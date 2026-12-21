//! Axum-based A2A v1 server exposing a ClawSeed agent.
//!
//! M1/M3 bridge: Agent Card discovery, JSON-RPC over HTTP, SSE streaming, and
//! in-memory task tracking. The executor trait keeps protocol tests fast while
//! `LocalA2aExecutor` runs the real ClawSeed agent loop.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use async_trait::async_trait;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use clawseed_a2a::{
    A2A_PROTOCOL_VERSION, AgentCapabilities, AgentCard, AgentInterface, AgentSkill, Artifact,
    ListTasksRequest, ListTasksResponse, Message, Part, SendMessageRequest, SendMessageResponse,
    StreamResponse, Task, TaskArtifactUpdateEvent, TaskState, TaskStatus, TaskStatusUpdateEvent,
};
use clawseed_agent::agent::{Agent, TurnEvent};
use clawseed_api::knowledge::LOCAL_OWNER_USER_ID;
use clawseed_api::user_profile::UserContext;
use clawseed_config::schema::Config;
use futures_util::stream;
use parking_lot::{Mutex, RwLock};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Skill id advertised by the built-in ClawSeed A2A server.
pub const CLAWSEED_A2A_SKILL_ID: &str = "assistant";

/// Server startup options for `clawseed a2a-serve`.
#[derive(Debug, Clone)]
pub struct A2aServerOptions {
    pub host: String,
    pub port: u16,
    /// Public interface URL advertised in the Agent Card. If a base URL or
    /// host:port URL is provided, `/a2a` is appended when missing.
    pub public_url: Option<String>,
    /// Optional environment variable holding a bearer token required on `/a2a`.
    pub token_env: Option<String>,
}

impl Default for A2aServerOptions {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 18080,
            public_url: None,
            token_env: None,
        }
    }
}

/// Result produced by an A2A task execution.
#[derive(Debug, Clone, Default)]
pub struct A2aExecutionOutput {
    pub text: String,
    pub artifacts: Vec<Artifact>,
}

/// Executes one A2A task against a local runtime.
#[async_trait]
pub trait A2aExecutor: Send + Sync {
    async fn execute(
        &self,
        task_id: &str,
        context_id: &str,
        message: &Message,
        cancel: CancellationToken,
    ) -> Result<A2aExecutionOutput, String>;
}

/// Executor backed by the real ClawSeed agent runtime.
pub struct LocalA2aExecutor {
    config: Config,
}

impl LocalA2aExecutor {
    pub fn new(config: Config) -> Self {
        Self { config }
    }
}

#[async_trait]
impl A2aExecutor for LocalA2aExecutor {
    async fn execute(
        &self,
        task_id: &str,
        _context_id: &str,
        message: &Message,
        cancel: CancellationToken,
    ) -> Result<A2aExecutionOutput, String> {
        let text = message_text(message);
        if text.trim().is_empty() {
            return Err("message has no text content".into());
        }
        let mut agent = Agent::from_config(&self.config).await.map_err(|error| {
            tracing::error!(%error, task_id, "A2A task agent initialization failed");
            "agent initialization failed".to_string()
        })?;
        agent.set_user_context(Some(UserContext {
            user_id: LOCAL_OWNER_USER_ID.into(),
            session_id: Some(task_id.to_string()),
            persona_id: None,
        }));
        let (tx, mut rx) = mpsc::channel::<TurnEvent>(256);
        let forward = tokio::spawn(async move {
            let mut collected = String::new();
            while let Some(event) = rx.recv().await {
                if let TurnEvent::Chunk { delta } = event {
                    collected.push_str(&delta);
                }
            }
            collected
        });
        let result = agent.turn_streamed(&text, tx, Some(cancel), false).await;
        let accumulated = forward.await.unwrap_or_default();
        match result {
            Ok(response) => {
                let text = if response.is_empty() {
                    accumulated
                } else {
                    response
                };
                Ok(A2aExecutionOutput {
                    text,
                    artifacts: Vec::new(),
                })
            }
            Err(error) => {
                tracing::error!(%error, task_id, "A2A task agent turn failed");
                Err("agent turn failed".into())
            }
        }
    }
}

