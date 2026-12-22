//! Axum-based HTTP gateway with proper HTTP/1.1 compliance, body limits, and timeouts.
//!
//! This module replaces the raw TCP implementation with axum for:
//! - Proper HTTP/1.1 parsing and compliance
//! - Content-Length validation (handled by hyper)
//! - Request body size limits (64KB max)
//! - Request timeouts (30s) to prevent slow-loris attacks
//! - Header sanitization (handled by axum/hyper)

#[cfg(feature = "a2a")]
mod a2a_runtime;
#[cfg(feature = "a2a")]
pub mod a2a_server;
#[cfg(feature = "a2a")]
mod a2a_tools;
pub mod api;
pub mod ask_user;
pub mod auth_rate_limit;
pub mod handlers;
pub mod media;
pub mod memory_maintenance;
pub(crate) mod platform;
pub mod ratelimit;
pub mod remote_tool;
mod session_attachments;
pub mod session_backend;
pub mod session_queue;
pub mod session_runtime;
pub mod session_sqlite;
pub mod static_files;
pub mod tls;
pub mod workspace_registry;
pub mod ws;

use crate::handlers::{
    handle_admin_paircode, handle_admin_paircode_new, handle_admin_shutdown, handle_health,
    handle_metrics, handle_pair, handle_pair_code, handle_webhook, hash_webhook_secret,
};
use crate::ratelimit::IDEMPOTENCY_MAX_KEYS_DEFAULT;
use crate::ratelimit::RATE_LIMIT_MAX_KEYS_DEFAULT;
use crate::ratelimit::dirs_data_local;
use crate::ratelimit::normalize_max_keys;
use crate::session_backend::SessionBackend;
use crate::session_sqlite::SqliteSessionBackend;
use anyhow::{Context, Result};
use axum::{
    Router,
    http::StatusCode,
    routing::{delete, get, patch, post, put},
};
use clawseed_agent::cost::CostTracker;
use clawseed_agent::security::SecurityPolicy;
use clawseed_agent::security::pairing::{PairingGuard, is_public_bind};
use clawseed_agent::tools;
use clawseed_agent::tools::CanvasStore;
use clawseed_api::memory_traits::Memory;
use clawseed_api::provider::Provider;
use clawseed_api::user_profile::UserProfileStore;

use clawseed_config::schema::Config;
use parking_lot::Mutex;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::timeout::TimeoutLayer;

/// Minimal event buffer stub (replaces removed `sse::EventBuffer`).
pub struct EventBuffer {
    _capacity: usize,
}
impl EventBuffer {
    pub fn new(cap: usize) -> Self {
        Self { _capacity: cap }
    }
}

/// Minimal node registry stub (replaces removed `nodes::NodeRegistry`).
pub struct NodeRegistry {
    _max: usize,
}
impl NodeRegistry {
    pub fn new(max: usize) -> Self {
        Self { _max: max }
    }
}

/// Maximum request body size (64KB) — prevents memory exhaustion
pub const MAX_BODY_SIZE: usize = 65_536;
/// Default request timeout (30s) — prevents slow-loris attacks.
pub const REQUEST_TIMEOUT_SECS: u64 = 30;
/// Stable principal for the current local, single-user gateway mode.
pub use clawseed_api::knowledge::LOCAL_OWNER_USER_ID;

