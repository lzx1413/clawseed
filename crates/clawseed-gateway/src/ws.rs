//! WebSocket agent chat handler.
//!
//! Connect: `ws://host:port/ws/chat?session_id=ID&name=My+Session`
//!
//! Protocol (Server → Client):
//! ```text
//! {"type":"session_start","session_id":"...","name":"...","resumed":true,"message_count":42,"context_window_tokens":512000}
//! {"type":"chunk","content":"Hi! "}
//! {"type":"thinking","content":"..."}
//! {"type":"tool_call","id":"...","name":"shell","args":{...}}
//! {"type":"tool_result","id":"...","name":"shell","output":"..."}
//! {"type":"tool_call_request","id":"...","name":"local_contacts","args":{...}}  ← Android bridge
//! {"type":"ask_user_request","request_id":"...","turn_id":"...","tool_call_id":"...",...}
//! {"type":"result_acknowledged","id":"..."}                                      ← Android bridge
//! {"type":"tools_registered","count":N,"registered":N}                          ← Android bridge
//! {"type":"registered_tools","tools":[...]}                                     ← Android bridge
//! {"type":"done","full_response":"..."}
//! {"type":"title_updated","title":"..."}
//! {"type":"aborted"}
//! {"type":"error","message":"...","code":"..."}
//! ```
//!
//! Protocol (Client → Server):
//! ```text
//! {"type":"connect","session_id":"...","device_name":"...","capabilities":[...]}
//! {"type":"message","content":"Hello"}
//! {"type":"register_tools","tools":[{"name":"...","description":"...","parameters":{...}},...]}
//! {"type":"tool_result","id":"...","output":"...","success":true,"presentation":{...},"assets":[{"path":"outputs/result.png","media_id":"med_..."}]} ← Android bridge (protocol v2: upload first, then reference by id)
//! {"type":"tool_result","id":"...","output":"...","success":false,"error":"..."}← Android bridge
//! {"type":"tool_error","id":"...","error":"Permission denied"}                   ← Android bridge
//! {"type":"ask_user_response","request_id":"...","turn_id":"...","tool_call_id":"...","status":"accepted","answer":...}
//! {"type":"get_registered_tools"}                                                ← Android bridge
//! ```
//!
//! Query params:
//! - `session_id` — resume or create a session (default: new UUID)
//! - `name` — optional human-readable label for the session
//! - `token` — bearer auth token (alternative to Authorization header)

use super::AppState;
use super::session_backend::SessionBackend;
use async_trait::async_trait;
use axum::{
    extract::{
        Query, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, header},
    response::IntoResponse,
};
use clawseed_api::tool::ToolPresentation;
use clawseed_api::tool_registry::ToolSource;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::sync::Arc;
use tracing::debug;

/// Optional connection parameters sent as the first WebSocket message.
///
/// If the first message after upgrade is `{"type":"connect",...}`, these
/// parameters are extracted and an acknowledgement is sent back. Old clients
/// that send `{"type":"message",...}` as the first frame still work — the
/// message is processed normally (backward-compatible).
#[derive(Debug, Deserialize)]
struct ConnectParams {
    #[serde(rename = "type")]
    msg_type: String,
    /// Protocol version the client supports
    #[serde(default)]
    v: Option<u32>,
    /// Client-chosen session ID for memory persistence
    #[serde(default)]
    session_id: Option<String>,
    /// Device name for device registry tracking
    #[serde(default)]
    device_name: Option<String>,
    /// Client capabilities
    #[serde(default)]
    capabilities: Vec<String>,
}

// ── Remote Tool Registry (Android Integration PoC) ────────────────────────────
// Stores tools registered by WebSocket client (e.g., Android Kotlin UI) that
// should be executed on the client side rather than locally by the agent.
//
// Phase 2: Uses RemoteToolRegistryHandle from remote_tool.rs for execution.
// The handle contains an mpsc channel for sending requests to ws.rs,
// and oneshot channels for waiting for responses.

use crate::remote_tool::{
    RemoteTool, RemoteToolAsset, RemoteToolRegistryHandle, RemoteToolRequest, RemoteToolResult,
    RemoteToolSpec,
};

/// Pending remote tool calls awaiting response from WebSocket client.
/// Keyed by call_id, contains oneshot sender to complete the tool execution.
type PendingRemoteCalls =
    std::collections::HashMap<String, tokio::sync::oneshot::Sender<RemoteToolResult>>;

/// One broadcast receiver is shared by the idle WebSocket loop and an active
/// streamed turn. Creating a second receiver for a turn would leave the outer
/// receiver holding the same event and replaying it after the turn completes.
type SharedBroadcastReceiver =
    Arc<tokio::sync::Mutex<tokio::sync::broadcast::Receiver<serde_json::Value>>>;

/// The sub-protocol we support for the chat WebSocket.
const WS_PROTOCOL: &str = "clawseed.v1";

/// Message protocol version for compatibility detection.
/// Clients should include `"v": MSG_PROTOCOL_VERSION` in their connect message.
/// Server includes it in session_start and connected responses.
pub const MSG_PROTOCOL_VERSION: u32 = 1;

fn apply_model_selection(
    state: &AppState,
    agent: &mut clawseed_agent::agent::Agent,
    frame: &serde_json::Value,
) -> anyhow::Result<()> {
    if let Some(route) = frame.get("model_route") {
        let provider = route["provider"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Missing channel"))?;
        let model = route["model"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Missing model"))?;
        agent.select_chat_model(&state.config.lock(), provider, model)?;
    }
    Ok(())
}

/// Prefix used in `Sec-WebSocket-Protocol` to carry a bearer token.
const BEARER_SUBPROTO_PREFIX: &str = "bearer.";

#[derive(Deserialize)]
pub struct WsQuery {
    pub token: Option<String>,
    pub session_id: Option<String>,
    /// Optional human-readable name for the session.
    pub name: Option<String>,
    /// Optional persona name to route this connection to a named persona in
    /// `config.agents`. When set, soul/memory/tool overrides are applied to
    /// this connection's agent. Resolved at HTTP-upgrade time (before the
    /// agent is built), so persona cannot be changed mid-connection.
    pub persona: Option<String>,
    /// Optional workspace id to bind this session's tool cwd to (first bind
    /// only; the stored binding is authoritative on resume).
    pub workspace_id: Option<String>,
    /// Optional explicit tool cwd (local clients). Must match `workspace_id`
    /// when both are given, and lie within the allowed roots.
    pub cwd: Option<String>,
}

/// Extract a bearer token from WebSocket-compatible sources.
///
/// Precedence (first non-empty wins):
/// 1. `Authorization: Bearer <token>` header
/// 2. `Sec-WebSocket-Protocol: bearer.<token>` subprotocol
/// 3. `?token=<token>` query parameter
///
/// Browsers cannot set custom headers on `new WebSocket(url)`, so the query
/// parameter and subprotocol paths are required for browser-based clients.
fn extract_ws_token<'a>(headers: &'a HeaderMap, query_token: Option<&'a str>) -> Option<&'a str> {
    // 1. Authorization header
    if let Some(t) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|auth| auth.strip_prefix("Bearer "))
        && !t.is_empty()
    {
        return Some(t);
    }

    // 2. Sec-WebSocket-Protocol: bearer.<token>
    if let Some(t) = headers
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .and_then(|protos| {
            protos
                .split(',')
                .map(|p| p.trim())
                .find_map(|p| p.strip_prefix(BEARER_SUBPROTO_PREFIX))
        })
        && !t.is_empty()
    {
        return Some(t);
    }

    // 3. ?token= query parameter
    if let Some(t) = query_token
        && !t.is_empty()
    {
        return Some(t);
    }

    None
}

/// GET /ws/chat — WebSocket upgrade for agent chat
pub async fn handle_ws_chat(
    State(state): State<AppState>,
    Query(params): Query<WsQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    // Auth: check header, subprotocol, then query param (precedence order)
    if state.pairing.require_pairing() {
        let token = extract_ws_token(&headers, params.token.as_deref()).unwrap_or("");
        if !state.pairing.is_authenticated(token) {
            return (
                axum::http::StatusCode::UNAUTHORIZED,
                "Unauthorized — provide Authorization header, Sec-WebSocket-Protocol bearer, or ?token= query param",
            )
                .into_response();
        }
    }

    // Echo Sec-WebSocket-Protocol if the client requests our sub-protocol.
    let ws = if headers
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|protos| protos.split(',').any(|p| p.trim() == WS_PROTOCOL))
    {
        ws.protocols([WS_PROTOCOL])
    } else {
        ws
    };

    let session_id = params.session_id;
    let session_name = params.name;
    let persona = params.persona;
    let workspace_id = params.workspace_id;
    let cwd = params.cwd;
    ws.on_upgrade(move |socket| {
        handle_socket(
            socket,
            state,
            session_id,
            session_name,
            persona,
            workspace_id,
            cwd,
        )
    })
    .into_response()
}

/// Gateway session key prefix to avoid collisions with channel sessions.
const GW_SESSION_PREFIX: &str = "gw_";

/// In-conversation plugin hot reload bound to one connection's persona.
///
/// `plugin_create` calls this after scaffolding a plugin: the gateway reloads
/// all plugins and admits only the new plugin's tools to this persona, so the
/// next turn can use them without a restart or a client-side action.
struct PersonaPluginReloadHook {
    state: AppState,
    persona: String,
}

#[async_trait]
impl clawseed_api::plugin_reload::PluginReloadHook for PersonaPluginReloadHook {
    async fn reload_and_admit(
        &self,
        plugin_id: &str,
    ) -> anyhow::Result<clawseed_api::plugin_reload::PluginReloadOutcome> {
        let report = crate::api::reload_plugins(
            &self.state,
            std::slice::from_ref(&self.persona),
            Some(plugin_id),
            true,
        )
        .await
        .map_err(|(_, body)| {
            anyhow::anyhow!(
                "{}",
                body.0["error"].as_str().unwrap_or("plugin reload failed")
            )
        })?;
        let admitted_tools = report
            .admitted
            .get(&self.persona)
            .cloned()
            .unwrap_or_default();
        let persona = if admitted_tools.is_empty() {
            None
        } else {
            Some(self.persona.clone())
        };
        Ok(clawseed_api::plugin_reload::PluginReloadOutcome {
            registered_tools: report.registered_tools,
            admitted_tools,
            persona,
        })
    }
}

