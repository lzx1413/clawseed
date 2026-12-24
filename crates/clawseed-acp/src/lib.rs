//! ACP (Agent Client Protocol) stdio adapter for ClawSeed.
//!
//! Implements the ACP v1 baseline used by dsh-Go / editors: initialize,
//! session/new, session/close, session/prompt, session/update, session/cancel,
//! $/cancel_request and session/request_permission.

mod client_tools;
mod mcp;
mod media;

use base64::Engine as _;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use clawseed_agent::agent::{
    Agent, AgentStopReason, TurnEvent, TurnOutcome, turn_limit_stop_reason,
};
use clawseed_agent::approval::ApprovalManager;
use clawseed_agent::history::ContextCompaction;
use clawseed_api::hook::{ApprovalDecision, ToolApprovalGate, ToolCall as HookToolCall};
use clawseed_api::knowledge::LOCAL_OWNER_USER_ID;
use clawseed_api::media::{MediaAdmitter, MediaRef};
use clawseed_api::provider::{ChatMessage, ConversationMessage, ImageAttachment};
use clawseed_api::user_profile::UserContext;
use clawseed_config::schema::Config;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::media::AcpMediaStore;

const ACP_PROTOCOL_VERSION: i64 = 1;
const ERR_PARSE: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;
const ERR_INTERNAL: i64 = -32603;
const ERR_RESOURCE_NOT_FOUND: i64 = -32002;
const ERR_SESSION_BUSY: i64 = -33000;
const ERR_SESSION_LIMIT: i64 = -33001;

#[derive(Default)]
pub struct AcpOptions {
    pub debug: bool,
}

/// Run the ACP adapter over the process stdio.
pub async fn run_stdio(config: Config, options: AcpOptions) -> anyhow::Result<()> {
    if !config.acp.enabled {
        anyhow::bail!("ACP is disabled in configuration ([acp].enabled = false)");
    }
    let reader = tokio::io::stdin();
    let writer = tokio::io::stdout();
    run_io(config, options, reader, writer).await
}

/// Run the adapter over arbitrary async reader/writer (used by tests and fake CLI clients).
pub async fn run_io<R, W>(
    config: Config,
    options: AcpOptions,
    reader: R,
    writer: W,
) -> anyhow::Result<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
    let writer_task = tokio::spawn(async move {
        let mut writer = writer;
        while let Some(message) = out_rx.recv().await {
            let Ok(line) = serde_json::to_string(&message) else {
                continue;
            };
            if writer.write_all(line.as_bytes()).await.is_err()
                || writer.write_all(b"\n").await.is_err()
                || writer.flush().await.is_err()
            {
                break;
            }
        }
    });

    let state = Arc::new(ServerState {
        config,
        debug: options.debug,
        output: out_tx,
        initialized: AtomicBool::new(false),
        sessions: Mutex::new(HashMap::new()),
        pending_permissions: Mutex::new(HashMap::new()),
        pending_client_requests: Mutex::new(HashMap::new()),
        client_capabilities: std::sync::Mutex::new(client_tools::ClientCapabilities::default()),
        next_server_id: AtomicI64::new(1_000_000),
    });

    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => {
                let _ = state.output.send(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": ERR_PARSE, "message": "Parse error" }
                }));
                continue;
            }
        };
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            handle_message(state, message).await;
        });
    }

    // EOF: cancel all active turns and pending permission waits.
    {
        let sessions = state.sessions.lock().await;
        for session in sessions.values() {
            if let Some(active) = session.active.lock().await.as_ref() {
                active.cancel.cancel();
            }
        }
    }
    state.cancel_all_permissions().await;
    state.cancel_all_client_requests().await;
    drop(state);
    let _ = writer_task.await;
    Ok(())
}

struct ServerState {
    config: Config,
    debug: bool,
    output: mpsc::UnboundedSender<Value>,
    initialized: AtomicBool,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    pending_permissions: Mutex<HashMap<i64, PendingPermission>>,
    pending_client_requests: Mutex<HashMap<i64, PendingClientRequest>>,
    client_capabilities: std::sync::Mutex<client_tools::ClientCapabilities>,
    next_server_id: AtomicI64,
}

struct PendingClientRequest {
    session_id: String,
    tx: oneshot::Sender<Result<Value, RpcError>>,
}

struct PendingPermission {
    session_id: String,
    tx: oneshot::Sender<PermissionOutcome>,
}

struct Session {
    id: String,
    cwd: PathBuf,
    media: Arc<AcpMediaStore>,
    agent: Mutex<Agent>,
    active: Mutex<Option<ActiveTurn>>,
    current_model: std::sync::Mutex<String>,
    current_effort: std::sync::Mutex<Option<String>>,
    context_window_tokens: std::sync::Mutex<Option<usize>>,
}

struct ActiveTurn {
    cancel: CancellationToken,
    request_id: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PersistedSession {
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    cwd: String,
    /// Legacy text-only transcript kept for backward compatibility.
    #[serde(default)]
    messages: Vec<PersistedMessage>,
    /// Complete provider-visible conversation history (including the system
    /// message and structured tool calls/results) persisted verbatim for
    /// prompt-cache-consistent session/resume.
    #[serde(default)]
    history: Vec<ConversationMessage>,
    #[serde(default)]
    compaction: Option<ContextCompaction>,
    /// Auto-generated conversation title for session/list and session_info_update.
    #[serde(default)]
    title: Option<String>,
    /// RFC3339 timestamp of the last persisted update, used by session/list.
    #[serde(default)]
    updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedMessage {
    role: String,
    content: String,
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

fn acp_sessions_dir(state: &ServerState) -> PathBuf {
    let workspace = clawseed_config::resolve_workspace_dir(&state.config);
    workspace.join("acp").join("sessions")
}

fn session_file(state: &ServerState, session_id: &str) -> Option<PathBuf> {
    if !valid_session_id(session_id) {
        return None;
    }
    Some(acp_sessions_dir(state).join(format!("{session_id}.json")))
}

fn load_persisted_session(state: &ServerState, session_id: &str) -> Option<PersistedSession> {
    let path = session_file(state, session_id)?;
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_persisted_session(state: &ServerState, persisted: &PersistedSession) {
    if !valid_session_id(&persisted.session_id) {
        return;
    }
    let dir = acp_sessions_dir(state);
    if let Err(error) = std::fs::create_dir_all(&dir) {
        tracing::warn!(%error, "failed to create ACP session store directory");
        return;
    }
    let path = dir.join(format!("{}.json", persisted.session_id));
    let mut persisted = persisted.clone();
    persisted.updated_at = chrono::Utc::now().to_rfc3339();
    match serde_json::to_string_pretty(&persisted) {
        Ok(json) => {
            if let Err(error) = std::fs::write(&path, json) {
                tracing::warn!(%error, "failed to write ACP session store");
            }
        }
        Err(error) => tracing::warn!(%error, "failed to serialize ACP session store"),
    }
}

#[derive(Debug)]
enum PermissionOutcome {
    AllowOnce,
    AllowAlways,
    Reject(String),
    RejectAlways,
    Cancelled,
}

#[derive(Debug)]
struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(ERR_INVALID_PARAMS, message)
    }

    fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}

fn acp_stop_reason(reason: AgentStopReason) -> &'static str {
    match reason {
        AgentStopReason::EndTurn => "end_turn",
        AgentStopReason::MaxTokens => "max_tokens",
        AgentStopReason::MaxTurnRequests => "max_turn_requests",
        AgentStopReason::Refusal => "refusal",
    }
}

/// Redact credentials and bound length of provider/tool failure text before it
/// crosses the ACP boundary.
fn sanitize_error_detail(raw: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        vec![
            (
                Regex::new(r"sk-[A-Za-z0-9_-]{6,}").expect("secret regex"),
                "[REDACTED]",
            ),
            (
                Regex::new(r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]+").expect("bearer regex"),
                "Bearer [REDACTED]",
            ),
            (
                Regex::new(
                    r#"(?i)((?:api[\s_-]?key|secret|token|password|authorization)["']?\s*[:=]\s*["']?)[^\s"',}]+"#,
                )
                .expect("secret assignment regex"),
                "$1[REDACTED]",
            ),
        ]
    });
    let mut text = raw.replace(['\r', '\n', '\t'], " ");
    for (pattern, replacement) in patterns {
        text = pattern.replace_all(&text, *replacement).into_owned();
    }
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() > 500 {
        let mut truncated: String = chars.into_iter().take(500).collect();
        truncated.push('…');
        truncated
    } else {
        collapsed
    }
}