/// Extract textual content from a message for the local agent prompt.
pub fn message_text(message: &Message) -> String {
    message
        .parts
        .iter()
        .filter_map(|part| {
            part.text
                .clone()
                .or_else(|| part.data.as_ref().map(Value::to_string))
                .or_else(|| part.url.clone())
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

struct TaskRecord {
    task_id: String,
    context_id: String,
    inner: Mutex<TaskRecordInner>,
    cancel: CancellationToken,
    events: broadcast::Sender<StreamResponse>,
    terminal_tx: watch::Sender<bool>,
}

struct TaskRecordInner {
    task: Task,
    terminal: bool,
}

impl TaskRecord {
    fn new(
        task_id: String,
        context_id: String,
        initial_message: Message,
        metadata: Option<Value>,
    ) -> Self {
        let (events, _) = broadcast::channel(64);
        let (terminal_tx, _) = watch::channel(false);
        let task = Task {
            id: task_id.clone(),
            context_id: Some(context_id.clone()),
            status: TaskStatus {
                state: TaskState::Submitted,
                message: None,
                timestamp: Some(timestamp()),
            },
            artifacts: Vec::new(),
            history: vec![initial_message],
            metadata,
        };
        Self {
            task_id,
            context_id,
            inner: Mutex::new(TaskRecordInner {
                task,
                terminal: false,
            }),
            cancel: CancellationToken::new(),
            events,
            terminal_tx,
        }
    }

    fn snapshot(&self) -> Task {
        self.inner.lock().task.clone()
    }

    fn is_terminal(&self) -> bool {
        self.inner.lock().terminal
    }

    fn subscribe(&self) -> broadcast::Receiver<StreamResponse> {
        self.events.subscribe()
    }

    async fn wait_terminal(&self) {
        let mut rx = self.terminal_tx.subscribe();
        if *rx.borrow() {
            return;
        }
        while rx.changed().await.is_ok() {
            if *rx.borrow() {
                break;
            }
        }
    }

    fn update_status(&self, state: TaskState, message: Option<Message>) -> StreamResponse {
        let (event, notify, already_terminal) = {
            let mut inner = self.inner.lock();
            if inner.terminal {
                let current = StreamResponse {
                    status_update: Some(TaskStatusUpdateEvent {
                        task_id: self.task_id.clone(),
                        context_id: Some(self.context_id.clone()),
                        status: inner.task.status.clone(),
                        metadata: None,
                    }),
                    ..StreamResponse::default()
                };
                (current, false, true)
            } else {
                let terminal = state.is_terminal();
                inner.task.status = TaskStatus {
                    state,
                    message: message.clone(),
                    timestamp: Some(timestamp()),
                };
                if let Some(message) = message
                    && terminal
                {
                    inner.task.history.push(message);
                }
                if terminal {
                    inner.terminal = true;
                }
                let event = StreamResponse {
                    status_update: Some(TaskStatusUpdateEvent {
                        task_id: self.task_id.clone(),
                        context_id: Some(self.context_id.clone()),
                        status: inner.task.status.clone(),
                        metadata: None,
                    }),
                    ..StreamResponse::default()
                };
                (event, terminal, false)
            }
        };
        if !already_terminal {
            let _ = self.events.send(event.clone());
            if notify {
                let _ = self.terminal_tx.send(true);
            }
        }
        event
    }

    fn add_artifact(&self, artifact: Artifact) -> StreamResponse {
        let event = {
            let mut inner = self.inner.lock();
            inner.task.artifacts.push(artifact.clone());
            StreamResponse {
                artifact_update: Some(TaskArtifactUpdateEvent {
                    task_id: self.task_id.clone(),
                    context_id: Some(self.context_id.clone()),
                    artifact,
                    append: false,
                    last_chunk: true,
                    metadata: None,
                }),
                ..StreamResponse::default()
            }
        };
        let _ = self.events.send(event.clone());
        event
    }
}

fn timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

struct A2aServerState {
    executor: Arc<dyn A2aExecutor>,
    card: AgentCard,
    tasks: RwLock<HashMap<String, Arc<TaskRecord>>>,
    token: Option<String>,
}

/// Build the HTTP router exposing the Agent Card and A2A JSON-RPC endpoint.
pub fn build_router(
    executor: Arc<dyn A2aExecutor>,
    public_url: String,
    token: Option<String>,
) -> Router {
    let state = Arc::new(A2aServerState {
        executor,
        card: build_card(public_url),
        tasks: RwLock::new(HashMap::new()),
        token,
    });
    Router::new()
        .route("/.well-known/agent-card.json", get(handle_card))
        .route("/a2a", post(handle_rpc))
        .with_state(state)
}

fn build_card(public_url: String) -> AgentCard {
    AgentCard {
        name: "ClawSeed Agent".into(),
        description: "Local ClawSeed agent runtime exposed over A2A".into(),
        supported_interfaces: vec![AgentInterface {
            url: public_url,
            protocol_binding: "JSONRPC".into(),
            tenant: None,
            protocol_version: A2A_PROTOCOL_VERSION.into(),
        }],
        provider: None,
        version: env!("CARGO_PKG_VERSION").into(),
        documentation_url: None,
        capabilities: AgentCapabilities {
            streaming: true,
            push_notifications: false,
            extensions: Vec::new(),
            extended_agent_card: false,
        },
        security_schemes: HashMap::new(),
        security_requirements: Vec::new(),
        default_input_modes: vec!["text/plain".into(), "application/json".into()],
        default_output_modes: vec!["text/plain".into(), "application/json".into()],
        skills: vec![AgentSkill {
            id: CLAWSEED_A2A_SKILL_ID.into(),
            name: "ClawSeed Agent".into(),
            description:
                "Run a task with the local ClawSeed agent using its configured tools and workspace."
                    .into(),
            tags: vec!["clawseed".into(), "local".into()],
            examples: Vec::new(),
            input_modes: vec!["text/plain".into(), "application/json".into()],
            output_modes: vec!["text/plain".into(), "application/json".into()],
            security_requirements: Vec::new(),
        }],
        signatures: Vec::new(),
        icon_url: None,
    }
}

async fn handle_card(State(state): State<Arc<A2aServerState>>) -> Json<AgentCard> {
    Json(state.card.clone())
}

#[derive(Debug, Deserialize)]
struct RpcRequest {
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: Option<String>,
    params: Option<Value>,
}

#[derive(Debug)]
struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }

    fn method_not_found() -> Self {
        Self::new(-32601, "Method not found")
    }
}

enum RpcReply {
    Json(Value),
    Stream(Box<StreamResponse>, broadcast::Receiver<StreamResponse>),
}

fn rpc_error(id: Value, code: i64, message: &str) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message}
        })),
    )
        .into_response()
}

