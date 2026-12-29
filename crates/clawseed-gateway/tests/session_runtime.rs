//! End-to-end tests for connection-independent session runtimes.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use clawseed_agent::security::pairing::PairingGuard;
use clawseed_agent::tool_registry::DefaultToolRegistry;
use clawseed_api::memory_traits::Memory;
use clawseed_gateway::AppState;
use clawseed_gateway::api::{
    handle_api_session_abort, handle_api_session_delete, handle_api_session_messages,
    handle_api_session_state, handle_api_sessions_list, handle_api_sessions_running,
};
use clawseed_gateway::session_backend::SessionBackend;
use clawseed_gateway::session_sqlite::SqliteSessionBackend;
use clawseed_gateway::ws::handle_ws_chat;
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use parking_lot::Mutex;
use tokio_tungstenite::{connect_async, tungstenite::Message};

struct MockMemory;

#[async_trait::async_trait]
impl Memory for MockMemory {
    fn name(&self) -> &str {
        "mock"
    }
    async fn store(
        &self,
        _key: &str,
        _content: &str,
        _category: clawseed_api::memory_traits::MemoryCategory,
        _session_id: Option<&str>,
    ) -> anyhow::Result<()> {
        Ok(())
    }
    async fn recall(
        &self,
        _query: &str,
        _limit: usize,
        _session_id: Option<&str>,
        _since: Option<&str>,
        _until: Option<&str>,
        _search_mode: Option<clawseed_api::memory_traits::SearchMode>,
    ) -> anyhow::Result<Vec<clawseed_api::memory_traits::MemoryEntry>> {
        Ok(Vec::new())
    }
    async fn get(
        &self,
        _key: &str,
    ) -> anyhow::Result<Option<clawseed_api::memory_traits::MemoryEntry>> {
        Ok(None)
    }
    async fn list(
        &self,
        _category: Option<&clawseed_api::memory_traits::MemoryCategory>,
        _session_id: Option<&str>,
    ) -> anyhow::Result<Vec<clawseed_api::memory_traits::MemoryEntry>> {
        Ok(Vec::new())
    }
    async fn forget(&self, _key: &str) -> anyhow::Result<bool> {
        Ok(false)
    }
    async fn count(&self) -> anyhow::Result<usize> {
        Ok(0)
    }
    async fn health_check(&self) -> bool {
        true
    }
}

#[derive(Clone)]
enum MockReply {
    Text {
        chunks: Vec<String>,
        delay_ms: u64,
    },
    ToolCalls(Vec<clawseed_api::provider::ToolCall>),
    /// Emit reasoning then end the stream without a finish chunk.
    ReasoningThenEof {
        reasoning: String,
    },
    /// Non-streaming reply that is only valid for one model id.
    NonStreamTextForModel {
        model: &'static str,
        content: &'static str,
    },
}

impl MockReply {
    fn text(chunks: &[&str], delay_ms: u64) -> Self {
        Self::Text {
            chunks: chunks.iter().map(|s| (*s).to_string()).collect(),
            delay_ms,
        }
    }
}

type MockQueue = Arc<Mutex<VecDeque<MockReply>>>;

async fn mock_chat(State(queue): State<MockQueue>, body: String) -> impl IntoResponse {
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let is_stream = parsed["stream"].as_bool().unwrap_or(false);
    let reply = queue
        .lock()
        .pop_front()
        .unwrap_or_else(|| MockReply::text(&["done"], 0));
    if let MockReply::NonStreamTextForModel { model, content } = reply {
        if is_stream || parsed["model"].as_str() != Some(model) {
            return (
                StatusCode::BAD_REQUEST,
                format!("unexpected title model: {}", parsed["model"]),
            )
                .into_response();
        }
        return axum::Json(serde_json::json!({
            "id": format!("chatcmpl-{}", uuid::Uuid::new_v4()),
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": content},
                "finish_reason": "stop",
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        }))
        .into_response();
    }
    let (chunks, tool_calls, delay_ms, reasoning) = match reply {
        MockReply::Text { chunks, delay_ms } => (chunks, Vec::new(), delay_ms, None),
        MockReply::ToolCalls(calls) => (Vec::new(), calls, 0, None),
        MockReply::ReasoningThenEof { reasoning } => (Vec::new(), Vec::new(), 0, Some(reasoning)),
        MockReply::NonStreamTextForModel { .. } => unreachable!(),
    };
    let chat_id = format!("chatcmpl-{}", uuid::Uuid::new_v4());
    if !is_stream {
        let content = chunks.concat();
        let tool_calls_json: Vec<serde_json::Value> = tool_calls
            .iter()
            .enumerate()
            .map(|(index, call)| {
                serde_json::json!({
                    "id": call.id,
                    "type": "function",
                    "function": {"name": call.name, "arguments": call.arguments},
                    "index": index
                })
            })
            .collect();
        return axum::Json(serde_json::json!({
            "id": chat_id,
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": content,
                    "tool_calls": if tool_calls_json.is_empty() { serde_json::Value::Null } else { serde_json::Value::Array(tool_calls_json) },
                },
                "finish_reason": if tool_calls.is_empty() { "stop" } else { "tool_calls" }
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        }))
        .into_response();
    }

    let role_chunk = serde_json::json!({
        "id": chat_id,
        "object": "chat.completion.chunk",
        "choices": [{"index": 0, "delta": {"role": "assistant", "content": ""}, "finish_reason": null}]
    })
    .to_string();
    if let Some(reasoning) = reasoning {
        let reasoning_frame = format!(
            "data: {}\n\n",
            serde_json::json!({
                "id": chat_id,
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {"reasoning_content": reasoning}, "finish_reason": null}]
            })
        );
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(4);
        tokio::spawn(async move {
            let _ = tx.send(Ok(format!("data: {role_chunk}\n\n"))).await;
            let _ = tx.send(Ok(reasoning_frame)).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = tx
                .send(Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "network stalled",
                )))
                .await;
        });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/event-stream".to_string())],
            Body::from_stream(stream),
        )
            .into_response();
    }
    let mut content_frames = Vec::new();
    for chunk in &chunks {
        content_frames.push(format!(
            "data: {}\n\n",
            serde_json::json!({
                "id": chat_id,
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {"content": chunk}, "finish_reason": null}]
            })
        ));
    }
    let mut tool_frames = Vec::new();
    for (index, call) in tool_calls.iter().enumerate() {
        tool_frames.push(format!(
            "data: {}\n\n",
            serde_json::json!({
                "id": chat_id,
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {
                    "tool_calls": [{
                        "index": index,
                        "id": call.id,
                        "type": "function",
                        "function": {"name": call.name, "arguments": call.arguments}
                    }]
                }, "finish_reason": null}]
            })
        ));
    }
    let finish = if tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    let finish_frame = format!(
        "data: {}\n\n",
        serde_json::json!({
            "id": chat_id,
            "object": "chat.completion.chunk",
            "choices": [{"index": 0, "delta": {}, "finish_reason": finish}]
        })
    );
    let mut usage_frame = String::new();
    if parsed
        .pointer("/stream_options/include_usage")
        .and_then(|value| value.as_bool())
        == Some(true)
    {
        usage_frame = format!(
            "data: {}\n\n",
            serde_json::json!({
                "choices": [],
                "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
            })
        );
    }

    if delay_ms == 0 {
        let mut body = format!("data: {role_chunk}\n\n");
        body.push_str(&content_frames.concat());
        body.push_str(&tool_frames.concat());
        body.push_str(&finish_frame);
        body.push_str(&usage_frame);
        body.push_str("data: [DONE]\n\n");
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/event-stream".to_string())],
            body,
        )
            .into_response();
    }

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(32);
    tokio::spawn(async move {
        let _ = tx.send(Ok(format!("data: {role_chunk}\n\n"))).await;
        for frame in content_frames {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            if tx.send(Ok(frame)).await.is_err() {
                return;
            }
        }
        let _ = tx.send(Ok(finish_frame)).await;
        if !usage_frame.is_empty() {
            let _ = tx.send(Ok(usage_frame)).await;
        }
        let _ = tx.send(Ok("data: [DONE]\n\n".to_string())).await;
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/event-stream".to_string())],
        Body::from_stream(stream),
    )
        .into_response()
}

