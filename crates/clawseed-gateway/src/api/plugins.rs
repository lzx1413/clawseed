use super::{AppState, require_auth};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json},
};
use clawseed_api::tool_registry::{ToolRegistry, ToolSource};
use clawseed_config::schema::PluginsConfig;
use clawseed_tools::plugins::{PluginManifest, valid_plugin_id};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub struct PluginConfigPatch {
    pub enabled: Option<bool>,
    pub extra_roots: Option<Vec<String>>,
    pub max_loaded: Option<usize>,
    pub allowed: Option<Vec<String>>,
    pub denied: Option<Vec<String>>,
}

fn plugin_roots(config: &clawseed_config::schema::Config) -> Vec<PathBuf> {
    let mut roots = vec![config.workspace_dir.join(".clawseed/plugins")];
    roots.extend(config.plugins.extra_roots.iter().map(PathBuf::from));
    roots
}

fn plugin_allowed(config: &PluginsConfig, plugin_id: &str) -> bool {
    (config.allowed.is_empty() || config.allowed.iter().any(|id| id == plugin_id))
        && !config.denied.iter().any(|id| id == plugin_id)
}

fn validate_id_list(
    field: &str,
    ids: &[String],
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if let Some(id) = ids.iter().find(|id| !valid_plugin_id(id)) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": format!("{field} contains invalid plugin id: {id}")
            })),
        ));
    }
    Ok(())
}

/// GET /api/plugins — list discovered plugin manifests and their load policy.
pub async fn handle_api_plugins(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let config = state.config.lock().clone();
    let mut seen = HashSet::new();
    let mut plugins = Vec::new();
    for root in plugin_roots(&config) {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        dirs.sort();
        for plugin_dir in dirs {
            let manifest_path = plugin_dir.join("manifest.json");
            let bytes = match std::fs::read(&manifest_path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    plugins.push(serde_json::json!({
                        "plugin_id": plugin_dir.file_name().and_then(|v| v.to_str()).unwrap_or(""),
                        "path": plugin_dir.display().to_string(),
                        "status": "invalid",
                        "manifest_valid": false,
                        "validation_error": format!("could not read manifest: {error}"),
                    }));
                    continue;
                }
            };
            let manifest: PluginManifest = match serde_json::from_slice(&bytes) {
                Ok(manifest) => manifest,
                Err(error) => {
                    plugins.push(serde_json::json!({
                        "plugin_id": plugin_dir.file_name().and_then(|v| v.to_str()).unwrap_or(""),
                        "path": plugin_dir.display().to_string(),
                        "status": "invalid",
                        "manifest_valid": false,
                        "validation_error": format!("invalid manifest: {error}"),
                    }));
                    continue;
                }
            };
            if !seen.insert(manifest.plugin_id.clone()) {
                continue;
            }
            let validation_error = manifest
                .validate(&plugin_dir)
                .err()
                .map(|error| error.to_string());
            let manifest_valid = validation_error.is_none();
            let enabled = manifest_valid && plugin_allowed(&config.plugins, &manifest.plugin_id);
            plugins.push(serde_json::json!({
                "plugin_id": manifest.plugin_id,
                "name": manifest.name,
                "version": manifest.version,
                "description": manifest.description,
                "language": manifest.runtime.language,
                "entry": manifest.entry,
                "path": plugin_dir.display().to_string(),
                "enabled": enabled,
                "status": if !manifest_valid { "invalid" } else if enabled { "enabled" } else { "disabled" },
                "manifest_valid": manifest_valid,
                "validation_error": validation_error,
            }));
        }
    }

    Json(serde_json::json!({
        "enabled": config.plugins.enabled,
        "max_loaded": config.plugins.max_loaded,
        "allowed": config.plugins.allowed,
        "denied": config.plugins.denied,
        "plugins": plugins,
    }))
    .into_response()
}

/// PATCH /api/plugins/config — update only the plugin configuration section.
pub async fn handle_api_plugins_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(patch): Json<PluginConfigPatch>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    if let Some(ids) = patch.allowed.as_deref()
        && let Err(error) = validate_id_list("allowed", ids)
    {
        return error.into_response();
    }
    if let Some(ids) = patch.denied.as_deref()
        && let Err(error) = validate_id_list("denied", ids)
    {
        return error.into_response();
    }

    let mut config = state.config.lock().clone();
    if let Some(enabled) = patch.enabled {
        config.plugins.enabled = enabled;
    }
    if let Some(extra_roots) = patch.extra_roots {
        config.plugins.extra_roots = extra_roots;
    }
    if let Some(max_loaded) = patch.max_loaded {
        config.plugins.max_loaded = max_loaded;
    }
    if let Some(allowed) = patch.allowed {
        config.plugins.allowed = allowed;
    }
    if let Some(denied) = patch.denied {
        config.plugins.denied = denied;
    }

    if let Err(error) = config.save() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to save plugin config: {error}")})),
        )
            .into_response();
    }
    let response = serde_json::json!({
        "status": "ok",
        "enabled": config.plugins.enabled,
        "extra_roots": config.plugins.extra_roots,
        "max_loaded": config.plugins.max_loaded,
        "allowed": config.plugins.allowed,
        "denied": config.plugins.denied,
        "reload_required": true,
    });
    *state.config.lock() = config;
    Json(response).into_response()
}

