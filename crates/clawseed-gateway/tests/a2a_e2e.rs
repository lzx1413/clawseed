#![cfg(feature = "a2a")]

//! End-to-end A2A tests: real Axum HTTP/SSE server + real `A2aClient`.
//!
//! The first pair uses a mock executor to test protocol behavior and task
//! lifecycle; the final test wires `LocalA2aExecutor` through the real
//! ClawSeed agent loop to a mock OpenAI-compatible provider.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::response::IntoResponse;
use axum::routing::post;
use clawseed_a2a::{A2aClient, SendMessageConfiguration, SendMessageRequest, types::TaskState};
use clawseed_config::schema::{A2aAgentConfig, A2aConfig, Config, ModelProviderConfig};
use clawseed_gateway::a2a_server::{
    A2aExecutionOutput, A2aExecutor, CLAWSEED_A2A_SKILL_ID, LocalA2aExecutor, build_router,
    build_router_with_config, message_text,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

struct EchoExecutor;

#[async_trait::async_trait]
impl A2aExecutor for EchoExecutor {
    async fn execute(
        &self,
        _task_id: &str,
        _context_id: &str,
        message: &clawseed_a2a::Message,
        cancel: CancellationToken,
    ) -> Result<A2aExecutionOutput, String> {
        let text = message_text(message);
        if text.contains("slow") {
            tokio::select! {
                _ = cancel.cancelled() => Ok(A2aExecutionOutput { text: "canceled".into(), artifacts: Vec::new(), interrupted: None }),
                _ = tokio::time::sleep(Duration::from_secs(5)) => Ok(A2aExecutionOutput { text: "slow done".into(), artifacts: Vec::new(), interrupted: None }),
            }
        } else {
            Ok(A2aExecutionOutput {
                text: format!("echo: {text}"),
                artifacts: Vec::new(),
                interrupted: None,
            })
        }
    }
}

async fn start_a2a_server(executor: Arc<dyn A2aExecutor>) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(executor, format!("http://{addr}/a2a"), None);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

fn client_for(addr: std::net::SocketAddr) -> A2aClient {
    A2aClient::new(A2aConfig {
        enabled: true,
        allow_private_hosts: vec!["127.0.0.1".into()],
        agents: vec![A2aAgentConfig {
            id: "local".into(),
            name: "Local".into(),
            agent_card_url: format!("http://{addr}"),
            allowed_skills: vec![CLAWSEED_A2A_SKILL_ID.into()],
            max_task_secs: 30,
            ..A2aAgentConfig::default()
        }],
        ..A2aConfig::default()
    })
    .unwrap()
}

#[tokio::test]
async fn client_server_send_message_and_streaming_roundtrip() {
    let addr = start_a2a_server(Arc::new(EchoExecutor)).await;
    let client = client_for(addr);
    let agent = client.agent_config("local").unwrap().clone();

    let card = client.discover(&agent).await.unwrap();
    assert_eq!(card.name, "ClawSeed Agent");
    assert_eq!(card.skills.len(), 1);
    assert_eq!(card.skills[0].id, CLAWSEED_A2A_SKILL_ID);
    assert!(card.capabilities.streaming);

    let response = client
        .send_message(
            &agent,
            SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "hello", "req-1"),
        )
        .await
        .unwrap();
    let task = response.task.unwrap();
    assert_eq!(task.status.state, TaskState::Completed);
    assert_eq!(task.artifacts.len(), 1);
    assert!(task.artifacts[0].summary().contains("echo: hello"));

    let mut events = client
        .send_streaming_message(
            &agent,
            SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "stream", "req-2"),
        )
        .await
        .unwrap();
    let mut kinds = Vec::new();
    let mut final_state = None;
    let mut artifact_text = None;
    while let Some(event) = events.next().await {
        let event = event.unwrap();
        kinds.push(event.kind().to_string());
        if let Some(status) = event.status_update {
            final_state = Some(status.status.state);
        }
        if let Some(artifact) = event.artifact_update {
            artifact_text = Some(artifact.artifact.summary());
        }
    }
    assert!(kinds.contains(&"task".to_string()));
    assert!(kinds.contains(&"status_update".to_string()));
    assert!(kinds.contains(&"artifact_update".to_string()));
    assert_eq!(final_state, Some(TaskState::Completed));
    assert!(artifact_text.unwrap_or_default().contains("echo: stream"));
}