fn make_config(
    api_addr: std::net::SocketAddr,
    workspace: &std::path::Path,
) -> clawseed_config::schema::Config {
    let mut config = clawseed_config::schema::Config {
        workspace_dir: workspace.to_path_buf(),
        ..Default::default()
    };
    config.user_model.enabled = false;
    config.providers.fallback = Some("openai".into());
    config.providers.models.insert(
        "openai".into(),
        clawseed_config::schema::ModelProviderConfig {
            vision: Default::default(),
            api_key: Some("test-key".into()),
            base_url: Some(format!("http://{api_addr}/v1")),
            model: Some("test-model".into()),
            name: None,
            api_path: None,
            temperature: None,
            models: vec!["test-model".into()],
            timeout_secs: None,
            extra_headers: Default::default(),
            wire_api: None,
            max_tokens: None,
            context_window_tokens: None,
            model_context_windows: Default::default(),
            reasoning_effort: None,
            reasoning_levels: None,
            provider_extra: None,
            merge_system_into_user: false,
        },
    );
    // Runtime/transport tests need tools enabled; persona permission mode
    // defaults to readonly in production.
    config
        .agents
        .entry("default".into())
        .or_default()
        .permission_mode = Some(clawseed_config::schema::AutonomyLevel::Full);
    config
}

fn make_state(config: clawseed_config::schema::Config, api_addr: std::net::SocketAddr) -> AppState {
    let provider: Arc<dyn clawseed_api::provider::Provider> = Arc::from(
        clawseed_providers::create_resilient_provider_with_options(
            "openai",
            Some("test-key"),
            Some(&format!("http://{api_addr}/v1")),
            &clawseed_config::schema::ReliabilityConfig {
                max_retries: 0,
                ..Default::default()
            },
            &clawseed_providers::ProviderRuntimeOptions::default(),
        )
        .unwrap(),
    );
    AppState {
        config: Arc::new(Mutex::new(config)),
        provider,
        model: "test-model".into(),
        temperature: 0.0,
        mem: Arc::new(MockMemory),
        user_profile_store: None,
        auto_save: false,
        webhook_secret_hash: None,
        pairing: Arc::new(PairingGuard::new(false, &[])),
        trust_forwarded_headers: false,
        rate_limiter: Arc::new(clawseed_gateway::GatewayRateLimiter::new(100, 100, 100)),
        auth_limiter: Arc::new(clawseed_gateway::auth_rate_limit::AuthRateLimiter::new()),
        idempotency_store: Arc::new(clawseed_gateway::IdempotencyStore::new(
            Duration::from_secs(300),
            1000,
        )),
        observer: Arc::new(clawseed_agent::observability::NoopObserver),
        tool_registry: Arc::new(DefaultToolRegistry::new()),
        mcp_registry: clawseed_gateway::mcp::empty_shared_mcp_registry(),
        shared_builtin_tools: Arc::new(parking_lot::RwLock::new(Arc::new([]))),
        shared_tool_sources: Arc::new(parking_lot::RwLock::new(HashMap::new())),
        plugin_sessions: Arc::new(parking_lot::RwLock::new(HashMap::new())),
        tools_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        skill_index: Arc::new(parking_lot::RwLock::new(Vec::new())),
        skills_excluded: Arc::new(std::sync::Mutex::new(Vec::new())),
        cost_tracker: None,
        event_tx: tokio::sync::broadcast::channel(64).0,
        event_buffer: Arc::new(clawseed_gateway::EventBuffer::new(16)),
        maintenance_lock: Default::default(),
        shutdown_tx: tokio::sync::watch::channel(false).0,
        node_registry: Arc::new(clawseed_gateway::NodeRegistry::new(16)),
        session_backend: None,
        session_queue: Arc::new(clawseed_gateway::session_queue::SessionActorQueue::new(
            8, 30, 600,
        )),
        workspaces: Arc::new(parking_lot::Mutex::new(
            clawseed_gateway::workspace_registry::WorkspaceRegistry::ephemeral(),
        )),
        path_prefix: String::new(),
        web_dist_dir: None,
        canvas_store: clawseed_agent::tools::CanvasStore::new(),
        session_runtimes: Arc::new(
            clawseed_gateway::session_runtime::SessionRuntimeRegistry::new(),
        ),
        ask_user_manager: Arc::new(clawseed_gateway::ask_user::AskUserManager::new(
            tokio::sync::broadcast::channel(1).0,
        )),
    }
}

struct TestEnv {
    addr: std::net::SocketAddr,
    state: AppState,
    backend: Arc<SqliteSessionBackend>,
    _tmp: tempfile::TempDir,
    _api_task: tokio::task::JoinHandle<()>,
    _gateway_task: tokio::task::JoinHandle<()>,
}

async fn setup(replies: Vec<MockReply>) -> TestEnv {
    setup_with(replies, |_| {}).await
}