/// Refresh a live connection's plugin tools and admission filters when the
/// gateway signals a reload or persona admission change (epoch bump).
///
/// Runs at turn boundaries only, so an in-flight turn keeps a stable tool
/// list. The epoch is read before the bundle: the bundle is then at least as
/// new as the recorded epoch, and a concurrent reload bumps again.
fn refresh_tools_if_stale(
    state: &AppState,
    agent: &mut clawseed_agent::agent::Agent,
    persona: Option<&str>,
    seen_epoch: &mut u64,
) {
    let current = state.tools_epoch.load(std::sync::atomic::Ordering::Acquire);
    if current == *seen_epoch {
        return;
    }
    let config = state.config.lock().clone();
    let agent_config =
        clawseed_agent::persona::resolve_persona(&config, persona, state.mem.clone())
            .map(|overrides| overrides.config)
            .unwrap_or(config);
    let tools = state.shared_builtin_tools.read().clone();
    let sources = state.shared_tool_sources.read().clone();
    agent.refresh_plugin_tools(
        &tools,
        &sources,
        agent_config.agent.allowed_tools.clone(),
        agent_config.agent.denied_tools.clone(),
    );
    *seen_epoch = current;
}

async fn handle_socket(
    socket: WebSocket,
    state: AppState,
    session_id: Option<String>,
    session_name: Option<String>,
    persona: Option<String>,
    workspace_id: Option<String>,
    cwd: Option<String>,
) {
    let (mut sender, mut receiver) = socket.split();

    // Resolve session ID: use provided or generate a new UUID
    let session_id = session_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let session_key = format!("{GW_SESSION_PREFIX}{session_id}");

    if let Some(ref backend) = state.session_backend {
        match backend.bind_session_user(&session_key, crate::LOCAL_OWNER_USER_ID) {
            Ok(true) => {}
            Ok(false) => {
                let error = serde_json::json!({
                    "type": "error",
                    "code": "SESSION_OWNER_MISMATCH",
                    "message": "Session belongs to another user"
                });
                let _ = sender.send(Message::Text(error.to_string().into())).await;
                return;
            }
            Err(error) => {
                tracing::error!(%error, %session_id, "Failed to bind session owner");
                let response = serde_json::json!({
                    "type": "error",
                    "code": "SESSION_BIND_FAILED",
                    "message": "Failed to establish session ownership"
                });
                let _ = sender
                    .send(Message::Text(response.to_string().into()))
                    .await;
                return;
            }
        }
    }

    // Build a persistent Agent for this connection so history is maintained across turns.
    let config = state.config.lock().clone();

    // ── Workspace binding (write-once, authoritative on resume) ──────────────
    // The stored cwd wins over query params; a bound directory that no longer
    // exists fails the connection instead of silently falling back.
    let roots = clawseed_config::workspace::effective_workspace_roots(&config);
    let session_workspace = {
        let mut registry = state.workspaces.lock();
        // No explicit workspace requested: bind to the persona's
        // auto-generated workspace (default persona → anchor).
        let requested = workspace_id.as_deref().map(str::to_owned).or_else(|| {
            crate::workspace_registry::persona_workspace_id_for_session(
                &mut registry,
                &config,
                persona.as_deref(),
                &roots,
            )
        });
        crate::workspace_registry::resolve_session_workspace(
            state.session_backend.as_deref(),
            &registry,
            &roots,
            &session_key,
            requested.as_deref(),
            cwd.as_deref(),
        )
    };
    let session_workspace = match session_workspace {
        Ok(ws) => ws,
        Err(e) => {
            let error = serde_json::json!({
                "type": "error",
                "code": e.code(),
                "message": e.to_string(),
            });
            let _ = sender.send(Message::Text(error.to_string().into())).await;
            return;
        }
    };

    // ── Persona↔session binding (write-once, immutable on resume) ──────────────
    //
    // The stored binding is authoritative: if a session already has a persona
    // bound (resume), it is used and the `?persona=` query param is IGNORED —
    // a persona cannot be changed mid-session. Only on first connect (no stored
    // binding) does the query param take effect, and it is then persisted.
    let stored_persona = state
        .session_backend
        .as_ref()
        .and_then(|b| b.get_session_persona(&session_key).ok().flatten());
    let is_first_binding = stored_persona.is_none();
    // Stored binding is authoritative on resume (ignores ?persona=); only on
    // first connect does the query param take effect.
    let effective_persona = stored_persona
        .or(persona)
        .or_else(|| Some("default".to_string()));
    if is_first_binding && let Some(ref backend) = state.session_backend {
        // Persist every new chat against a persona. An omitted selection is
        // the explicit default persona.
        if effective_persona.is_some() {
            let _ = backend.set_session_persona(&session_key, effective_persona.as_deref());
        }
    }

    // Resolve a named persona into config + memory overrides, if requested.
    // Falls back to the global config + shared memory when persona is unset or
    // names an entry with no persona-specific overrides. Done before building
    // the agent because soul/tools/memory-namespace are construction-time
    // properties (no post-build setter, unlike session_id).
    let (agent_config, shared_memory) = match clawseed_agent::persona::resolve_persona(
        &config,
        effective_persona.as_deref(),
        state.mem.clone(),
    ) {
        Some(ov) => (ov.config, ov.memory.unwrap_or_else(|| state.mem.clone())),
        None => (config, state.mem.clone()),
    };
    let agent_model = agent_config
        .providers
        .fallback_provider()
        .and_then(|entry| entry.model.clone())
        .unwrap_or_else(|| state.model.clone());
    let agent_temperature = agent_config
        .providers
        .fallback_provider()
        .and_then(|entry| entry.temperature)
        .unwrap_or(state.temperature);

    // Persona LLM settings must reach the provider as well as the agent model.
    let persona_has_llm_override = effective_persona
        .as_ref()
        .and_then(|name| agent_config.agents.get(name))
        .is_some_and(|entry| {
            entry.provider.is_some()
                || entry.model.is_some()
                || entry.vision.is_some()
                || entry.thinking_enabled.is_some()
                || entry.reasoning_effort.is_some()
        });
    let agent_provider = if persona_has_llm_override {
        let profile = agent_config.providers.fallback_provider();
        match clawseed_providers::create_resilient_provider_with_options(
            agent_config
                .providers
                .fallback
                .as_deref()
                .unwrap_or("openrouter"),
            profile.and_then(|p| p.api_key.as_deref()),
            profile.and_then(|p| p.base_url.as_deref()),
            &agent_config.reliability,
            &clawseed_providers::provider_runtime_options_from_config(&agent_config),
        ) {
            Ok(provider) => std::sync::Arc::from(provider),
            Err(e) => {
                let error = serde_json::json!({"type": "error", "code": "AGENT_INIT_FAILED", "message": format!("Failed to initialise persona provider: {e}")});
                let _ = sender.send(Message::Text(error.to_string().into())).await;
                return;
            }
        }
    } else {
        state.provider.clone()
    };
    let image_support = agent_provider.image_attachment_support(&agent_model);

    // Bind the bundle before the await: temporary lock guards in the call
    // arguments would otherwise live across the await and break Send.
    let shared_tools = clawseed_agent::agent::SharedToolBundle {
        tools: state.shared_builtin_tools.read().clone(),
        sources: state.shared_tool_sources.read().clone(),
    };
    let mut agent =
        match clawseed_agent::agent::Agent::from_config_with_shared_components_and_sources(
            &agent_config,
            agent_provider,
            shared_memory,
            state.observer.clone(),
            agent_model,
            agent_temperature,
            shared_tools,
        )
        .await
        {
            Ok(a) => a,
            Err(e) => {
                tracing::error!(error = %e, "Agent initialization failed");
                let err = serde_json::json!({
                    "type": "error",
                    "message": format!("Failed to initialise agent: {e}"),
                    "code": "AGENT_INIT_FAILED"
                });
                let _ = sender.send(Message::Text(err.to_string().into())).await;
                let _ = sender
                    .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                        code: 1011,
                        reason: axum::extract::ws::Utf8Bytes::from_static(
                            "Agent initialization failed",
                        ),
                    })))
                    .await;
                return;
            }
        };
    agent.set_memory_session_id(Some(session_id.clone()));
    agent.set_user_profile_store(
        state.user_profile_store.clone(),
        agent_config.user_model.max_prompt_items,
    );
    agent.set_user_context(Some(clawseed_api::user_profile::UserContext {
        user_id: crate::LOCAL_OWNER_USER_ID.to_string(),
        session_id: Some(session_id.clone()),
        persona_id: effective_persona.clone(),
    }));
    // File/shell tools operate in the session workspace; internal state
    // (memory, skills, SOUL.md) stays in the anchor workspace.
    agent.set_tool_workspace_dir(session_workspace.cwd.clone());
    // Tools admit generated media through the session-scoped store.
    if let Some(backend) = state.session_backend.clone() {
        agent.set_media_admitter(std::sync::Arc::new(
            crate::media::SessionMediaAdmitter::new(
                backend,
                session_key.clone(),
                crate::LOCAL_OWNER_USER_ID.to_string(),
                session_workspace.cwd.clone(),
            ),
        ));
    }
    // Plugin hot reload: plugin_create loads and admits new plugins for this
    // connection's persona without a gateway restart.
    agent.set_plugin_reload_hook(std::sync::Arc::new(PersonaPluginReloadHook {
        state: state.clone(),
        persona: effective_persona
            .clone()
            .unwrap_or_else(|| "default".to_string()),
    }));
    let mut tools_epoch = state.tools_epoch.load(std::sync::atomic::Ordering::Acquire);

    // ── Remote tool registry for Android integration PoC (Phase 2) ────────────────
    // Creates an mpsc channel for RemoteTool to send execution requests.
    // Requests are handled in the main select! loop to send tool_call_request to client.
    let (remote_request_tx, mut remote_request_rx) =
        tokio::sync::mpsc::channel::<RemoteToolRequest>(32);

    // Pending calls awaiting response from client (call_id -> oneshot sender)
    let pending_remote_calls: std::sync::Arc<tokio::sync::RwLock<PendingRemoteCalls>> =
        std::sync::Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new()));

    // Shared handle for RemoteTool instances to send requests
    let mut remote_handle = RemoteToolRegistryHandle::new(remote_request_tx);
    remote_handle.asset_store = state.session_backend.clone();
    let remote_registry_handle = std::sync::Arc::new(tokio::sync::RwLock::new(remote_handle));

    // Hydrate agent from persisted session (if available)
    let mut resumed = false;
    let mut message_count: usize = 0;
    let mut effective_name: Option<String> = None;
    if let Some(ref backend) = state.session_backend {
        let mut messages = backend.load(&session_key);
        for message in &mut messages {
            let ids = message
                .attachments
                .iter()
                .map(|image| image.id.clone())
                .collect::<Vec<_>>();
            if let Ok(images) =
                backend.resolve_images(&session_key, crate::LOCAL_OWNER_USER_ID, &ids)
            {
                message.attachments = images;
            }
        }
        if !messages.is_empty() {
            message_count = messages.len();
            if agent_config.agent.context_compaction_enabled
                && (agent_config
                    .agent
                    .context_compaction_trigger_tokens
                    .is_some_and(|tokens| tokens > 0)
                    || agent.context_window_tokens().is_some())
                && let Some(compaction) = backend.load_compaction(&session_key)
            {
                agent.set_context_compaction(Some(compaction));
            }
            agent.seed_history(&messages);
            resumed = true;
        }
        // Set session name if provided (non-empty) on connect
        if let Some(ref name) = session_name
            && !name.is_empty()
        {
            let _ = backend.set_session_name(&session_key, name);
            effective_name = Some(name.clone());
        }
        // If no name was provided via query param, load the stored name
        if effective_name.is_none() {
            effective_name = backend.get_session_name(&session_key).unwrap_or(None);
        }
    }

    // Send session_start message to client
    let mut session_start = serde_json::json!({
        "type": "session_start",
        "model_routing_supported": true,
        "image_model_support": match image_support { Some(true) => "supported", Some(false) => "unsupported", None => "unknown" },
        "v": MSG_PROTOCOL_VERSION,
        "session_id": session_id,
        "resumed": resumed,
        "message_count": message_count,
        // Lets the client show context pressure against the configured window.
        // Absent/null means the client cannot compute a ratio and hides it.
        "context_window_tokens": agent.context_window_tokens(),
    });
    if let Some(ref name) = effective_name {
        session_start["name"] = serde_json::Value::String(name.clone());
    }
    // Echo the effective persona so the client knows which persona this
    // session is bound to (write-once; resume always reflects the stored value).
    if let Some(ref p) = effective_persona {
        session_start["persona"] = serde_json::Value::String(p.clone());
    }
    // Workspace binding so clients can show where tools operate.
    session_start["cwd"] =
        serde_json::Value::String(session_workspace.cwd.to_string_lossy().into_owned());
    if let Some(ref id) = session_workspace.workspace_id {
        session_start["workspace_id"] = serde_json::Value::String(id.clone());
    }
    if let Some(ref title) = session_workspace.title {
        session_start["workspace_title"] = serde_json::Value::String(title.clone());
    }
    // media v2 capabilities: clients render media by opaque id and stream
    // uploads instead of embedding bytes or server-local paths.
    let media_v2 = state.session_backend.is_some();
    session_start["media_v2"] = serde_json::json!(media_v2);
    session_start["media_upload_stream"] = serde_json::json!(media_v2);
    session_start["media_range"] = serde_json::json!(media_v2);
    session_start["media_video"] = serde_json::json!(media_v2);
    if media_v2 {
        let media = state.config.lock().media.clone();
        session_start["media_max_bytes"] = serde_json::json!({
            "image": media.max_image_bytes,
            "file": media.max_file_bytes,
            "video": media.max_video_bytes,
        });
    }
    let _ = sender
        .send(Message::Text(session_start.to_string().into()))
        .await;
    for request in state.ask_user_manager.pending_for_session(&session_id) {
        if let Ok(mut event) = serde_json::to_value(request) {
            event["kind"] = event["type"].clone();
            event["type"] = serde_json::json!("ask_user_request");
            let _ = sender.send(Message::Text(event.to_string().into())).await;
        }
    }

    // ── Optional connect handshake ──────────────────────────────────
    // The first message may be a `{"type":"connect",...}` frame carrying
    // connection parameters.  If it is, we extract the params, send an
    // ack, and proceed to the normal message loop.  If the first message
    // is a regular `{"type":"message",...}` frame, we fall through and
    // process it immediately (backward-compatible).
    let mut first_msg_fallback: Option<String> = None;

    if let Some(first) = receiver.next().await {
        match first {
            Ok(Message::Text(text)) => {
                if let Ok(cp) = serde_json::from_str::<ConnectParams>(&text) {
                    if cp.msg_type == "connect" {
                        if let Some(client_v) = cp.v {
                            if client_v != MSG_PROTOCOL_VERSION {
                                tracing::warn!(
                                    client_version = client_v,
                                    server_version = MSG_PROTOCOL_VERSION,
                                    "Client protocol version mismatch"
                                );
                            }
                        } else {
                            tracing::debug!(
                                "Client did not send protocol version in connect message"
                            );
                        }
                        debug!(
                            session_id = ?cp.session_id,
                            device_name = ?cp.device_name,
                            capabilities = ?cp.capabilities,
                            "WebSocket connect params received"
                        );
                        // Override session_id if provided in connect params
                        if let Some(sid) = &cp.session_id {
                            agent.set_memory_session_id(Some(sid.clone()));
                        }
                        let ack = serde_json::json!({
                            "type": "connected",
                            "v": MSG_PROTOCOL_VERSION,
                            "message": "Connection established"
                        });
                        let _ = sender.send(Message::Text(ack.to_string().into())).await;
                    } else {
                        // Not a connect message — fall through to normal processing
                        first_msg_fallback = Some(text.to_string());
                    }
                } else {
                    // Not parseable as ConnectParams — fall through
                    first_msg_fallback = Some(text.to_string());
                }
            }
            Ok(Message::Close(_)) | Err(_) => return,
            _ => {}
        }
    }

    // Keep one receiver for both the idle WebSocket loop and active turns.
    // A broadcast receiver is stateful, so a second subscription would retain
    // and replay an event after the active turn returns.
    let broadcast_rx: SharedBroadcastReceiver =
        Arc::new(tokio::sync::Mutex::new(state.event_tx.subscribe()));

    // Process the first message if it was not a connect frame
    if let Some(ref text) = first_msg_fallback {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(text) {
            let msg_type = parsed["type"].as_str().unwrap_or("unknown");
            if msg_type == "message" {
                if let Err(error) = apply_model_selection(&state, &mut agent, &parsed) {
                    let event = serde_json::json!({"type":"error","message":error.to_string(),"code":"INVALID_MODEL_ROUTE"});
                    let _ = sender.send(Message::Text(event.to_string().into())).await;
                    return;
                }
                let user_message = match resolve_image_message(
                    &state,
                    &agent,
                    &session_key,
                    &parsed,
                ) {
                    Ok(message) => message,
                    Err(error) => {
                        let event = serde_json::json!({"type":"error", "code":"INVALID_IMAGE_MESSAGE", "message":error.to_string()});
                        let _ = sender.send(Message::Text(event.to_string().into())).await;
                        return;
                    }
                };
                let content = user_message.content.clone();
                if !content.is_empty()
                    || !user_message.attachments.is_empty()
                    || !user_message.media.is_empty()
                {
                    let debug = parsed["debug"].as_bool().unwrap_or(false);
                    // Inject remote tools into agent before processing
                    {
                        let handle = remote_registry_handle.read().await;
                        if !handle.is_empty() {
                            let remote_tools = std::sync::Arc::new(handle.clone()).build_tools();
                            agent.add_remote_tools(remote_tools, session_id.clone());
                        }
                    }
                    // Persist user message
                    if let Some(ref backend) = state.session_backend {
                        let user_msg = user_message.clone();
                        let _ = backend.append(&session_key, &user_msg);
                    }
                    process_chat_message(
                        &state,
                        &mut agent,
                        &mut sender,
                        &mut receiver,
                        &mut remote_request_rx,
                        pending_remote_calls.clone(),
                        broadcast_rx.clone(),
                        &content,
                        user_message.attachments.clone(),
                        user_message.media.clone(),
                        &session_key,
                        debug,
                        parsed["run_id"].as_str().map(str::to_owned),
                    )
                    .await;
                }
            } else if msg_type == "register_tools" {
                // Allow register_tools as first message (Android integration PoC)
                let tools = parsed["tools"].as_array().cloned().unwrap_or_default();
                let count = tools.len();
                {
                    let mut handle = remote_registry_handle.write().await;
                    for tool_json in tools {
                        if let Ok(spec) = serde_json::from_value::<RemoteToolSpec>(tool_json) {
                            debug!(
                                tool_name = %spec.name,
                                description = %spec.description,
                                "Remote tool registered (first message)"
                            );
                            // Register in shared tool_registry so /api/tools includes it
                            let remote_tool = RemoteTool::new(
                                spec.name.clone(),
                                spec.description.clone(),
                                spec.parameters.clone(),
                                Arc::new(handle.clone()),
                            );
                            state.tool_registry.register_or_replace(
                                Box::new(remote_tool),
                                ToolSource::Remote {
                                    session: session_id.clone(),
                                },
                            );
                            handle.register(spec);
                        }
                    }
                }
                let handle = remote_registry_handle.read().await;
                let ack = serde_json::json!({
                    "type": "tools_registered",
                    "count": count,
                    "registered": handle.len()
                });
                let _ = sender.send(Message::Text(ack.to_string().into())).await;
            } else {
                let err = serde_json::json!({
                    "type": "error",
                    "message": format!(
                        "Unsupported message type \"{msg_type}\". Send {{\"type\":\"message\",\"content\":\"your text\"}}"
                    )
                });
                let _ = sender.send(Message::Text(err.to_string().into())).await;
            }
        } else {
            let err = serde_json::json!({
                "type": "error",
                "message": "Invalid JSON. Send {\"type\":\"message\",\"content\":\"your text\"}"
            });
            let _ = sender.send(Message::Text(err.to_string().into())).await;
        }
    }

    loop {
        tokio::select! {
            // ── Client message ────────────────────────────────────────
            client_msg = receiver.next() => {
                let Some(msg) = client_msg else { break };
                let msg = match msg {
                    Ok(Message::Text(text)) => text,
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => continue,
                };

                // Parse incoming message
                let parsed: serde_json::Value = match serde_json::from_str(&msg) {
                    Ok(v) => v,
                    Err(e) => {
                        let err = serde_json::json!({
                            "type": "error",
                            "message": format!("Invalid JSON: {}", e),
                            "code": "INVALID_JSON"
                        });
                        let _ = sender.send(Message::Text(err.to_string().into())).await;
                        continue;
                    }
                };

                let msg_type = parsed["type"].as_str().unwrap_or("");

                if msg_type == "ask_user_response" {
                    handle_ask_user_response(&parsed, &state, &session_id, &mut sender).await;
                    continue;
                }

                // ── Remote tool protocol (Android integration PoC) ────────────────
                // Handle register_tools: client registers tools it can execute locally
                if msg_type == "register_tools" {
                    let tools = parsed["tools"].as_array().cloned().unwrap_or_default();
                    let count = tools.len();
                    {
                        let mut handle = remote_registry_handle.write().await;
                        for tool_json in tools {
                            if let Ok(spec) = serde_json::from_value::<RemoteToolSpec>(tool_json) {
                                debug!(
                                    tool_name = %spec.name,
                                    description = %spec.description,
                                    "Remote tool registered"
                                );
                                // Register in shared tool_registry so /api/tools includes it
                                let remote_tool = RemoteTool::new(
                                    spec.name.clone(),
                                    spec.description.clone(),
                                    spec.parameters.clone(),
                                    Arc::new(handle.clone()),
                                );
                                state.tool_registry.register_or_replace(
                                    Box::new(remote_tool),
                                    ToolSource::Remote { session: session_id.clone() },
                                );
                                handle.register(spec);
                            } else {
                                tracing::warn!("Failed to parse remote tool spec");
                            }
                        }
                    }
                    let handle = remote_registry_handle.read().await;
                    let ack = serde_json::json!({
                        "type": "tools_registered",
                        "count": count,
                        "registered": handle.len()
                    });
                    let _ = sender.send(Message::Text(ack.to_string().into())).await;
                    continue;
                }

                // Handle tool_result / tool_error: client returns result of a remote tool execution.
                // Reuses the same parse helper used inside process_chat_message.
                if msg_type == "tool_result" || msg_type == "tool_error" {
                    handle_mid_turn_client_message(&msg, &mut sender, &pending_remote_calls).await;
                    continue;
                }

                // Handle get_registered_tools: client queries available remote tools
                if msg_type == "get_registered_tools" {
                    let handle = remote_registry_handle.read().await;
                    let tools: Vec<serde_json::Value> = handle
                        .specs
                        .values()
                        .map(|spec| {
                            serde_json::json!({
                                "name": spec.name,
                                "description": spec.description,
                                "parameters": spec.parameters
                            })
                        })
                        .collect();
                    let response = serde_json::json!({
                        "type": "registered_tools",
                        "tools": tools
                    });
                    let _ = sender.send(Message::Text(response.to_string().into())).await;
                    continue;
                }

                if msg_type == "abort" {
                    let token = state
                        .cancel_tokens
                        .lock()
                        .expect("cancel_tokens lock poisoned")
                        .get(&session_key)
                        .cloned();
                    if let Some(token) = token {
                        token.cancel();
                        if let Some(turn_id) = state.active_turn_ids
                            .lock().expect("active_turn_ids lock poisoned")
                            .get(&session_key).cloned() {
                            state.ask_user_manager.cancel_turn(&session_id, &turn_id);
                        }
                        tracing::info!(session_key, "session abort via WebSocket");
                        let ack = serde_json::json!({ "type": "abort_ack", "status": "aborted" });
                        let _ = sender.send(Message::Text(ack.to_string().into())).await;
                    } else {
                        let ack = serde_json::json!({ "type": "abort_ack", "status": "no_active_response" });
                        let _ = sender.send(Message::Text(ack.to_string().into())).await;
                    }
                    continue;
                }

                if matches!(msg_type, "message" | "regenerate")
                    && let Err(error) = apply_model_selection(&state, &mut agent, &parsed) {
                    let event = serde_json::json!({"type":"error","message":error.to_string(),"code":"INVALID_MODEL_ROUTE"});
                    let _ = sender.send(Message::Text(event.to_string().into())).await;
                    continue;
                }

                if msg_type == "regenerate" {
                    // Remove the last assistant turn + user message from agent history
                    if let Err(error) = agent.validate_image_model(false) {
                        let event = serde_json::json!({"type":"error", "code":"IMAGE_MODEL_UNSUPPORTED", "message":error.to_string()});
                        let _ = sender.send(Message::Text(event.to_string().into())).await;
                        continue;
                    }
                    let attachments = agent.last_user_attachments();
                    let media = agent.last_user_media();
                    let user_content = agent.remove_last_assistant_turn();
                    let Some(content) = user_content else {
                        let err = serde_json::json!({
                            "type": "error",
                            "message": "No user message found to regenerate from",
                            "code": "NO_USER_MESSAGE"
                        });
                        let _ = sender.send(Message::Text(err.to_string().into())).await;
                        continue;
                    };

                    // Remove from session persistence
                    if let Some(ref backend) = state.session_backend {
                        backend.remove_last_assistant_turn(&session_key);
                    }

                    // Pick up plugin reloads / persona admission changes
                    refresh_tools_if_stale(
                        &state,
                        &mut agent,
                        effective_persona.as_deref(),
                        &mut tools_epoch,
                    );

                    // Inject remote tools
                    {
                        let handle = remote_registry_handle.read().await;
                        if !handle.is_empty() {
                            let remote_tools = std::sync::Arc::new(handle.clone()).build_tools();
                            agent.add_remote_tools(remote_tools, session_id.clone());
                        }
                    }

                    // Acquire session lock
                    let _session_guard = match state.session_queue.acquire(&session_key).await {
                        Ok(guard) => guard,
                        Err(e) => {
                            let err = serde_json::json!({
                                "type": "error",
                                "message": e.to_string(),
                                "code": "SESSION_BUSY"
                            });
                            let _ = sender.send(Message::Text(err.to_string().into())).await;
                            continue;
                        }
                    };

                    let mut user_message = clawseed_api::provider::ChatMessage::user(&content);
                    user_message.attachments = attachments;
                    user_message.media = media;

                    process_chat_message(
                        &state,
                        &mut agent,
                        &mut sender,
                        &mut receiver,
                        &mut remote_request_rx,
                        pending_remote_calls.clone(),
                        broadcast_rx.clone(),
                        &content,
                        user_message.attachments.clone(),
                        user_message.media.clone(),
                        &session_key,
                        parsed["debug"].as_bool().unwrap_or(false),
                        None,
                    )
                    .await;
                    continue;
                }

                if msg_type != "message" {
                    let err = serde_json::json!({
                        "type": "error",
                        "message": format!(
                            "Unsupported message type \"{msg_type}\". Send {{\"type\":\"message\",\"content\":\"your text\"}}"
                        ),
                        "code": "UNKNOWN_MESSAGE_TYPE"
                    });
                    let _ = sender.send(Message::Text(err.to_string().into())).await;
                    continue;
                }

                let user_message = match resolve_image_message(&state, &agent, &session_key, &parsed) {
                    Ok(message) => message,
                    Err(error) => {
                        let event = serde_json::json!({"type":"error", "code":"INVALID_IMAGE_MESSAGE", "message":error.to_string()});
                        let _ = sender.send(Message::Text(event.to_string().into())).await;
                        continue;
                    }
                };
                let content = user_message.content.clone();
                let debug = parsed["debug"].as_bool().unwrap_or(false);
                if content.is_empty()
                    && user_message.attachments.is_empty()
                    && user_message.media.is_empty()
                {
                    let err = serde_json::json!({
                        "type": "error",
                        "message": "Message content cannot be empty",
                        "code": "EMPTY_CONTENT"
                    });
                    let _ = sender.send(Message::Text(err.to_string().into())).await;
                    continue;
                }

                // Pick up plugin reloads / persona admission changes
                refresh_tools_if_stale(
                    &state,
                    &mut agent,
                    effective_persona.as_deref(),
                    &mut tools_epoch,
                );

                // Inject remote tools into agent before processing (Phase 2)
                {
                    let handle = remote_registry_handle.read().await;
                    if !handle.is_empty() {
                        let remote_tools = std::sync::Arc::new(handle.clone()).build_tools();
                        agent.add_remote_tools(remote_tools, session_id.clone());
                    }
                }

                // Acquire session lock to serialize concurrent turns
                let _session_guard = match state.session_queue.acquire(&session_key).await {
                    Ok(guard) => guard,
                    Err(e) => {
                        let err = serde_json::json!({
                            "type": "error",
                            "message": e.to_string(),
                            "code": "SESSION_BUSY"
                        });
                        let _ = sender.send(Message::Text(err.to_string().into())).await;
                        continue;
                    }
                };

                // Persist user message
                if let Some(ref backend) = state.session_backend {
                    let user_msg = user_message.clone();
                    let _ = backend.append(&session_key, &user_msg);
                }

                process_chat_message(
                    &state,
                    &mut agent,
                    &mut sender,
                    &mut receiver,
                    &mut remote_request_rx,
                    pending_remote_calls.clone(),
                    broadcast_rx.clone(),
                    &content,
                    user_message.attachments.clone(),
                    user_message.media.clone(),
                    &session_key,
                    debug,
                    parsed["run_id"].as_str().map(str::to_owned),
                )
                .await;
            }

            // ── Broadcast event (cron/heartbeat results) ──────────────
            event = recv_broadcast(&broadcast_rx) => {
                if let Ok(event) = event && event_matches_session(&event, &session_id) {
                    let _ = sender.send(Message::Text(event.to_string().into())).await;
                }
            }
        }
    }

    // ── Cleanup: unregister remote tools from shared registry on disconnect ──
    state
        .tool_registry
        .unregister_by_source(&ToolSource::Remote {
            session: session_id.clone(),
        });
}