fn turn_failure_to_rpc(error: &anyhow::Error) -> RpcError {
    let raw = format!("{error:#}");
    let lower = raw.to_ascii_lowercase();
    let (kind, prefix) = if lower.contains("does not support image attachments") {
        (
            "image_unsupported",
            "Model does not support image attachments",
        )
    } else if [
        "context length",
        "context window",
        "maximum context",
        "token limit",
        "context_length_exceeded",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        ("context_overflow", "Context window exceeded")
    } else if [
        "401",
        "unauthorized",
        "authentication",
        "invalid api key",
        "invalid_api_key",
        "403",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        ("authentication", "Provider authentication failed")
    } else if ["429", "rate limit", "too many requests", "quota"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        ("rate_limit", "Provider rate limit exceeded")
    } else if [
        "model not found",
        "unknown model",
        "supported api model names",
        "does not exist",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        ("model_unavailable", "Provider model unavailable")
    } else if [
        "error sending request",
        "connection refused",
        "timed out",
        "timeout",
        "network",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        ("network", "Provider network request failed")
    } else if lower.contains("provider error") || lower.contains("all providers/models failed") {
        ("provider", "Provider request failed")
    } else {
        ("agent", "Agent turn failed")
    };
    let detail = sanitize_error_detail(&raw);
    let message = if detail.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}: {detail}")
    };
    RpcError::new(ERR_INTERNAL, message).with_data(json!({
        "kind": kind,
        "detail": detail,
    }))
}

impl ServerState {
    fn send_message(&self, message: Value) {
        let _ = self.output.send(message);
    }

    fn send_notification(&self, method: &str, params: Value) {
        self.send_message(json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }));
    }

    fn send_response(&self, id: Value, result: Value) {
        self.send_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }));
    }

    fn send_error(&self, id: Value, error: RpcError) {
        let mut error_obj = json!({
            "code": error.code,
            "message": error.message,
        });
        if let Some(data) = error.data {
            error_obj["data"] = data;
        }
        self.send_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": error_obj,
        }));
    }

    async fn request_permission(
        &self,
        session_id: &str,
        tool_call: Value,
        timeout: Duration,
    ) -> PermissionOutcome {
        let id = self.next_server_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending_permissions.lock().await.insert(
            id,
            PendingPermission {
                session_id: session_id.to_string(),
                tx,
            },
        );
        self.send_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {
                "sessionId": session_id,
                "toolCall": tool_call,
                "options": [
                    { "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" },
                    { "optionId": "allow_always", "name": "Always allow this tool in this session", "kind": "allow_always" },
                    { "optionId": "reject_once", "name": "Reject", "kind": "reject_once" },
                    { "optionId": "reject_always", "name": "Always reject this tool in this session", "kind": "reject_always" }
                ]
            }
        }));
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(outcome)) => outcome,
            _ => {
                self.pending_permissions.lock().await.remove(&id);
                PermissionOutcome::Reject("permission request timed out or was cancelled".into())
            }
        }
    }

    async fn cancel_permissions_for(&self, session_id: &str) {
        let mut pending = self.pending_permissions.lock().await;
        let ids: Vec<i64> = pending
            .iter()
            .filter(|(_, entry)| entry.session_id == session_id)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(entry) = pending.remove(&id) {
                let _ = entry.tx.send(PermissionOutcome::Cancelled);
            }
        }
    }

    async fn cancel_all_permissions(&self) {
        let mut pending = self.pending_permissions.lock().await;
        for (_, entry) in pending.drain() {
            let _ = entry.tx.send(PermissionOutcome::Cancelled);
        }
    }

    async fn request_client(
        &self,
        session_id: &str,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let id = self.next_server_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending_client_requests.lock().await.insert(
            id,
            PendingClientRequest {
                session_id: session_id.to_string(),
                tx,
            },
        );
        self.send_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(RpcError::new(
                ERR_INTERNAL,
                format!("Client request '{method}' was cancelled"),
            )),
            Err(_) => {
                self.pending_client_requests.lock().await.remove(&id);
                Err(RpcError::new(
                    ERR_INTERNAL,
                    format!("Client request '{method}' timed out"),
                ))
            }
        }
    }

    async fn cancel_client_requests_for(&self, session_id: &str) {
        let mut pending = self.pending_client_requests.lock().await;
        let ids: Vec<i64> = pending
            .iter()
            .filter(|(_, entry)| entry.session_id == session_id)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(entry) = pending.remove(&id) {
                let _ = entry
                    .tx
                    .send(Err(RpcError::new(ERR_INTERNAL, "Client request cancelled")));
            }
        }
    }

    async fn cancel_all_client_requests(&self) {
        let mut pending = self.pending_client_requests.lock().await;
        for (_, entry) in pending.drain() {
            let _ = entry
                .tx
                .send(Err(RpcError::new(ERR_INTERNAL, "Client request cancelled")));
        }
    }
}

async fn handle_message(state: Arc<ServerState>, message: Value) {
    let Some(object) = message.as_object() else {
        state.send_error(
            Value::Null,
            RpcError::new(ERR_INVALID_REQUEST, "Invalid request"),
        );
        return;
    };
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        // Response to a server-initiated request (e.g. session/request_permission).
        if let Some(id) = object.get("id").and_then(Value::as_i64) {
            if let Some(pending) = state.pending_permissions.lock().await.remove(&id) {
                let outcome = parse_permission_outcome(object.get("result"), object.get("error"));
                let _ = pending.tx.send(outcome);
                return;
            }
            if let Some(pending) = state.pending_client_requests.lock().await.remove(&id) {
                let result = match object.get("error") {
                    Some(error) if !error.is_null() => Err(RpcError {
                        code: error
                            .get("code")
                            .and_then(Value::as_i64)
                            .unwrap_or(ERR_INTERNAL),
                        message: error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("Client request failed")
                            .to_string(),
                        data: error.get("data").cloned(),
                    }),
                    _ => Ok(object.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = pending.tx.send(result);
            }
        }
        return;
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    let id = object.get("id").cloned();
    match id {
        None => handle_notification(&state, method, params).await,
        Some(id) => {
            let result = handle_request(&state, method, params, &id).await;
            match result {
                Ok(value) => state.send_response(id, value),
                Err(error) => state.send_error(id, error),
            }
        }
    }
}

async fn handle_notification(state: &Arc<ServerState>, method: &str, params: Value) {
    match method {
        "session/cancel" => {
            let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
                return;
            };
            let session = state.sessions.lock().await.get(session_id).cloned();
            if let Some(session) = session {
                if let Some(active) = session.active.lock().await.as_ref() {
                    active.cancel.cancel();
                }
                state.cancel_permissions_for(session_id).await;
                state.cancel_client_requests_for(session_id).await;
            }
        }
        "$/cancel_request" => {
            let Some(request_id) = params.get("requestId") else {
                return;
            };
            let sessions: Vec<Arc<Session>> =
                state.sessions.lock().await.values().cloned().collect();
            for session in sessions {
                let show = session
                    .active
                    .lock()
                    .await
                    .as_ref()
                    .is_some_and(|active| active.request_id.as_ref() == Some(request_id));
                if show {
                    if let Some(active) = session.active.lock().await.as_ref() {
                        active.cancel.cancel();
                    }
                    state.cancel_permissions_for(&session.id).await;
                    state.cancel_client_requests_for(&session.id).await;
                }
            }
        }
        _ => {}
    }
}

async fn handle_request(
    state: &Arc<ServerState>,
    method: &str,
    params: Value,
    request_id: &Value,
) -> Result<Value, RpcError> {
    if method != "initialize" && !state.initialized.load(Ordering::SeqCst) {
        return Err(RpcError::new(
            ERR_INVALID_REQUEST,
            "Connection must be initialized before other requests",
        ));
    }
    match method {
        "initialize" => handle_initialize(state, params),
        "session/new" => handle_session_new(state, params).await,
        "session/resume" => handle_session_resume(state, params).await,
        "session/load" => handle_session_load(state, params).await,
        "session/list" => handle_session_list(state, params).await,
        "session/delete" => handle_session_delete(state, params).await,
        "session/close" => handle_session_close(state, params).await,
        "session/set_config_option" => handle_session_set_config_option(state, params).await,
        "session/prompt" => handle_session_prompt(state, params, request_id).await,
        _ => Err(RpcError::new(
            ERR_METHOD_NOT_FOUND,
            format!("Method not found: {method}"),
        )),
    }
}

fn handle_initialize(state: &Arc<ServerState>, params: Value) -> Result<Value, RpcError> {
    let protocol_version = params
        .get("protocolVersion")
        .and_then(Value::as_i64)
        .ok_or_else(|| RpcError::invalid_params("Missing or invalid protocolVersion"))?;
    // The agent supports only version 1; per ACP it answers with its latest supported version.
    let _ = protocol_version;
    let negotiated = ACP_PROTOCOL_VERSION;
    state.initialized.store(true, Ordering::SeqCst);
    *state
        .client_capabilities
        .lock()
        .unwrap_or_else(|error| error.into_inner()) =
        client_tools::parse_client_capabilities(&params);
    Ok(json!({
        "protocolVersion": negotiated,
        "agentCapabilities": {
            "loadSession": true,
            "promptCapabilities": {
                "image": true,
                "audio": false,
                "embeddedContext": true
            },
            "mcpCapabilities": { "http": false, "sse": false },
            "sessionCapabilities": {
                "close": {},
                "resume": {},
                "list": {},
                "delete": {}
            },
            "auth": {}
        },
        "authMethods": [],
        "agentInfo": {
            "name": "clawseed",
            "title": "ClawSeed",
            "version": env!("CARGO_PKG_VERSION")
        }
    }))
}

fn normalize_path_display(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path.to_string()
    }
}