fn authorized(state: &A2aServerState, headers: &HeaderMap) -> bool {
    match state.token.as_deref() {
        None => true,
        Some(expected) => headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|actual| {
                actual
                    .strip_prefix("Bearer ")
                    .is_some_and(|token| token == expected)
            }),
    }
}

async fn handle_rpc(
    State(state): State<Arc<A2aServerState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !authorized(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"message": "unauthorized"})),
        )
            .into_response();
    }
    let request: RpcRequest = match serde_json::from_str(&body) {
        Ok(request) => request,
        Err(_) => return rpc_error(Value::Null, -32700, "Invalid JSON payload"),
    };
    let id = request.id.unwrap_or(Value::Null);
    if request.jsonrpc.as_deref() != Some("2.0") {
        return rpc_error(id, -32600, "Invalid Request");
    }
    let Some(method) = request.method else {
        return rpc_error(id, -32600, "Invalid Request");
    };
    let params = request.params.unwrap_or(Value::Null);
    match dispatch(&state, &method, params).await {
        Ok(RpcReply::Json(value)) => (
            StatusCode::OK,
            Json(json!({"jsonrpc": "2.0", "id": id, "result": value})),
        )
            .into_response(),
        Ok(RpcReply::Stream(initial, receiver)) => sse_response(id, *initial, receiver),
        Err(error) => rpc_error(id, error.code, &error.message),
    }
}

async fn dispatch(
    state: &Arc<A2aServerState>,
    method: &str,
    params: Value,
) -> Result<RpcReply, RpcError> {
    match method {
        "SendMessage" => handle_send_message(state, params).await,
        "SendStreamingMessage" => handle_streaming_message(state, params).await,
        "GetTask" => handle_get_task(state, params).await,
        "ListTasks" => handle_list_tasks(state, params).await,
        "CancelTask" => handle_cancel_task(state, params).await,
        "SubscribeToTask" => handle_subscribe_task(state, params).await,
        "GetExtendedAgentCard" => Err(RpcError::new(
            -32004,
            "Extended agent card is not supported",
        )),
        _ => Err(RpcError::method_not_found()),
    }
}