#[tokio::test]
async fn client_server_task_management_and_cancel_roundtrip() {
    let addr = start_a2a_server(Arc::new(EchoExecutor)).await;
    let client = client_for(addr);
    let agent = client.agent_config("local").unwrap().clone();

    let response = client
        .send_message(
            &agent,
            SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "list", "req-3"),
        )
        .await
        .unwrap();
    let task_id = response.task.unwrap().id;
    let fetched = client.get_task(&agent, &task_id, None).await.unwrap();
    assert_eq!(fetched.id, task_id);
    assert_eq!(fetched.status.state, TaskState::Completed);

    let listed = client.list_tasks(&agent, Default::default()).await.unwrap();
    assert!(listed.tasks.iter().any(|task| task.id == task_id));

    // Slow task: return immediately, observe it running, then cancel.
    let started = client
        .send_message(
            &agent,
            SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "slow job", "req-4")
                .with_configuration(SendMessageConfiguration {
                    return_immediately: true,
                    ..SendMessageConfiguration::default()
                }),
        )
        .await
        .unwrap();
    let slow_id = started.task.unwrap().id;
    let canceled = client.cancel_task(&agent, &slow_id).await.unwrap();
    assert_eq!(canceled.status.state, TaskState::Canceled);
    let fetched = client.get_task(&agent, &slow_id, None).await.unwrap();
    assert_eq!(fetched.status.state, TaskState::Canceled);

    // Subscribe to a slow task, cancel it from another task, and observe the
    // terminal status event on the stream.
    let started = client
        .send_message(
            &agent,
            SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "slow subscribe", "req-5")
                .with_configuration(SendMessageConfiguration {
                    return_immediately: true,
                    ..SendMessageConfiguration::default()
                }),
        )
        .await
        .unwrap();
    let sub_id = started.task.unwrap().id;
    let mut events = client.subscribe_to_task(&agent, &sub_id).await.unwrap();
    let cancel_client = client.clone();
    let cancel_agent = agent.clone();
    let cancel_id = sub_id.clone();
    let cancel_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cancel_client.cancel_task(&cancel_agent, &cancel_id).await
    });
    let mut saw_canceled = false;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(3), events.next())
        .await
        .expect("subscribe stream timed out")
    {
        let event = event.unwrap();
        if let Some(update) = event.status_update
            && update.status.state == TaskState::Canceled
        {
            saw_canceled = true;
        }
    }
    cancel_task.await.unwrap().unwrap();
    assert!(saw_canceled);
}

// ── Real LocalA2aExecutor + mock OpenAI-compatible provider ──────────────────

async fn mock_chat_completions(body: String) -> impl IntoResponse {
    let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
    let is_stream = parsed["stream"].as_bool().unwrap_or(false);
    let content = "hello from mock provider";
    if is_stream {
        let chunks = [
            json!({
                "id": "chatcmpl-a2a",
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {"role": "assistant", "content": ""}, "finish_reason": null}]
            }),
            json!({
                "id": "chatcmpl-a2a",
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {"content": content}, "finish_reason": null}]
            }),
            json!({
                "id": "chatcmpl-a2a",
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]
            }),
        ];
        let sse = chunks
            .iter()
            .map(|chunk| format!("data: {chunk}\n\n"))
            .collect::<Vec<_>>()
            .join("")
            + "data: [DONE]\n\n";
        (
            axum::http::StatusCode::OK,
            [(
                axum::http::header::CONTENT_TYPE,
                "text/event-stream".to_string(),
            )],
            sse,
        )
            .into_response()
    } else {
        axum::Json(json!({
            "id": "chatcmpl-a2a",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": content},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }))
        .into_response()
    }
}

async fn start_mock_provider() -> std::net::SocketAddr {
    let app = Router::new().route("/v1/chat/completions", post(mock_chat_completions));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

fn config_with_mock_provider(
    api_addr: std::net::SocketAddr,
    workspace: &std::path::Path,
) -> Config {
    let mut config = Config {
        workspace_dir: workspace.to_path_buf(),
        ..Config::default()
    };
    config.providers.fallback = Some("openai".into());
    config.providers.models.insert(
        "openai".into(),
        ModelProviderConfig {
            api_key: Some("test-key".into()),
            base_url: Some(format!("http://{api_addr}/v1")),
            model: Some("test-model".into()),
            models: vec!["test-model".into()],
            ..ModelProviderConfig::default()
        },
    );
    config
}

#[tokio::test]
async fn local_agent_executor_end_to_end_roundtrip() {
    let provider_addr = start_mock_provider().await;
    let workspace = tempfile::tempdir().unwrap();
    let config = config_with_mock_provider(provider_addr, workspace.path());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let executor = Arc::new(LocalA2aExecutor::new(config));
    let app = build_router(executor, format!("http://{addr}/a2a"), None);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = client_for(addr);
    let agent = client.agent_config("local").unwrap().clone();
    let response = client
        .send_message(
            &agent,
            SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "say hello", "req-real"),
        )
        .await
        .unwrap();
    let task = response.task.unwrap();
    assert_eq!(task.status.state, TaskState::Completed);
    assert_eq!(task.artifacts.len(), 1);
    let text = task.artifacts[0].summary();
    assert!(
        text.contains("hello from mock provider"),
        "unexpected artifact text: {text}"
    );

    let mut events = client
        .send_streaming_message(
            &agent,
            SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "stream hello", "req-real-stream"),
        )
        .await
        .unwrap();
    let mut progress_kinds = Vec::new();
    let mut final_state = None;
    while let Some(event) = events.next().await {
        let event = event.unwrap();
        if let Some(update) = event.status_update {
            if update.status.state.is_terminal() {
                final_state = Some(update.status.state);
            }
            if let Some(progress) = update
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("progress"))
            {
                progress_kinds.push(
                    progress
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                );
            }
        }
    }
    assert_eq!(final_state, Some(TaskState::Completed));
    assert!(
        progress_kinds.iter().any(|kind| kind == "text"),
        "expected streaming text progress, got {progress_kinds:?}"
    );
}