/// DELETE /api/plugins/{plugin_id} — remove a workspace-local plugin.
pub async fn handle_api_plugin_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plugin_id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    if !valid_plugin_id(&plugin_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "invalid plugin id"})),
        )
            .into_response();
    }

    let mut config = state.config.lock().clone();
    let plugin_root = config
        .workspace_dir
        .join(".clawseed")
        .join("plugins")
        .join(&plugin_id);
    let metadata = match std::fs::symlink_metadata(&plugin_root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({"error": "workspace plugin not found"})),
            )
                .into_response();
        }
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": format!("could not inspect plugin: {error}")})),
            )
                .into_response();
        }
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "plugin path is not a regular workspace directory"})),
        )
            .into_response();
    }
    if let Err(error) = std::fs::remove_dir_all(&plugin_root) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("could not delete plugin: {error}")})),
        )
            .into_response();
    }

    config.plugins.allowed.retain(|id| id != &plugin_id);
    config.plugins.denied.retain(|id| id != &plugin_id);
    if let Err(error) = config.save() {
        tracing::warn!(plugin = %plugin_id, %error, "plugin deleted but plugin config cleanup failed");
    }
    *state.config.lock() = config.clone();
    Json(serde_json::json!({
        "status": "deleted",
        "plugin_id": plugin_id,
        "reload_required": true,
        "enabled": config.plugins.enabled,
        "allowed": config.plugins.allowed,
        "denied": config.plugins.denied,
    }))
    .into_response()
}

#[derive(Debug, Deserialize, Default)]
pub struct ReloadPluginsBody {
    /// Personas whose tool admission list additively gains the loaded plugin
    /// tools. Omitted or empty: reload only, no admission changes.
    #[serde(default)]
    pub admit_to: Vec<String>,
}

/// Outcome of a plugin reload, shared by the HTTP endpoint and the
/// in-conversation `plugin_create` hook.
pub struct ReloadReport {
    pub loaded_plugins: usize,
    pub registered_tools: Vec<String>,
    pub admitted: HashMap<String, Vec<String>>,
    pub stopped_sessions: usize,
}

/// Append tool names to a persona's admission list (additive, deduplicated).
/// An empty list means "no tools"; admitting into it is an explicit opt-in
/// that replaces the emptiness with exactly the admitted names.
fn admit_tools_to_persona(
    config: &mut clawseed_config::schema::Config,
    persona: &str,
    names: &[String],
) -> Vec<String> {
    let Some(entry) = config.agents.get_mut(persona) else {
        return Vec::new();
    };
    let mut added = Vec::new();
    for name in names {
        if !entry.allowed_tools.iter().any(|pattern| pattern == name) {
            entry.allowed_tools.push(name.clone());
            added.push(name.clone());
        }
    }
    added
}

/// Rebuild the shared bundle: keep non-plugin tools, append fresh plugin
/// tools. Built-in tools have no source entry; plugin sources are replaced
/// wholesale so removed plugins disappear from new connections.
fn rebuild_shared_bundle(
    current: &[Arc<dyn clawseed_api::tool::Tool>],
    sources: &HashMap<String, ToolSource>,
    registered: &[(Arc<dyn clawseed_api::tool::Tool>, ToolSource)],
) -> (
    Vec<Arc<dyn clawseed_api::tool::Tool>>,
    HashMap<String, ToolSource>,
) {
    let mut tools: Vec<Arc<dyn clawseed_api::tool::Tool>> = current
        .iter()
        .filter(|tool| !matches!(sources.get(tool.name()), Some(ToolSource::Plugin { .. })))
        .cloned()
        .collect();
    let mut sources: HashMap<String, ToolSource> = sources
        .iter()
        .filter(|(_, source)| !matches!(source, ToolSource::Plugin { .. }))
        .map(|(name, source)| (name.clone(), source.clone()))
        .collect();
    for (tool, source) in registered {
        sources.insert(tool.name().to_string(), source.clone());
        tools.push(Arc::clone(tool));
    }
    (tools, sources)
}