// ── Remote tool message helpers ───────────────────────────────────────────────
//
// `parse_mid_turn_message` is pure (no I/O) and can be unit-tested directly.
// `handle_mid_turn_client_message` wraps it with WebSocket I/O and is called
// from both the outer loop (inter-turn stray messages) and `process_chat_message`
// (messages arriving while a turn is running).

/// Parse a `tool_result` or `tool_error` client→server WebSocket message.
///
/// Returns `(call_id, RemoteToolResult, ack_json)` on success, or `None` if the
/// message type is not recognized or the `id` field is absent/empty.
///
/// Differences between the two message types:
/// - **`tool_result`**: `output` ← JSON `output` field; `error` ← optional JSON `error` field.
///   `success` is taken from the JSON `success` field (default `true`).
/// - **`tool_error`**: `success = false`; both `output` and `error` are set to the
///   JSON `error` field so the LLM can read the failure reason as tool output.
fn parse_mid_turn_message(
    parsed: &serde_json::Value,
) -> Option<(String, RemoteToolResult, serde_json::Value)> {
    let msg_type = parsed["type"].as_str()?;
    let call_id = parsed["id"]
        .as_str()
        .filter(|id| !id.is_empty())?
        .to_string();
    let ack = serde_json::json!({ "type": "result_acknowledged", "id": call_id });

    let result = match msg_type {
        "tool_result" => {
            let output = parsed["output"].as_str().unwrap_or("").to_string();
            let success = parsed["success"].as_bool().unwrap_or(true);
            let error = parsed["error"].as_str().map(|e| e.to_string());
            RemoteToolResult {
                success,
                output,
                error,
                presentation: parse_remote_presentation(parsed),
                assets: parse_remote_assets(parsed),
            }
        }
        "tool_error" => {
            let error = parsed["error"]
                .as_str()
                .unwrap_or("Unknown error")
                .to_string();
            RemoteToolResult {
                success: false,
                output: error.clone(),
                error: Some(error),
                presentation: None,
                assets: Vec::new(),
            }
        }
        _ => return None,
    };

    Some((call_id, result, ack))
}