/// Read gateway request timeout from `CLAWSEED_GATEWAY_TIMEOUT_SECS` env var
/// at runtime, falling back to [`REQUEST_TIMEOUT_SECS`].
///
/// Agentic workloads with tool use (web search, MCP tools, sub-agent
/// delegation) regularly exceed 30 seconds. This allows operators to
/// increase the timeout without recompiling.
pub fn gateway_request_timeout_secs() -> u64 {
    std::env::var("CLAWSEED_GATEWAY_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(REQUEST_TIMEOUT_SECS)
}

/// Resolve the gateway request timeout with config participation:
/// `CLAWSEED_GATEWAY_TIMEOUT_SECS` env override > `[gateway] timeout_secs`
/// config value > [`REQUEST_TIMEOUT_SECS`].
///
/// Unlike [`gateway_request_timeout_secs`], this honors `gateway.timeout_secs`
/// from the config file so the field actually takes effect on the router.
/// The timeout layer is built once at startup; config hot-updates require a
/// gateway restart to change it.
pub fn resolve_gateway_timeout_secs(config: &Config) -> u64 {
    std::env::var("CLAWSEED_GATEWAY_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&secs| secs > 0)
        .unwrap_or_else(|| config.gateway.timeout_secs.max(1))
}

// Re-export from submodules for backward compatibility
pub use ratelimit::GatewayRateLimiter;
pub use ratelimit::IdempotencyStore;

/// Lock-protected shared tool slice. A plugin reload swaps the inner `Arc`
/// wholesale so new connections see the fresh bundle.
pub type SharedTools = Arc<parking_lot::RwLock<Arc<[Arc<dyn clawseed_api::tool::Tool>]>>>;

/// Shared state for all axum handlers
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Mutex<Config>>,
    pub provider: Arc<dyn Provider>,
    pub model: String,
    pub temperature: f64,
    pub mem: Arc<dyn Memory>,
    pub maintenance_lock: Arc<tokio::sync::Mutex<()>>,
    pub user_profile_store: Option<Arc<dyn UserProfileStore>>,
    pub auto_save: bool,
    /// SHA-256 hash of `X-Webhook-Secret` (hex-encoded), never plaintext.
    pub webhook_secret_hash: Option<Arc<str>>,
    pub pairing: Arc<PairingGuard>,
    pub trust_forwarded_headers: bool,
    pub rate_limiter: Arc<GatewayRateLimiter>,
    pub auth_limiter: Arc<auth_rate_limit::AuthRateLimiter>,
    pub idempotency_store: Arc<IdempotencyStore>,
    /// Observability backend for metrics scraping
    pub observer: Arc<dyn clawseed_agent::observability::Observer>,
    /// Registered tool registry (for web dashboard tools page)
    pub tool_registry: Arc<dyn clawseed_api::tool_registry::ToolRegistry>,
    /// Shared built-in and plugin tool instances reused across connections.
    /// RwLock so a plugin reload can swap the bundle for new connections.
    pub shared_builtin_tools: SharedTools,
    /// Source metadata for shared tools, keyed by tool name.
    pub shared_tool_sources: Arc<
        parking_lot::RwLock<
            std::collections::HashMap<String, clawseed_api::tool_registry::ToolSource>,
        >,
    >,
    /// Resident plugin session handles keyed by plugin id (hot reload).
    pub plugin_sessions: Arc<
        parking_lot::RwLock<
            std::collections::HashMap<String, clawseed_tools::plugins::PluginSessionHandle>,
        >,
    >,
    /// Bumped whenever plugin tools or persona admission change, so live
    /// connections refresh their per-agent registries at the next turn.
    pub tools_epoch: Arc<std::sync::atomic::AtomicU64>,
    /// Skill index entries for the /api/skills endpoint (all entries, including excluded)
    pub skill_index: Arc<parking_lot::RwLock<Vec<clawseed_agent::skills::SkillIndexEntry>>>,
    /// Skill names excluded by config (mutable for hot-update)
    pub skills_excluded: Arc<std::sync::Mutex<Vec<String>>>,
    /// Cost tracker (optional, for web dashboard cost page)
    pub cost_tracker: Option<Arc<CostTracker>>,
    /// SSE broadcast channel for real-time events
    pub event_tx: tokio::sync::broadcast::Sender<serde_json::Value>,
    /// Ring buffer of recent events for history replay
    pub event_buffer: Arc<EventBuffer>,
    /// Shutdown signal sender for graceful shutdown
    pub shutdown_tx: tokio::sync::watch::Sender<bool>,
    /// Registry of dynamically connected nodes
    pub node_registry: Arc<NodeRegistry>,
    /// Path prefix for reverse-proxy deployments (empty string = no prefix)
    pub path_prefix: String,
    /// Filesystem path to `web/dist/` for serving the dashboard (None = API-only)
    pub web_dist_dir: Option<std::path::PathBuf>,
    /// Session backend for persisting gateway WS chat sessions
    pub session_backend: Option<Arc<dyn SessionBackend>>,
    /// Per-session actor queue for serializing concurrent turns
    pub session_queue: Arc<session_queue::SessionActorQueue>,
    /// Shared canvas store for Live Canvas (A2UI) system
    pub canvas_store: CanvasStore,
    /// Per-session actor runtimes; authority for running state, active turn,
    /// abort/delete and remote-tool routing.
    pub session_runtimes: Arc<session_runtime::SessionRuntimeRegistry>,
    /// In-process structured interaction broker shared by all WebSocket sessions.
    pub ask_user_manager: Arc<ask_user::AskUserManager>,
    /// Registered workspaces (anchor + user project directories).
    pub workspaces: Arc<parking_lot::Mutex<workspace_registry::WorkspaceRegistry>>,
}

/// One-time migration to persona-only admission.
///
/// Persona resolution replaces `agent.allowed_tools`, `agent.denied_tools` and
/// `skills.excluded` wholesale, so the global lists were already inert for
/// persona sessions while the settings UI still presented them as effective.
/// Admission now lives only on personas; this clears the stranded global lists
/// once and retires the global plugin gate so installed plugins always load.
fn migrate_persona_only_gating(config: &mut Config) {
    let marker = config
        .workspace_dir
        .join(".clawseed")
        .join("migrations")
        .join("persona-only-gating-v1");
    if marker.exists() {
        return;
    }
    let mut changed = false;
    if !config.agent.denied_tools.is_empty() {
        config.agent.denied_tools.clear();
        changed = true;
    }
    if !config.skills.excluded.is_empty() {
        config.skills.excluded.clear();
        changed = true;
    }
    if !config.plugins.allowed.is_empty() || !config.plugins.denied.is_empty() {
        config.plugins.allowed.clear();
        config.plugins.denied.clear();
        changed = true;
    }
    if !config.plugins.enabled {
        config.plugins.enabled = true;
        changed = true;
    }
    if changed {
        if let Err(e) = config.save() {
            // Leave the marker unwritten so the next start retries.
            tracing::warn!(error = %e, "Cannot persist persona-only gating migration");
            return;
        }
        tracing::info!(
            "Cleared global tool/skill/plugin admission lists; personas are authoritative"
        );
    }
    if let Some(parent) = marker.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = std::fs::write(&marker, "1\n") {
        tracing::warn!(error = %e, "Cannot write persona-only gating migration marker");
    }
}

/// Run the HTTP gateway using axum with proper HTTP/1.1 compliance.
#[allow(clippy::too_many_lines)]
pub async fn run_gateway(
    host: &str,
    port: u16,
    config: Config,
    external_event_tx: Option<tokio::sync::broadcast::Sender<serde_json::Value>>,
) -> Result<()> {
    // ── Workspace normalization ─────────────────────────────────────
    // Resolve before any consumer reads `config.workspace_dir` so memory,
    // profile and session data never land in the process current directory
    // when the field is unset (mirrors `load_or_init_config`).
    let mut config = config;
    config.workspace_dir = clawseed_config::resolve_workspace_dir(&config);
    // Guarantee the anchor exists so workspace binding and the registry work
    // even when the session backend is unavailable (degraded startup).
    if let Err(e) = std::fs::create_dir_all(&config.workspace_dir) {
        tracing::warn!(error = %e, dir = %config.workspace_dir.display(), "Cannot create workspace dir");
    }
    migrate_persona_only_gating(&mut config);

    // ── Security: public bind requires authentication or explicit opt-in ──
    if is_public_bind(host) && config.tunnel.provider == "none" {
        if config.gateway.require_pairing {
            tracing::info!("Binding to {host} with pairing required — clients must authenticate.");
        } else if config.gateway.allow_public_bind {
            tracing::warn!(
                "Binding to {host} with allow_public_bind = true but pairing is disabled — \
                 the gateway is reachable from all network interfaces without authentication.\n\
                 Set [gateway] require_pairing = true or front it with an authenticated proxy.\n\
                 Docker/VM: if you are running inside a container or VM, this may be expected."
            );
        } else {
            anyhow::bail!(
                "refusing to bind public address {host}: the gateway would be exposed to all \
                 network interfaces without authentication.\n\
                 Options:\n\
                 - bind loopback instead: --host 127.0.0.1 (default)\n\
                 - require authentication: set [gateway] require_pairing = true\n\
                 - explicit opt-in (Docker/VM/authenticated reverse proxy): \
                 set [gateway] allow_public_bind = true\n\
                 - or configure a tunnel ([tunnel] provider)"
            );
        }
    }
    let config_state = Arc::new(Mutex::new(config.clone()));

    // ── Hooks ──────────────────────────────────────────────────────
    let hooks: Option<std::sync::Arc<clawseed_agent::hooks::HookRunner>> = if config.hooks.enabled {
        Some(std::sync::Arc::new(clawseed_agent::hooks::HookRunner::new()))
    } else {
        None
    };

    let addr: SocketAddr = format!("{host}:{port}")
        .parse()
        .with_context(|| format!("invalid gateway listen address {host}:{port}"))?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind gateway listener on {addr}"))?;
    let actual_port = listener
        .local_addr()
        .context("failed to read gateway listener address")?
        .port();
    let display_addr = format!("{host}:{actual_port}");

    let fallback = config.providers.fallback_provider();
    let provider: Arc<dyn Provider> = Arc::from(
        clawseed_providers::create_resilient_provider_with_options(
            config.providers.fallback.as_deref().unwrap_or("openrouter"),
            fallback.and_then(|e| e.api_key.as_deref()),
            fallback.and_then(|e| e.base_url.as_deref()),
            &config.reliability,
            &clawseed_providers::provider_runtime_options_from_config(&config),
        )
        .context("failed to initialize gateway provider")?,
    );
    let model = fallback
        .and_then(|e| e.model.clone())
        .unwrap_or_else(|| "anthropic/claude-sonnet-4".into());
    let temperature = fallback.and_then(|e| e.temperature).unwrap_or(0.7);
    let mem: Arc<dyn Memory> = clawseed_memory::create_memory_with_storage_and_routes(
        &config.memory,
        &config.providers,
        Some(&config.storage),
        &config.workspace_dir,
        fallback.and_then(|e| e.api_key.as_deref()),
    )
    .await
    .context("failed to initialize gateway memory")?;
    let user_profile_store: Option<Arc<dyn UserProfileStore>> = if config.user_model.enabled {
        match clawseed_memory::user_profile::SqliteUserProfileStore::with_governance(
            &config.workspace_dir,
            config.user_model.max_active_items_per_category,
            config.user_model.min_observations_for_implicit_fact,
            config.user_model.undo_retention_hours,
        ) {
            Ok(store) => Some(Arc::new(store)),
            Err(error) => {
                tracing::warn!(%error, "User modeling disabled: profile store initialization failed");
                None
            }
        }
    } else {
        None
    };
    let runtime: Box<dyn std::any::Any> = Box::new(());
    let security = Arc::new(SecurityPolicy::from_config(
        &config.autonomy,
        &config.workspace_dir,
    ));

    // Shared event bus is created before built-in tools so long-running tools can
    // publish completion independently of the chat turn that started them.
    let event_tx = external_event_tx.unwrap_or_else(|| {
        let (tx, _rx) = tokio::sync::broadcast::channel::<serde_json::Value>(256);
        tx
    });
    let background_event_tx = event_tx.clone();
    let background_event_sink: clawseed_tools::background::BackgroundEventSink =
        Arc::new(move |event| {
            let mut value = serde_json::to_value(event).unwrap_or_else(|_| serde_json::json!({}));
            if let Some(object) = value.as_object_mut() {
                object.insert("type".into(), serde_json::json!("background_job"));
            }
            let _ = background_event_tx.send(value);
        });
    let ask_user_manager = Arc::new(ask_user::AskUserManager::new(event_tx.clone()));
    let session_runtimes = Arc::new(session_runtime::SessionRuntimeRegistry::new());
    ask_user_manager.bind_runtimes(session_runtimes.clone());

    let (composio_key, composio_entity_id) = if config.composio.enabled {
        (
            config.composio.api_key.as_deref(),
            Some(config.composio.entity_id.as_str()),
        )
    } else {
        (None, None)
    };

    let canvas_store = tools::CanvasStore::new();

    let (
        mut tools_registry_raw,
        delegate_handle_gw,
        _reaction_handle_gw,
        _channel_map_handle,
        _ask_user_handle_gw,
        _escalate_handle_gw,
    ) = tools::all_tools_with_runtime(
        Arc::new(config.clone()),
        &security,
        runtime,
        Arc::clone(&mem),
        composio_key,
        composio_entity_id,
        &config,
        &config,
        &config,
        &config.workspace_dir,
        &config,
        config
            .providers
            .fallback_provider()
            .and_then(|e| e.api_key.as_deref()),
        &config,
        Some(canvas_store.clone()),
        Some(background_event_sink),
        Some(ask_user_manager.clone()),
    );

    // ── Wire MCP tools into the gateway tool registry (non-fatal) ───
    // Without this, the `/api/tools` endpoint misses MCP tools.
    if config.mcp.enabled && !config.mcp.servers.is_empty() {
        tracing::info!(
            "Gateway: initializing MCP client — {} server(s) configured",
            config.mcp.servers.len()
        );
        match tools::McpRegistry::connect_all(&config.mcp.servers).await {
            Ok(registry) => {
                let registry = std::sync::Arc::new(registry);
                if config.mcp.deferred_loading {
                    let deferred_set =
                        tools::DeferredMcpToolSet::from_registry(std::sync::Arc::clone(&registry))
                            .await;
                    tracing::info!(
                        "Gateway MCP deferred: {} tool stub(s) from {} server(s)",
                        deferred_set.len(),
                        registry.server_count()
                    );
                    let activated =
                        std::sync::Arc::new(std::sync::Mutex::new(tools::ActivatedToolSet::new()));
                    tools_registry_raw.push(Box::new(tools::ToolSearchTool::new(
                        deferred_set,
                        activated,
                    )));
                } else {
                    let names = registry.tool_names();
                    let mut registered = 0usize;
                    for name in names {
                        if let Some(def) = registry.get_tool_def(&name).await {
                            let wrapper: std::sync::Arc<dyn tools::DynTool> =
                                std::sync::Arc::new(tools::McpToolWrapper::new(
                                    name,
                                    def,
                                    std::sync::Arc::clone(&registry),
                                ));
                            if let Some(ref handle) = delegate_handle_gw {
                                handle.write().push(std::sync::Arc::clone(&wrapper));
                            }
                            tools_registry_raw.push(Box::new(tools::ArcToolRef(wrapper)));
                            registered += 1;
                        }
                    }
                    tracing::info!(
                        "Gateway MCP: {} tool(s) registered from {} server(s)",
                        registered,
                        registry.server_count()
                    );
                }
            }
            Err(e) => {
                tracing::error!("Gateway MCP registry failed to initialize: {e:#}");
            }
        }
    }

    // Build the shared tool registry from all sources
    #[cfg(feature = "a2a")]
    let dynamic_a2a_tools = {
        crate::a2a_tools::strip_a2a_tools(&mut tools_registry_raw);
        crate::a2a_tools::build_a2a_tools(&config.a2a)
    };
    #[cfg(not(feature = "a2a"))]
    let dynamic_a2a_tools: Vec<Arc<dyn clawseed_api::tool::Tool>> = Vec::new();
    let builtin_tools: Arc<[Arc<dyn clawseed_api::tool::Tool>]> = tools_registry_raw
        .into_iter()
        .map(|t| Arc::from(t) as Arc<dyn clawseed_api::tool::Tool>)
        .collect();
    // ── Session persistence for WS chat ─────────────────────
    let sqlite_backend = if config.gateway.session_persistence {
        match SqliteSessionBackend::new(&config.workspace_dir) {
            Ok(b) => {
                let b = b.with_media_config(&config.workspace_dir, config.media.clone());
                tracing::info!("Gateway session persistence enabled (SQLite)");
                if config.gateway.session_ttl_hours > 0
                    && let Ok(cleaned) = b.cleanup_stale(config.gateway.session_ttl_hours)
                    && cleaned > 0
                {
                    tracing::info!("Cleaned up {cleaned} stale gateway sessions");
                }
                Some(Arc::new(b))
            }
            Err(e) => {
                tracing::warn!("Session persistence disabled: {e}");
                None
            }
        }
    } else {
        None
    };

    let session_backend = sqlite_backend.map(|backend| backend as Arc<dyn SessionBackend>);
    if let Some(ref backend) = session_backend {
        match backend.recover_interrupted_sessions() {
            Ok(count) if count > 0 => {
                tracing::info!(count, "Recovered sessions interrupted by restart");
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(%error, "Failed to recover interrupted sessions");
            }
        }
    }

    // ── Workspace registry (anchor + registered project directories) ──
    let workspaces = {
        let registry_path = config.workspace_dir.join("gateway").join("workspaces.json");
        let mut registry = match workspace_registry::WorkspaceRegistry::load_or_init(
            &config.workspace_dir,
            registry_path,
        ) {
            Ok(reg) => reg,
            Err(e) => {
                tracing::warn!("Workspace registry unavailable ({e}); using in-memory default");
                let mut reg = workspace_registry::WorkspaceRegistry::ephemeral();
                let _ = reg.set_anchor(&config.workspace_dir);
                reg
            }
        };
        // Auto-generate workspaces for existing personas (idempotent; covers
        // upgrades and restored configs). Failures heal lazily at bind time.
        let roots = clawseed_config::workspace::effective_workspace_roots(&config);
        for name in config.agents.keys() {
            if let Err(e) = registry.ensure_persona_workspace(name, &roots) {
                tracing::warn!(persona = %name, error = %e, "persona workspace ensure failed at startup");
            }
        }
        Arc::new(parking_lot::Mutex::new(registry))
    };

    let plugin_registrations = {
        let (_, _, plugin_mounts) = clawseed_config::workspace::filesystem_policy(&config);
        clawseed_tools::plugins::load_plugin_tools_with_mounts(
            &config.workspace_dir,
            &config.plugins,
            &plugin_mounts,
        )
        .await
    };
    let mut plugin_sessions = std::collections::HashMap::new();
    let mut plugin_tools: Vec<(
        Arc<dyn clawseed_api::tool::Tool>,
        clawseed_api::tool_registry::ToolSource,
    )> = Vec::new();
    for registration in plugin_registrations {
        if let clawseed_api::tool_registry::ToolSource::Plugin { plugin_id } = &registration.source
        {
            plugin_sessions
                .entry(plugin_id.clone())
                .or_insert_with(|| registration.session.clone());
        }
        plugin_tools.push((Arc::from(registration.tool), registration.source));
    }
    let mut registered_plugin_tools = Vec::new();
    let shared_tool_registry: Arc<dyn clawseed_api::tool_registry::ToolRegistry> = {
        let reg = clawseed_agent::tool_registry::DefaultToolRegistry::with_filters(
            config.agent.allowed_tools.clone(),
            config.agent.denied_tools.clone(),
            config.agent.mcp_tool_filters.clone(),
        );
        reg.register_all_arc(
            builtin_tools.to_vec(),
            clawseed_api::tool_registry::ToolSource::BuiltIn,
        );
        for tool in &dynamic_a2a_tools {
            if !reg.register_arc(
                Arc::clone(tool),
                clawseed_api::tool_registry::ToolSource::A2a,
            ) {
                tracing::warn!(
                    tool = tool.name(),
                    "Gateway A2A tool name conflicts with an existing tool"
                );
            }
        }
        for (tool, source) in &plugin_tools {
            if reg.register_arc(Arc::clone(tool), source.clone()) {
                registered_plugin_tools.push((Arc::clone(tool), source.clone()));
            } else {
                tracing::warn!(
                    source = ?source,
                    "Gateway plugin tool name conflicts with an existing tool"
                );
            }
        }
        Arc::new(reg)
    };
    let mut agent_tools = builtin_tools.to_vec();
    let mut shared_tool_sources = registered_plugin_tools
        .iter()
        .map(|(tool, source)| (tool.name().to_string(), source.clone()))
        .collect::<std::collections::HashMap<_, _>>();
    for tool in &dynamic_a2a_tools {
        shared_tool_sources.insert(
            tool.name().to_string(),
            clawseed_api::tool_registry::ToolSource::A2a,
        );
        agent_tools.push(Arc::clone(tool));
    }
    agent_tools.extend(registered_plugin_tools.into_iter().map(|(tool, _)| tool));
    let shared_builtin_tools: Arc<[Arc<dyn clawseed_api::tool::Tool>]> = agent_tools.into();
    let shared_builtin_tools = Arc::new(parking_lot::RwLock::new(shared_builtin_tools));
    let shared_tool_sources = Arc::new(parking_lot::RwLock::new(shared_tool_sources));
    let plugin_sessions = Arc::new(parking_lot::RwLock::new(plugin_sessions));

    // Cost tracker — process-global singleton so channels share the same instance
    let cost_tracker = Some(CostTracker::get_or_init_global(
        config.cost.clone(),
        &config.workspace_dir,
    ));

    let event_buffer = Arc::new(EventBuffer::new(500));
    // Extract webhook secret for authentication
    let webhook_secret_hash: Option<Arc<str>> =
        config.channels.webhook.as_ref().and_then(|webhook| {
            webhook.secret.as_ref().and_then(|raw_secret| {
                let trimmed_secret = raw_secret.trim();
                (!trimmed_secret.is_empty())
                    .then(|| Arc::<str>::from(hash_webhook_secret(trimmed_secret)))
            })
        });

    // ── Pairing guard ──────────────────────────────────────
    let pairing = Arc::new(PairingGuard::new(
        config.gateway.require_pairing,
        &config.gateway.paired_tokens,
    ));
    let rate_limit_max_keys = normalize_max_keys(
        config.gateway.rate_limit_max_keys,
        RATE_LIMIT_MAX_KEYS_DEFAULT,
    );
    let rate_limiter = Arc::new(GatewayRateLimiter::new(
        config.gateway.pair_rate_limit_per_minute,
        config.gateway.webhook_rate_limit_per_minute,
        rate_limit_max_keys,
    ));
    let idempotency_max_keys = normalize_max_keys(
        config.gateway.idempotency_max_keys,
        IDEMPOTENCY_MAX_KEYS_DEFAULT,
    );
    let idempotency_store = Arc::new(IdempotencyStore::new(
        Duration::from_secs(config.gateway.idempotency_ttl_secs.max(1)),
        idempotency_max_keys,
    ));

    // Resolve optional path prefix for reverse-proxy deployments.
    let path_prefix: Option<&str> = config
        .gateway
        .path_prefix
        .as_deref()
        .filter(|p| !p.is_empty());

    // ── Tunnel ────────────────────────────────────────────────
    let tunnel_url: Option<String> = None;

    // Resolve web_dist_dir: explicit config → auto-detect common locations
    let web_dist_dir: Option<std::path::PathBuf> = config
        .gateway
        .web_dist_dir
        .as_ref()
        .map(std::path::PathBuf::from)
        .or_else(|| {
            // Auto-detect: check common locations relative to the binary and CWD
            let mut candidates = vec![
                // Relative to CWD (development: running from repo root)
                std::path::PathBuf::from("web/dist"),
                // Relative to binary (installed alongside binary)
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|d| d.join("web/dist")))
                    .unwrap_or_default(),
                // Docker / packaged layout
                std::path::PathBuf::from("/clawseed-data/web/dist"),
                // AUR / system package
                std::path::PathBuf::from("/usr/share/clawseed/web/dist"),
            ];
            // XDG data home (prebuilt binary installer)
            if let Some(data_dir) = dirs_data_local() {
                candidates.push(data_dir.join("clawseed/web/dist"));
            }
            candidates
                .into_iter()
                .find(|p| !p.as_os_str().is_empty() && p.join("index.html").is_file())
        });

    if let Some(ref dir) = web_dist_dir {
        tracing::info!("Web dashboard: serving from {}", dir.display());
    } else {
        tracing::info!(
            "Web dashboard: not available (set gateway.web_dist_dir or CLAWSEED_WEB_DIST_DIR)"
        );
    }

    let pfx = path_prefix.unwrap_or("");
    println!("ClawSeed Gateway listening on http://{display_addr}{pfx}");
    if let Some(ref url) = tunnel_url {
        println!("  Public URL: {url}");
    }
    println!("  Web Dashboard: http://{display_addr}{pfx}/");
    if let Some(code) = pairing.pairing_code() {
        println!();
        println!("  PAIRING REQUIRED — use this one-time code:");
        println!("     +--------------+");
        println!("     |  {code}  |");
        println!("     +--------------+");
        println!("     Send: POST {pfx}/pair with header X-Pairing-Code: {code}");
    } else if pairing.require_pairing() {
        println!("  Pairing: ACTIVE (bearer token required)");
        println!("     To pair a new device: clawseed gateway get-paircode --new");
        println!();
    } else {
        println!("  Pairing: DISABLED (all requests accepted)");
        println!();
    }
    println!("  POST {pfx}/pair      — pair a new client (X-Pairing-Code header)");
    println!("  POST {pfx}/webhook   — {{\"message\": \"your prompt\"}}");
    println!("  GET  {pfx}/api/*     — REST API (bearer token required)");
    println!("  GET  {pfx}/ws/chat   — WebSocket agent chat");
    if config.nodes.enabled {
        println!("  GET  {pfx}/ws/nodes  — WebSocket node discovery");
    }
    println!("  GET  {pfx}/health    — health check");
    println!("  GET  {pfx}/metrics   — Prometheus metrics");
    println!("  Press Ctrl+C to stop.\n");

    // Gateway is ready.

    // Fire gateway start hook
    if let Some(ref hooks) = hooks {
        hooks.fire_gateway_start(host, actual_port).await;
    }

    // Observer backend: Prometheus text exposition when the feature is
    // enabled (served at /metrics), Noop otherwise. Per-connection agents
    // receive this observer and record tool-call events into it.
    let broadcast_observer: Arc<dyn clawseed_agent::observability::Observer> = {
        #[cfg(feature = "observability-prometheus")]
        {
            Arc::new(clawseed_agent::observability::PrometheusObserver::new())
        }
        #[cfg(not(feature = "observability-prometheus"))]
        {
            Arc::new(clawseed_agent::observability::NoopObserver)
        }
    };

    // Load skill index for the /api/skills endpoint (all entries, before exclusion filter)
    type SkillIndex = Arc<parking_lot::RwLock<Vec<clawseed_agent::skills::SkillIndexEntry>>>;
    type SkillExcluded = Arc<std::sync::Mutex<Vec<String>>>;

    let (skill_index, skills_excluded): (SkillIndex, SkillExcluded) = {
        // Seed built-in skills before loading the index
        clawseed_agent::skills::builtin::ensure_builtin_skills(&config.workspace_dir);

        let extra_roots: Vec<String> = config.skills.extra_roots.clone();
        let excluded = config.skills.excluded.clone();
        if config.skills.enabled {
            (
                Arc::new(parking_lot::RwLock::new(
                    clawseed_agent::skills::load_skill_index_with_roots(
                        &config.workspace_dir,
                        &extra_roots,
                    )
                    .into_iter()
                    .collect(),
                )),
                Arc::new(std::sync::Mutex::new(excluded)),
            )
        } else {
            (
                Arc::new(parking_lot::RwLock::new(Vec::new())),
                Arc::new(std::sync::Mutex::new(excluded)),
            )
        }
    };

    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);

    let node_registry = Arc::new(NodeRegistry::new(config.nodes.max_nodes));

    let state = AppState {
        config: config_state,
        provider,
        model,
        temperature,
        mem,
        user_profile_store,
        auto_save: config.memory.auto_save,
        webhook_secret_hash,
        pairing,
        trust_forwarded_headers: config.gateway.trust_forwarded_headers,
        rate_limiter,
        auth_limiter: Arc::new(auth_rate_limit::AuthRateLimiter::new()),
        idempotency_store,
        observer: broadcast_observer,
        tool_registry: shared_tool_registry,
        shared_builtin_tools,
        shared_tool_sources,
        plugin_sessions,
        tools_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        skill_index,
        skills_excluded,
        cost_tracker,
        event_tx,
        event_buffer,
        maintenance_lock: Default::default(),
        shutdown_tx,
        node_registry,
        session_backend,
        session_queue: Arc::new(session_queue::SessionActorQueue::new(8, 30, 600)),
        path_prefix: path_prefix.unwrap_or("").to_string(),
        web_dist_dir,
        canvas_store,
        session_runtimes,
        ask_user_manager,
        workspaces,
    };

    #[cfg(feature = "a2a")]
    match a2a_runtime::A2aTaskRuntime::ensure(&state) {
        Ok(runtime) => {
            if let Ok(deleted) = runtime.prune_tasks(7)
                && deleted > 0
            {
                tracing::info!(deleted, "Pruned stale local A2A tasks");
            }
        }
        Err(error) => tracing::warn!(%error, "A2A task runtime initialization failed"),
    }

    // Maintenance only inspects memories already committed to SQLite, so it
    // can run concurrently with an active chat turn.
    memory_maintenance::spawn_scheduler(&state);

    // Config PUT needs larger body limit (1MB)
    if let Some(backend) = state.session_backend.as_ref() {
        let backend = Arc::downgrade(backend);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(300));
            loop {
                interval.tick().await;
                let Some(backend) = backend.upgrade() else {
                    break;
                };
                let result = tokio::task::spawn_blocking(move || backend.cleanup_media()).await;
                match result {
                    Ok(Err(e)) => tracing::warn!(%e, "Media blob cleanup failed; will retry"),
                    Ok(Ok(_)) => {}
                    Err(e) => tracing::warn!(%e, "Cleanup task failed; will retry"),
                }
            }
        });
    }

    let config_put_router = Router::new()
        .route("/api/config", put(api::handle_api_config_put))
        .layer(RequestBodyLimitLayer::new(1_048_576));

    // Personality PUT needs 65KB body limit
    let personality_put_router = Router::new()
        .route("/api/personality", put(api::handle_api_personality_put))
        .layer(RequestBodyLimitLayer::new(65_536));

    // Profile backups may contain multiple values up to 16KB each.
    let user_profile_import_router = Router::new()
        .route(
            "/api/users/me/profile/import",
            put(api::handle_api_user_profile_import),
        )
        .layer(RequestBodyLimitLayer::new(1_048_576));

    // media v2: opaque ids, streaming upload and immutable byte-range reads.
    // The body ceiling is the largest per-kind limit; the store re-checks the
    // detected kind against its own tighter limit.
    let media_body_limit = config
        .media
        .max_image_bytes
        .max(config.media.max_file_bytes)
        .max(config.media.max_video_bytes)
        .min(usize::MAX as u64) as usize;
    let media_router = Router::new()
        .route(
            "/api/sessions/{id}/media",
            post(api::handle_api_media_upload).get(api::handle_api_media_list),
        )
        .route(
            "/api/sessions/{id}/media/{media_id}",
            get(api::handle_api_media_read).delete(api::handle_api_media_delete),
        )
        .route(
            "/api/sessions/{id}/media/{media_id}/thumb",
            get(api::handle_api_media_thumb),
        )
        .route(
            "/api/sessions/{id}/workspace-media/{wm_id}",
            get(api::handle_api_workspace_media_read),
        )
        .layer(axum::extract::DefaultBodyLimit::max(media_body_limit))
        .layer(RequestBodyLimitLayer::new(media_body_limit));

    let inner = Router::new()
        // ── Admin routes (for CLI management) ──
        .route("/admin/shutdown", post(handle_admin_shutdown))
        .route("/admin/paircode", get(handle_admin_paircode))
        .route("/admin/paircode/new", post(handle_admin_paircode_new))
        // ── Existing routes ──
        .route("/health", get(handle_health))
        .route("/metrics", get(handle_metrics))
        .route("/pair", post(handle_pair))
        .route("/pair/code", get(handle_pair_code))
        .route("/webhook", post(handle_webhook))
        // ── Claude Code runner hooks ──
        .route("/hooks/claude-code", post(api::handle_claude_code_hook))
        // ── Web Dashboard API routes ──
        .route("/api/status", get(api::handle_api_status))
        .route("/api/config", get(api::handle_api_config_get))
        .route("/api/tools", get(api::handle_api_tools))
        .route("/api/plugins", get(api::handle_api_plugins))
        .route("/api/plugins/config", patch(api::handle_api_plugins_config))
        .route("/api/plugins/reload", post(api::handle_api_plugins_reload))
        .route(
            "/api/plugins/{plugin_id}",
            delete(api::handle_api_plugin_delete),
        )
        .route("/api/background-jobs", get(api::handle_api_background_jobs))
        .route("/api/skills", get(api::handle_api_skills))
        .route("/api/skills/reload", post(api::handle_api_skills_reload))
        .route(
            "/api/skills/{name}",
            get(api::handle_api_skill_get)
                .put(api::handle_api_skill_put)
                .delete(api::handle_api_skill_delete),
        )
        .route(
            "/api/provider/models",
            get(api::handle_api_provider_models_query),
        )
        .route("/api/providers", get(api::handle_api_providers))
        .route(
            "/api/provider/balance",
            post(api::handle_api_provider_balance),
        )
        .route("/api/tts", post(api::handle_api_tts))
        .route("/api/personality", get(api::handle_api_personality_get))
        .route("/api/cron", get(api::handle_api_cron_list))
        .route("/api/cron", post(api::handle_api_cron_add))
        .route(
            "/api/cron/settings",
            get(api::handle_api_cron_settings_get).patch(api::handle_api_cron_settings_patch),
        )
        .route(
            "/api/cron/{id}",
            delete(api::handle_api_cron_delete).patch(api::handle_api_cron_patch),
        )
        .route("/api/cron/{id}/runs", get(api::handle_api_cron_runs))
        .route("/api/integrations", get(api::handle_api_integrations))
        .route(
            "/api/integrations/settings",
            get(api::handle_api_integrations_settings),
        )
        .route(
            "/api/doctor",
            get(api::handle_api_doctor).post(api::handle_api_doctor),
        )
        .route("/api/memory", get(api::handle_api_memory_list))
        .route("/api/memory", post(api::handle_api_memory_store))
        .route("/api/memory/{key}", delete(api::handle_api_memory_delete))
        .route(
            "/api/memory/organize",
            post(api::handle_api_memory_organize),
        )
        .route(
            "/api/users/me/profile",
            get(api::handle_api_user_profile_get)
                .post(api::handle_api_user_profile_upsert)
                .delete(api::handle_api_user_profile_clear),
        )
        .route(
            "/api/users/me/profile/items/{id}",
            delete(api::handle_api_user_profile_delete).patch(api::handle_api_user_profile_patch),
        )
        .route(
            "/api/users/me/profile/search",
            post(api::handle_api_user_profile_search),
        )
        .route(
            "/api/users/me/profile/change-plans",
            post(api::handle_api_user_profile_change_plan),
        )
        .route(
            "/api/users/me/profile/change-plans/{plan_id}/apply",
            post(api::handle_api_user_profile_apply_plan),
        )
        .route(
            "/api/users/me/profile/operations/{operation_id}/undo",
            post(api::handle_api_user_profile_undo),
        )
        .route(
            "/api/users/me/knowledge/forget-plans",
            post(api::handle_api_knowledge_forget_plan),
        )
        .route(
            "/api/users/me/knowledge/forget-plans/{plan_id}/apply",
            post(api::handle_api_knowledge_forget_apply),
        )
        .route(
            "/api/users/me/knowledge/legacy-report",
            get(api::handle_api_knowledge_legacy_report),
        )
        .route(
            "/api/users/me/knowledge",
            post(api::handle_api_knowledge_capture),
        )
        .route(
            "/api/users/me/knowledge/search",
            post(api::handle_api_knowledge_search),
        )
        .route(
            "/api/users/me/knowledge/relate",
            post(api::handle_api_knowledge_relate),
        )
        .route(
            "/api/users/me/knowledge/stats",
            get(api::handle_api_knowledge_stats),
        )
        .route(
            "/api/users/me/knowledge/entities/{entity_id}/relations",
            get(api::handle_api_knowledge_relations),
        )
        .route(
            "/api/users/me/knowledge/evidence/{evidence_id}",
            get(api::handle_api_knowledge_evidence),
        )
        .route(
            "/api/users/me/knowledge/outbox",
            get(api::handle_api_knowledge_outbox),
        )
        .route("/api/cost", get(api::handle_api_cost))
        .route("/api/cli-tools", get(api::handle_api_cli_tools))
        .route("/api/channels", get(api::handle_api_channels))
        .route("/api/health", get(api::handle_api_health))
        .route("/api/sessions", get(api::handle_api_sessions_list))
        .route(
            "/api/sessions/running",
            get(api::handle_api_sessions_running),
        )
        .route(
            "/api/sessions/{id}/messages",
            get(api::handle_api_session_messages),
        )
        .route(
            "/api/sessions/{id}",
            delete(api::handle_api_session_delete).put(api::handle_api_session_rename),
        )
        .route(
            "/api/sessions/{id}/state",
            get(api::handle_api_session_state),
        )
        .route(
            "/api/sessions/{id}/abort",
            post(api::handle_api_session_abort),
        )
        // ── Workspaces (multi-project directories) ──
        .route(
            "/api/workspaces",
            get(api::handle_api_workspaces_list).post(api::handle_api_workspace_create),
        )
        .route(
            "/api/workspaces/{id}",
            patch(api::handle_api_workspace_rename).delete(api::handle_api_workspace_delete),
        )
        .route(
            "/api/workspaces/{id}/sessions",
            get(api::handle_api_workspace_sessions),
        )
        .route("/api/directories", get(api::handle_api_directories))
        // ── Personas (named agent 分身: soul + memory + tools isolation) ──
        .route("/api/personas", get(api::handle_api_personas_list))
        .route(
            "/api/personas/{name}",
            get(api::handle_api_persona_get)
                .put(api::handle_api_persona_put)
                .delete(api::handle_api_persona_delete),
        );

    #[cfg(feature = "a2a")]
    let inner = inner
        .route(
            "/api/a2a/agents",
            get(api::handle_api_a2a_agents_list).post(api::handle_api_a2a_agent_add),
        )
        .route(
            "/api/a2a/agents/{id}",
            patch(api::handle_api_a2a_agent_update).delete(api::handle_api_a2a_agent_delete),
        )
        .route(
            "/api/a2a/agents/{id}/refresh",
            post(api::handle_api_a2a_agent_refresh),
        )
        .route(
            "/api/a2a/tasks",
            get(api::handle_api_a2a_tasks_list).post(api::handle_api_a2a_tasks_prune),
        )
        .route(
            "/api/a2a/tasks/{id}",
            get(api::handle_api_a2a_task_get).delete(api::handle_api_a2a_task_delete),
        )
        .route(
            "/api/a2a/tasks/{id}/cancel",
            post(api::handle_api_a2a_task_cancel),
        )
        .route(
            "/api/a2a/tasks/{id}/input",
            post(api::handle_api_a2a_task_input),
        )
        .route(
            "/api/a2a/tasks/{id}/approve",
            post(api::handle_api_a2a_task_approve),
        )
        .route(
            "/api/a2a/tasks/{id}/reject",
            post(api::handle_api_a2a_task_reject),
        );

    let inner = inner
        // ── WebSocket agent chat ──
        .route("/ws/chat", get(ws::handle_ws_chat))
        // ── Static assets (web dashboard) ──
        .route("/_app/{*path}", get(static_files::handle_static))
        // ── Config PUT with larger body limit ──
        .merge(config_put_router)
        .merge(personality_put_router)
        .merge(user_profile_import_router)
        // ── SPA fallback: non-API GET requests serve index.html ──
        .fallback(get(static_files::handle_spa_fallback))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_SIZE))
        .merge(media_router)
        .with_state(state)
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(resolve_gateway_timeout_secs(&config)),
        ));

    // Nest under path prefix when configured (axum strips prefix before routing).
    // nest() at "/prefix" handles both "/prefix" and "/prefix/*" but not "/prefix/"
    // with a trailing slash, so we add a fallback redirect for that case.
    let app = if let Some(prefix) = path_prefix {
        let redirect_target = prefix.to_string();
        Router::new().nest(prefix, inner).route(
            &format!("{prefix}/"),
            get(|| async move { axum::response::Redirect::permanent(&redirect_target) }),
        )
    } else {
        inner
    };

    // ── TLS / mTLS setup ───────────────────────────────────────────
    let tls_acceptor = match &config.gateway.tls {
        Some(tls_cfg) => {
            let has_mtls = tls_cfg.client_auth.as_ref().is_some_and(|ca| ca.enabled);
            if has_mtls {
                tracing::info!("TLS enabled with mutual TLS (mTLS) client verification");
            } else {
                tracing::info!("TLS enabled (no client certificate requirement)");
            }
            Some(tls::build_tls_acceptor(tls_cfg)?)
        }
        _ => None,
    };

    if let Some(tls_acceptor) = tls_acceptor {
        // Manual TLS accept loop — serves each connection via hyper.
        let app = app.into_make_service_with_connect_info::<SocketAddr>();
        let mut app = app;

        let mut shutdown_signal = shutdown_rx;
        loop {
            tokio::select! {
                conn = listener.accept() => {
                    let (tcp_stream, remote_addr) = conn?;
                    let tls_acceptor = tls_acceptor.clone();
                    let svc = tower::MakeService::<
                        SocketAddr,
                        hyper::Request<hyper::body::Incoming>,
                    >::make_service(&mut app, remote_addr)
                    .await
                    .expect("infallible make_service");

                    tokio::spawn(async move {
                        let tls_stream = match tls_acceptor.accept(tcp_stream).await {
                            Ok(s) => s,
                            Err(e) => {
                                tracing::debug!("TLS handshake failed from {remote_addr}: {e}");
                                return;
                            }
                        };
                        let io = hyper_util::rt::TokioIo::new(tls_stream);
                        let hyper_svc = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                            let mut svc = svc.clone();
                            async move {
                                tower::Service::call(&mut svc, req).await
                            }
                        });
                        if let Err(e) = hyper_util::server::conn::auto::Builder::new(
                            hyper_util::rt::TokioExecutor::new(),
                        )
                        .serve_connection(io, hyper_svc)
                        .await
                        {
                            tracing::debug!("connection error from {remote_addr}: {e}");
                        }
                    });
                }
                _ = shutdown_signal.changed() => {
                    tracing::info!("ClawSeed Gateway shutting down...");
                    break;
                }
            }
        }
    } else {
        // Plain TCP — use axum's built-in serve.
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.changed().await;
            tracing::info!("ClawSeed Gateway shutting down...");
        })
        .await?;
    }

    Ok(())
}