fn parse_send_request(params: Value) -> Result<SendMessageRequest, RpcError> {
    let request: SendMessageRequest = serde_json::from_value(params).map_err(|error| {
        RpcError::invalid_params(format!("Invalid SendMessage params: {error}"))
    })?;
    if request.message.parts.is_empty() {
        return Err(RpcError::invalid_params(
            "message.parts must contain at least one part",
        ));
    }
    Ok(request)
}

fn create_task(state: &A2aServerState, request: &SendMessageRequest) -> (Arc<TaskRecord>, Message) {
    let task_id = Uuid::new_v4().to_string();
    let message = request.message.clone();
    let context_id = message
        .context_id
        .clone()
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let record = Arc::new(TaskRecord::new(
        task_id.clone(),
        context_id,
        message.clone(),
        request.metadata.clone(),
    ));
    state.tasks.write().insert(task_id, Arc::clone(&record));
    (record, message)
}

fn spawn_task(state: Arc<A2aServerState>, record: Arc<TaskRecord>, message: Message) {
    tokio::spawn(async move {
        record.update_status(TaskState::Working, None);
        if record.is_terminal() {
            return;
        }
        let result = state
            .executor
            .execute(
                &record.task_id,
                &record.context_id,
                &message,
                record.cancel.clone(),
            )
            .await;
        if record.is_terminal() {
            return;
        }
        match result {
            Ok(output) => {
                let mut artifacts = output.artifacts;
                if artifacts.is_empty() && !output.text.trim().is_empty() {
                    artifacts.push(Artifact {
                        artifact_id: Uuid::new_v4().to_string(),
                        name: Some("result".into()),
                        description: None,
                        parts: vec![Part::text(output.text.clone())],
                        metadata: None,
                        extensions: Vec::new(),
                    });
                }
                for artifact in artifacts {
                    record.add_artifact(artifact);
                }
                let message = if output.text.is_empty() {
                    None
                } else {
                    Some(Message::agent(vec![Part::text(output.text)]))
                };
                record.update_status(TaskState::Completed, message);
            }
            Err(error) => {
                let message = Message::agent(vec![Part::text(error)]);
                record.update_status(TaskState::Failed, Some(message));
            }
        }
    });
}

async fn handle_send_message(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let request = parse_send_request(params)?;
    let return_immediately = request
        .configuration
        .as_ref()
        .is_some_and(|configuration| configuration.return_immediately);
    let (record, message) = create_task(state, &request);
    spawn_task(Arc::clone(state), Arc::clone(&record), message);
    if !return_immediately {
        record.wait_terminal().await;
    }
    let task = record.snapshot();
    let response = SendMessageResponse {
        task: Some(task),
        message: None,
    };
    let value = serde_json::to_value(response)
        .map_err(|error| RpcError::new(-32603, format!("Internal error: {error}")))?;
    Ok(RpcReply::Json(value))
}

async fn handle_streaming_message(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let request = parse_send_request(params)?;
    let (record, message) = create_task(state, &request);
    let receiver = record.subscribe();
    let initial = StreamResponse {
        task: Some(record.snapshot()),
        ..StreamResponse::default()
    };
    spawn_task(Arc::clone(state), record, message);
    Ok(RpcReply::Stream(Box::new(initial), receiver))
}

#[derive(Debug, Deserialize)]
struct TaskIdParams {
    id: String,
    #[serde(default)]
    history_length: Option<i32>,
    #[serde(default)]
    #[allow(dead_code)]
    tenant: Option<String>,
}

fn parse_task_id(params: Value) -> Result<TaskIdParams, RpcError> {
    let parsed: TaskIdParams = serde_json::from_value(params)
        .map_err(|error| RpcError::invalid_params(format!("Invalid task params: {error}")))?;
    if parsed.id.trim().is_empty() {
        return Err(RpcError::invalid_params("id must not be empty"));
    }
    Ok(parsed)
}

fn get_record(state: &A2aServerState, task_id: &str) -> Result<Arc<TaskRecord>, RpcError> {
    state
        .tasks
        .read()
        .get(task_id)
        .cloned()
        .ok_or_else(|| RpcError::new(-32001, "Task not found"))
}