fn parse_cwd(params: &serde_json::Map<String, Value>) -> Result<PathBuf, RpcError> {
    let cwd_raw = params
        .get("cwd")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("Missing cwd"))?;
    let cwd_path = PathBuf::from(cwd_raw);
    if !cwd_path.is_absolute() {
        return Err(RpcError::invalid_params("cwd must be an absolute path"));
    }
    let cwd = cwd_path
        .canonicalize()
        .map_err(|_| RpcError::invalid_params("cwd does not exist"))?;
    if !cwd.is_dir() {
        return Err(RpcError::invalid_params("cwd is not a directory"));
    }
    Ok(PathBuf::from(normalize_path_display(
        &cwd.to_string_lossy(),
    )))
}

fn parse_mcp_servers(
    params: &serde_json::Map<String, Value>,
    _method: &str,
) -> Result<Vec<mcp::McpServerSpec>, RpcError> {
    let mcp_servers = params
        .get("mcpServers")
        .ok_or_else(|| RpcError::invalid_params("mcpServers must be an array"))?;
    mcp::parse_server_specs(mcp_servers).map_err(RpcError::invalid_params)
}

fn reject_unsupported_session_fields(
    params: &serde_json::Map<String, Value>,
    method: &str,
) -> Result<(), RpcError> {
    for key in ["additionalDirectories", "systemPrompt", "configOptions"] {
        if let Some(value) = params.get(key) {
            let empty = value.is_null() || value.as_array().is_some_and(Vec::is_empty);
            if !empty {
                return Err(RpcError::invalid_params(format!(
                    "Unsupported {method} field: {key}"
                )));
            }
        }
    }
    Ok(())
}

fn default_model_name(config: &Config) -> String {
    config
        .providers
        .fallback_provider()
        .and_then(|profile| profile.model.clone())
        .unwrap_or_else(|| "anthropic/claude-sonnet-4".into())
}

fn collect_models(config: &Config, current: &str) -> Vec<String> {
    let mut models: Vec<String> = Vec::new();
    let mut push = |model: &str| {
        let trimmed = model.trim();
        if !trimmed.is_empty() && !models.iter().any(|existing| existing == trimmed) {
            models.push(trimmed.to_string());
        }
    };
    push(current);
    if let Some(profile) = config.providers.fallback_provider() {
        if let Some(model) = profile.model.as_deref() {
            push(model);
        }
        for model in &profile.models {
            push(model);
        }
    }
    for profile in config.providers.models.values() {
        if let Some(model) = profile.model.as_deref() {
            push(model);
        }
        for model in &profile.models {
            push(model);
        }
    }
    models
}

fn default_reasoning_effort(config: &Config, model: &str) -> Option<String> {
    let profile = find_model_profile(config, model).and_then(|id| config.providers.models.get(&id));
    profile
        .and_then(|profile| profile.reasoning_effort.clone())
        .or_else(|| config.providers.reasoning_effort.clone())
        .or_else(|| config.runtime.reasoning_effort.clone())
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            model
                .to_ascii_lowercase()
                .contains("deepseek")
                .then(|| "auto".to_string())
        })
}

fn reasoning_levels_for(config: &Config, model: &str) -> Option<Vec<String>> {
    let profile = find_model_profile(config, model).and_then(|id| config.providers.models.get(&id));
    if let Some(levels) = profile.and_then(|profile| profile.reasoning_levels.as_ref()) {
        if levels.is_empty() {
            return None;
        }
        return Some(levels.clone());
    }
    let explicitly_configured = profile
        .and_then(|profile| profile.reasoning_effort.as_ref())
        .is_some()
        || config.providers.reasoning_effort.is_some()
        || config.runtime.reasoning_effort.is_some();
    let lower = model.to_ascii_lowercase();
    let reasoning_capable =
        lower.contains("deepseek") || lower.contains("minimax") || lower.contains("gpt-5");
    if explicitly_configured || reasoning_capable {
        Some(
            ["auto", "none", "low", "medium", "high", "xhigh"]
                .iter()
                .map(|level| (*level).to_string())
                .collect(),
        )
    } else {
        None
    }
}

fn config_options_for(config: &Config, current_model: &str, current_effort: Option<&str>) -> Value {
    let options: Vec<Value> = collect_models(config, current_model)
        .into_iter()
        .map(|model| json!({ "value": model, "name": model }))
        .collect();
    let mut config_options = vec![json!({
        "id": "model",
        "name": "Model",
        "type": "select",
        "category": "model",
        "currentValue": current_model,
        "options": options
    })];
    if let Some(levels) = reasoning_levels_for(config, current_model) {
        let current = current_effort
            .map(|value| value.to_ascii_lowercase())
            .or_else(|| default_reasoning_effort(config, current_model))
            .unwrap_or_else(|| "auto".to_string());
        let mut values = levels;
        if !values.iter().any(|level| level == &current) {
            values.insert(0, current.clone());
        }
        let effort_options: Vec<Value> = values
            .into_iter()
            .map(|level| json!({ "value": level, "name": level }))
            .collect();
        config_options.push(json!({
            "id": "thought_level",
            "name": "Reasoning effort",
            "type": "select",
            "category": "thought_level",
            "currentValue": current,
            "options": effort_options
        }));
    }
    Value::Array(config_options)
}

fn find_model_profile(config: &Config, model: &str) -> Option<String> {
    let contains = |profile: &clawseed_config::schema::ModelProviderConfig| {
        profile.model.as_deref() == Some(model) || profile.models.iter().any(|m| m == model)
    };
    if let Some(fallback) = config.providers.fallback.as_deref()
        && let Some(profile) = config.providers.models.get(fallback)
        && contains(profile)
    {
        return Some(fallback.to_string());
    }
    config
        .providers
        .models
        .iter()
        .find_map(|(id, profile)| contains(profile).then(|| id.clone()))
}

