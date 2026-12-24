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
    ConnectionId, RemoteTool, RemoteToolAsset, RemoteToolHub, RemoteToolRequest, RemoteToolResult,
    RemoteToolSpec,
};
use crate::session_runtime::{ResumeRequest, SessionRuntime, SessionRuntimeInfo};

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

pub(crate) fn apply_model_selection(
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
    /// Last applied session event sequence number for cursor resume.
    pub last_seq: Option<u64>,
    /// Runtime epoch the client's cursor belongs to.
    pub epoch: Option<String>,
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
    let last_seq = params.last_seq;
    let epoch = params.epoch;
    ws.on_upgrade(move |socket| {
        handle_socket(
            socket,
            state,
            session_id,
            session_name,
            persona,
            workspace_id,
            cwd,
            last_seq,
            epoch,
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
pub(crate) fn refresh_tools_if_stale(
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
    agent.update_mcp_tool_filters(agent_config.agent.mcp_tool_filters.clone());
    *seen_epoch = current;
}

#[allow(clippy::too_many_arguments)]
async fn handle_socket(
    socket: WebSocket,
    state: AppState,
    session_id: Option<String>,
    session_name: Option<String>,
    persona: Option<String>,
    workspace_id: Option<String>,
    cwd: Option<String>,
    last_seq: Option<u64>,
    epoch: Option<String>,
) {
    let (mut sender, mut receiver) = socket.split();
    state
        .ask_user_manager
        .bind_runtimes(state.session_runtimes.clone());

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

    let config = state.config.lock().clone();

    // ── Workspace binding (write-once, authoritative on resume) ──────────────
    let roots = clawseed_config::workspace::effective_workspace_roots(&config);
    let session_workspace = {
        let mut registry = state.workspaces.lock();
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
    let stored_persona = state
        .session_backend
        .as_ref()
        .and_then(|b| b.get_session_persona(&session_key).ok().flatten());
    let is_first_binding = stored_persona.is_none();
    let effective_persona = stored_persona
        .or(persona)
        .or_else(|| Some("default".to_string()));
    if is_first_binding
        && let Some(ref backend) = state.session_backend
        && effective_persona.is_some()
    {
        let _ = backend.set_session_persona(&session_key, effective_persona.as_deref());
    }

    let mut resumed = false;
    let mut message_count: usize = 0;
    let mut effective_name: Option<String> = None;

    let existing_runtime = state.session_runtimes.get(&session_key);
    let runtime = if let Some(runtime) = existing_runtime {
        if runtime.is_deleting() {
            let error = serde_json::json!({
                "type": "error",
                "code": "SESSION_DELETING",
                "message": "Session is being deleted"
            });
            let _ = sender.send(Message::Text(error.to_string().into())).await;
            return;
        }
        if let Some(ref backend) = state.session_backend {
            let messages = backend.load(&session_key);
            message_count = messages.len();
            resumed = !messages.is_empty();
        }
        runtime
    } else {
        // ── Build the session's persistent Agent (first connection only) ──────
        let persona_permission_mode =
            clawseed_agent::persona::permission_mode(&config, effective_persona.as_deref());
        let (mut agent_config, shared_memory) = match clawseed_agent::persona::resolve_persona(
            &config,
            effective_persona.as_deref(),
            state.mem.clone(),
        ) {
            Some(ov) => (ov.config, ov.memory.unwrap_or_else(|| state.mem.clone())),
            None => (config.clone(), state.mem.clone()),
        };
        agent_config.autonomy.level = persona_permission_mode;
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
                Ok(agent) => agent,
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
        agent.set_tool_workspace_dir(session_workspace.cwd.clone());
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
        agent.set_plugin_reload_hook(std::sync::Arc::new(PersonaPluginReloadHook {
            state: state.clone(),
            persona: effective_persona
                .clone()
                .unwrap_or_else(|| "default".to_string()),
        }));
        agent.set_approval_gate(std::sync::Arc::new(
            crate::approval::GatewayApprovalGate::new(
                session_key.clone(),
                state.session_runtimes.clone(),
            ),
        ));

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
        }

        let image_support_label = match image_support {
            Some(true) => "supported",
            Some(false) => "unsupported",
            None => "unknown",
        };
        let info = SessionRuntimeInfo {
            session_id: session_id.clone(),
            session_key: session_key.clone(),
            persona: effective_persona.clone(),
            image_support: image_support_label.to_string(),
            context_window_tokens: agent.context_window_tokens(),
            autonomy: agent_config.autonomy.clone(),
        };
        let hub = std::sync::Arc::new(RemoteToolHub::new(state.session_backend.clone()));
        let state_for_spawn = state.clone();
        let info_for_spawn = info.clone();
        let hub_for_spawn = hub.clone();
        state.session_runtimes.get_or_insert(&session_key, move || {
            SessionRuntime::spawn(state_for_spawn, agent, info_for_spawn, hub_for_spawn)
        })
    };

    let effective_persona = runtime.info.persona.clone().or(effective_persona);
    let image_support = runtime.info.image_support.clone();
    let context_window_tokens = runtime.info.context_window_tokens;

    if let Some(ref backend) = state.session_backend {
        if let Some(ref name) = session_name
            && !name.is_empty()
        {
            let _ = backend.set_session_name(&session_key, name);
            effective_name = Some(name.clone());
        }
        if effective_name.is_none() {
            effective_name = backend.get_session_name(&session_key).unwrap_or(None);
        }
    }

    // Send session_start message to client
    let mut session_start = serde_json::json!({
        "type": "session_start",
        "model_routing_supported": true,
        "image_model_support": image_support,
        "v": MSG_PROTOCOL_VERSION,
        "session_id": session_id,
        "epoch": runtime.epoch(),
        "resumed": resumed,
        "message_count": message_count,
        "context_window_tokens": context_window_tokens,
    });
    if let Some(ref name) = effective_name {
        session_start["name"] = serde_json::Value::String(name.clone());
    }
    if let Some(ref p) = effective_persona {
        session_start["persona"] = serde_json::Value::String(p.clone());
    }
    session_start["cwd"] =
        serde_json::Value::String(session_workspace.cwd.to_string_lossy().into_owned());
    if let Some(ref id) = session_workspace.workspace_id {
        session_start["workspace_id"] = serde_json::Value::String(id.clone());
    }
    if let Some(ref title) = session_workspace.title {
        session_start["workspace_title"] = serde_json::Value::String(title.clone());
    }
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

    let connection_id = state.session_runtimes.next_connection_id();
    let queue_capacity = state.config.lock().gateway.subscriber_queue_capacity.max(1);
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel::<String>(queue_capacity);
    let (control_tx, mut control_rx) = tokio::sync::mpsc::channel::<String>(8);
    let resume = last_seq.map(|last_seq| ResumeRequest { last_seq, epoch });
    if !runtime
        .subscribe(connection_id, event_tx, control_tx, resume)
        .await
    {
        let error = serde_json::json!({
            "type": "error",
            "code": "SESSION_DELETING",
            "message": "Session is being deleted"
        });
        let _ = sender.send(Message::Text(error.to_string().into())).await;
        return;
    }
    let (remote_request_tx, mut remote_request_rx) =
        tokio::sync::mpsc::channel::<RemoteToolRequest>(32);
    let mut pending_remote_calls: std::collections::HashMap<
        String,
        tokio::sync::oneshot::Sender<RemoteToolResult>,
    > = std::collections::HashMap::new();
    let broadcast_rx: SharedBroadcastReceiver =
        Arc::new(tokio::sync::Mutex::new(state.event_tx.subscribe()));

    loop {
        tokio::select! {
            event = event_rx.recv() => {
                match event {
                    Some(text) => {
                        if sender.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            control = control_rx.recv() => {
                match control {
                    Some(text) => {
                        let is_resync = serde_json::from_str::<serde_json::Value>(&text)
                            .ok()
                            .and_then(|value| value["type"].as_str().map(str::to_owned))
                            .as_deref()
                            == Some("resync_required");
                        let _ = sender.send(Message::Text(text.into())).await;
                        if is_resync {
                            let _ = sender.send(Message::Close(None)).await;
                            break;
                        }
                    }
                    None => break,
                }
            }
            req = remote_request_rx.recv() => {
                if let Some(req) = req {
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
                        pending_remote_calls.insert(req.call_id, req.response_tx);
                    }
                }
            }
            client_msg = receiver.next() => {
                let Some(msg) = client_msg else { break };
                match msg {
                    Ok(Message::Text(text)) => {
                        if !dispatch_client_message(
                            &state,
                            &runtime,
                            connection_id,
                            &session_id,
                            &remote_request_tx,
                            &mut pending_remote_calls,
                            &mut sender,
                            &text,
                        )
                        .await
                        {
                            break;
                        }
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => continue,
                }
            }
            event = recv_broadcast(&broadcast_rx) => {
                if let Ok(event) = event && event_matches_session(&event, &session_id) {
                    let _ = sender.send(Message::Text(event.to_string().into())).await;
                }
            }
        }
    }

    // ── Cleanup: connection gone; the turn keeps running in the runtime ──
    for (_, response_tx) in pending_remote_calls.drain() {
        let _ = response_tx.send(RemoteToolResult {
            success: false,
            output: String::new(),
            error: Some("client_disconnected".into()),
            presentation: None,
            assets: Vec::new(),
        });
    }
    let orphaned_tools = runtime.hub.unregister_connection(connection_id);
    for name in orphaned_tools {
        let is_remote_for_session = state.tool_registry.get_entry(&name).is_some_and(|entry| {
            matches!(
                entry.source,
                ToolSource::Remote { ref session } if session == &session_id
            )
        });
        if is_remote_for_session {
            state.tool_registry.unregister(&name);
        }
    }
    runtime.remote_tools_removed(connection_id);
    runtime.unsubscribe(connection_id);
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_client_message(
    state: &AppState,
    runtime: &Arc<SessionRuntime>,
    connection_id: ConnectionId,
    session_id: &str,
    remote_request_tx: &tokio::sync::mpsc::Sender<RemoteToolRequest>,
    pending_remote_calls: &mut std::collections::HashMap<
        String,
        tokio::sync::oneshot::Sender<RemoteToolResult>,
    >,
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    text: &str,
) -> bool {
    let parsed: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(e) => {
            send_ws_error(sender, "INVALID_JSON", format!("Invalid JSON: {e}")).await;
            return true;
        }
    };
    let msg_type = parsed["type"].as_str().unwrap_or("");
    match msg_type {
        "tool_result" | "tool_error" => {
            if let Some((call_id, result, ack)) = parse_mid_turn_message(&parsed) {
                debug!(call_id = %call_id, success = result.success, "Remote tool result received");
                if let Some(response_tx) = pending_remote_calls.remove(&call_id) {
                    let _ = response_tx.send(result);
                } else {
                    tracing::debug!(call_id = %call_id, "No pending remote call found for id");
                }
                let _ = sender.send(Message::Text(ack.to_string().into())).await;
            } else {
                tracing::debug!(msg_type = %msg_type, "Unexpected message ignored");
            }
        }
        "ask_user_response" => {
            let reply = runtime.ask_user_response(&parsed).await;
            let ack = serde_json::json!({
                "type": "ask_user_ack",
                "request_id": reply.request_id.or_else(|| parsed["request_id"].as_str().map(str::to_owned)),
                "status": reply.status,
                "error": reply.error,
            });
            let _ = sender.send(Message::Text(ack.to_string().into())).await;
        }
        "approval_response" => {
            let reply = runtime.approval_response(&parsed).await;
            let ack = serde_json::json!({
                "type": "approval_ack",
                "request_id": reply.request_id.or_else(|| parsed["request_id"].as_str().map(str::to_owned)),
                "status": reply.status,
                "error": reply.error,
            });
            let _ = sender.send(Message::Text(ack.to_string().into())).await;
        }
        "approval_policy" => {
            if let Some(enabled) = parsed["auto_approve"].as_bool() {
                runtime.set_approval_auto_approve(enabled);
            } else {
                send_ws_error(
                    sender,
                    "INVALID_APPROVAL_POLICY",
                    "auto_approve must be a boolean",
                )
                .await;
            }
        }
        "abort" => {
            let turn_id = parsed["turn_id"]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned);
            let outcome = runtime.abort(turn_id).await;
            let status = match outcome {
                crate::session_runtime::AbortOutcome::Aborted => "aborted",
                crate::session_runtime::AbortOutcome::NoActiveResponse => "no_active_response",
            };
            let ack = serde_json::json!({ "type": "abort_ack", "status": status });
            let _ = sender.send(Message::Text(ack.to_string().into())).await;
        }
        "register_tools" => {
            if runtime.is_deleting() {
                send_ws_error(sender, "SESSION_DELETING", "Session is being deleted").await;
                return true;
            }
            let tools = parsed["tools"].as_array().cloned().unwrap_or_default();
            let count = tools.len();
            let mut specs = Vec::new();
            for tool_json in tools {
                match serde_json::from_value::<RemoteToolSpec>(tool_json) {
                    Ok(spec) => {
                        debug!(
                            tool_name = %spec.name,
                            description = %spec.description,
                            "Remote tool registered"
                        );
                        let remote_tool = RemoteTool::from_hub(
                            spec.name.clone(),
                            spec.description.clone(),
                            spec.parameters.clone(),
                            runtime.hub.clone(),
                            None,
                        );
                        state.tool_registry.register_or_replace(
                            Box::new(remote_tool),
                            ToolSource::Remote {
                                session: session_id.to_string(),
                            },
                        );
                        specs.push(spec);
                    }
                    Err(_) => tracing::warn!("Failed to parse remote tool spec"),
                }
            }
            runtime
                .hub
                .register_tools(connection_id, specs, remote_request_tx.clone());
            runtime.remote_tools_changed(connection_id);
            let registered = runtime.hub.connection_tools(connection_id).len();
            let ack = serde_json::json!({
                "type": "tools_registered",
                "count": count,
                "registered": registered
            });
            let _ = sender.send(Message::Text(ack.to_string().into())).await;
        }
        "get_registered_tools" => {
            let tools: Vec<serde_json::Value> = runtime
                .hub
                .connection_tools(connection_id)
                .into_iter()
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
            let _ = sender
                .send(Message::Text(response.to_string().into()))
                .await;
        }
        "connect" => {
            if let Ok(cp) = serde_json::from_value::<ConnectParams>(parsed.clone()) {
                if cp.msg_type != "connect" {
                    tracing::debug!(msg_type = %cp.msg_type, "Unexpected connect payload");
                }
                if let Some(client_v) = cp.v
                    && client_v != MSG_PROTOCOL_VERSION
                {
                    tracing::warn!(
                        client_version = client_v,
                        server_version = MSG_PROTOCOL_VERSION,
                        "Client protocol version mismatch"
                    );
                }
                debug!(
                    session_id = ?cp.session_id,
                    device_name = ?cp.device_name,
                    capabilities = ?cp.capabilities,
                    "WebSocket connect params received"
                );
            }
            let ack = serde_json::json!({
                "type": "connected",
                "v": MSG_PROTOCOL_VERSION,
                "message": "Connection established"
            });
            let _ = sender.send(Message::Text(ack.to_string().into())).await;
        }
        "sync" => {
            let resume = ResumeRequest {
                last_seq: parsed["last_seq"].as_u64().unwrap_or(0),
                epoch: parsed["epoch"].as_str().map(str::to_owned),
            };
            runtime.sync(connection_id, resume);
        }
        "message" => {
            let request_id = parsed["request_id"]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned);
            match runtime.send_message(connection_id, parsed).await {
                Ok(ack) => {
                    if request_id.is_some() {
                        let _ = sender
                            .send(Message::Text(ack.to_json().to_string().into()))
                            .await;
                    }
                }
                Err(error) => {
                    if let Some(request_id) = request_id {
                        let ack = serde_json::json!({
                            "type": "message_ack",
                            "request_id": request_id,
                            "item_id": serde_json::Value::Null,
                            "status": "failed",
                            "error": error.message,
                            "code": error.code,
                        });
                        let _ = sender.send(Message::Text(ack.to_string().into())).await;
                    } else {
                        send_ws_error(sender, &error.code, error.message).await;
                    }
                }
            }
        }
        "queue_update" => match runtime.queue_update(parsed).await {
            Ok(()) => {
                let ack = serde_json::json!({ "type": "queue_update_ack", "status": "ok" });
                let _ = sender.send(Message::Text(ack.to_string().into())).await;
            }
            Err(error) => {
                let ack = serde_json::json!({
                    "type": "queue_update_ack",
                    "status": "failed",
                    "code": error.code,
                    "error": error.message,
                });
                let _ = sender.send(Message::Text(ack.to_string().into())).await;
            }
        },
        "regenerate" => {
            if let Err(error) = runtime.regenerate(connection_id, parsed).await {
                send_ws_error(sender, &error.code, error.message).await;
            }
        }
        _ => {
            let err = serde_json::json!({
                "type": "error",
                "message": format!(
                    "Unsupported message type \"{msg_type}\". Send {{\"type\":\"message\",\"content\":\"your text\"}}"
                ),
                "code": "UNKNOWN_MESSAGE_TYPE"
            });
            let _ = sender.send(Message::Text(err.to_string().into())).await;
        }
    }
    true
}

async fn send_ws_error(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    code: &str,
    message: impl Into<String>,
) {
    let event = serde_json::json!({
        "type": "error",
        "code": code,
        "message": message.into(),
    });
    let _ = sender.send(Message::Text(event.to_string().into())).await;
}

/// Parse a `tool_result` or `tool_error` client→server WebSocket message.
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
pub(crate) fn merge_turn_presentations(presentations: &[ToolPresentation]) -> ToolPresentation {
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
pub(crate) fn resolve_image_message(
    state: &AppState,
    agent: &clawseed_agent::agent::Agent,
    session_key: &str,
    parsed: &serde_json::Value,
) -> anyhow::Result<clawseed_api::provider::ChatMessage> {
    let message =
        resolve_image_message_with(state, session_key, parsed, agent.supports_image_input())?;
    agent.validate_image_model(!message.attachments.is_empty())?;
    Ok(message)
}

/// Resolve attachments and media references without requiring exclusive access
/// to the running Agent. Used while a turn is active (queued / steering input),
/// where the Agent is owned by the turn task; `supports_images` is captured from
/// the active model at turn start.
pub(crate) fn resolve_image_message_with(
    state: &AppState,
    session_key: &str,
    parsed: &serde_json::Value,
    supports_images: bool,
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
    vision_ids.extend(vision_media_ids(&message.media, &ids, supports_images));
    anyhow::ensure!(
        vision_ids.len() <= crate::session_attachments::MAX_MESSAGE_IMAGES,
        "At most 4 images may be attached to a message"
    );
    anyhow::ensure!(
        !(!vision_ids.is_empty() && !supports_images),
        "Model does not support image attachments; select a supported vision model"
    );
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
