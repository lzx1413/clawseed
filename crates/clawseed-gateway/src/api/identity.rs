use super::{AppState, require_auth};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json},
};
use serde::Deserialize;

/// GET /api/personality — read personality files from workspace
pub async fn handle_api_personality_get(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let config = state.config.lock().clone();
    let workspace_dir = clawseed_config::resolve_workspace_dir(&config);
    let allowed = clawseed_agent::personality::allowed_personality_files();

    let mut files = serde_json::Map::new();
    for &name in allowed {
        let path = workspace_dir.join(name);
        if let Ok(content) = std::fs::read_to_string(&path) {
            files.insert(name.to_string(), serde_json::Value::String(content));
        }
    }

    Json(serde_json::json!({ "files": files })).into_response()
}

/// PUT /api/personality — write personality files to workspace
#[derive(Deserialize)]
pub struct PersonalityPutBody {
    pub files: std::collections::HashMap<String, String>,
}

pub async fn handle_api_personality_put(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PersonalityPutBody>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let config = state.config.lock().clone();
    let workspace_dir = clawseed_config::resolve_workspace_dir(&config);
    let allowed = clawseed_agent::personality::allowed_personality_files();

    if let Err(e) = std::fs::create_dir_all(&workspace_dir) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to create workspace dir: {e}")})),
        )
            .into_response();
    }

    for (name, content) in &body.files {
        if !allowed.contains(&name.as_str()) {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error": format!("Unknown personality file: {name}")})),
            )
                .into_response();
        }
        let path = workspace_dir.join(name);
        if let Err(e) = std::fs::write(&path, content) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": format!("Failed to write {name}: {e}")})),
            )
                .into_response();
        }
    }

    Json(serde_json::json!({"status": "ok"})).into_response()
}

// ── /api/personas — named persona (分身) management ─────────────────────────
//
// Personas live in `config.agents` as `AgentEntryConfig` entries. An entry is
// a "persona" (vs a plain named API key) when `has_persona_overrides()` is
// true — i.e. it sets identity / system_prompt / memory_namespace /
// allowed_tools / denied_tools. These endpoints manage only the persona fields
// and preserve any existing `api_key`. Persistence goes through the standard
// `Config::save()` path (no second source of truth).

/// GET /api/personas — list personas with their configured overrides.
///
/// Never exposes `api_key`. Returns each entry's name, which override fields
/// are set, and the memory namespace (if any).
pub async fn handle_api_personas_list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let config = state.config.lock().clone();
    let mut personas: Vec<serde_json::Value> = config
        .agents
        .iter()
        .filter(|(name, _)| name.as_str() != "default")
        .map(|(name, entry)| {
            persona_entry_json(
                name,
                entry,
                entry.has_persona_overrides(),
                config.agent.max_tool_iterations,
            )
        })
        .collect();

    personas.push(default_persona_json(&config));
    personas.sort_by(|a, b| {
        let a_name = a["name"].as_str().unwrap_or_default();
        let b_name = b["name"].as_str().unwrap_or_default();
        (a_name != "default", a_name).cmp(&(b_name != "default", b_name))
    });

    Json(serde_json::json!({"personas": personas})).into_response()
}

/// GET /api/personas/:name — read full editable persona detail.
pub async fn handle_api_persona_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let config = state.config.lock().clone();
    if name == "default" {
        return Json(default_persona_json(&config)).into_response();
    }
    let Some(entry) = config.agents.get(&name) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": format!("Persona '{name}' not found")})),
        )
            .into_response();
    };

    Json(persona_entry_json(
        &name,
        entry,
        entry.has_persona_overrides(),
        config.agent.max_tool_iterations,
    ))
    .into_response()
}