fn task_with_history(mut task: Task, history_length: Option<i32>) -> Task {
    if let Some(length) = history_length {
        if length <= 0 {
            task.history.clear();
        } else {
            let length = length as usize;
            let total = task.history.len();
            if total > length {
                task.history.drain(0..total - length);
            }
        }
    }
    task
}

async fn handle_get_task(state: &Arc<A2aServerState>, params: Value) -> Result<RpcReply, RpcError> {
    let parsed = parse_task_id(params)?;
    let record = get_record(state, &parsed.id)?;
    let task = task_with_history(record.snapshot(), parsed.history_length);
    let value = serde_json::to_value(task)
        .map_err(|error| RpcError::new(-32603, format!("Internal error: {error}")))?;
    Ok(RpcReply::Json(value))
}

async fn handle_list_tasks(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let request: ListTasksRequest = if params.is_null() {
        ListTasksRequest::default()
    } else {
        serde_json::from_value(params).map_err(|error| {
            RpcError::invalid_params(format!("Invalid ListTasks params: {error}"))
        })?
    };
    let page_size = request.page_size.unwrap_or(50).clamp(1, 100) as usize;
    let mut tasks: Vec<Task> = {
        let registry = state.tasks.read();
        registry
            .values()
            .map(|record| task_with_history(record.snapshot(), request.history_length))
            .filter(|task| {
                request
                    .context_id
                    .as_deref()
                    .filter(|id| !id.is_empty())
                    .is_none_or(|id| task.context_id.as_deref() == Some(id))
            })
            .filter(|task| {
                request
                    .status
                    .is_none_or(|status| task.status.state == status)
            })
            .collect()
    };
    tasks.sort_by(|a, b| a.id.cmp(&b.id));
    let total_size = tasks.len();
    tasks.truncate(page_size);
    let response = ListTasksResponse {
        tasks,
        next_page_token: String::new(),
        page_size: page_size as i32,
        total_size: total_size as i32,
    };
    let value = serde_json::to_value(response)
        .map_err(|error| RpcError::new(-32603, format!("Internal error: {error}")))?;
    Ok(RpcReply::Json(value))
}

async fn handle_cancel_task(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let parsed = parse_task_id(params)?;
    let record = get_record(state, &parsed.id)?;
    if record.is_terminal() {
        return Err(RpcError::new(-32002, "Task is not cancelable"));
    }
    record.cancel.cancel();
    record.update_status(TaskState::Canceled, None);
    let value = serde_json::to_value(record.snapshot())
        .map_err(|error| RpcError::new(-32603, format!("Internal error: {error}")))?;
    Ok(RpcReply::Json(value))
}

async fn handle_subscribe_task(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let parsed = parse_task_id(params)?;
    let record = get_record(state, &parsed.id)?;
    let receiver = record.subscribe();
    if record.is_terminal() {
        return Err(RpcError::new(-32004, "Task is already terminal"));
    }
    let initial = StreamResponse {
        task: Some(record.snapshot()),
        ..StreamResponse::default()
    };
    Ok(RpcReply::Stream(Box::new(initial), receiver))
}