#[tokio::test]
async fn bearer_token_is_enforced_on_rpc_endpoint() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(
        Arc::new(EchoExecutor),
        format!("http://{addr}/a2a"),
        Some("test-secret".into()),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let http = reqwest::Client::new();
    let rpc_url = format!("http://{addr}/a2a");
    let body = json!({"jsonrpc": "2.0", "id": "1", "method": "ListTasks", "params": {}});

    let card = http
        .get(format!("http://{addr}/.well-known/agent-card.json"))
        .send()
        .await
        .unwrap();
    assert_eq!(card.status(), 200);

    let unauthorized = http.post(&rpc_url).json(&body).send().await.unwrap();
    assert_eq!(unauthorized.status(), 401);

    let authorized = http
        .post(&rpc_url)
        .bearer_auth("test-secret")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(authorized.status(), 200);
    let value: Value = authorized.json().await.unwrap();
    assert!(value["result"]["tasks"].is_array());
}

async fn system_echo_provider(body: String) -> impl IntoResponse {
    let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
    let is_stream = parsed["stream"].as_bool().unwrap_or(false);
    let system_text = parsed["messages"]
        .as_array()
        .and_then(|messages| {
            messages.iter().find_map(|message| {
                if message["role"].as_str() == Some("system") {
                    message["content"].as_str().map(str::to_string)
                } else {
                    None
                }
            })
        })
        .unwrap_or_default();
    let content = format!(
        "SYSTEM_ECHO: {}",
        system_text.chars().take(160).collect::<String>()
    );
    if is_stream {
        let chunks = [
            json!({
                "id": "chatcmpl-skill",
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {"role": "assistant", "content": content}, "finish_reason": null}]
            }),
            json!({
                "id": "chatcmpl-skill",
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]
            }),
        ];
        let sse = chunks
            .iter()
            .map(|chunk| format!("data: {chunk}\n\n"))
            .collect::<Vec<_>>()
            .join("")
            + "data: [DONE]\n\n";
        (
            axum::http::StatusCode::OK,
            [(
                axum::http::header::CONTENT_TYPE,
                "text/event-stream".to_string(),
            )],
            sse,
        )
            .into_response()
    } else {
        axum::Json(json!({
            "id": "chatcmpl-skill",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": content},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }))
        .into_response()
    }
}

async fn start_system_echo_provider() -> std::net::SocketAddr {
    let app = Router::new().route("/v1/chat/completions", post(system_echo_provider));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

#[tokio::test]
async fn local_executor_routes_skill_to_persona_workspace_and_tools() {
    use clawseed_config::schema::{A2aServerSkillConfig, AgentEntryConfig};

    let provider_addr = start_system_echo_provider().await;
    let workspace = tempfile::tempdir().unwrap();
    let mut config = config_with_mock_provider(provider_addr, workspace.path());
    config.providers.models.get_mut("openai").unwrap().base_url =
        Some(format!("http://{provider_addr}/v1"));
    config.agents.insert(
        "coder".into(),
        AgentEntryConfig {
            system_prompt: Some("PERSONA_CODER_TOKEN".into()),
            ..Default::default()
        },
    );
    config.a2a.server.skills = vec![A2aServerSkillConfig {
        id: "coder".into(),
        name: "Coder".into(),
        description: "Coding skill".into(),
        persona: Some("coder".into()),
        workspace: Some("skill_workspace".into()),
        allowed_tools: vec!["file_read".into()],
        ..Default::default()
    }];

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_config = config.a2a.server.clone();
    let executor = Arc::new(LocalA2aExecutor::new(config));
    let app =
        build_router_with_config(executor, format!("http://{addr}/a2a"), None, &server_config);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = A2aClient::new(A2aConfig {
        enabled: true,
        allow_private_hosts: vec!["127.0.0.1".into()],
        agents: vec![A2aAgentConfig {
            id: "local".into(),
            name: "Local".into(),
            agent_card_url: format!("http://{addr}"),
            allowed_skills: vec!["coder".into()],
            max_task_secs: 30,
            ..A2aAgentConfig::default()
        }],
        ..A2aConfig::default()
    })
    .unwrap();
    let agent = client.agent_config("local").unwrap().clone();

    let response = client
        .send_message(
            &agent,
            SendMessageRequest::for_skill("coder", "write code", "req-skill"),
        )
        .await
        .unwrap();
    let task = response.task.unwrap();
    assert_eq!(task.status.state, TaskState::Completed);
    let text = task.artifacts[0].summary();
    assert!(
        text.contains("PERSONA_CODER_TOKEN"),
        "expected persona system prompt in provider request, got: {text}"
    );
    assert!(workspace.path().join("skill_workspace").is_dir());

    // The custom skill card does not declare `assistant`.
    let unknown = client
        .send_message(
            &agent,
            SendMessageRequest::for_skill("assistant", "wrong skill", "req-wrong"),
        )
        .await;
    assert!(unknown.is_err());
}