fn default_persona_json(config: &clawseed_config::schema::Config) -> serde_json::Value {
    let provider_id = config.providers.fallback.clone();
    let provider = provider_id
        .as_ref()
        .and_then(|id| config.providers.models.get(id));
    let thinking_enabled = provider
        .and_then(|entry| entry.provider_extra.as_ref())
        .and_then(|extra| extra.get("thinking"))
        .and_then(|thinking| thinking.get("type"))
        .and_then(serde_json::Value::as_str)
        .map(|kind| kind == "enabled")
        .or(config.providers.reasoning_enabled)
        .unwrap_or(false);

    if let Some(entry) = config
        .agents
        .get("default")
        .filter(|entry| entry.has_persona_overrides())
    {
        let mut value =
            persona_entry_json("default", entry, true, config.agent.max_tool_iterations);
        let provider_missing = entry
            .provider
            .as_deref()
            .is_none_or(|id| id.trim().is_empty());
        let model_missing = entry
            .model
            .as_deref()
            .is_none_or(|model| model.trim().is_empty());
        let effective_provider_id = if provider_missing {
            provider_id.clone()
        } else {
            entry
                .provider
                .as_deref()
                .map(str::trim)
                .map(ToString::to_string)
        };
        let effective_provider = effective_provider_id
            .as_ref()
            .and_then(|id| config.providers.models.get(id));
        if provider_missing {
            value["provider"] = serde_json::json!(effective_provider_id);
        }
        if model_missing {
            value["model"] =
                serde_json::json!(effective_provider.and_then(|entry| entry.model.clone()));
        }
        if entry.reasoning_effort.is_none() {
            value["reasoning_effort"] = serde_json::json!(
                effective_provider.and_then(|entry| entry.reasoning_effort.clone())
            );
        }
        if entry.vision.is_none() {
            value["vision"] = serde_json::json!(effective_provider.map(|entry| entry.vision));
        }
        if entry.thinking_enabled.is_none() {
            let inherited_thinking = effective_provider
                .and_then(|entry| entry.provider_extra.as_ref())
                .and_then(|extra| extra.get("thinking"))
                .and_then(|thinking| thinking.get("type"))
                .and_then(serde_json::Value::as_str)
                .map(|kind| kind == "enabled")
                .or(config.providers.reasoning_enabled)
                .unwrap_or(false);
            value["thinking_enabled"] = serde_json::json!(inherited_thinking);
        }
        value["uses_provider_defaults"] = serde_json::json!(
            provider_missing
                && model_missing
                && entry.reasoning_effort.is_none()
                && entry.thinking_enabled.is_none()
                && entry.vision.is_none()
        );
        return value;
    }

    serde_json::json!({
        "name": "default",
        "uses_provider_defaults": true,
        "is_persona": true,
        "identity": config.identity,
        "has_identity": config.identity.aieos_inline.is_some()
            || config.identity.aieos_path.is_some()
            || config.identity.personality_dir.is_some(),
        "system_prompt": config.agent.system_prompt,
        "has_system_prompt": config.agent.system_prompt.is_some(),
        "memory_namespace": config.agent.memory_namespace,
        "provider": provider_id,
        "allowed_tools": config.agent.allowed_tools,
        "tools_configured": false,
        "denied_tools": config.agent.denied_tools,
        "denied_skills": config.skills.excluded,
        "model": provider.and_then(|entry| entry.model.clone()),
        "reasoning_effort": provider.and_then(|entry| entry.reasoning_effort.clone()),
        "thinking_enabled": thinking_enabled,
        "max_tool_iterations": serde_json::Value::Null,
        "inherited_max_tool_iterations": config.agent.max_tool_iterations,
        "vision": provider.map(|entry| entry.vision),
        "avatar": serde_json::Value::Null,
        "color": serde_json::Value::Null,
        "permission_mode": clawseed_config::schema::AutonomyLevel::ReadOnly,
    })
}

fn persona_entry_json(
    name: &str,
    entry: &clawseed_config::schema::AgentEntryConfig,
    is_persona: bool,
    inherited_max_tool_iterations: usize,
) -> serde_json::Value {
    // Explicit no-tools selections are stored with a sentinel that never
    // matches; hide it from clients and expose a flag instead so they can tell
    // "configured none" apart from a legacy entry that inherits global tools.
    let tools_configured = !entry.allowed_tools.is_empty();
    let allowed_tools: Vec<&String> = entry
        .allowed_tools
        .iter()
        .filter(|tool| tool.as_str() != clawseed_config::schema::PERSONA_NO_TOOLS)
        .collect();
    serde_json::json!({
        "name": name,
        "is_persona": is_persona,
        "identity": entry.identity,
        "has_identity": entry.identity.is_some(),
        "system_prompt": entry.system_prompt,
        "has_system_prompt": entry.system_prompt.is_some(),
        "memory_namespace": entry.memory_namespace,
        "provider": entry.provider,
        "allowed_tools": allowed_tools,
        "tools_configured": tools_configured,
        "denied_tools": entry.denied_tools,
        "denied_skills": entry.denied_skills,
        "model": entry.model,
        "reasoning_effort": entry.reasoning_effort,
        "thinking_enabled": entry.thinking_enabled,
        "max_tool_iterations": entry.max_tool_iterations,
        "inherited_max_tool_iterations": inherited_max_tool_iterations,
        "vision": entry.vision,
        "avatar": entry.avatar,
        "color": entry.color,
        "permission_mode": entry
            .permission_mode
            .unwrap_or(clawseed_config::schema::AutonomyLevel::ReadOnly),
    })
}