/// Reload core: stop resident sessions, re-discover plugins, swap the global
/// registry and the shared bundle, optionally admit tools to personas, and
/// bump the epoch so live connections refresh at their next turn boundary.
///
/// `only_plugin` restricts admission to one plugin (the in-conversation hook
/// path). Missing persona entries are a 400 for the explicit HTTP path and
/// silently skipped when `skip_missing_personas` is set, because a connection
/// may run against the implicit default persona with no stored entry.
pub async fn reload_plugins(
    state: &AppState,
    admit_to: &[String],
    only_plugin: Option<&str>,
    skip_missing_personas: bool,
) -> Result<ReloadReport, (StatusCode, Json<serde_json::Value>)> {
    let _guard = state.maintenance_lock.lock().await;
    let mut config = state.config.lock().clone();

    if !skip_missing_personas {
        for name in admit_to {
            if !config.agents.contains_key(name) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"error": format!("unknown persona: {name}")})),
                ));
            }
        }
    }

    // Stop resident sessions before re-discovering: a registered tool must
    // never keep executing code that was replaced on disk. Each stop waits
    // for an in-flight call (the session lock serializes calls and shutdown).
    let old_handles: Vec<_> = state.plugin_sessions.read().values().cloned().collect();
    let stopped_sessions = old_handles.len();
    for handle in &old_handles {
        handle.stop().await;
    }
    state.plugin_sessions.write().clear();

    let (_, _, plugin_mounts) = clawseed_config::workspace::filesystem_policy(&config);
    let registrations = clawseed_tools::plugins::load_plugin_tools_with_mounts(
        &config.workspace_dir,
        &config.plugins,
        &plugin_mounts,
    )
    .await;

    let Some(registry) = state
        .tool_registry
        .as_any()
        .downcast_ref::<clawseed_agent::tool_registry::DefaultToolRegistry>()
    else {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": "tool registry does not support hot reload"})),
        ));
    };

    let mut old_plugin_ids: Vec<String> = Vec::new();
    for name in registry.all_tool_names() {
        if let Some(entry) = registry.get_entry(&name)
            && let ToolSource::Plugin { plugin_id } = entry.source
            && !old_plugin_ids.contains(&plugin_id)
        {
            old_plugin_ids.push(plugin_id);
        }
    }
    for plugin_id in &old_plugin_ids {
        registry.unregister_by_source(&ToolSource::Plugin {
            plugin_id: plugin_id.clone(),
        });
    }

    let mut registered: Vec<(Arc<dyn clawseed_api::tool::Tool>, ToolSource)> = Vec::new();
    let mut sessions: HashMap<String, clawseed_tools::plugins::PluginSessionHandle> =
        HashMap::new();
    let mut loaded_plugins = HashSet::new();
    for registration in registrations {
        if let ToolSource::Plugin { plugin_id } = &registration.source {
            loaded_plugins.insert(plugin_id.clone());
            sessions
                .entry(plugin_id.clone())
                .or_insert_with(|| registration.session.clone());
        }
        let tool: Arc<dyn clawseed_api::tool::Tool> = Arc::from(registration.tool);
        if registry.register_arc(Arc::clone(&tool), registration.source.clone()) {
            registered.push((tool, registration.source));
        } else {
            tracing::warn!(
                source = ?registration.source,
                "Reloaded plugin tool name conflicts with an existing tool"
            );
        }
    }
    let registered_tools: Vec<String> = registered
        .iter()
        .map(|(tool, _)| tool.name().to_string())
        .collect();
    *state.plugin_sessions.write() = sessions;

    {
        let mut bundle = state.shared_builtin_tools.write();
        let mut sources = state.shared_tool_sources.write();
        let (new_tools, new_sources) = rebuild_shared_bundle(&bundle, &sources, &registered);
        *bundle = new_tools.into();
        *sources = new_sources;
    }

    let mut admitted: HashMap<String, Vec<String>> = HashMap::new();
    if !admit_to.is_empty() {
        let names: Vec<String> = registered
            .iter()
            .filter(|(_, source)| match only_plugin {
                Some(id) => {
                    matches!(source, ToolSource::Plugin { plugin_id } if plugin_id == id)
                }
                None => true,
            })
            .map(|(tool, _)| tool.name().to_string())
            .collect();
        for persona in admit_to {
            let added = admit_tools_to_persona(&mut config, persona, &names);
            if !added.is_empty() {
                admitted.insert(persona.clone(), added);
            }
        }
        if !admitted.is_empty() {
            if let Err(error) = config.save() {
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": format!("plugins reloaded but persona admission save failed: {error}")
                    })),
                ));
            }
            *state.config.lock() = config;
        }
    }

    state
        .tools_epoch
        .fetch_add(1, std::sync::atomic::Ordering::Release);
    let _ = state.event_tx.send(serde_json::json!({
        "type": "plugins_reloaded",
        "loaded_plugins": loaded_plugins.len(),
        "registered_tools": registered_tools,
    }));

    Ok(ReloadReport {
        loaded_plugins: loaded_plugins.len(),
        registered_tools,
        admitted,
        stopped_sessions,
    })
}