async fn setup_with(replies: Vec<MockReply>, configure: impl FnOnce(&mut AppState)) -> TestEnv {
    let tmp = tempfile::tempdir().unwrap();
    let queue: MockQueue = Arc::new(Mutex::new(replies.into_iter().collect()));
    let api = Router::new()
        .route("/v1/chat/completions", post(mock_chat))
        .with_state(queue);
    let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = api_listener.local_addr().unwrap();
    let api_task = tokio::spawn(async move { axum::serve(api_listener, api).await.unwrap() });

    let config = make_config(api_addr, tmp.path());
    let mut state = make_state(config, api_addr);
    let backend = Arc::new(SqliteSessionBackend::new(tmp.path()).unwrap());
    state.session_backend = Some(backend.clone());
    configure(&mut state);
    let app = Router::new()
        .route("/ws/chat", get(handle_ws_chat))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let gateway_task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    TestEnv {
        addr,
        state,
        backend,
        _tmp: tmp,
        _api_task: api_task,
        _gateway_task: gateway_task,
    }
}

async fn connect(
    addr: std::net::SocketAddr,
    session_id: &str,
) -> (
    futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        Message,
    >,
    futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
    serde_json::Value,
) {
    let (socket, _) = connect_async(format!(
        "ws://{addr}/ws/chat?session_id={session_id}&name=TestSession"
    ))
    .await
    .unwrap();
    let (mut tx, mut rx) = socket.split();
    let started = expect_type(&mut rx, "session_start").await;
    tx.send(Message::Text("{\"type\":\"connect\"}".into()))
        .await
        .unwrap();
    expect_type(&mut rx, "connected").await;
    (tx, rx, started)
}

async fn connect_sync(
    addr: std::net::SocketAddr,
    query: &str,
) -> (
    futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        Message,
    >,
    futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
    serde_json::Value,
) {
    let (socket, _) = connect_async(format!("ws://{addr}/ws/chat?{query}"))
        .await
        .unwrap();
    let (tx, mut rx) = socket.split();
    let started = expect_type(&mut rx, "session_start").await;
    (tx, rx, started)
}

async fn next_json(
    rx: &mut futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
) -> Option<serde_json::Value> {
    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            msg = rx.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        return Some(serde_json::from_str(&text).unwrap());
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return None,
                    _ => {}
                }
            }
            _ = &mut deadline => panic!("timeout waiting for next ws frame"),
        }
    }
}

async fn expect_type(
    rx: &mut futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
    expected: &str,
) -> serde_json::Value {
    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            msg = rx.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                        if value["type"].as_str() == Some(expected) {
                            return value;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => panic!("closed while waiting for {expected}"),
                    Some(Err(error)) => panic!("ws error while waiting for {expected}: {error}"),
                    _ => {}
                }
            }
            _ = &mut deadline => panic!("timeout waiting for {expected}"),
        }
    }
}

async fn response_json(response: axum::response::Response) -> serde_json::Value {
    let body = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&body).unwrap()
}