/// PUT /api/personas/:name — upsert a persona's override fields.
///
/// Body fields are optional; only provided fields are overwritten. The entry's
/// `api_key` is preserved if it already exists. An empty `allowed_tools` is
/// stored as an explicit no-tools sentinel, so it is not confused with a legacy
/// entry that inherits the global allow list.
#[derive(Deserialize)]
pub struct PersonaPutBody {
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub identity: Option<clawseed_config::schema::IdentityConfig>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub memory_namespace: Option<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    #[serde(default)]
    pub denied_skills: Vec<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub thinking_enabled: Option<bool>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// Per-persona tool-loop cap; null/omitted inherits the global
    /// `[agent].max_tool_iterations` (default 25). Must be > 0 when set.
    #[serde(default)]
    pub max_tool_iterations: Option<usize>,
    #[serde(default)]
    pub vision: Option<clawseed_config::schema::VisionMode>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<clawseed_config::schema::AutonomyLevel>,
}

pub async fn handle_api_persona_put(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<PersonaPutBody>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    if body.max_tool_iterations == Some(0) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "max_tool_iterations must be greater than 0"})),
        )
            .into_response();
    }

    let mut config = state.config.lock().clone();

    // Upsert, preserving any existing api_key.
    let existing = config.agents.get(&name).cloned();
    let existing_permission_mode = existing.as_ref().and_then(|entry| entry.permission_mode);
    // An empty selection is an explicit "no tools" choice from the client.
    // Persist it as a sentinel so it stays distinguishable from a legacy entry
    // whose empty list inherits the global allow list.
    let allowed_tools = if body.allowed_tools.is_empty() {
        vec![clawseed_config::schema::PERSONA_NO_TOOLS.to_string()]
    } else {
        body.allowed_tools
    };
    let entry = clawseed_config::schema::AgentEntryConfig {
        provider: body.provider,
        api_key: existing.and_then(|e| e.api_key),
        identity: body.identity,
        system_prompt: body.system_prompt,
        memory_namespace: body.memory_namespace,
        allowed_tools,
        denied_tools: body.denied_tools,
        denied_skills: body.denied_skills,
        model: body.model,
        thinking_enabled: body.thinking_enabled,
        reasoning_effort: body.reasoning_effort,
        max_tool_iterations: body.max_tool_iterations,
        vision: body.vision,
        avatar: body.avatar,
        color: body.color,
        permission_mode: body.permission_mode.or(existing_permission_mode),
    };
    config.agents.insert(name.clone(), entry);

    if let Err(e) = config.save() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to save config: {e}")})),
        )
            .into_response();
    }
    *state.config.lock() = config;

    // Auto-generate the persona's workspace (idempotent). A failure is logged
    // and healed lazily when a session binds to this persona.
    {
        let roots = clawseed_config::workspace::effective_workspace_roots(&state.config.lock());
        if let Err(e) = state
            .workspaces
            .lock()
            .ensure_persona_workspace(&name, &roots)
        {
            tracing::warn!(persona = %name, error = %e, "persona workspace ensure failed");
        }
    }

    Json(serde_json::json!({"status": "ok", "name": name})).into_response()
}

/// DELETE /api/personas/:name — remove a persona entry entirely.
pub async fn handle_api_persona_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    if name == "default" {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "The default persona cannot be deleted"})),
        )
            .into_response();
    }

    let mut config = state.config.lock().clone();
    if config.agents.remove(&name).is_none() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": format!("Persona '{name}' not found")})),
        )
            .into_response();
    }
    if let Err(e) = config.save() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to save config: {e}")})),
        )
            .into_response();
    }
    *state.config.lock() = config;

    // The persona's workspace follows it: unregister only, files are kept.
    if let Err(e) = state.workspaces.lock().remove_persona_workspace(&name) {
        tracing::warn!(persona = %name, error = %e, "persona workspace unregister failed");
    }

    Json(serde_json::json!({"status": "ok", "deleted": name})).into_response()
}