/// Rebind persisted image attachments to their session media blobs. Missing
/// blobs are dropped with a warning so a resumed session stays usable instead
/// of failing every subsequent provider request.
fn resolve_history_attachments(history: &mut [ConversationMessage], media: &AcpMediaStore) {
    for message in history {
        let ConversationMessage::Chat(chat) = message else {
            continue;
        };
        chat.attachments
            .retain_mut(|attachment| match media.resolve(&attachment.id) {
                Ok((_, resolved)) => {
                    attachment.resolved_path = Some(media.blob_path(&resolved));
                    true
                }
                Err(error) => {
                    tracing::warn!(
                        media_id = %attachment.id,
                        %error,
                        "dropping unavailable image attachment during ACP resume"
                    );
                    false
                }
            });
    }
}

async fn build_session(
    state: &Arc<ServerState>,
    session_id: String,
    cwd: PathBuf,
    persisted: Option<&PersistedSession>,
    mcp_servers: &[mcp::McpServerSpec],
) -> Result<Arc<Session>, RpcError> {
    let mut agent = Agent::from_config(&state.config).await.map_err(|error| {
        tracing::error!(%error, "failed to create ACP session agent");
        RpcError::new(ERR_INTERNAL, "Failed to create session")
    })?;
    agent.set_user_context(Some(UserContext {
        user_id: LOCAL_OWNER_USER_ID.into(),
        session_id: Some(session_id.clone()),
        persona_id: None,
    }));
    agent.set_tool_workspace_dir(cwd.clone());
    let media_root = clawseed_config::resolve_workspace_dir(&state.config)
        .join("acp")
        .join("media")
        .join(&session_id);
    let media = Arc::new(
        AcpMediaStore::open(cwd.clone(), media_root, state.config.media.clone()).map_err(
            |error| {
                tracing::error!(%error, "failed to initialize ACP session media store");
                RpcError::new(ERR_INTERNAL, "Failed to initialize session media")
            },
        )?,
    );
    agent.set_media_admitter(media.clone());
    // ACP stdio is not an interactive TTY; the default CLI ask_user handler
    // would always fail, so never advertise ask_user to the model here.
    agent.unregister_tool("ask_user");
    let client_caps = *state
        .client_capabilities
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let bridge_tools = client_tools::client_tools(state, &session_id, client_caps);
    if !bridge_tools.is_empty() {
        tracing::info!(
            count = bridge_tools.len(),
            "registered ACP client capability bridge tools"
        );
        agent.add_remote_tools(bridge_tools, format!("acp-client:{session_id}"));
    }
    if let Some(persisted) = persisted {
        if !persisted.history.is_empty() {
            let mut history = persisted.history.clone();
            resolve_history_attachments(&mut history, &media);
            agent.restore_conversation_history(&history, persisted.compaction.as_ref());
        } else if !persisted.messages.is_empty() {
            let messages: Vec<ChatMessage> = persisted
                .messages
                .iter()
                .filter(|message| !message.content.is_empty())
                .map(|message| match message.role.as_str() {
                    "assistant" => ChatMessage::assistant(message.content.clone()),
                    "system" => ChatMessage::system(message.content.clone()),
                    _ => ChatMessage::user(message.content.clone()),
                })
                .collect();
            agent.seed_history(&messages);
        }
    }
    let approvals = ApprovalManager::new(
        state.config.autonomy.auto_approve.clone(),
        state.config.autonomy.always_ask.clone(),
        state.config.autonomy.level,
    );
    let gate = Arc::new(AcpApprovalGate {
        session_id: session_id.clone(),
        workspace: cwd.clone(),
        server: Arc::downgrade(state),
        approvals,
        denied: std::sync::Mutex::new(HashSet::new()),
        timeout: Duration::from_secs(state.config.acp.permission_timeout_secs),
    });
    agent.set_approval_gate(gate);
    if !mcp_servers.is_empty() {
        if state.config.acp.allow_client_mcp {
            let mut mcp_tools: Vec<Box<dyn clawseed_api::tool::Tool>> = Vec::new();
            for spec in mcp_servers {
                match mcp::connect_stdio(spec, &cwd).await {
                    Ok((_client, mut tools)) => {
                        tracing::info!(
                            server = %spec.name,
                            tools = tools.len(),
                            "connected ACP MCP server"
                        );
                        mcp_tools.append(&mut tools);
                    }
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            server = %spec.name,
                            "failed to connect ACP MCP server"
                        );
                    }
                }
            }
            if !mcp_tools.is_empty() {
                agent.sync_remote_tools(mcp_tools, format!("acp-mcp:{session_id}"));
            }
        } else {
            tracing::warn!(
                count = mcp_servers.len(),
                "ACP request received mcpServers; set [acp].allow_client_mcp = true to enable MCP tools"
            );
        }
    }
    let current_model = default_model_name(&state.config);
    let current_effort = default_reasoning_effort(&state.config, &current_model);
    let context_window_tokens = agent.context_window_tokens();
    Ok(Arc::new(Session {
        id: session_id,
        cwd,
        media,
        agent: Mutex::new(agent),
        active: Mutex::new(None),
        current_model: std::sync::Mutex::new(current_model),
        current_effort: std::sync::Mutex::new(current_effort),
        context_window_tokens: std::sync::Mutex::new(context_window_tokens),
    }))
}

async fn handle_session_new(state: &Arc<ServerState>, params: Value) -> Result<Value, RpcError> {
    let Some(params) = params.as_object() else {
        return Err(RpcError::invalid_params("Invalid session/new params"));
    };
    let cwd = parse_cwd(params)?;
    let mcp_servers = parse_mcp_servers(params, "session/new")?;
    reject_unsupported_session_fields(params, "session/new")?;

    let mut sessions = state.sessions.lock().await;
    if sessions.len() >= state.config.acp.max_concurrent_sessions {
        return Err(RpcError::new(ERR_SESSION_LIMIT, "Session limit exceeded"));
    }
    let session_id = format!("sess_{}", Uuid::new_v4().simple());
    let session = build_session(state, session_id.clone(), cwd.clone(), None, &mcp_servers).await?;
    save_persisted_session(
        state,
        &PersistedSession {
            session_id: session_id.clone(),
            cwd: cwd.to_string_lossy().into_owned(),
            messages: Vec::new(),
            history: Vec::new(),
            compaction: None,
            title: None,
            updated_at: String::new(),
        },
    );
    let current_model = session
        .current_model
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let current_effort = session
        .current_effort
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let config_options =
        config_options_for(&state.config, &current_model, current_effort.as_deref());
    sessions.insert(session_id.clone(), session);
    Ok(json!({ "sessionId": session_id, "configOptions": config_options }))
}

async fn handle_session_resume(state: &Arc<ServerState>, params: Value) -> Result<Value, RpcError> {
    let Some(params) = params.as_object() else {
        return Err(RpcError::invalid_params("Invalid session/resume params"));
    };
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("Missing sessionId"))?
        .to_string();
    if !valid_session_id(&session_id) {
        return Err(RpcError::invalid_params("Invalid sessionId"));
    }
    let cwd = parse_cwd(params)?;
    let mcp_servers = parse_mcp_servers(params, "session/resume")?;
    reject_unsupported_session_fields(params, "session/resume")?;

    let persisted = load_persisted_session(state, &session_id).ok_or_else(|| {
        RpcError::new(ERR_RESOURCE_NOT_FOUND, "Resource not found")
            .with_data(json!({ "sessionId": session_id }))
    })?;

    let mut sessions = state.sessions.lock().await;
    if sessions.contains_key(&session_id) {
        return Err(RpcError::new(ERR_INTERNAL, "Session is already active"));
    }
    if sessions.len() >= state.config.acp.max_concurrent_sessions {
        return Err(RpcError::new(ERR_SESSION_LIMIT, "Session limit exceeded"));
    }
    let session = build_session(
        state,
        session_id.clone(),
        cwd.clone(),
        Some(&persisted),
        &mcp_servers,
    )
    .await?;
    let mut updated = persisted;
    updated.cwd = cwd.to_string_lossy().into_owned();
    save_persisted_session(state, &updated);
    let current_model = session
        .current_model
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let current_effort = session
        .current_effort
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let config_options =
        config_options_for(&state.config, &current_model, current_effort.as_deref());
    sessions.insert(session_id, session);
    Ok(json!({ "configOptions": config_options }))
}