/// POST /api/plugins/reload — re-discover plugins without a gateway restart.
///
/// Stops resident plugin sessions, swaps registered tools, and (with
/// `admit_to`) additively admits the loaded plugin tools to named personas.
/// Live conversations pick up the change at their next turn boundary.
pub async fn handle_api_plugins_reload(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<ReloadPluginsBody>>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let admit_to = body.map(|Json(body)| body.admit_to).unwrap_or_default();
    match reload_plugins(&state, &admit_to, None, false).await {
        Ok(report) => Json(serde_json::json!({
            "status": "ok",
            "loaded_plugins": report.loaded_plugins,
            "registered_tools": report.registered_tools,
            "admitted": report.admitted,
            "stopped_sessions": report.stopped_sessions,
            "reload_required": false,
        }))
        .into_response(),
        Err(error) => error.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_config::schema::{AgentEntryConfig, Config};

    struct MockTool(&'static str);

    #[async_trait::async_trait]
    impl clawseed_api::tool::Tool for MockTool {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            "mock"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        async fn execute(
            &self,
            _args: serde_json::Value,
            _ctx: &dyn clawseed_api::tool_context::ToolContext,
        ) -> anyhow::Result<clawseed_api::tool::ToolResult> {
            Ok(clawseed_api::tool::ToolResult {
                media: Vec::new(),
                success: true,
                output: "ok".into(),
                error: None,
                presentation: None,
            })
        }
    }

    fn persona_config(allowed: Vec<String>) -> Config {
        let mut config = Config::default();
        config.agents.insert(
            "default".into(),
            AgentEntryConfig {
                allowed_tools: allowed,
                ..Default::default()
            },
        );
        config
    }

    #[test]
    fn admission_appends_only_missing_names() {
        let mut config = persona_config(vec!["p__one".into()]);
        let added =
            admit_tools_to_persona(&mut config, "default", &["p__one".into(), "p__two".into()]);
        assert_eq!(added, vec!["p__two".to_string()]);
        assert_eq!(
            config.agents["default"].allowed_tools,
            vec!["p__one".to_string(), "p__two".to_string()]
        );
    }

    #[test]
    fn admission_into_empty_whitelist_is_explicit_opt_in() {
        let mut config = persona_config(vec![]);
        let added = admit_tools_to_persona(&mut config, "default", &["p__two".into()]);
        assert_eq!(added, vec!["p__two".to_string()]);
        assert_eq!(
            config.agents["default"].allowed_tools,
            vec!["p__two".to_string()]
        );
    }

    #[test]
    fn admission_skips_unknown_persona() {
        let mut config = persona_config(vec![]);
        assert!(admit_tools_to_persona(&mut config, "ghost", &["p__two".into()]).is_empty());
        assert!(config.agents["default"].allowed_tools.is_empty());
    }

    #[test]
    fn bundle_rebuild_keeps_builtins_and_replaces_plugins() {
        let builtin: Arc<dyn clawseed_api::tool::Tool> = Arc::new(MockTool("builtin_x"));
        let old_plugin: Arc<dyn clawseed_api::tool::Tool> = Arc::new(MockTool("p__one"));
        let new_plugin: Arc<dyn clawseed_api::tool::Tool> = Arc::new(MockTool("p__two"));
        let current = vec![Arc::clone(&builtin), Arc::clone(&old_plugin)];
        let mut sources = HashMap::new();
        sources.insert(
            "p__one".to_string(),
            ToolSource::Plugin {
                plugin_id: "p".into(),
            },
        );
        let registered = vec![(
            Arc::clone(&new_plugin),
            ToolSource::Plugin {
                plugin_id: "p".into(),
            },
        )];
        let (tools, sources) = rebuild_shared_bundle(&current, &sources, &registered);
        let names: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
        assert_eq!(names, vec!["builtin_x", "p__two"]);
        assert_eq!(sources.len(), 1);
        assert_eq!(
            sources["p__two"],
            ToolSource::Plugin {
                plugin_id: "p".into()
            }
        );
    }
}