fn sse_response(
    id: Value,
    initial: StreamResponse,
    receiver: broadcast::Receiver<StreamResponse>,
) -> Response {
    struct SseState {
        initial: Option<StreamResponse>,
        receiver: Option<broadcast::Receiver<StreamResponse>>,
        id: Value,
    }

    let state = SseState {
        initial: Some(initial),
        receiver: Some(receiver),
        id,
    };

    let stream = stream::unfold(state, |mut state| async move {
        if let Some(initial) = state.initial.take() {
            let line = sse_line(&state.id, &initial);
            return Some((Ok::<String, Infallible>(line), state));
        }
        loop {
            let receiver = state.receiver.as_mut()?;
            match receiver.recv().await {
                Ok(event) => {
                    let line = sse_line(&state.id, &event);
                    if is_terminal_event(&event) {
                        state.receiver = None;
                    }
                    return Some((Ok::<String, Infallible>(line), state));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn sse_line(id: &Value, event: &StreamResponse) -> String {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": event,
    });
    format!(
        "data: {}\n\n",
        serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into())
    )
}

fn is_terminal_event(event: &StreamResponse) -> bool {
    event
        .status_update
        .as_ref()
        .is_some_and(|update| update.status.state.is_terminal())
        || event
            .task
            .as_ref()
            .is_some_and(|task| task.status.state.is_terminal())
}

fn resolve_public_url(public_url: Option<&str>, host: &str, port: u16) -> String {
    let base = match public_url.map(str::trim).filter(|value| !value.is_empty()) {
        Some(url) => url.to_string(),
        None => format!("http://{host}:{port}"),
    };
    if base.trim_end_matches('/').ends_with("/a2a") {
        base
    } else {
        format!("{}/a2a", base.trim_end_matches('/'))
    }
}

/// Run the A2A HTTP server until the process is stopped.
pub async fn run_server(config: Config, options: A2aServerOptions) -> anyhow::Result<()> {
    let token =
        match options
            .token_env
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            Some(name) => Some(std::env::var(name).with_context(|| {
                format!("A2A bearer token environment variable {name} is not set")
            })?),
            None => None,
        };
    let addr: SocketAddr = format!("{}:{}", options.host, options.port)
        .parse()
        .with_context(|| {
            format!(
                "invalid A2A listen address {}:{}",
                options.host, options.port
            )
        })?;
    let is_loopback = addr.ip().is_loopback();
    if !is_loopback && token.is_none() {
        anyhow::bail!(
            "refusing to bind non-loopback A2A address {addr} without authentication; \
             bind 127.0.0.1 and use adb reverse, or configure --token-env"
        );
    }
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind A2A server on {addr}"))?;
    let actual_port = listener.local_addr()?.port();
    let public_url = resolve_public_url(options.public_url.as_deref(), &options.host, actual_port);
    let executor = Arc::new(LocalA2aExecutor::new(config));
    let router = build_router(executor, public_url.clone(), token);
    tracing::info!(
        address = %listener.local_addr()?,
        interface = %public_url,
        "ClawSeed A2A server listening"
    );
    axum::serve(listener, router).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_a2a::A2aClient;
    use clawseed_config::schema::{A2aAgentConfig, A2aConfig};
    use futures_util::StreamExt;

    struct EchoExecutor;

    #[async_trait]
    impl A2aExecutor for EchoExecutor {
        async fn execute(
            &self,
            _task_id: &str,
            _context_id: &str,
            message: &Message,
            _cancel: CancellationToken,
        ) -> Result<A2aExecutionOutput, String> {
            Ok(A2aExecutionOutput {
                text: format!("echo: {}", message_text(message)),
                artifacts: Vec::new(),
            })
        }
    }

    fn client_for(addr: SocketAddr) -> A2aClient {
        A2aClient::new(A2aConfig {
            enabled: true,
            allow_private_hosts: vec!["127.0.0.1".into()],
            agents: vec![A2aAgentConfig {
                id: "local".into(),
                name: "Local".into(),
                agent_card_url: format!("http://{addr}"),
                allowed_skills: vec![CLAWSEED_A2A_SKILL_ID.into()],
                max_task_secs: 5,
                ..A2aAgentConfig::default()
            }],
            ..A2aConfig::default()
        })
        .unwrap()
    }

    #[tokio::test]
    async fn card_and_send_message_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(Arc::new(EchoExecutor), format!("http://{addr}/a2a"), None);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();
        let card = client.discover(&agent).await.unwrap();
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
    }

    #[tokio::test]
    async fn streaming_and_task_management_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(Arc::new(EchoExecutor), format!("http://{addr}/a2a"), None);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();
        let mut events = client
            .send_streaming_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "stream", "req-2"),
            )
            .await
            .unwrap();
        let mut kinds = Vec::new();
        let mut final_state = None;
        while let Some(event) = events.next().await {
            let event = event.unwrap();
            kinds.push(event.kind().to_string());
            if let Some(update) = event.status_update {
                final_state = Some(update.status.state);
            }
        }
        assert!(kinds.contains(&"task".to_string()));
        assert!(kinds.contains(&"status_update".to_string()));
        assert!(kinds.contains(&"artifact_update".to_string()));
        assert_eq!(final_state, Some(TaskState::Completed));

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
        let listed = client
            .list_tasks(&agent, ListTasksRequest::default())
            .await
            .unwrap();
        assert!(listed.tasks.iter().any(|task| task.id == task_id));
    }
}