async fn wait_for_idle(state: &AppState, session_id: &str) {
    let key = format!("gw_{session_id}");
    for _ in 0..200 {
        if let Some(runtime) = state.session_runtimes.get(&key)
            && let Some(snapshot) = runtime.snapshot().await
            && snapshot.state == "idle"
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("session {session_id} never became idle");
}

#[tokio::test]
async fn disconnect_mid_turn_keeps_running_and_persists_result() {
    let env = setup(vec![MockReply::text(&["hello ", "world", "!"], 150)]).await;
    let (mut tx, mut rx, started) = connect(env.addr, "disc").await;
    assert!(started["epoch"].is_string());
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "hi"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let chunk = expect_type(&mut rx, "chunk").await;
    assert!(chunk["seq"].as_u64().is_some());
    assert!(chunk["turn_id"].is_string());

    // While running, REST state exposes live progress and history_version excludes
    // streaming placeholder updates.
    let live = response_json(
        handle_api_session_state(
            State(env.state.clone()),
            HeaderMap::new(),
            axum::extract::Path("disc".to_string()),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(live["state"], "running");
    assert_eq!(live["history_version"], 1);
    assert!(live["active_turn"]["text"].is_string());
    assert!(
        live["active_turn"]["text"]
            .as_str()
            .unwrap()
            .contains("hello ")
    );
    assert_eq!(live["epoch"], started["epoch"]);
    assert!(live["seq"].as_u64().unwrap() >= 2);

    let list = response_json(
        handle_api_sessions_list(State(env.state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    let entry = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["session_id"] == "disc")
        .unwrap();
    assert_eq!(entry["state"], "running");
    assert_eq!(entry["running"], true);
    assert!(entry["turn_id"].is_string());
    let running = response_json(
        handle_api_sessions_running(State(env.state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    assert!(
        running["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["session_id"] == "disc")
    );

    let streaming = response_json(
        handle_api_session_messages(
            State(env.state.clone()),
            HeaderMap::new(),
            axum::extract::Path("disc".to_string()),
        )
        .await
        .into_response(),
    )
    .await;
    let messages = streaming["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["status"], "streaming");
    assert!(messages[1]["turn_id"].is_string());
    assert_eq!(streaming["history_version"], 1);

    // Dropping the socket must not cancel the turn.
    drop(tx);
    drop(rx);
    wait_for_idle(&env.state, "disc").await;

    let history = env.backend.load_with_presentations("gw_disc");
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].role, "assistant");
    assert_eq!(history[1].content, "hello world!");
    assert_eq!(history[1].status, "complete");
    assert!(history[1].turn_id.is_some());
    assert_eq!(env.backend.history_version("gw_disc"), 2);

    let final_state = response_json(
        handle_api_session_state(
            State(env.state.clone()),
            HeaderMap::new(),
            axum::extract::Path("disc".to_string()),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(final_state["state"], "idle");
    assert!(final_state["active_turn"].is_null());
    assert_eq!(final_state["history_version"], 2);
}

#[tokio::test]
async fn rest_abort_after_disconnect_persists_interrupted_turn() {
    let env = setup(vec![MockReply::text(&["partial ", "answer"], 250)]).await;
    let (mut tx, mut rx, _) = connect(env.addr, "abort-me").await;
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "hi"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "chunk").await;
    drop(tx);
    drop(rx);

    let aborted = response_json(
        handle_api_session_abort(
            State(env.state.clone()),
            HeaderMap::new(),
            axum::extract::Path("abort-me".to_string()),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(aborted["status"], "aborted");
    wait_for_idle(&env.state, "abort-me").await;

    let history = env.backend.load_with_presentations("gw_abort-me");
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].status, "interrupted");
    assert!(history[1].content.contains("partial"));
    assert!(history[1].content.contains("[interrupted by user]"));
    assert_eq!(env.backend.history_version("gw_abort-me"), 2);
}

#[tokio::test]
async fn delete_during_turn_waits_for_exit_and_purges() {
    let env = setup(vec![MockReply::text(&["long ", "answer"], 200)]).await;
    let (mut tx, mut rx, _) = connect(env.addr, "delete-me").await;
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "hi"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "chunk").await;

    let deleted = response_json(
        handle_api_session_delete(
            State(env.state.clone()),
            HeaderMap::new(),
            axum::extract::Path("delete-me".to_string()),
            axum::extract::Query(HashMap::new()),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(deleted["deleted"], true);
    assert!(env.backend.is_session_deleted("gw_delete-me").unwrap());
    assert!(env.backend.load("gw_delete-me").is_empty());
    assert!(env.state.session_runtimes.get("gw_delete-me").is_none());
}

#[tokio::test]
async fn concurrent_regenerate_allows_only_one_turn() {
    let env = setup(vec![
        MockReply::text(&["original"], 0),
        MockReply::text(&["regenerated"], 150),
    ])
    .await;
    let (mut tx1, mut rx1, _) = connect(env.addr, "regen").await;
    let (mut tx2, mut rx2, _) = connect(env.addr, "regen").await;
    tx1.send(Message::Text(
        serde_json::json!({"type": "message", "content": "hi"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx1, "done").await;
    expect_type(&mut rx2, "done").await;

    let frame = serde_json::json!({"type": "regenerate"}).to_string();
    tx1.send(Message::Text(frame.clone().into())).await.unwrap();
    tx2.send(Message::Text(frame.into())).await.unwrap();

    async fn collect_outcome(
        rx: &mut futures_util::stream::SplitStream<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
        >,
    ) -> (bool, bool) {
        let deadline = tokio::time::sleep(Duration::from_secs(5));
        tokio::pin!(deadline);
        let mut saw_done = false;
        let mut saw_busy = false;
        loop {
            tokio::select! {
                msg = rx.next() => {
                    match msg {
                        Some(Ok(Message::Text(text))) => {
                            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                            match value["type"].as_str() {
                                Some("done") => saw_done = true,
                                Some("error") if value["code"] == "SESSION_BUSY" => saw_busy = true,
                                _ => {}
                            }
                            if saw_done {
                                return (saw_done, saw_busy);
                            }
                        }
                        Some(Ok(Message::Close(_))) | None => return (saw_done, saw_busy),
                        _ => {}
                    }
                }
                _ = &mut deadline => return (saw_done, saw_busy),
            }
        }
    }
    let ((done1, busy1), (done2, busy2)) =
        tokio::join!(collect_outcome(&mut rx1), collect_outcome(&mut rx2));
    assert!(done1 && done2, "both subscribers observe the winning done");
    assert!(busy1 ^ busy2, "exactly one regenerate is rejected as busy");

    let history = env.backend.load("gw_regen");
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].content, "regenerated");
}

#[tokio::test]
async fn ask_user_state_lives_in_runtime_and_answers_are_broadcast() {
    let env = setup_with(
        vec![
            MockReply::ToolCalls(vec![clawseed_api::provider::ToolCall {
                id: "call_q".into(),
                name: "ask_user".into(),
                arguments: r#"{"type":"text","question":"What is your name?"}"#.into(),
            }]),
            MockReply::text(&["Hello Ada"], 0),
        ],
        |state| {
            let tool: Arc<dyn clawseed_api::tool::Tool> = Arc::new(
                clawseed_tools::ask_user::AskUserTool::new(state.ask_user_manager.clone()),
            );
            *state.shared_builtin_tools.write() = Arc::from([tool]);
        },
    )
    .await;
    let (mut tx1, mut rx1, _) = connect(env.addr, "ask-user").await;
    let (mut tx2, mut rx2, _) = connect(env.addr, "ask-user").await;
    tx1.send(Message::Text(
        serde_json::json!({"type": "message", "content": "ask me"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    let request1 = expect_type(&mut rx1, "ask_user_request").await;
    let request2 = expect_type(&mut rx2, "ask_user_request").await;
    assert_eq!(request1["request_id"], request2["request_id"]);
    assert_eq!(request1["question"], "What is your name?");
    assert!(request1["seq"].as_u64().is_some());
    assert!(request1["turn_id"].is_string());

    let state_json = response_json(
        handle_api_session_state(
            State(env.state.clone()),
            HeaderMap::new(),
            axum::extract::Path("ask-user".to_string()),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(state_json["state"], "running");
    assert_eq!(
        state_json["active_turn"]["pending_question"]["request_id"],
        request1["request_id"]
    );
    assert_eq!(
        state_json["active_turn"]["pending_question"]["question"],
        "What is your name?"
    );

    tx2.send(Message::Text(
        serde_json::json!({
            "type": "ask_user_response",
            "request_id": request1["request_id"],
            "turn_id": request1["turn_id"],
            "tool_call_id": request1["tool_call_id"],
            "status": "accepted",
            "answer": "Ada",
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let ack = expect_type(&mut rx2, "ask_user_ack").await;
    assert_eq!(ack["status"], "accepted");
    let broadcast2 = expect_type(&mut rx2, "ask_user_acknowledged").await;
    assert_eq!(broadcast2["status"], "accepted");
    let broadcast1 = expect_type(&mut rx1, "ask_user_acknowledged").await;
    assert_eq!(broadcast1["request_id"], request1["request_id"]);
    let done = expect_type(&mut rx1, "done").await;
    assert_eq!(done["full_response"], "Hello Ada");
    let done2 = expect_type(&mut rx2, "done").await;
    assert_eq!(done2["full_response"], "Hello Ada");
    wait_for_idle(&env.state, "ask-user").await;
}

#[tokio::test]
async fn remote_tool_registration_is_isolated_per_connection() {
    let env = setup(vec![]).await;
    let (mut tx1, mut rx1, _) = connect(env.addr, "remote-tools").await;
    let (mut tx2, mut rx2, _) = connect(env.addr, "remote-tools").await;
    let spec = |name: &str| {
        serde_json::json!({
            "name": name,
            "description": "remote tool",
            "parameters": {"type": "object", "properties": {}}
        })
    };
    tx1.send(Message::Text(
        serde_json::json!({
            "type": "register_tools",
            "tools": [spec("shared_tool"), spec("only_conn1_tool")]
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let ack1 = expect_type(&mut rx1, "tools_registered").await;
    assert_eq!(ack1["registered"], 2);
    tx2.send(Message::Text(
        serde_json::json!({
            "type": "register_tools",
            "tools": [spec("shared_tool")]
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let ack2 = expect_type(&mut rx2, "tools_registered").await;
    assert_eq!(ack2["registered"], 1);
    assert!(env.state.tool_registry.get_entry("shared_tool").is_some());
    assert!(
        env.state
            .tool_registry
            .get_entry("only_conn1_tool")
            .is_some()
    );

    drop(tx1);
    drop(rx1);
    for _ in 0..100 {
        if env
            .state
            .tool_registry
            .get_entry("only_conn1_tool")
            .is_none()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        env.state
            .tool_registry
            .get_entry("only_conn1_tool")
            .is_none()
    );
    assert!(
        env.state.tool_registry.get_entry("shared_tool").is_some(),
        "shared tool must survive while another connection still provides it"
    );

    // Connection 2 still lists and can use its registration.
    tx2.send(Message::Text(
        serde_json::json!({"type": "get_registered_tools"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let tools = expect_type(&mut rx2, "registered_tools").await;
    assert_eq!(tools["tools"].as_array().unwrap().len(), 1);
    assert_eq!(tools["tools"][0]["name"], "shared_tool");
}

#[tokio::test]
async fn reconnect_with_cursor_replays_missing_events() {
    let env = setup(vec![MockReply::text(&["one ", "two ", "three"], 150)]).await;
    let (mut tx, mut rx, started) =
        connect_sync(env.addr, "session_id=resume-cursor&name=TestSession").await;
    let epoch = started["epoch"].as_str().unwrap().to_string();
    let initial = next_json(&mut rx).await.unwrap();
    assert_eq!(initial["type"], "session_snapshot");
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "go"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let first_chunk = expect_type(&mut rx, "chunk").await;
    let first_seq = first_chunk["seq"].as_u64().unwrap();
    drop(tx);
    drop(rx);

    let (tx2, mut rx2, started2) = connect_sync(
        env.addr,
        &format!("session_id=resume-cursor&name=TestSession&last_seq={first_seq}&epoch={epoch}"),
    )
    .await;
    assert_eq!(started2["epoch"], epoch);
    let resumed = next_json(&mut rx2).await.unwrap();
    assert_eq!(resumed["type"], "session_resumed");
    assert_eq!(resumed["epoch"], epoch);
    assert_eq!(resumed["from_seq"], first_seq);
    assert!(resumed["to_seq"].as_u64().unwrap() >= first_seq);

    let mut seqs = Vec::new();
    let mut saw_done = false;
    while let Some(frame) = next_json(&mut rx2).await {
        if frame["type"] == "done" {
            assert_eq!(frame["full_response"], "one two three");
            saw_done = true;
            break;
        }
        if let Some(seq) = frame["seq"].as_u64() {
            seqs.push(seq);
        }
    }
    assert!(saw_done);
    assert!(!seqs.is_empty());
    assert_eq!(seqs[0], first_seq + 1);
    for pair in seqs.windows(2) {
        assert_eq!(pair[1], pair[0] + 1, "replayed events must be contiguous");
    }
    assert!(seqs.iter().all(|seq| *seq > first_seq));
    drop(tx2);
}

#[tokio::test]
async fn snapshot_is_used_for_wrong_epoch_or_after_runtime_rebuild() {
    let env = setup(vec![MockReply::text(&["alpha ", "beta"], 200)]).await;
    let (mut tx, mut rx, started) =
        connect_sync(env.addr, "session_id=snap-epoch&name=TestSession").await;
    let epoch = started["epoch"].as_str().unwrap().to_string();
    let initial = next_json(&mut rx).await.unwrap();
    assert_eq!(initial["type"], "session_snapshot");
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "go"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let first_chunk = expect_type(&mut rx, "chunk").await;
    let first_seq = first_chunk["seq"].as_u64().unwrap();

    // Wrong epoch while the turn is running forces a live snapshot.
    let (_tx2, mut rx2, _) = connect_sync(
        env.addr,
        &format!("session_id=snap-epoch&name=TestSession&last_seq={first_seq}&epoch=wrong"),
    )
    .await;
    let snapshot = next_json(&mut rx2).await.unwrap();
    assert_eq!(snapshot["type"], "session_snapshot");
    assert_eq!(snapshot["epoch"], epoch);
    assert_eq!(snapshot["state"], "running");
    assert!(
        snapshot["active_turn"]["text"]
            .as_str()
            .unwrap()
            .contains("alpha ")
    );
    let snapshot_seq = snapshot["seq"].as_u64().unwrap();
    assert!(snapshot_seq >= first_seq);

    // Live events after the snapshot continue strictly after snapshot.seq.
    let mut saw_done = false;
    while let Some(frame) = next_json(&mut rx2).await {
        if let Some(seq) = frame["seq"].as_u64() {
            assert!(
                seq > snapshot_seq,
                "live event {seq} must be > {snapshot_seq}"
            );
        }
        if frame["type"] == "done" {
            assert_eq!(frame["full_response"], "alpha beta");
            saw_done = true;
            break;
        }
    }
    assert!(saw_done);
    drop(tx);

    // Rebuilding the runtime changes epoch, so an old cursor gets a snapshot.
    let old_runtime = env.state.session_runtimes.remove("gw_snap-epoch").unwrap();
    old_runtime.shutdown();
    let (_tx3, mut rx3, started3) = connect_sync(
        env.addr,
        "session_id=snap-epoch&name=TestSession&last_seq=1&epoch=old",
    )
    .await;
    let new_epoch = started3["epoch"].as_str().unwrap().to_string();
    assert_ne!(new_epoch, epoch);
    let rebuilt = next_json(&mut rx3).await.unwrap();
    assert_eq!(rebuilt["type"], "session_snapshot");
    assert_eq!(rebuilt["epoch"], new_epoch);
    assert_eq!(rebuilt["state"], "idle");
    assert!(rebuilt["active_turn"].is_null());
    assert!(rebuilt["history_version"].as_u64().unwrap() >= 2);
}

#[tokio::test]
async fn replay_includes_image_context_and_debug_prompt() {
    let env = setup(vec![MockReply::text(&["answer"], 0)]).await;
    let (mut tx, mut rx, started) =
        connect_sync(env.addr, "session_id=events-consistent&name=TestSession").await;
    let epoch = started["epoch"].as_str().unwrap().to_string();
    let initial = next_json(&mut rx).await.unwrap();
    let base_seq = initial["seq"].as_u64().unwrap();
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "hi", "debug": true})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let mut done_seq = 0;
    while let Some(frame) = next_json(&mut rx).await {
        if frame["type"] == "done" {
            done_seq = frame["seq"].as_u64().unwrap();
            break;
        }
    }
    assert!(done_seq > base_seq);
    drop(tx);
    drop(rx);

    let (_tx2, mut rx2, _) = connect_sync(
        env.addr,
        &format!("session_id=events-consistent&name=TestSession&last_seq={base_seq}&epoch={epoch}"),
    )
    .await;
    let resumed = next_json(&mut rx2).await.unwrap();
    assert_eq!(resumed["type"], "session_resumed");
    assert_eq!(resumed["from_seq"], base_seq);
    let mut types = Vec::new();
    let mut seqs = Vec::new();
    while let Some(frame) = next_json(&mut rx2).await {
        if let Some(seq) = frame["seq"].as_u64() {
            seqs.push(seq);
        }
        types.push(frame["type"].as_str().unwrap_or("").to_string());
        if frame["type"] == "done" {
            assert_eq!(frame["seq"].as_u64().unwrap(), done_seq);
            break;
        }
    }
    assert!(types.iter().any(|t| t == "image_context"));
    assert!(types.iter().any(|t| t == "debug_prompt"));
    assert!(types.iter().any(|t| t == "chunk_reset"));
    assert_eq!(types.last().map(String::as_str), Some("done"));
    assert_eq!(seqs[0], base_seq + 1);
    for pair in seqs.windows(2) {
        assert_eq!(pair[1], pair[0] + 1);
    }
}

#[tokio::test]
async fn ring_overflow_falls_back_to_snapshot() {
    let env = setup_with(vec![MockReply::text(&["x", "y", "z", "w"], 0)], |state| {
        let mut config = state.config.lock();
        config.gateway.event_ring_max_events = 2;
        config.gateway.subscriber_queue_capacity = 64;
    })
    .await;
    let (mut tx, mut rx, started) =
        connect_sync(env.addr, "session_id=ring-overflow&name=TestSession").await;
    let epoch = started["epoch"].as_str().unwrap().to_string();
    let initial = next_json(&mut rx).await.unwrap();
    let base_seq = initial["seq"].as_u64().unwrap();
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "hi"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "done").await;
    drop(tx);
    drop(rx);

    let (_tx2, mut rx2, _) = connect_sync(
        env.addr,
        &format!("session_id=ring-overflow&name=TestSession&last_seq={base_seq}&epoch={epoch}"),
    )
    .await;
    let frame = next_json(&mut rx2).await.unwrap();
    assert_eq!(frame["type"], "session_snapshot");
    assert!(frame["seq"].as_u64().unwrap() > base_seq);
}

#[tokio::test]
async fn large_snapshot_is_chunked_and_followed_by_live_events() {
    let env = setup_with(
        vec![MockReply::text(&["A".repeat(300).as_str(), "tail"], 250)],
        |state| {
            let mut config = state.config.lock();
            config.gateway.snapshot_chunk_bytes = 120;
            config.gateway.subscriber_queue_capacity = 64;
        },
    )
    .await;
    let (mut tx, mut rx, started) =
        connect_sync(env.addr, "session_id=chunked-snap&name=TestSession").await;
    let epoch = started["epoch"].as_str().unwrap().to_string();
    let _initial = next_json(&mut rx).await.unwrap();
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "hi"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let first_chunk = expect_type(&mut rx, "chunk").await;
    assert!(first_chunk["seq"].as_u64().is_some());

    let (_tx2, mut rx2, _) = connect_sync(
        env.addr,
        &format!("session_id=chunked-snap&name=TestSession&last_seq=0&epoch=wrong-{epoch}"),
    )
    .await;
    let mut chunks: Vec<(usize, usize, String)> = Vec::new();
    let mut snapshot_seq;
    loop {
        let frame = next_json(&mut rx2).await.unwrap();
        assert_eq!(frame["type"], "session_snapshot_chunk");
        let index = frame["chunk_index"].as_u64().unwrap() as usize;
        let count = frame["chunk_count"].as_u64().unwrap() as usize;
        assert!(count > 1);
        chunks.push((index, count, frame["chunk"].as_str().unwrap().to_string()));
        snapshot_seq = frame["seq"].as_u64().unwrap();
        if chunks.len() == count {
            break;
        }
    }
    chunks.sort_by_key(|(index, _, _)| *index);
    let joined: String = chunks.into_iter().map(|(_, _, chunk)| chunk).collect();
    let snapshot: serde_json::Value = serde_json::from_str(&joined).unwrap();
    assert_eq!(snapshot["type"], "session_snapshot");
    assert_eq!(snapshot["epoch"], epoch);
    assert_eq!(snapshot["state"], "running");
    assert!(
        snapshot["active_turn"]["text"]
            .as_str()
            .unwrap()
            .contains('A')
    );
    assert_eq!(snapshot["seq"].as_u64().unwrap(), snapshot_seq);

    let mut saw_live = false;
    while let Some(frame) = next_json(&mut rx2).await {
        if let Some(seq) = frame["seq"].as_u64() {
            assert!(seq > snapshot_seq);
            saw_live = true;
        }
        if frame["type"] == "done" {
            break;
        }
    }
    assert!(saw_live);
}

#[tokio::test]
async fn explicit_sync_resumes_or_snapshots_without_reordering() {
    let env = setup(vec![MockReply::text(&["one ", "two"], 0)]).await;
    let (mut tx, mut rx, started) =
        connect_sync(env.addr, "session_id=explicit-sync&name=TestSession").await;
    let epoch = started["epoch"].as_str().unwrap().to_string();
    let _initial = next_json(&mut rx).await.unwrap();
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "hi"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let mut current_seq = 0;
    while let Some(frame) = next_json(&mut rx).await {
        if let Some(seq) = frame["seq"].as_u64() {
            current_seq = seq;
        }
        if frame["type"] == "agent_end" {
            break;
        }
    }
    assert!(current_seq > 0);

    tx.send(Message::Text(
        serde_json::json!({"type": "sync", "last_seq": current_seq, "epoch": epoch})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let resumed = next_json(&mut rx).await.unwrap();
    assert_eq!(resumed["type"], "session_resumed");
    assert_eq!(resumed["from_seq"], current_seq);
    assert_eq!(resumed["to_seq"], current_seq);

    tx.send(Message::Text(
        serde_json::json!({"type": "sync", "last_seq": current_seq - 1, "epoch": epoch})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let snapshot = next_json(&mut rx).await.unwrap();
    assert_eq!(snapshot["type"], "session_snapshot");
    assert_eq!(snapshot["seq"], current_seq);
}

#[tokio::test]
async fn slow_subscriber_gets_resync_required_and_turn_continues() {
    let payload = "x".repeat(4096);
    let chunks: Vec<&str> = (0..200).map(|_| payload.as_str()).collect();
    let env = setup_with(vec![MockReply::text(&chunks, 0)], |state| {
        state.config.lock().gateway.subscriber_queue_capacity = 2;
    })
    .await;
    let (mut tx, mut rx, _) = connect_sync(env.addr, "session_id=slow-sub&name=TestSession").await;
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "hi"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    // Do not read for a while so the socket blocks and the actor queue fills.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut saw_resync = false;
    while let Some(frame) = next_json(&mut rx).await {
        if frame["type"] == "resync_required" {
            assert_eq!(frame["reason"], "buffer_overflow");
            saw_resync = true;
        }
    }
    assert!(saw_resync, "slow subscriber must receive resync_required");
    wait_for_idle(&env.state, "slow-sub").await;
    let history = env.backend.load_with_presentations("gw_slow-sub");
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].status, "complete");
    assert_eq!(history[1].content.len(), 200 * 4096);
    assert_eq!(history[1].content, payload.repeat(200));

    // Reconnect recovers via snapshot.
    let (_tx2, mut rx2, _) = connect_sync(env.addr, "session_id=slow-sub&name=TestSession").await;
    let snapshot = next_json(&mut rx2).await.unwrap();
    assert_eq!(snapshot["type"], "session_snapshot");
    assert_eq!(snapshot["state"], "idle");
    assert!(snapshot["active_turn"].is_null());
}

#[tokio::test]
async fn failed_reasoning_turn_persists_thinking_and_regenerate_recovers_raw_user_text() {
    use clawseed_api::user_profile::{
        ProfileCategory, ProfileItemInput, ProfileSource, ProfileStatus, UserProfileStore,
    };
    use clawseed_gateway::session_backend::SessionBackend;

    let profile_dir = tempfile::tempdir().unwrap();
    let profile_store = Arc::new(
        clawseed_memory::user_profile::SqliteUserProfileStore::new(profile_dir.path()).unwrap(),
    );
    profile_store
        .upsert(
            clawseed_gateway::LOCAL_OWNER_USER_ID,
            ProfileItemInput {
                key: "response.style".into(),
                value: serde_json::json!("concise"),
                category: ProfileCategory::Preference,
                confidence: 1.0,
                source: ProfileSource::Explicit,
                status: ProfileStatus::Active,
                evidence_session_id: None,
                expires_at: None,
            },
        )
        .await
        .unwrap();
    let env = setup_with(
        vec![
            MockReply::ReasoningThenEof {
                reasoning: "thinking before stall".into(),
            },
            MockReply::text(&["fresh answer"], 0),
        ],
        move |state| state.user_profile_store = Some(profile_store),
    )
    .await;
    let (mut tx, mut rx, _) = connect(env.addr, "stall").await;
    tx.send(Message::Text(
        serde_json::json!({"type": "message", "content": "explain 这个"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let error = loop {
        let value = next_json(&mut rx)
            .await
            .expect("socket closed before error");
        if value["type"] == "error" || value["type"] == "done" {
            break value;
        }
    };
    assert_eq!(error["type"], "error", "{error}");
    for _ in 0..100 {
        if env
            .backend
            .load_with_presentations("gw_stall")
            .iter()
            .any(|message| message.role == "assistant")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let history = env.backend.load_with_presentations("gw_stall");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].role, "user");
    assert!(
        history[0].content.contains("[Context]"),
        "{}",
        history[0].content
    );
    assert!(
        history[0].content.contains("preference.response_style"),
        "{}",
        history[0].content
    );
    assert_eq!(history[1].role, "assistant");
    assert_eq!(history[1].status, "interrupted");
    assert_eq!(history[1].content, "[interrupted by error]");
    let timeline = history[1]
        .timeline
        .as_ref()
        .expect("failed turn timeline must be persisted");
    assert!(
        timeline.to_string().contains("thinking before stall"),
        "{timeline}"
    );

    tx.send(Message::Text("{\"type\":\"regenerate\"}".into()))
        .await
        .unwrap();
    expect_type(&mut rx, "done").await;
    let after = env.backend.load_with_presentations("gw_stall");
    let last_user = after
        .iter()
        .rev()
        .find(|message| message.role == "user")
        .unwrap();
    assert!(
        last_user.content.contains("explain 这个"),
        "{}",
        last_user.content
    );
    assert!(
        !last_user.content.contains("[Context"),
        "{}",
        last_user.content
    );
    assert!(
        !last_user.content.contains("[/Context"),
        "{}",
        last_user.content
    );
    assert!(
        !last_user.content.contains("response.style"),
        "{}",
        last_user.content
    );
    assert_eq!(last_user.content.matches("explain 这个").count(), 1);
}

struct PingTool;

#[async_trait::async_trait]
impl clawseed_api::tool::Tool for PingTool {
    fn name(&self) -> &str {
        "ping"
    }
    fn description(&self) -> &str {
        "Sleep briefly and return pong"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {}})
    }
    async fn execute(
        &self,
        _args: serde_json::Value,
        _ctx: &dyn clawseed_api::tool_context::ToolContext,
    ) -> anyhow::Result<clawseed_api::tool::ToolResult> {
        tokio::time::sleep(Duration::from_millis(180)).await;
        Ok(clawseed_api::tool::ToolResult {
            media: Vec::new(),
            success: true,
            output: "pong".into(),
            error: None,
            presentation: None,
        })
    }
}

#[tokio::test]
async fn queued_prompt_runs_after_running_turn() {
    let env = setup(vec![
        MockReply::text(&["first ", "reply"], 120),
        MockReply::text(&["second reply"], 0),
    ])
    .await;
    let (mut tx, mut rx, _) = connect(env.addr, "queue-me").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "r1",
            "mode": "now",
            "content": "first"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "chunk").await;

    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "r2",
            "mode": "queue",
            "content": "second"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let ack = expect_type(&mut rx, "message_ack").await;
    assert_eq!(ack["request_id"], "r2");
    assert_eq!(ack["status"], "queued");
    assert!(ack["item_id"].is_string());
    let updated = expect_type(&mut rx, "queue_updated").await;
    assert!(
        updated["inbox"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["request_id"] == "r2" && item["content"] == "second")
    );
    expect_type(&mut rx, "user_message_injected").await;
    expect_type(&mut rx, "done").await;
    wait_for_idle(&env.state, "queue-me").await;

    let history = env.backend.load_with_presentations("gw_queue-me");
    assert_eq!(history.len(), 4, "{history:?}");
    assert_eq!(history[0].role, "user");
    assert!(history[0].content.contains("first"));
    assert_eq!(history[1].role, "assistant");
    assert_eq!(history[2].role, "user");
    assert!(history[2].content.contains("second"));
    assert_eq!(history[3].role, "assistant");
}

#[tokio::test]
async fn stop_button_aborts_and_continues_queued_prompt() {
    let env = setup(vec![
        MockReply::text(&["partial ", "reply"], 200),
        MockReply::text(&["queued reply"], 0),
    ])
    .await;
    let (mut tx, mut rx, _) = connect(env.addr, "stop-queue").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "s1",
            "mode": "now",
            "content": "first"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "chunk").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "s2",
            "mode": "queue",
            "content": "queued"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "message_ack").await;
    tx.send(Message::Text("{\"type\":\"abort\"}".into()))
        .await
        .unwrap();
    expect_type(&mut rx, "aborted").await;
    expect_type(&mut rx, "done").await;
    wait_for_idle(&env.state, "stop-queue").await;

    let history = env.backend.load_with_presentations("gw_stop-queue");
    assert_eq!(history.len(), 4, "{history:?}");
    assert_eq!(history[1].status, "interrupted");
    assert!(history[3].content.contains("queued reply"));
}

#[tokio::test]
async fn interrupt_prompt_stops_turn_and_runs_first() {
    let env = setup(vec![
        MockReply::text(&["old ", "reply"], 250),
        MockReply::text(&["new reply"], 0),
    ])
    .await;
    let (mut tx, mut rx, _) = connect(env.addr, "interrupt-me").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "i1",
            "mode": "now",
            "content": "old"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "chunk").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "i2",
            "mode": "interrupt",
            "content": "new"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let ack = expect_type(&mut rx, "message_ack").await;
    assert_eq!(ack["status"], "stopping");
    expect_type(&mut rx, "aborted").await;
    let injected = expect_type(&mut rx, "user_message_injected").await;
    assert_eq!(injected["content"], "new");
    expect_type(&mut rx, "done").await;
    wait_for_idle(&env.state, "interrupt-me").await;

    let history = env.backend.load_with_presentations("gw_interrupt-me");
    assert_eq!(history.len(), 4, "{history:?}");
    assert_eq!(history[1].status, "interrupted");
    assert!(history[2].content.contains("new"));
    assert!(history[3].content.contains("new reply"));
}

#[tokio::test]
async fn steering_prompt_is_injected_and_persisted_mid_turn() {
    let env = setup_with(
        vec![
            MockReply::ToolCalls(vec![clawseed_api::provider::ToolCall {
                id: "call_ping".into(),
                name: "ping".into(),
                arguments: "{}".into(),
            }]),
            MockReply::text(&["after steer"], 0),
        ],
        |state| {
            let tool: Arc<dyn clawseed_api::tool::Tool> = Arc::new(PingTool);
            *state.shared_builtin_tools.write() = Arc::from([tool]);
        },
    )
    .await;
    let (mut tx, mut rx, _) = connect(env.addr, "steer-me").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "st1",
            "mode": "now",
            "content": "first"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "tool_call").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "st2",
            "mode": "steer",
            "content": "steer now"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let ack = expect_type(&mut rx, "message_ack").await;
    assert_eq!(ack["request_id"], "st2");
    assert_eq!(ack["status"], "steered");
    let injected = expect_type(&mut rx, "user_message_injected").await;
    assert_eq!(injected["content"], "steer now");
    expect_type(&mut rx, "done").await;
    wait_for_idle(&env.state, "steer-me").await;

    let history = env.backend.load_with_presentations("gw_steer-me");
    assert_eq!(history.len(), 3, "{history:?}");
    assert_eq!(history[0].role, "user");
    assert!(history[0].content.contains("first"));
    assert_eq!(history[1].role, "user");
    assert!(history[1].content.contains("steer now"));
    assert_eq!(history[2].role, "assistant");
    assert!(history[2].content.contains("after steer"));
}

#[tokio::test]
async fn queued_prompt_can_be_withdrawn_before_claim() {
    let env = setup(vec![MockReply::text(&["partial ", "reply"], 250)]).await;
    let (mut tx, mut rx, _) = connect(env.addr, "withdraw-me").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "w1",
            "mode": "now",
            "content": "first"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "chunk").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "w2",
            "mode": "queue",
            "content": "withdraw me"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let ack = expect_type(&mut rx, "message_ack").await;
    let item_id = ack["item_id"].as_str().unwrap().to_string();
    tx.send(Message::Text(
        serde_json::json!({
            "type": "queue_update",
            "item_id": item_id,
            "action": {"kind": "remove"}
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "queue_update_ack").await;
    let updated = expect_type(&mut rx, "queue_updated").await;
    assert!(updated["inbox"].as_array().unwrap().is_empty());
    tx.send(Message::Text("{\"type\":\"abort\"}".into()))
        .await
        .unwrap();
    expect_type(&mut rx, "aborted").await;
    wait_for_idle(&env.state, "withdraw-me").await;

    let history = env.backend.load_with_presentations("gw_withdraw-me");
    assert_eq!(history.len(), 2, "{history:?}");
    assert!(!history[0].content.contains("withdraw me"));
}

#[tokio::test]
async fn duplicate_abort_for_old_turn_does_not_cancel_queued_next_turn() {
    let env = setup(vec![
        MockReply::text(&["old ", "reply"], 200),
        MockReply::text(&["queued reply"], 0),
    ])
    .await;
    let (mut tx, mut rx, _) = connect(env.addr, "abort-target").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "a1",
            "mode": "now",
            "content": "first"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let chunk = expect_type(&mut rx, "chunk").await;
    let first_turn = chunk["turn_id"].as_str().unwrap().to_string();
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "request_id": "a2",
            "mode": "queue",
            "content": "queued"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "message_ack").await;
    tx.send(Message::Text(
        serde_json::json!({"type": "abort", "turn_id": first_turn})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    expect_type(&mut rx, "aborted").await;
    // Duplicate/late abort targeting the retired turn must be ignored.
    tx.send(Message::Text(
        serde_json::json!({"type": "abort", "turn_id": first_turn})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let late = expect_type(&mut rx, "abort_ack").await;
    assert_eq!(late["status"], "no_active_response");
    wait_for_idle(&env.state, "abort-target").await;

    let history = env.backend.load_with_presentations("gw_abort-target");
    assert_eq!(history.len(), 4, "{history:?}");
    assert_eq!(history[1].status, "interrupted");
    assert!(history[3].content.contains("queued reply"));
}

#[tokio::test]
async fn title_generation_uses_session_routed_model() {
    let env = setup_with(
        vec![
            MockReply::text(&["answer body"], 0),
            MockReply::NonStreamTextForModel {
                model: "alt-model",
                content: "路由模型标题",
            },
        ],
        |state| {
            let mut config = state.config.lock();
            let mut alt = config.providers.models.get("openai").unwrap().clone();
            alt.model = Some("alt-model".into());
            alt.models = vec!["alt-model".into()];
            config.providers.models.insert("alt".into(), alt);
        },
    )
    .await;
    let (mut tx, mut rx, _) = connect_sync(env.addr, "session_id=title-route").await;
    tx.send(Message::Text(
        serde_json::json!({
            "type": "message",
            "content": "帮我排查标题生成服务",
            "model_route": {"provider": "alt", "model": "alt-model"},
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let title = expect_type(&mut rx, "title_updated").await;
    assert_eq!(title["title"].as_str(), Some("路由模型标题"));
    assert_eq!(
        env.backend
            .get_session_name("gw_title-route")
            .unwrap()
            .as_deref(),
        Some("路由模型标题")
    );
}