async fn handle_session_load(state: &Arc<ServerState>, params: Value) -> Result<Value, RpcError> {
    let Some(params) = params.as_object() else {
        return Err(RpcError::invalid_params("Invalid session/load params"));
    };
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("Missing sessionId"))?
        .to_string();
    if !valid_session_id(&session_id) {
        return Err(RpcError::invalid_params("Invalid sessionId"));
    }
    let cwd = parse_cwd(params)?;
    let mcp_servers = parse_mcp_servers(params, "session/load")?;
    reject_unsupported_session_fields(params, "session/load")?;

    let persisted = load_persisted_session(state, &session_id).ok_or_else(|| {
        RpcError::new(ERR_RESOURCE_NOT_FOUND, "Resource not found")
            .with_data(json!({ "sessionId": session_id }))
    })?;
    let mut sessions = state.sessions.lock().await;
    if sessions.contains_key(&session_id) {
        return Err(RpcError::new(ERR_INTERNAL, "Session is already active"));
    }
    if sessions.len() >= state.config.acp.max_concurrent_sessions {
        return Err(RpcError::new(ERR_SESSION_LIMIT, "Session limit exceeded"));
    }
    let session = build_session(
        state,
        session_id.clone(),
        cwd.clone(),
        Some(&persisted),
        &mcp_servers,
    )
    .await?;
    let mut updated = persisted;
    updated.cwd = cwd.to_string_lossy().into_owned();
    save_persisted_session(state, &updated);
    let current_model = session
        .current_model
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let current_effort = session
        .current_effort
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let config_options =
        config_options_for(&state.config, &current_model, current_effort.as_deref());
    replay_session_history(state, &session_id, &updated, &cwd, &session.media);
    sessions.insert(session_id, session);
    Ok(json!({ "configOptions": config_options }))
}

fn strip_enrichment_prefixes(mut content: &str) -> String {
    content = content.trim();
    'outer: loop {
        for (open, close) in [
            ("[Context]", "[/Context]"),
            ("[Context update]", "[/Context update]"),
            ("[Memory context]", "[/Memory context]"),
        ] {
            if let Some(rest) = content.strip_prefix(open)
                && let Some(end) = rest.find(close)
            {
                content = rest[end + close.len()..].trim_start();
                continue 'outer;
            }
        }
        break;
    }
    if content.starts_with('[')
        && let Some(end) = content.find("] ")
    {
        let prefix = &content[1..end];
        if prefix.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            content = &content[end + 2..];
        }
    }
    content.trim().to_string()
}

fn replay_session_history(
    state: &Arc<ServerState>,
    session_id: &str,
    persisted: &PersistedSession,
    workspace: &std::path::Path,
    media: &AcpMediaStore,
) {
    let send = |update: Value| {
        state.send_notification(
            "session/update",
            json!({ "sessionId": session_id, "update": update }),
        );
    };
    if persisted.history.is_empty() {
        for message in &persisted.messages {
            match message.role.as_str() {
                "assistant" => send(json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": message.content }
                })),
                "user" => send(json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "text", "text": message.content }
                })),
                _ => {}
            }
        }
        return;
    }
    for message in &persisted.history {
        match message {
            ConversationMessage::Chat(chat) => match chat.role.as_str() {
                "user" => {
                    if clawseed_agent::history::is_context_summary_message(chat) {
                        continue;
                    }
                    let text = strip_enrichment_prefixes(&chat.content);
                    if !text.is_empty() {
                        send(json!({
                            "sessionUpdate": "user_message_chunk",
                            "content": { "type": "text", "text": text }
                        }));
                    }
                    for attachment in &chat.attachments {
                        let Ok((mut file, resolved)) = media.resolve(&attachment.id) else {
                            continue;
                        };
                        let mut bytes = Vec::new();
                        if file.read_to_end(&mut bytes).is_err() {
                            continue;
                        }
                        send(json!({
                            "sessionUpdate": "user_message_chunk",
                            "content": {
                                "type": "image",
                                "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                                "mimeType": resolved.mime
                            }
                        }));
                    }
                }
                "assistant" if !chat.content.is_empty() => {
                    send(json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": chat.content }
                    }));
                }
                _ => {}
            },
            ConversationMessage::AssistantToolCalls {
                text, tool_calls, ..
            } => {
                if let Some(text) = text
                    && !text.is_empty()
                {
                    send(json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": text }
                    }));
                }
                for call in tool_calls {
                    let args: Value =
                        serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
                    let mut update = json!({
                        "sessionUpdate": "tool_call",
                        "toolCallId": call.id,
                        "title": call.name,
                        "name": call.name,
                        "kind": tool_kind(&call.name),
                        "status": "pending",
                        "rawInput": args
                    });
                    if let Some(locations) = tool_locations(&call.name, &args, workspace) {
                        update["locations"] = json!(locations);
                    }
                    if let Some(diff) = tool_diff_content(&call.name, &args) {
                        update["content"] = json!([diff]);
                    }
                    send(update);
                }
            }
            ConversationMessage::ToolResults(results) => {
                for result in results {
                    let mut update = json!({
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": result.tool_call_id,
                        "status": "completed",
                        "rawOutput": result.content
                    });
                    if let Some(text) = tool_text_content(&result.content) {
                        update["content"] = json!([text]);
                    }
                    send(update);
                }
            }
        }
    }
}

async fn handle_session_list(state: &Arc<ServerState>, params: Value) -> Result<Value, RpcError> {
    let params = params.as_object();
    let cwd_filter = params
        .and_then(|p| p.get("cwd"))
        .and_then(Value::as_str)
        .map(std::path::PathBuf::from)
        .map(|path| std::fs::canonicalize(&path).unwrap_or(path));
    let cursor = params
        .and_then(|p| p.get("cursor"))
        .and_then(Value::as_str)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let dir = acp_sessions_dir(state);
    let mut rows = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            let Some(session_id) = path.file_stem().and_then(|value| value.to_str()) else {
                continue;
            };
            if !valid_session_id(session_id) {
                continue;
            }
            let Some(persisted) = load_persisted_session(state, session_id) else {
                continue;
            };
            if persisted.messages.is_empty() && persisted.history.is_empty() {
                continue;
            }
            let cwd_path = std::path::PathBuf::from(&persisted.cwd);
            if let Some(filter) = &cwd_filter {
                let stored = std::fs::canonicalize(&cwd_path).unwrap_or(cwd_path.clone());
                if &stored != filter {
                    continue;
                }
            }
            let updated_at = if persisted.updated_at.is_empty() {
                std::fs::metadata(&path)
                    .and_then(|meta| meta.modified())
                    .map(chrono::DateTime::<chrono::Utc>::from)
                    .map(|time| time.to_rfc3339())
                    .unwrap_or_default()
            } else {
                persisted.updated_at.clone()
            };
            let title = persisted.title.clone().or_else(|| {
                persisted
                    .messages
                    .iter()
                    .find(|message| message.role == "user")
                    .map(|message| {
                        let trimmed = message.content.trim();
                        let chars: String = trimmed.chars().take(80).collect();
                        chars
                    })
                    .filter(|title| !title.is_empty())
            });
            rows.push((
                updated_at.clone(),
                json!({
                    "sessionId": session_id,
                    "cwd": normalize_path_display(&persisted.cwd),
                    "title": title,
                    "updatedAt": updated_at,
                }),
            ));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    let total = rows.len();
    let page: Vec<Value> = rows
        .into_iter()
        .skip(cursor)
        .take(100)
        .map(|(_, row)| row)
        .collect();
    let consumed = cursor + page.len();
    let mut result = json!({ "sessions": page });
    if consumed < total {
        result["nextCursor"] = json!(consumed.to_string());
    }
    Ok(result)
}