#[cfg(test)]
mod persona_gating_tests {
    use super::*;

    #[test]
    fn migration_clears_global_admission_once() {
        let root = tempfile::tempdir().expect("temp root");
        let mut config = Config {
            workspace_dir: root.path().to_path_buf(),
            config_path: root.path().join("clawseed.toml"),
            ..Default::default()
        };
        config.agent.denied_tools = vec!["file_write".into()];
        config.skills.excluded = vec!["some-skill".into()];
        config.plugins.allowed = vec!["example.echo".into()];
        config.plugins.denied = vec!["other.plugin".into()];
        config.plugins.enabled = false;

        migrate_persona_only_gating(&mut config);
        assert!(config.agent.denied_tools.is_empty());
        assert!(config.skills.excluded.is_empty());
        assert!(config.plugins.allowed.is_empty());
        assert!(config.plugins.denied.is_empty());
        assert!(config.plugins.enabled);
        assert!(
            root.path()
                .join(".clawseed/migrations/persona-only-gating-v1")
                .exists()
        );

        // The marker makes it one-time: a later hand-edited denial survives.
        config.agent.denied_tools = vec!["file_write".into()];
        migrate_persona_only_gating(&mut config);
        assert_eq!(config.agent.denied_tools, vec!["file_write".to_string()]);
    }

    #[test]
    fn migration_is_a_noop_on_clean_config() {
        let root = tempfile::tempdir().expect("temp root");
        let mut config = Config {
            workspace_dir: root.path().to_path_buf(),
            config_path: root.path().join("clawseed.toml"),
            ..Default::default()
        };
        config.plugins.enabled = true;
        migrate_persona_only_gating(&mut config);
        assert!(config.agent.denied_tools.is_empty());
        assert!(config.skills.excluded.is_empty());
        assert!(!root.path().join("clawseed.toml").exists());
    }
}