fn parse_remote_presentation(parsed: &serde_json::Value) -> Option<ToolPresentation> {
    let value = parsed.get("presentation")?.clone();
    let presentation = serde_json::from_value::<ToolPresentation>(value).ok()?;
    presentation.validate().ok().map(|_| presentation)
}

fn parse_remote_assets(parsed: &serde_json::Value) -> Vec<RemoteToolAsset> {
    parsed
        .get("assets")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

/// Merge every presentation produced in one turn into a single card set.
///
/// v2 wins when any tool emitted media/file blocks, because those blocks are
/// only valid under the v2 schema. The result is validated again by the backend
/// before it is persisted.
fn merge_turn_presentations(presentations: &[ToolPresentation]) -> ToolPresentation {
    let blocks = presentations
        .iter()
        .flat_map(|presentation| presentation.blocks.clone())
        .collect();
    if presentations.iter().any(ToolPresentation::is_v2) {
        ToolPresentation::new_v2(blocks)
    } else {
        ToolPresentation::new(blocks)
    }
}

/// Process a `tool_result` or `tool_error` message from the WebSocket client.
///
/// Completes the matching pending oneshot channel so `RemoteTool::execute` can
/// return, then sends a `result_acknowledged` ack back to the client.
/// Unknown message types are silently ignored (debug-logged).
async fn handle_mid_turn_client_message(
    msg_text: &str,
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    pending_remote_calls: &tokio::sync::RwLock<PendingRemoteCalls>,
) {
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(msg_text) else {
        return;
    };
    if let Some((call_id, result, ack)) = parse_mid_turn_message(&parsed) {
        debug!(
            call_id = %call_id,
            success = result.success,
            "Remote tool result received"
        );
        if let Some(response_tx) = pending_remote_calls.write().await.remove(&call_id) {
            let _ = response_tx.send(result);
        } else {
            tracing::debug!(call_id = %call_id, "No pending remote call found for id");
        }
        let _ = sender.send(Message::Text(ack.to_string().into())).await;
    } else {
        let msg_type = parsed["type"].as_str().unwrap_or("?");
        tracing::debug!(
            msg_type = %msg_type,
            "Unexpected message received during active agent turn — ignored"
        );
    }
}

async fn recv_broadcast(
    receiver: &SharedBroadcastReceiver,
) -> Result<serde_json::Value, tokio::sync::broadcast::error::RecvError> {
    let mut receiver = receiver.lock().await;
    receiver.recv().await
}

fn event_matches_session(event: &serde_json::Value, session_id: &str) -> bool {
    event["type"].as_str() != Some("ask_user_request")
        || event["session_id"].as_str() == Some(session_id)
}

async fn handle_ask_user_response(
    parsed: &serde_json::Value,
    state: &AppState,
    session_id: &str,
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
) {
    let parsed_response = serde_json::from_value::<clawseed_tools::ask_user::AskUserResponse>(
        serde_json::json!({"status": parsed["status"], "answer": parsed.get("answer")}),
    );
    let result = match (
        parsed["request_id"].as_str(),
        parsed["turn_id"].as_str(),
        parsed["tool_call_id"].as_str(),
        parsed_response,
    ) {
        (Some(request_id), Some(turn_id), Some(tool_call_id), Ok(response)) => state
            .ask_user_manager
            .submit(session_id, request_id, turn_id, tool_call_id, response),
        _ => Err(crate::ask_user::SubmitError::InvalidResponse(
            "missing or invalid response fields".into(),
        )),
    };
    let (status, error) = match result {
        Ok(()) => ("accepted", None),
        Err(crate::ask_user::SubmitError::NotPending) => ("not_pending", None),
        Err(crate::ask_user::SubmitError::IdentityMismatch) => {
            ("rejected", Some("request identity mismatch"))
        }
        Err(crate::ask_user::SubmitError::InvalidResponse(ref error)) => {
            ("rejected", Some(error.as_str()))
        }
    };
    let ack = serde_json::json!({
        "type": "ask_user_ack",
        "request_id": parsed["request_id"],
        "status": status,
        "error": error,
    });
    let _ = sender.send(Message::Text(ack.to_string().into())).await;
}

/// Process a single chat message through the agent and send the response.
///
/// Uses [`Agent::turn_streamed`] so that intermediate text chunks, tool calls,
/// and tool results are forwarded to the WebSocket client in real time.
///
/// `receiver`, `remote_request_rx`, and `pending_remote_calls` are needed to
/// concurrently handle the remote tool bridge: while the agent turn is running,
/// this function drains remote tool requests from `remote_request_rx` (forwarding
/// them to the client) and reads `tool_result`/`tool_error` replies back from
/// `receiver`.  Without this, both channels would be blocked by the outer
/// `select!` loop and every remote tool call would hit its 30-second timeout.
#[allow(clippy::too_many_arguments)]
async fn process_chat_message(
    state: &AppState,
    agent: &mut clawseed_agent::agent::Agent,
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    receiver: &mut futures_util::stream::SplitStream<WebSocket>,
    remote_request_rx: &mut tokio::sync::mpsc::Receiver<RemoteToolRequest>,
    pending_remote_calls: std::sync::Arc<tokio::sync::RwLock<PendingRemoteCalls>>,
    broadcast_rx: SharedBroadcastReceiver,
    content: &str,
    attachments: Vec<clawseed_api::provider::ImageAttachment>,
    media: Vec<clawseed_api::media::MediaRef>,
    session_key: &str,
    debug: bool,
    run_id: Option<String>,
) {
    use clawseed_agent::agent::TurnEvent;

    let provider_label = state
        .config
        .lock()
        .providers
        .fallback
        .clone()
        .unwrap_or_else(|| "unknown".to_string());

    let mut image_history = agent
        .history()
        .iter()
        .filter_map(|message| match message {
            clawseed_api::provider::ConversationMessage::Chat(chat) => Some(chat.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut new_message = clawseed_api::provider::ChatMessage::user(content);
    new_message.attachments = attachments.clone();
    new_message.media = media.clone();
    image_history.push(new_message);
    let (_, omitted_ids) = clawseed_providers::multimodal::budget_image_attachments(&image_history);
    let image_context = serde_json::json!({"type":"image_context", "omitted_ids":omitted_ids});
    let _ = sender
        .send(Message::Text(image_context.to_string().into()))
        .await;

    // Broadcast agent_start event
    let _ = state.event_tx.send(serde_json::json!({
        "type": "agent_start",
        "provider": provider_label,
        "model": state.model,
        "run_id": run_id.as_deref(),
    }));

    // Set session state to running
    let turn_id = uuid::Uuid::new_v4().to_string();
    agent.set_turn_id(Some(turn_id.clone()));
    state
        .active_turn_ids
        .lock()
        .expect("active_turn_ids lock poisoned")
        .insert(session_key.to_string(), turn_id.clone());
    if let Some(ref backend) = state.session_backend {
        let _ = backend.set_session_state(session_key, "running", Some(&turn_id));
    }

    // ── Cancellation token lifecycle ─────────────────────────────
    // Create a token before the turn starts so the abort endpoint
    // can cancel it. Remove it after the turn completes regardless
    // of outcome (normal, error, or cancelled).
    let cancel_token = tokio_util::sync::CancellationToken::new();
    {
        state
            .cancel_tokens
            .lock()
            .expect("cancel_tokens lock poisoned")
            .insert(session_key.to_string(), cancel_token.clone());
    }

    // Channel for streaming turn events from the agent.
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel::<TurnEvent>(64);
    // Run the streamed turn concurrently: the agent produces events
    // while we forward them to the WebSocket below.  We cannot move
    // `agent` into a spawned task (it is `&mut`), so we use a join
    // instead — `turn_streamed` writes to the channel and we drain it
    // from the other branch.
    let content_owned = content.to_string();
    let turn_fut = async {
        agent
            .turn_streamed_with_media(
                &content_owned,
                attachments,
                media,
                event_tx,
                Some(cancel_token.clone()),
                debug,
            )
            .await
    };

    // Drive both futures concurrently: the agent turn produces events
    // and we relay them over WebSocket. Track streamed chunks so we
    // can reconstruct partial content on cancellation.
    //
    // WHY incremental persistence: If the process crashes during streaming,
    // the assistant's response is lost — only the user message survives.
    // We append a placeholder assistant message on the first chunk, then
    // update_last periodically (every 500ms) so partial content survives.
    // The final response overwrites this via update_last on completion.
    let mut accumulated_text = String::new();
    // UI-only event timeline. This is persisted separately from the model
    // transcript so resuming a session can restore thinking/tool activity
    // without sending it back to the provider as chat content.
    let mut turn_timeline: Vec<serde_json::Value> = Vec::new();
    // Presentations are emitted live with each tool result, then consolidated
    // onto the final assistant message for durable history restoration.
    let mut turn_presentations = Vec::new();
    let mut turn_metrics = None;
    let mut partial_saved = false;
    let mut last_partial_save = std::time::Instant::now();
    let partial_save_interval = std::time::Duration::from_millis(500);

    let forward_fut = async {
        loop {
            tokio::select! {
                // ── Agent events ────────────────────────────────────────
                event = event_rx.recv() => {
                    let Some(event) = event else { break };
                    let ws_msg = match event {
                        TurnEvent::Metrics(metrics) => {
                            turn_metrics = Some(metrics);
                            continue;
                        }
                        TurnEvent::Chunk { ref delta } => {
                            accumulated_text.push_str(delta);

                            // Incremental persistence: save partial content so it
                            // survives a crash. First chunk appends, subsequent
                            // chunks update in-place.
                            if last_partial_save.elapsed() >= partial_save_interval {
                                if let Some(ref backend) = state.session_backend {
                                    let partial =
                                        clawseed_api::provider::ChatMessage::assistant(&accumulated_text);
                                    if partial_saved {
                                        let _ = backend.update_last(session_key, &partial);
                                    } else {
                                        let _ = backend.append(session_key, &partial);
                                        partial_saved = true;
                                    }
                                }
                                last_partial_save = std::time::Instant::now();
                            }

                            serde_json::json!({ "type": "chunk", "content": delta })
                        }
                        TurnEvent::Thinking { delta } => {
                            if let Some(last) = turn_timeline.last_mut()
                                && last["kind"] == serde_json::json!("thinking")
                            {
                                if let Some(content) = last["content"].as_str() {
                                    last["content"] = serde_json::json!(format!("{content}{delta}"));
                                }
                            } else {
                                turn_timeline.push(serde_json::json!({
                                    "kind": "thinking",
                                    "content": delta.clone(),
                                }));
                            }
                            serde_json::json!({ "type": "thinking", "content": delta })
                        }
                        TurnEvent::ToolCall { id, name, args } => {
                            turn_timeline.push(serde_json::json!({
                                "kind": "tool_call",
                                "id": id.clone(),
                                "name": name.clone(),
                                "args": args.clone(),
                            }));
                            serde_json::json!({ "type": "tool_call", "id": id, "name": name, "args": args })
                        }
                        TurnEvent::ToolResult { id, name, output, success, presentation } => {
                            turn_timeline.push(serde_json::json!({
                                "kind": "tool_result",
                                "id": id.clone(),
                                "name": name.clone(),
                                "output": output.clone(),
                                "success": success,
                            }));
                            if let Some(ref presentation) = presentation {
                                turn_presentations.push(presentation.clone());
                            }
                            serde_json::json!({
                                "type": "tool_result",
                                "id": id,
                                "name": name,
                                "output": output,
                                "success": success,
                                "presentation": presentation,
                            })
                        }
                        TurnEvent::DebugPrompt { messages_json, estimated_tokens, tools_json, estimated_tool_tokens } => {
                            serde_json::json!({ "type": "debug_prompt", "messages": messages_json, "estimated_tokens": estimated_tokens, "tools": tools_json, "estimated_tool_tokens": estimated_tool_tokens })
                        }
                        TurnEvent::ContextCompactionStarted { before_tokens, source_tokens, total_chunks } => {
                            serde_json::json!({
                                "type": "context_compaction_started",
                                "before_tokens": before_tokens,
                                "source_tokens": source_tokens,
                                "total_chunks": total_chunks,
                            })
                        }
                        TurnEvent::ContextCompactionProgress { completed_chunks, total_chunks, stage } => {
                            serde_json::json!({
                                "type": "context_compaction_progress",
                                "completed_chunks": completed_chunks,
                                "total_chunks": total_chunks,
                                "stage": stage,
                            })
                        }
                        TurnEvent::ContextCompactionCompleted { before_tokens, after_tokens, summary_tokens } => {
                            serde_json::json!({
                                "type": "context_compaction_completed",
                                "before_tokens": before_tokens,
                                "after_tokens": after_tokens,
                                "summary_tokens": summary_tokens,
                            })
                        }
                        TurnEvent::ContextCompactionFailed { before_tokens, message } => {
                            serde_json::json!({
                                "type": "context_compaction_failed",
                                "before_tokens": before_tokens,
                                "message": message,
                            })
                        }
                    };
                    let _ = sender.send(Message::Text(ws_msg.to_string().into())).await;
                }

                // ── Remote tool request (Android bridge) ──────────────
                // RemoteTool.execute() sends requests here while the turn is active.
                // Forward the request to the WebSocket client and store the pending
                // oneshot channel so the result can be routed back when it arrives.
                request = remote_request_rx.recv() => {
                    if let Some(req) = request {
                        let msg = serde_json::json!({
                            "type": "tool_call_request",
                            "id": req.call_id,
                            "name": req.tool_name,
                            "args": req.args,
                        });
                        if sender.send(Message::Text(msg.to_string().into())).await.is_err() {
                            let _ = req.response_tx.send(RemoteToolResult {
                                success: false,
                                output: String::new(),
                                error: Some("WebSocket send failed".into()),
                                presentation: None,
                                assets: Vec::new(),
                            });
                        } else {
                            pending_remote_calls.write().await.insert(req.call_id, req.response_tx);
                        }
                    }
                }

                event = recv_broadcast(&broadcast_rx) => {
                    if let Ok(event) = event && event_matches_session(&event, &session_key[GW_SESSION_PREFIX.len()..]) {
                        let _ = sender.send(Message::Text(event.to_string().into())).await;
                    }
                }

                // ── Incoming client messages during the turn ───────────
                // While the turn is running, the client may send tool_result or
                // tool_error replies for remote tool calls.  Handle them here so
                // the outer select! loop is not needed during the turn.
                ws_msg = receiver.next() => {
                    match ws_msg {
                        Some(Ok(Message::Text(ref text))) => {
                            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(text) {
                                match parsed["type"].as_str() {
                                    Some("ask_user_response") => {
                                        handle_ask_user_response(&parsed, state, &session_key[GW_SESSION_PREFIX.len()..], sender).await;
                                    }
                                    Some("abort") => {
                                        cancel_token.cancel();
                                        state.ask_user_manager.cancel_turn(&session_key[GW_SESSION_PREFIX.len()..], &turn_id);
                                        let ack = serde_json::json!({ "type": "abort_ack", "status": "aborted" });
                                        let _ = sender.send(Message::Text(ack.to_string().into())).await;
                                    }
                                    _ => handle_mid_turn_client_message(text, sender, &pending_remote_calls).await,
                                }
                            }
                        }
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                            cancel_token.cancel();
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }
    };

    let (result, ()) = tokio::join!(turn_fut, forward_fut);
    agent.set_turn_id(None);
    state
        .active_turn_ids
        .lock()
        .expect("active_turn_ids lock poisoned")
        .remove(session_key);

    // ── Remove cancel token (turn finished) ──────────────────────
    {
        state
            .cancel_tokens
            .lock()
            .expect("cancel_tokens lock poisoned")
            .remove(session_key);
    }

    // Check if this turn was cancelled. `turn_streamed` propagates
    // `ToolLoopCancelled` through anyhow, so we detect it here.
    let was_cancelled = match &result {
        Err(e) => e.to_string().contains("ToolLoopCancelled"),
        Ok(_) => false,
    };

    if was_cancelled {
        // Store partial content with interruption marker so the
        // conversation stays coherent for subsequent turns.
        let truncated = if accumulated_text.is_empty() {
            "[interrupted by user]".to_string()
        } else {
            format!("{accumulated_text}\n\n[interrupted by user]")
        };

        // Keep the in-memory chat transcript aligned with the persisted
        // assistant placeholder so compaction source counts stay valid.
        agent.record_interrupted_assistant(&truncated);
        if let Some(ref backend) = state.session_backend {
            let assistant_msg = clawseed_api::provider::ChatMessage::assistant(&truncated);
            if partial_saved {
                let _ = backend.update_last(session_key, &assistant_msg);
            } else {
                let _ = backend.append(session_key, &assistant_msg);
            }
            if let Some(enriched) = agent.current_turn_user_content() {
                let enriched_msg = clawseed_api::provider::ChatMessage::user(&enriched);
                let _ = backend.update_last_user(session_key, &enriched_msg);
            }
            if let Some(compaction) = agent.context_compaction()
                && let Err(error) = backend.save_compaction(session_key, compaction)
            {
                tracing::warn!(%error, "failed to persist context compaction after abort");
            }
        }

        // Inform the client the turn was aborted
        let aborted = serde_json::json!({ "type": "aborted" });
        let _ = sender.send(Message::Text(aborted.to_string().into())).await;

        // Set session state to idle
        if let Some(ref backend) = state.session_backend {
            let _ = backend.set_session_state(session_key, "idle", None);
        }

        // Broadcast agent_end event
        let _ = state.event_tx.send(serde_json::json!({
            "type": "agent_end",
            "provider": provider_label,
            "model": state.model,
        }));

        return;
    }

    match result {
        Ok(response) => {
            // Use accumulated_text (which contains ALL text deltas from ALL
            // iterations of the agent loop) instead of the raw `response`
            // string which only contains the final iteration's text.  Without
            // this, multi-iteration turns (tool-call → tool-result → final
            // text) would lose the text produced before tool calls, leaving
            // only the last iteration's fragment (often just a punctuation
            // mark).
            let final_response = if accumulated_text.is_empty() {
                response
            } else {
                accumulated_text
            };

            // Persist final assistant response. If we saved partial content
            // during streaming, update it in-place; otherwise append fresh.
            if let Some(ref backend) = state.session_backend {
                let assistant_msg = clawseed_api::provider::ChatMessage::assistant(&final_response);
                if partial_saved {
                    let _ = backend.update_last(session_key, &assistant_msg);
                } else {
                    let _ = backend.append(session_key, &assistant_msg);
                }

                if let Some(ref metrics) = turn_metrics
                    && let Err(error) = backend.set_last_assistant_metrics(session_key, metrics)
                {
                    tracing::warn!(%error, "failed to persist response metrics");
                }
                if !turn_presentations.is_empty() {
                    let presentation = merge_turn_presentations(&turn_presentations);
                    if let Err(error) =
                        backend.set_last_assistant_presentation(session_key, &presentation)
                    {
                        tracing::warn!(%error, "failed to persist assistant rich-content presentation");
                    }
                }
                if !turn_timeline.is_empty() {
                    let timeline = serde_json::json!({
                        "version": 1,
                        "events": turn_timeline,
                    });
                    if let Err(error) = backend.set_last_assistant_timeline(session_key, &timeline)
                    {
                        tracing::warn!(%error, "failed to persist assistant thinking/tool timeline");
                    }
                }

                // Update the persisted user message with enriched content
                // (timestamp prefix + memory context). On session resume,
                // seed_history() must see exactly what the LLM saw so
                // prompt cache prefixes remain byte-for-byte identical.
                if let Some(enriched) = agent.current_turn_user_content() {
                    let enriched_msg = clawseed_api::provider::ChatMessage::user(&enriched);
                    let _ = backend.update_last_user(session_key, &enriched_msg);
                }

                if let Some(compaction) = agent.context_compaction()
                    && let Err(error) = backend.save_compaction(session_key, compaction)
                {
                    tracing::warn!(%error, "failed to persist context compaction");
                }
            }

            // ── Auto title generation (first turn only) ────────────
            // When the session still has the default title "新会话", use the
            // provider to generate a proper title from the first Q&A pair.
            // On failure, fall back to the first 15 characters of user message.
            let title_rx = if let Some(ref backend) = state.session_backend {
                let current_name = backend.get_session_name(session_key).ok().flatten();
                let needs_title = current_name.as_deref() == Some("新会话");
                if needs_title {
                    let provider = state.provider.clone();
                    let model = state.model.clone();
                    let user_msg = content.to_string();
                    let assistant_resp = final_response.clone();
                    let backend_clone: Arc<dyn SessionBackend> = Arc::clone(backend);
                    let session_key_owned = session_key.to_string();
                    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
                    tokio::spawn(async move {
                        let prompt = format!(
                            "用户：{}\n助手：{}\n\n根据以上对话内容，生成一个简短的会话标题（20字以内）。\
                             只回复标题本身，不要加引号或其他内容。",
                            user_msg, assistant_resp,
                        );
                        let title = match provider
                            .chat_with_system(
                                Some("你是一个会话标题生成器。"),
                                &prompt,
                                &model,
                                Some(0.3),
                            )
                            .await
                        {
                            Ok(t) if !t.trim().is_empty() => {
                                tracing::info!(title = %t.trim(), "Auto-generated session title");
                                t.trim().to_string()
                            }
                            Ok(t) => {
                                tracing::warn!(raw = %t, "LLM returned empty title, using fallback");
                                let end = user_msg
                                    .char_indices()
                                    .nth(15)
                                    .map_or(user_msg.len(), |(i, _)| i);
                                user_msg[..end].to_string()
                            }
                            Err(e) => {
                                tracing::warn!(error = %e, "LLM title generation failed, using fallback");
                                let end = user_msg
                                    .char_indices()
                                    .nth(15)
                                    .map_or(user_msg.len(), |(i, _)| i);
                                user_msg[..end].to_string()
                            }
                        };
                        let _ = backend_clone.set_session_name(&session_key_owned, &title);
                        let _ = tx.send(title);
                    });
                    Some(rx)
                } else {
                    None
                }
            } else {
                None
            };

            // Send chunk_reset so the client clears any accumulated draft
            // before the authoritative done message.
            let reset = serde_json::json!({ "type": "chunk_reset" });
            let _ = sender.send(Message::Text(reset.to_string().into())).await;

            let done = serde_json::json!({
                "type": "done",
                "full_response": final_response,
                "metrics": turn_metrics,
                "run_id": run_id.as_deref(),
            });
            let _ = sender.send(Message::Text(done.to_string().into())).await;

            // Set session state to idle
            if let Some(ref backend) = state.session_backend {
                let _ = backend.set_session_state(session_key, "idle", None);
            }

            // Broadcast agent_end event
            let _ = state.event_tx.send(serde_json::json!({
                "type": "agent_end",
                "provider": provider_label,
                "model": state.model,
            }));

            // Send title_updated event after everything else is complete.
            if let Some(rx) = title_rx
                && let Ok(title) = rx.await
            {
                let msg = serde_json::json!({
                    "type": "title_updated",
                    "title": title,
                });
                let _ = sender.send(Message::Text(msg.to_string().into())).await;
            }
        }
        Err(e) => {
            // A partial assistant row may already exist from incremental
            // streaming; finalize it in both DB and agent history so the
            // chat transcript stays aligned for compaction restore.
            if partial_saved {
                let interrupted = if accumulated_text.is_empty() {
                    "[interrupted by error]".to_string()
                } else {
                    format!("{accumulated_text}\n\n[interrupted by error]")
                };
                agent.record_interrupted_assistant(&interrupted);
                if let Some(ref backend) = state.session_backend {
                    let assistant_msg =
                        clawseed_api::provider::ChatMessage::assistant(&interrupted);
                    let _ = backend.update_last(session_key, &assistant_msg);
                }
            }
            if let Some(ref backend) = state.session_backend {
                if let Some(enriched) = agent.current_turn_user_content() {
                    let enriched_msg = clawseed_api::provider::ChatMessage::user(&enriched);
                    let _ = backend.update_last_user(session_key, &enriched_msg);
                }
                if let Some(compaction) = agent.context_compaction()
                    && let Err(error) = backend.save_compaction(session_key, compaction)
                {
                    tracing::warn!(%error, "failed to persist context compaction after error");
                }
                let _ = backend.set_session_state(session_key, "error", Some(&turn_id));
            }

            tracing::error!(error = %e, "Agent turn failed");
            let sanitized = clawseed_providers::sanitize_api_error(&e.to_string());
            let error_code = if sanitized.to_lowercase().contains("api key")
                || sanitized.to_lowercase().contains("authentication")
                || sanitized.to_lowercase().contains("unauthorized")
            {
                "AUTH_ERROR"
            } else if sanitized.to_lowercase().contains("provider")
                || sanitized.to_lowercase().contains("model")
            {
                "PROVIDER_ERROR"
            } else {
                "AGENT_ERROR"
            };
            let err = serde_json::json!({
                "type": "error",
                "message": sanitized,
                "code": error_code,
            });
            let _ = sender.send(Message::Text(err.to_string().into())).await;

            // Broadcast error event
            let _ = state.event_tx.send(serde_json::json!({
                "type": "error",
                "component": "ws_chat",
                "message": sanitized,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;

    #[tokio::test]
    async fn shared_broadcast_receiver_consumes_event_once() {
        let (event_tx, _) = tokio::sync::broadcast::channel(8);
        let receiver: SharedBroadcastReceiver =
            Arc::new(tokio::sync::Mutex::new(event_tx.subscribe()));
        let event = serde_json::json!({
            "type": "ask_user_request",
            "request_id": "request-1",
            "session_id": "session-1",
        });

        event_tx.send(event.clone()).unwrap();
        assert_eq!(recv_broadcast(&receiver).await.unwrap(), event);

        // The outer loop must not see the same event again after an active
        // turn has consumed it.
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(20),
                recv_broadcast(&receiver),
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn extract_ws_token_from_authorization_header() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer zc_test123".parse().unwrap());
        assert_eq!(extract_ws_token(&headers, None), Some("zc_test123"));
    }

    #[test]
    fn extract_ws_token_from_subprotocol() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "sec-websocket-protocol",
            "clawseed.v1, bearer.zc_sub456".parse().unwrap(),
        );
        assert_eq!(extract_ws_token(&headers, None), Some("zc_sub456"));
    }

    #[test]
    fn extract_ws_token_from_query_param() {
        let headers = HeaderMap::new();
        assert_eq!(
            extract_ws_token(&headers, Some("zc_query789")),
            Some("zc_query789")
        );
    }

    #[test]
    fn extract_ws_token_precedence_header_over_subprotocol() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer zc_header".parse().unwrap());
        headers.insert("sec-websocket-protocol", "bearer.zc_sub".parse().unwrap());
        assert_eq!(
            extract_ws_token(&headers, Some("zc_query")),
            Some("zc_header")
        );
    }

    #[test]
    fn extract_ws_token_precedence_subprotocol_over_query() {
        let mut headers = HeaderMap::new();
        headers.insert("sec-websocket-protocol", "bearer.zc_sub".parse().unwrap());
        assert_eq!(extract_ws_token(&headers, Some("zc_query")), Some("zc_sub"));
    }

    #[test]
    fn extract_ws_token_returns_none_when_empty() {
        let headers = HeaderMap::new();
        assert_eq!(extract_ws_token(&headers, None), None);
    }

    #[test]
    fn extract_ws_token_skips_empty_header_value() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer ".parse().unwrap());
        assert_eq!(
            extract_ws_token(&headers, Some("zc_fallback")),
            Some("zc_fallback")
        );
    }

    #[test]
    fn extract_ws_token_skips_empty_query_param() {
        let headers = HeaderMap::new();
        assert_eq!(extract_ws_token(&headers, Some("")), None);
    }

    #[test]
    fn extract_ws_token_subprotocol_with_multiple_entries() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "sec-websocket-protocol",
            "clawseed.v1, bearer.zc_tok, other".parse().unwrap(),
        );
        assert_eq!(extract_ws_token(&headers, None), Some("zc_tok"));
    }
}

#[cfg(test)]
mod mid_turn_tests {
    use super::*;

    // ── parse_mid_turn_message ────────────────────────────────────────────────

    #[test]
    fn parse_tool_result_success() {
        let parsed = serde_json::json!({
            "type": "tool_result",
            "id": "call_123",
            "output": "result data",
            "success": true
        });
        let (call_id, result, ack) = parse_mid_turn_message(&parsed).unwrap();
        assert_eq!(call_id, "call_123");
        assert!(result.success);
        assert_eq!(result.output, "result data");
        assert!(result.error.is_none());
        assert_eq!(ack["type"], "result_acknowledged");
        assert_eq!(ack["id"], "call_123");
    }

    #[test]
    fn parse_tool_result_preserves_valid_media_presentation() {
        let parsed = serde_json::json!({
            "type": "tool_result",
            "id": "call_media",
            "output": "image ready",
            "presentation": {
                "version": 1,
                "blocks": [{
                    "type": "image",
                    "media": {
                        "asset_id": "att_0123456789abcdef0123456789abcdef",
                        "mime_type": "image/png"
                    },
                    "alt": "Generated image"
                }]
            }
        });
        let (_call_id, result, _ack) = parse_mid_turn_message(&parsed).unwrap();
        assert_eq!(result.presentation.as_ref().unwrap().blocks.len(), 1);
    }

    #[test]
    fn merging_turn_presentations_keeps_v2_when_any_tool_used_media_blocks() {
        use clawseed_api::tool::{ContentBlock, PresentationMediaItem};
        let v1 = ToolPresentation::new(vec![ContentBlock::Markdown {
            text: "before".into(),
        }]);
        let v2 = ToolPresentation::new_v2(vec![ContentBlock::Media {
            kind: clawseed_api::media::MediaKind::Image,
            status: Some("done".into()),
            job_id: None,
            items: vec![PresentationMediaItem {
                media_id: Some("med_1".into()),
                poster_media_id: Some("med_2".into()),
                ..Default::default()
            }],
            prompt: None,
            revised_prompt: None,
            error: None,
        }]);
        let merged = merge_turn_presentations(&[v1, v2]);
        assert!(merged.is_v2());
        assert_eq!(merged.blocks.len(), 2);
        assert_eq!(merged.media_ids(), vec!["med_1", "med_2"]);
        merged.validate().unwrap();
    }

    #[test]
    fn merging_only_v1_presentations_stays_v1() {
        use clawseed_api::tool::ContentBlock;
        let text = |value: &str| {
            ToolPresentation::new(vec![ContentBlock::Markdown { text: value.into() }])
        };
        let merged = merge_turn_presentations(&[text("a"), text("b")]);
        assert_eq!(merged.version, ToolPresentation::VERSION);
        assert_eq!(merged.blocks.len(), 2);
        assert!(merged.media_ids().is_empty());
        merged.validate().unwrap();
    }

    #[test]
    fn parse_tool_result_collects_remote_media_assets() {
        let parsed = serde_json::json!({
            "type": "tool_result",
            "id": "call_asset",
            "output": "image ready",
            "assets": [{
                "path": "outputs/result.png",
                "media_id": "med_abc123"
            }]
        });
        let (_, result, _) = parse_mid_turn_message(&parsed).unwrap();
        assert_eq!(result.assets.len(), 1);
        assert_eq!(result.assets[0].path, "outputs/result.png");
        assert_eq!(result.assets[0].media_id, "med_abc123");
    }

    #[test]
    fn parse_tool_result_failure_with_error_field() {
        let parsed = serde_json::json!({
            "type": "tool_result",
            "id": "call_456",
            "output": "partial output",
            "success": false,
            "error": "Something went wrong"
        });
        let (_call_id, result, _ack) = parse_mid_turn_message(&parsed).unwrap();
        assert!(!result.success);
        assert_eq!(result.output, "partial output");
        assert_eq!(result.error.as_deref(), Some("Something went wrong"));
    }

    #[test]
    fn parse_tool_result_failure_no_error_field() {
        // success=false without an "error" field — output is NOT duplicated into error
        let parsed = serde_json::json!({
            "type": "tool_result",
            "id": "call_789",
            "output": "failure description",
            "success": false
        });
        let (_call_id, result, _ack) = parse_mid_turn_message(&parsed).unwrap();
        assert!(!result.success);
        assert_eq!(result.output, "failure description");
        assert!(
            result.error.is_none(),
            "error should not be duplicated from output"
        );
    }

    #[test]
    fn parse_tool_error_sets_output_and_error() {
        // tool_error puts the error message into both output (visible to LLM) and error
        let parsed = serde_json::json!({
            "type": "tool_error",
            "id": "call_abc",
            "error": "Permission denied: READ_CONTACTS required"
        });
        let (call_id, result, ack) = parse_mid_turn_message(&parsed).unwrap();
        assert_eq!(call_id, "call_abc");
        assert!(!result.success);
        assert_eq!(result.output, "Permission denied: READ_CONTACTS required");
        assert_eq!(
            result.error.as_deref(),
            Some("Permission denied: READ_CONTACTS required")
        );
        assert_eq!(ack["type"], "result_acknowledged");
    }

    #[test]
    fn parse_tool_error_missing_error_field_uses_default() {
        let parsed = serde_json::json!({ "type": "tool_error", "id": "call_x" });
        let (_call_id, result, _ack) = parse_mid_turn_message(&parsed).unwrap();
        assert!(!result.success);
        assert_eq!(result.output, "Unknown error");
    }

    #[test]
    fn parse_unknown_type_returns_none() {
        let parsed = serde_json::json!({ "type": "register_tools", "id": "x", "tools": [] });
        assert!(parse_mid_turn_message(&parsed).is_none());
    }

    #[test]
    fn parse_missing_id_returns_none() {
        let parsed = serde_json::json!({ "type": "tool_result", "output": "foo", "success": true });
        assert!(parse_mid_turn_message(&parsed).is_none());
    }

    #[test]
    fn parse_empty_id_returns_none() {
        let parsed = serde_json::json!({
            "type": "tool_result",
            "id": "",
            "output": "foo",
            "success": true
        });
        assert!(parse_mid_turn_message(&parsed).is_none());
    }

    #[test]
    fn parse_tool_result_defaults_success_to_true_when_absent() {
        let parsed = serde_json::json!({
            "type": "tool_result",
            "id": "call_d",
            "output": "data"
        });
        let (_call_id, result, _ack) = parse_mid_turn_message(&parsed).unwrap();
        assert!(result.success);
    }

    #[test]
    fn parse_media_ids_accepts_only_opaque_ids() {
        assert!(parse_media_ids(None).unwrap().is_empty());
        assert!(
            parse_media_ids(Some(&serde_json::json!([])))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            parse_media_ids(Some(&serde_json::json!(["med_a", "wm_b"]))).unwrap(),
            vec!["med_a".to_string(), "wm_b".to_string()]
        );
        for bad in [
            serde_json::json!("med_a"),
            serde_json::json!([1]),
            serde_json::json!(["att_a"]),
            serde_json::json!(["../../etc/passwd"]),
            serde_json::json!(["med_a", "med_a"]),
        ] {
            assert!(parse_media_ids(Some(&bad)).is_err(), "{bad}");
        }
        let too_many = serde_json::json!(
            (0..=clawseed_api::media::MAX_MESSAGE_MEDIA)
                .map(|index| format!("med_{index}"))
                .collect::<Vec<_>>()
        );
        assert!(parse_media_ids(Some(&too_many)).is_err());
    }

    fn media_ref(
        id: &str,
        kind: clawseed_api::media::MediaKind,
        offloaded: bool,
    ) -> clawseed_api::media::MediaRef {
        clawseed_api::media::MediaRef {
            media_id: id.to_string(),
            kind,
            mime: "image/png".to_string(),
            bytes: 10,
            width: Some(4),
            height: Some(4),
            duration_ms: None,
            name: format!("{id}.png"),
            sha256: "0".repeat(64),
            offloaded,
        }
    }

    #[test]
    fn vision_media_ids_materialises_only_live_images() {
        use clawseed_api::media::MediaKind;
        let media = vec![
            media_ref("med_img", MediaKind::Image, false),
            media_ref("med_off", MediaKind::Image, true),
            media_ref("med_doc", MediaKind::Document, false),
            media_ref("med_vid", MediaKind::Video, false),
            media_ref("med_aud", MediaKind::Audio, false),
            media_ref("wm_img", MediaKind::Image, false),
        ];
        // A vision model receives live images as pixels, in client order.
        assert_eq!(
            vision_media_ids(&media, &[], true),
            vec!["med_img".to_string(), "wm_img".to_string()]
        );
        // A text-only model keeps metadata instead of failing the turn.
        assert!(vision_media_ids(&media, &[], false).is_empty());
        // An id already carried by the legacy channel is not resolved twice.
        assert_eq!(
            vision_media_ids(&media, &["med_img".to_string()], true),
            vec!["wm_img".to_string()]
        );
        // Repeated ids collapse to one image input.
        let mut doubled = media.clone();
        doubled.push(media_ref("med_img", MediaKind::Image, false));
        assert_eq!(vision_media_ids(&doubled, &[], true).len(), 2);
    }
}

/// Parse the media v2 reference list of a user message.
///
/// Only opaque ids are accepted (`med_*` store objects, `wm_*` workspace
/// snapshots); duplicates and oversized lists are rejected before any lookup.
fn parse_media_ids(value: Option<&serde_json::Value>) -> anyhow::Result<Vec<String>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("media_ids must be an array"))?;
    anyhow::ensure!(
        items.len() <= clawseed_api::media::MAX_MESSAGE_MEDIA,
        "At most {} media items may be attached to a message",
        clawseed_api::media::MAX_MESSAGE_MEDIA
    );
    let mut ids = Vec::with_capacity(items.len());
    for item in items {
        let id = item
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Media ID must be a string"))?;
        anyhow::ensure!(
            id.starts_with("med_") || id.starts_with("wm_"),
            "Unsupported media ID"
        );
        anyhow::ensure!(
            !ids.iter().any(|existing| existing == id),
            "Duplicate media ID"
        );
        ids.push(id.to_string());
    }
    Ok(ids)
}

/// Pick the media v2 refs that must be materialised as image input.
///
/// Only live (non-offloaded) images qualify, a text-only model keeps metadata
/// instead of failing the turn, and an id already carried by the legacy
/// attachment channel is not resolved twice.
fn vision_media_ids(
    media: &[clawseed_api::media::MediaRef],
    legacy_ids: &[String],
    supports_images: bool,
) -> Vec<String> {
    if !supports_images {
        return Vec::new();
    }
    let mut ids: Vec<String> = Vec::new();
    for item in media {
        if !item.kind.is_model_input() || item.offloaded {
            continue;
        }
        if legacy_ids.iter().any(|existing| existing == &item.media_id)
            || ids.iter().any(|existing| existing == &item.media_id)
        {
            continue;
        }
        ids.push(item.media_id.clone());
    }
    ids
}

/// Client IDs are resolved against durable server metadata; supplied paths and
/// metadata never enter the model request.
fn resolve_image_message(
    state: &AppState,
    agent: &clawseed_agent::agent::Agent,
    session_key: &str,
    parsed: &serde_json::Value,
) -> anyhow::Result<clawseed_api::provider::ChatMessage> {
    let mut message =
        clawseed_api::provider::ChatMessage::user(parsed["content"].as_str().unwrap_or(""));
    let mut ids = Vec::new();
    if let Some(attachments) = parsed.get("attachments") {
        let attachments = attachments
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("attachments must be an array"))?;
        anyhow::ensure!(
            attachments.len() <= crate::session_attachments::MAX_MESSAGE_IMAGES,
            "At most 4 images may be attached to a message"
        );
        for attachment in attachments {
            anyhow::ensure!(
                attachment["type"].as_str() == Some("image"),
                "Unsupported attachment type"
            );
            let id = attachment["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Image attachment ID is required"))?;
            anyhow::ensure!(
                !ids.iter().any(|existing| existing == id),
                "Duplicate attachment ID"
            );
            ids.push(id.to_string());
        }
    }
    // Media v2 refs carry metadata for the model and bytes-by-id for clients.
    let media_ids = parse_media_ids(parsed.get("media_ids"))?;
    if !media_ids.is_empty() {
        let backend = state
            .session_backend
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Media references require session persistence"))?;
        for id in &media_ids {
            let media = backend
                .media_metadata(session_key, crate::LOCAL_OWNER_USER_ID, id)
                .map_err(|error| anyhow::anyhow!("{}: {error}", error.code()))?;
            message.media.push(media);
        }
    }
    // Images must reach a vision model as pixels no matter which channel the
    // client used; documents stay text-readable through `media_read`.
    let mut vision_ids = ids.clone();
    vision_ids.extend(vision_media_ids(
        &message.media,
        &ids,
        agent.supports_image_input(),
    ));
    anyhow::ensure!(
        vision_ids.len() <= crate::session_attachments::MAX_MESSAGE_IMAGES,
        "At most 4 images may be attached to a message"
    );
    agent.validate_image_model(!vision_ids.is_empty())?;
    if !vision_ids.is_empty() {
        let backend = state
            .session_backend
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Image attachments require session persistence"))?;
        message.attachments =
            backend.resolve_images(session_key, crate::LOCAL_OWNER_USER_ID, &vision_ids)?;
    }
    // One budget covers legacy attachments and media v2 refs; an id present in
    // both channels is counted once.
    let attached: std::collections::HashSet<&str> = message
        .attachments
        .iter()
        .map(|image| image.id.as_str())
        .collect();
    let total_bytes = message
        .attachments
        .iter()
        .map(|image| image.size_bytes)
        .sum::<u64>()
        + message
            .media
            .iter()
            .filter(|media| !attached.contains(media.media_id.as_str()))
            .map(|media| media.bytes)
            .sum::<u64>();
    let limit = state.config.lock().media.max_message_bytes;
    anyhow::ensure!(
        total_bytes <= limit,
        "MEDIA_TOO_LARGE: message media exceeds {limit} bytes"
    );
    Ok(message)
}