async fn handle_session_delete(state: &Arc<ServerState>, params: Value) -> Result<Value, RpcError> {
    let Some(session_id) = params
        .as_object()
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
    else {
        return Err(RpcError::invalid_params("Missing sessionId"));
    };
    if !valid_session_id(session_id) {
        return Err(RpcError::invalid_params("Invalid sessionId"));
    }
    let session = state.sessions.lock().await.remove(session_id);
    if let Some(session) = session {
        if let Some(active) = session.active.lock().await.as_ref() {
            active.cancel.cancel();
        }
        state.cancel_permissions_for(session_id).await;
        state.cancel_client_requests_for(session_id).await;
    }
    if let Some(path) = session_file(state, session_id) {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(%error, "failed to delete ACP session file");
                return Err(RpcError::new(ERR_INTERNAL, "Failed to delete session"));
            }
        }
    }
    let media_dir = clawseed_config::resolve_workspace_dir(&state.config)
        .join("acp")
        .join("media")
        .join(session_id);
    if media_dir.exists() {
        let _ = std::fs::remove_dir_all(&media_dir);
    }
    Ok(json!({}))
}

async fn handle_session_close(state: &Arc<ServerState>, params: Value) -> Result<Value, RpcError> {
    let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
        return Err(RpcError::invalid_params("Missing sessionId"));
    };
    let session = state.sessions.lock().await.remove(session_id);
    if let Some(session) = session {
        if let Some(active) = session.active.lock().await.as_ref() {
            active.cancel.cancel();
        }
        state.cancel_permissions_for(session_id).await;
        state.cancel_client_requests_for(session_id).await;
    }
    Ok(json!({}))
}

async fn handle_session_set_config_option(
    state: &Arc<ServerState>,
    params: Value,
) -> Result<Value, RpcError> {
    let Some(params) = params.as_object() else {
        return Err(RpcError::invalid_params(
            "Invalid session/set_config_option params",
        ));
    };
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("Missing sessionId"))?;
    let config_id = params
        .get("configId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("Missing configId"))?;
    let value = params
        .get("value")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("Missing value"))?;
    if !matches!(config_id, "model" | "thought_level") {
        return Err(RpcError::invalid_params(format!(
            "Unsupported config option: {config_id}"
        )));
    }
    let session = state
        .sessions
        .lock()
        .await
        .get(session_id)
        .cloned()
        .ok_or_else(|| {
            RpcError::new(ERR_RESOURCE_NOT_FOUND, "Resource not found")
                .with_data(json!({ "sessionId": session_id }))
        })?;
    if session.active.lock().await.is_some() {
        return Err(RpcError::new(ERR_SESSION_BUSY, "Session busy"));
    }
    let current_model = session
        .current_model
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    if config_id == "model" {
        let profile_id = find_model_profile(&state.config, value)
            .ok_or_else(|| RpcError::invalid_params(format!("Unsupported model: {value}")))?;
        {
            let mut agent = session.agent.lock().await;
            agent
                .select_chat_model(&state.config, &profile_id, value)
                .map_err(|error| {
                    tracing::warn!(%error, model = value, "ACP failed to switch model");
                    RpcError::invalid_params(format!("Failed to select model: {error}"))
                })?;
            let context_window = agent.context_window_tokens();
            *session
                .context_window_tokens
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = context_window;
        }
        *session
            .current_model
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = value.to_string();
        let default_effort = default_reasoning_effort(&state.config, value);
        *session
            .current_effort
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = default_effort;
    } else {
        let levels = reasoning_levels_for(&state.config, &current_model).ok_or_else(|| {
            RpcError::invalid_params("Reasoning effort is not available for this model")
        })?;
        let normalized = value.trim().to_ascii_lowercase();
        if !levels.iter().any(|level| level == &normalized) {
            return Err(RpcError::invalid_params(format!(
                "Unsupported thought_level: {value}"
            )));
        }
        let profile_id = find_model_profile(&state.config, &current_model).ok_or_else(|| {
            RpcError::invalid_params(format!("Unsupported model: {current_model}"))
        })?;
        let mut agent = session.agent.lock().await;
        agent
            .set_reasoning_effort(
                &state.config,
                &profile_id,
                &current_model,
                Some(normalized.as_str()),
            )
            .map_err(|error| {
                tracing::warn!(%error, effort = %normalized, "ACP failed to set reasoning effort");
                RpcError::invalid_params(format!("Failed to set reasoning effort: {error}"))
            })?;
        *session
            .current_effort
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(normalized);
    }
    let current_model = session
        .current_model
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let current_effort = session
        .current_effort
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let config_options =
        config_options_for(&state.config, &current_model, current_effort.as_deref());
    state.send_notification(
        "session/update",
        json!({
            "sessionId": session_id,
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": config_options
            }
        }),
    );
    Ok(json!({ "configOptions": config_options }))
}

async fn handle_session_prompt(
    state: &Arc<ServerState>,
    params: Value,
    request_id: &Value,
) -> Result<Value, RpcError> {
    let Some(params) = params.as_object() else {
        return Err(RpcError::invalid_params("Invalid session/prompt params"));
    };
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("Missing sessionId"))?
        .to_string();
    let blocks = params
        .get("prompt")
        .and_then(Value::as_array)
        .ok_or_else(|| RpcError::invalid_params("prompt must be an array"))?;
    let mut parts = Vec::new();
    let mut raw_images = Vec::new();
    for block in blocks {
        let block_type = block
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("content block missing type"))?;
        match block_type {
            "text" => {
                let text = block
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid_params("text block missing text"))?;
                parts.push(text.to_string());
            }
            "resource_link" => {
                let uri = block
                    .get("uri")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid_params("resource_link missing uri"))?;
                let name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid_params("resource_link missing name"))?;
                parts.push(format!("[resource_link: {name} ({uri})]"));
            }
            "image" => {
                let data = block
                    .get("data")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid_params("image block missing data"))?;
                let mime = block
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid_params("image block missing mimeType"))?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data.trim())
                    .map_err(|_| RpcError::invalid_params("image block has invalid base64 data"))?;
                raw_images.push((mime.to_string(), bytes));
            }
            "resource" => {
                let resource = block
                    .get("resource")
                    .and_then(Value::as_object)
                    .ok_or_else(|| RpcError::invalid_params("resource block missing resource"))?;
                let uri = resource
                    .get("uri")
                    .and_then(Value::as_str)
                    .unwrap_or("embedded");
                if let Some(text) = resource.get("text").and_then(Value::as_str) {
                    parts.push(format!(
                        "[resource: {uri}]
{text}"
                    ));
                } else if let Some(blob) = resource.get("blob").and_then(Value::as_str) {
                    let mime = resource
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            RpcError::invalid_params("resource blob missing mimeType")
                        })?;
                    if !mime.starts_with("image/") {
                        return Err(RpcError::invalid_params(
                            "Only image resource blobs are supported",
                        ));
                    }
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(blob.trim())
                        .map_err(|_| {
                            RpcError::invalid_params("resource blob has invalid base64 data")
                        })?;
                    raw_images.push((mime.to_string(), bytes));
                } else {
                    return Err(RpcError::invalid_params(
                        "resource block missing text or blob",
                    ));
                }
            }
            other => {
                return Err(RpcError::invalid_params(format!(
                    "Unsupported content block type: {other}"
                )));
            }
        }
    }
    if parts.is_empty() && raw_images.is_empty() {
        return Err(RpcError::invalid_params("prompt must not be empty"));
    }
    let text = parts.join("\n\n");

    let session = state
        .sessions
        .lock()
        .await
        .get(&session_id)
        .cloned()
        .ok_or_else(|| {
            RpcError::new(ERR_RESOURCE_NOT_FOUND, "Resource not found")
                .with_data(json!({ "sessionId": session_id }))
        })?;

    let mut attachments = Vec::with_capacity(raw_images.len());
    let mut media_refs: Vec<MediaRef> = Vec::with_capacity(raw_images.len());
    for (index, (mime, bytes)) in raw_images.into_iter().enumerate() {
        let name = format!("image-{}.{}", index + 1, image_extension(&mime));
        let media = session
            .media
            .admit_bytes(Some(&name), Some(&mime), &bytes)
            .map_err(|error| RpcError::invalid_params(format!("Invalid image content: {error}")))?;
        attachments.push(ImageAttachment {
            id: media.media_id.clone(),
            mime_type: media.mime.clone(),
            size_bytes: media.bytes,
            width: media.width.unwrap_or(0),
            height: media.height.unwrap_or(0),
            resolved_path: Some(session.media.blob_path(&media)),
        });
        media_refs.push(media);
    }

    let cancel = {
        let mut active = session.active.lock().await;
        if active.is_some() {
            return Err(RpcError::new(ERR_SESSION_BUSY, "Session busy"));
        }
        let cancel = CancellationToken::new();
        *active = Some(ActiveTurn {
            cancel: cancel.clone(),
            request_id: Some(request_id.clone()),
        });
        cancel
    };

    let (result, assistant_text, history, compaction) = run_turn(
        state,
        session.clone(),
        text.clone(),
        attachments,
        media_refs,
        cancel.clone(),
    )
    .await;
    {
        let mut active = session.active.lock().await;
        if active
            .as_ref()
            .is_some_and(|turn| turn.request_id.as_ref() == Some(request_id))
        {
            *active = None;
        }
    }

    let cancelled = cancel.is_cancelled()
        || result
            .as_ref()
            .err()
            .is_some_and(clawseed_agent::agent_loop::is_tool_loop_cancelled);
    let limit_stop = result.as_ref().err().and_then(turn_limit_stop_reason);
    let outcome = if cancelled {
        Ok(json!({ "stopReason": "cancelled" }))
    } else {
        match &result {
            Ok(turn) => Ok(json!({ "stopReason": acp_stop_reason(turn.stop_reason) })),
            Err(error) => {
                if let Some(reason) = limit_stop {
                    Ok(json!({ "stopReason": acp_stop_reason(reason) }))
                } else {
                    Err(turn_failure_to_rpc(error))
                }
            }
        }
    };
    if let Err(error) = &result
        && !cancelled
        && limit_stop.is_none()
    {
        tracing::error!(%error, "ACP prompt turn failed");
    }
    if result.is_ok() || cancelled {
        let mut persisted =
            load_persisted_session(state, &session.id).unwrap_or_else(|| PersistedSession {
                session_id: session.id.clone(),
                cwd: session.cwd.to_string_lossy().into_owned(),
                messages: Vec::new(),
                history: Vec::new(),
                compaction: None,
                title: None,
                updated_at: String::new(),
            });
        let mut new_title = None;
        if persisted.title.is_none() && !text.trim().is_empty() {
            let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let title: String = normalized.chars().take(80).collect();
            if !title.is_empty() {
                persisted.title = Some(title.clone());
                new_title = Some(title);
            }
        }
        persisted.messages.push(PersistedMessage {
            role: "user".to_string(),
            content: text,
        });
        if !assistant_text.is_empty() {
            persisted.messages.push(PersistedMessage {
                role: "assistant".to_string(),
                content: assistant_text,
            });
        }
        persisted.history = history;
        persisted.compaction = compaction;
        save_persisted_session(state, &persisted);
        if let Some(title) = new_title {
            state.send_notification(
                "session/update",
                json!({
                    "sessionId": session.id,
                    "update": {
                        "sessionUpdate": "session_info_update",
                        "title": title
                    }
                }),
            );
        }
    }
    outcome
}

async fn run_turn(
    state: &Arc<ServerState>,
    session: Arc<Session>,
    text: String,
    attachments: Vec<ImageAttachment>,
    media_refs: Vec<MediaRef>,
    cancel: CancellationToken,
) -> (
    anyhow::Result<TurnOutcome>,
    String,
    Vec<ConversationMessage>,
    Option<ContextCompaction>,
) {
    let (tx, mut rx) = mpsc::channel::<TurnEvent>(256);
    let state = Arc::clone(state);
    let debug = state.debug;
    let session_id = session.id.clone();
    let session_cwd = session.cwd.clone();
    let media_store = Arc::clone(&session.media);
    let context_window = *session
        .context_window_tokens
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let accumulated = Arc::new(std::sync::Mutex::new(String::new()));
    let accumulated_forward = Arc::clone(&accumulated);
    let forward = tokio::spawn(async move {
        let mut tool_contexts: HashMap<String, (String, Value)> = HashMap::new();
        while let Some(event) = rx.recv().await {
            if let TurnEvent::Chunk { delta } = &event {
                accumulated_forward.lock().unwrap().push_str(delta);
            }
            if let TurnEvent::ToolCall { id, name, args } = &event {
                tool_contexts.insert(id.clone(), (name.clone(), args.clone()));
            }
            if let TurnEvent::Metrics(metrics) = &event
                && let Some(used) = metrics.input_tokens
            {
                let mut update = json!({
                    "sessionUpdate": "usage_update",
                    "used": used
                });
                if let Some(size) = context_window {
                    update["size"] = json!(size);
                }
                state.send_notification(
                    "session/update",
                    json!({ "sessionId": session_id, "update": update }),
                );
                continue;
            }
            let call_context = match &event {
                TurnEvent::ToolResult { id, .. } => tool_contexts.remove(id),
                _ => None,
            };
            let call_ref = call_context
                .as_ref()
                .map(|(name, args)| (name.as_str(), args));
            if let Some(update) = map_turn_event(&event, &media_store, &session_cwd, call_ref) {
                state.send_notification(
                    "session/update",
                    json!({ "sessionId": session_id, "update": update }),
                );
            }
        }
    });
    let (result, history, compaction) = {
        let mut agent = session.agent.lock().await;
        let result = agent
            .turn_streamed_with_media_outcome(
                &text,
                attachments,
                media_refs,
                tx,
                Some(cancel),
                debug,
            )
            .await;
        let history = agent.history().to_vec();
        let compaction = agent.context_compaction().cloned();
        (result, history, compaction)
    };
    let _ = forward.await;
    let accumulated = accumulated.lock().unwrap().clone();
    let assistant = match &result {
        Ok(outcome) if !outcome.text.is_empty() => outcome.text.clone(),
        _ => accumulated,
    };
    (result, assistant, history, compaction)
}

fn image_extension(mime: &str) -> &'static str {
    match mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "png",
    }
}

fn tool_media_content(media: &[MediaRef], store: &AcpMediaStore) -> Vec<Value> {
    const MAX_ACP_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
    let mut content = Vec::new();
    for item in media {
        if item.kind != clawseed_api::media::MediaKind::Image
            || item.offloaded
            || item.bytes > MAX_ACP_IMAGE_BYTES
        {
            continue;
        }
        let Ok((mut file, resolved)) = store.resolve(&item.media_id) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            continue;
        }
        content.push(json!({
            "type": "content",
            "content": {
                "type": "image",
                "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                "mimeType": resolved.mime
            }
        }));
    }
    content
}

fn tool_locations(name: &str, args: &Value, workspace: &std::path::Path) -> Option<Vec<Value>> {
    if matches!(
        name,
        "shell" | "linux_exec" | "background_run" | "bash" | "exec"
    ) {
        return None;
    }
    let path = args
        .get("path")
        .or_else(|| args.get("file_path"))
        .and_then(Value::as_str)?;
    let resolved = if std::path::Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        workspace.join(path)
    };
    Some(vec![json!({
        "path": normalize_path_display(&resolved.to_string_lossy())
    })])
}

fn tool_diff_content(name: &str, args: &Value) -> Option<Value> {
    let path = args
        .get("path")
        .or_else(|| args.get("file_path"))
        .and_then(Value::as_str)?;
    match name {
        "file_edit" => {
            let old_text = args
                .get("old_string")
                .or_else(|| args.get("old_text"))
                .and_then(Value::as_str)?;
            let new_text = args
                .get("new_string")
                .or_else(|| args.get("new_text"))
                .and_then(Value::as_str)?;
            Some(json!({
                "type": "diff",
                "path": path,
                "oldText": old_text,
                "newText": new_text,
            }))
        }
        "file_write" => {
            let new_text = args.get("content").and_then(Value::as_str)?;
            Some(json!({
                "type": "diff",
                "path": path,
                "oldText": Value::Null,
                "newText": new_text,
            }))
        }
        _ => None,
    }
}

fn tool_text_content(output: &str) -> Option<Value> {
    if output.is_empty() {
        return None;
    }
    const MAX_UI_TEXT_CHARS: usize = 128 * 1024;
    let text: String = output.chars().take(MAX_UI_TEXT_CHARS).collect();
    let text = if output.chars().count() > MAX_UI_TEXT_CHARS {
        format!("{text}\n\n[Output truncated]")
    } else {
        text
    };
    Some(json!({
        "type": "content",
        "content": { "type": "text", "text": text }
    }))
}

fn map_turn_event(
    event: &TurnEvent,
    media_store: &AcpMediaStore,
    workspace: &std::path::Path,
    call_context: Option<(&str, &Value)>,
) -> Option<Value> {
    match event {
        TurnEvent::Chunk { delta } => Some(json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": delta }
        })),
        TurnEvent::Thinking { delta } => Some(json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": { "type": "text", "text": delta }
        })),
        TurnEvent::ToolCall { id, name, args } => {
            let mut call = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": id,
                "title": name,
                "name": name,
                "kind": tool_kind(name),
                "status": "pending",
                "rawInput": args
            });
            if let Some(locations) = tool_locations(name, args, workspace) {
                call["locations"] = json!(locations);
            }
            if let Some(diff) = tool_diff_content(name, args) {
                call["content"] = json!([diff]);
            }
            Some(call)
        }
        TurnEvent::ToolProgress { id, output, .. } => {
            let mut update = json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": id,
                "status": "in_progress"
            });
            if let Some(text) = tool_text_content(output) {
                update["content"] = json!([text]);
            }
            Some(update)
        }
        TurnEvent::ToolResult {
            id,
            output,
            success,
            media,
            ..
        } => {
            let mut update = json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": id,
                "status": if *success == Some(false) { "failed" } else { "completed" },
                "rawOutput": output
            });
            let mut content = Vec::new();
            if let Some(text) = tool_text_content(output) {
                content.push(text);
            }
            if let Some((name, args)) = call_context {
                if let Some(diff) = tool_diff_content(name, args) {
                    content.push(diff);
                }
                if let Some(locations) = tool_locations(name, args, workspace) {
                    update["locations"] = json!(locations);
                }
            }
            content.extend(tool_media_content(media, media_store));
            if !content.is_empty() {
                update["content"] = json!(content);
            }
            Some(update)
        }
        _ => None,
    }
}

fn tool_kind(name: &str) -> &'static str {
    match name {
        "file_read" | "memory_recall" | "media_read" | "pdf_read" => "read",
        "file_write" | "file_edit" | "skill_create" | "plugin_create" | "model_routing_config" => {
            "edit"
        }
        "shell" | "linux_exec" | "background_run" => "execute",
        "glob_search" | "content_search" => "search",
        "web_fetch" | "web_search_tool" | "http_request" => "fetch",
        _ if name.starts_with("cron_") => "execute",
        _ if name.starts_with("user_profile_") => "edit",
        _ => "other",
    }
}

struct AcpApprovalGate {
    session_id: String,
    workspace: PathBuf,
    server: Weak<ServerState>,
    approvals: ApprovalManager,
    denied: std::sync::Mutex<HashSet<String>>,
    timeout: Duration,
}

impl AcpApprovalGate {
    fn tool_call_json(&self, call: &HookToolCall) -> Value {
        let tool_call_id = if call.id.is_empty() {
            Uuid::new_v4().to_string()
        } else {
            call.id.clone()
        };
        let mut tool_call = json!({
            "toolCallId": tool_call_id,
            "title": call.name,
            "name": call.name,
            "kind": tool_kind(&call.name),
            "status": "pending",
            "rawInput": call.arguments
        });
        if let Some(locations) = tool_locations(&call.name, &call.arguments, &self.workspace) {
            tool_call["locations"] = json!(locations);
        }
        if let Some(diff) = tool_diff_content(&call.name, &call.arguments) {
            tool_call["content"] = json!([diff]);
        }
        tool_call
    }

    fn send_in_progress(&self, call: &HookToolCall) {
        let Some(server) = self.server.upgrade() else {
            return;
        };
        let tool_call = self.tool_call_json(call);
        let id = tool_call["toolCallId"].clone();
        let mut update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": id,
            "status": "in_progress",
        });
        if let Some(locations) = tool_call.get("locations") {
            update["locations"] = locations.clone();
        }
        if let Some(content) = tool_call.get("content") {
            update["content"] = content.clone();
        }
        server.send_notification(
            "session/update",
            json!({ "sessionId": self.session_id, "update": update }),
        );
    }
}

#[async_trait::async_trait]
impl ToolApprovalGate for AcpApprovalGate {
    async fn request_approval(&self, call: &HookToolCall) -> ApprovalDecision {
        if self
            .denied
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&call.name)
        {
            return ApprovalDecision::Deny("rejected for this session".into());
        }
        if !self.approvals.needs_approval(&call.name, &call.arguments) {
            self.send_in_progress(call);
            return ApprovalDecision::Allow;
        }
        let Some(server) = self.server.upgrade() else {
            return ApprovalDecision::Deny("server unavailable".into());
        };
        let tool_call = self.tool_call_json(call);
        match server
            .request_permission(&self.session_id, tool_call, self.timeout)
            .await
        {
            PermissionOutcome::AllowOnce => {
                self.approvals.record_decision(
                    &call.name,
                    &call.arguments,
                    clawseed_agent::approval::ApprovalResponse::Yes,
                    "acp",
                );
                self.send_in_progress(call);
                ApprovalDecision::Allow
            }
            PermissionOutcome::AllowAlways => {
                self.approvals.record_decision(
                    &call.name,
                    &call.arguments,
                    clawseed_agent::approval::ApprovalResponse::Always,
                    "acp",
                );
                self.send_in_progress(call);
                ApprovalDecision::Allow
            }
            PermissionOutcome::Reject(reason) => {
                self.approvals.record_decision(
                    &call.name,
                    &call.arguments,
                    clawseed_agent::approval::ApprovalResponse::No,
                    "acp",
                );
                ApprovalDecision::Deny(reason)
            }
            PermissionOutcome::RejectAlways => {
                self.denied
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(call.name.clone());
                self.approvals.record_decision(
                    &call.name,
                    &call.arguments,
                    clawseed_agent::approval::ApprovalResponse::No,
                    "acp",
                );
                ApprovalDecision::Deny("rejected for this session".into())
            }
            PermissionOutcome::Cancelled => ApprovalDecision::Deny("cancelled".into()),
        }
    }
}

fn parse_permission_outcome(result: Option<&Value>, error: Option<&Value>) -> PermissionOutcome {
    if error.is_some() {
        return PermissionOutcome::Reject("permission request failed".into());
    }
    let Some(result) = result else {
        return PermissionOutcome::Reject("missing permission result".into());
    };
    let outcome = &result["outcome"];
    match outcome.get("outcome").and_then(Value::as_str) {
        Some("selected") => match outcome.get("optionId").and_then(Value::as_str) {
            Some("allow_once") => PermissionOutcome::AllowOnce,
            Some("allow_always") => PermissionOutcome::AllowAlways,
            Some("reject_always") => PermissionOutcome::RejectAlways,
            Some("reject_once") => PermissionOutcome::Reject("rejected by user".into()),
            _ => PermissionOutcome::Reject("rejected by user".into()),
        },
        Some("cancelled") => PermissionOutcome::Cancelled,
        _ => PermissionOutcome::Reject("unrecognized permission outcome".into()),
    }
}

/// Redacted debug helper exposed for tests.
pub fn protocol_version() -> i64 {
    ACP_PROTOCOL_VERSION
}
