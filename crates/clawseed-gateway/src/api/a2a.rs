//! A2A remote-agent management API.
//!
//! Stores agent configuration in `[a2a]` (TOML) and persists the last fetched
//! Agent Card snapshot per agent under `<workspace>/gateway/a2a_cards.json`.
//! Mutations rebuild the gateway's A2A tools and bump `tools_epoch` so live
//! sessions pick up the new remote-agent set at their next turn boundary.

use std::collections::HashMap;
use std::path::PathBuf;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use clawseed_a2a::{A2aClient, A2aError, AgentCard, resolve_card_url};
use clawseed_config::schema::{A2aAgentConfig, A2aConfig};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{AppState, require_auth};
use crate::a2a_tools::sync_a2a_tools;

const DEFAULT_MAX_TASK_SECS: u64 = 900;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CardSnapshot {
    agent_card_url: String,
    #[serde(default)]
    fetched_at: Option<String>,
    #[serde(default)]
    card: Option<AgentCard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_error: Option<CardErrorSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CardErrorSnapshot {
    category: String,
    message: String,
    at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CardCacheFile {
    #[serde(default)]
    cards: HashMap<String, CardSnapshot>,
}

fn cards_path(config: &clawseed_config::schema::Config) -> PathBuf {
    config.workspace_dir.join("gateway").join("a2a_cards.json")
}

fn load_card_cache(config: &clawseed_config::schema::Config) -> CardCacheFile {
    let path = cards_path(config);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return CardCacheFile::default();
    };
    match serde_json::from_str(&text) {
        Ok(cache) => cache,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "ignoring corrupt A2A card cache");
            CardCacheFile::default()
        }
    }
}

fn save_card_cache(
    config: &clawseed_config::schema::Config,
    cache: &CardCacheFile,
) -> anyhow::Result<()> {
    let path = cards_path(config);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(cache)?;
    let tmp = path.with_extension(format!("json.tmp-{}", Uuid::new_v4().simple()));
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn snapshot_for<'a>(agent: &A2aAgentConfig, cache: &'a CardCacheFile) -> Option<&'a CardSnapshot> {
    cache
        .cards
        .get(&agent.id)
        .filter(|snapshot| snapshot.agent_card_url == agent.agent_card_url)
}

fn agent_entry(agent: &A2aAgentConfig, cache: &CardCacheFile) -> Value {
    let snapshot = snapshot_for(agent, cache);
    json!({
        "id": agent.id,
        "name": agent.name,
        "agent_card_url": agent.agent_card_url,
        "trust_level": agent.trust_level,
        "allowed_skills": agent.allowed_skills,
        "auth_profile": agent.auth_profile,
        "max_task_secs": agent.max_task_secs,
        "card": snapshot.and_then(|snapshot| snapshot.card.as_ref()),
        "card_fetched_at": snapshot.and_then(|snapshot| snapshot.fetched_at.as_deref()),
        "last_error": snapshot.and_then(|snapshot| snapshot.last_error.as_ref()),
    })
}

fn error_response(err: &A2aError) -> Response {
    let status = match err.category() {
        "policy_denied"
        | "invalid_arguments"
        | "invalid_url"
        | "unsupported"
        | "version_unsupported" => StatusCode::BAD_REQUEST,
        "auth" => StatusCode::UNAUTHORIZED,
        _ => StatusCode::BAD_GATEWAY,
    };
    (
        status,
        Json(json!({
            "error": err.to_string(),
            "category": err.category(),
            "retryable": err.is_retryable(),
        })),
    )
        .into_response()
}

fn bad_request(message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": message.into()})),
    )
        .into_response()
}

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
}

fn validate_trust_level(value: &str) -> Result<(), &'static str> {
    match value {
        "personal" | "organization" | "public" => Ok(()),
        _ => Err("trust_level must be one of personal, organization, public"),
    }
}

fn normalized_skills(skills: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for skill in skills {
        let skill = skill.trim();
        if !skill.is_empty() && !out.iter().any(|existing| existing == skill) {
            out.push(skill.to_string());
        }
    }
    out
}

fn validate_skills_against_card(skills: &[String], card: &AgentCard) -> Result<(), String> {
    for skill in skills {
        if skill == "*" {
            continue;
        }
        if !card.skills.iter().any(|declared| declared.id == *skill) {
            return Err(format!(
                "skill '{skill}' is not declared by the remote Agent Card"
            ));
        }
    }
    Ok(())
}

fn sanitize_id(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(48).collect()
}

fn host_slug(raw_url: &str) -> String {
    resolve_card_url(raw_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .map(|host| sanitize_id(&host))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "agent".to_string())
}

fn choose_agent_id(
    requested: Option<&str>,
    raw_url: &str,
    existing: &[A2aAgentConfig],
) -> Result<String, (StatusCode, String)> {
    let taken = |id: &str| existing.iter().any(|agent| agent.id == id);
    if let Some(requested) = requested.map(str::trim).filter(|value| !value.is_empty()) {
        let id = sanitize_id(requested);
        if id.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "agent id is invalid".into()));
        }
        if taken(&id) {
            return Err((
                StatusCode::CONFLICT,
                format!("agent id '{id}' already exists"),
            ));
        }
        return Ok(id);
    }
    let base = host_slug(raw_url);
    if !taken(&base) {
        return Ok(base);
    }
    for suffix in 2..1000 {
        let candidate = format!("{base}-{suffix}");
        if !taken(&candidate) {
            return Ok(candidate);
        }
    }
    Err((
        StatusCode::BAD_REQUEST,
        "could not allocate an agent id".into(),
    ))
}

/// Discover a card, explicitly trusting a private/loopback host if needed by
/// appending the URL host to `allow_private_hosts` and retrying once.
async fn discover_for_agent(
    agent: &A2aAgentConfig,
    mut a2a: A2aConfig,
) -> Result<(AgentCard, A2aConfig), A2aError> {
    let client = A2aClient::new(a2a.clone())?;
    match client.discover(agent).await {
        Ok(card) => Ok((card, a2a)),
        Err(err) if err.category() == "policy_denied" => {
            let Some(host) = resolve_card_url(&agent.agent_card_url)
                .ok()
                .and_then(|url| url.host_str().map(str::to_string))
                .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
            else {
                return Err(err);
            };
            if a2a
                .allow_private_hosts
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&host))
            {
                return Err(err);
            }
            a2a.allow_private_hosts.push(host);
            let client = A2aClient::new(a2a.clone())?;
            let card = client.discover(agent).await?;
            Ok((card, a2a))
        }
        Err(err) => Err(err),
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateA2aAgentRequest {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub agent_card_url: String,
    #[serde(default)]
    pub trust_level: Option<String>,
    #[serde(default)]
    pub allowed_skills: Option<Vec<String>>,
    #[serde(default)]
    pub auth_profile: Option<String>,
    #[serde(default)]
    pub max_task_secs: Option<u64>,
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateA2aAgentRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub trust_level: Option<String>,
    #[serde(default)]
    pub allowed_skills: Option<Vec<String>>,
    /// `Some("")` clears the auth profile.
    #[serde(default)]
    pub auth_profile: Option<String>,
    #[serde(default)]
    pub max_task_secs: Option<u64>,
}

pub async fn handle_api_a2a_agents_list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let config = state.config.lock().clone();
    let cache = load_card_cache(&config);
    let agents: Vec<Value> = config
        .a2a
        .agents
        .iter()
        .map(|agent| agent_entry(agent, &cache))
        .collect();
    let auth_profiles: Vec<Value> = config
        .a2a
        .auth_profiles
        .iter()
        .map(|(name, profile)| json!({"name": name, "kind": profile.kind}))
        .collect();
    json_ok(json!({
        "enabled": config.a2a.enabled,
        "allow_private_hosts": config.a2a.allow_private_hosts,
        "allowed_domains": config.a2a.allowed_domains,
        "agents": agents,
        "auth_profiles": auth_profiles,
    }))
}

pub async fn handle_api_a2a_agent_add(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateA2aAgentRequest>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let card_url = request.agent_card_url.trim().to_string();
    if card_url.is_empty() {
        return bad_request("agent_card_url is required");
    }
    let trust_level = request
        .trust_level
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("personal")
        .to_string();
    if let Err(message) = validate_trust_level(&trust_level) {
        return bad_request(message);
    }
    let max_task_secs = request
        .max_task_secs
        .unwrap_or(DEFAULT_MAX_TASK_SECS)
        .max(1);

    let _guard = state.maintenance_lock.lock().await;
    let current = state.config.lock().clone();
    let agent_id = match choose_agent_id(request.id.as_deref(), &card_url, &current.a2a.agents) {
        Ok(id) => id,
        Err((status, message)) => {
            return (status, Json(json!({"error": message}))).into_response();
        }
    };
    let auth_profile = request
        .auth_profile
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(profile) = &auth_profile
        && !current.a2a.auth_profiles.contains_key(profile)
    {
        return bad_request(format!("auth profile '{profile}' is not configured"));
    }
    let allowed_skills = normalized_skills(request.allowed_skills.unwrap_or_default());
    let agent = A2aAgentConfig {
        id: agent_id.clone(),
        name: request
            .name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| agent_id.clone()),
        agent_card_url: card_url,
        trust_level,
        allowed_skills,
        auth_profile,
        max_task_secs,
    };
    let mut candidate_a2a = current.a2a.clone();
    candidate_a2a.enabled = true;
    candidate_a2a.agents.push(agent.clone());
    let (card, mut updated_a2a) = match discover_for_agent(&agent, candidate_a2a).await {
        Ok(result) => result,
        Err(err) => return error_response(&err),
    };
    if let Some(agent) = updated_a2a
        .agents
        .iter_mut()
        .find(|entry| entry.id == agent.id)
        && let Err(message) = validate_skills_against_card(&agent.allowed_skills, &card)
    {
        return bad_request(message);
    }
    updated_a2a.enabled = true;

    let mut new_config = current.clone();
    new_config.a2a = updated_a2a;
    if let Err(error) = new_config.save() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("failed to save configuration: {error}")})),
        )
            .into_response();
    }
    *state.config.lock() = new_config.clone();
    sync_a2a_tools(&state, &new_config);

    let mut cache = load_card_cache(&new_config);
    cache.cards.insert(
        agent.id.clone(),
        CardSnapshot {
            agent_card_url: agent.agent_card_url.clone(),
            fetched_at: Some(now_iso()),
            card: Some(card),
            last_error: None,
        },
    );
    if let Err(error) = save_card_cache(&new_config, &cache) {
        tracing::warn!(%error, "failed to persist A2A card cache");
    }
    let stored = new_config
        .a2a
        .agents
        .iter()
        .find(|entry| entry.id == agent.id)
        .cloned()
        .unwrap_or(agent);
    json_ok(json!({
        "status": "ok",
        "agent": agent_entry(&stored, &cache),
    }))
}

pub async fn handle_api_a2a_agent_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    Json(request): Json<UpdateA2aAgentRequest>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let _guard = state.maintenance_lock.lock().await;
    let current = state.config.lock().clone();
    let cache = load_card_cache(&current);
    let Some(index) = current
        .a2a
        .agents
        .iter()
        .position(|agent| agent.id == agent_id)
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("unknown A2A agent '{agent_id}'")})),
        )
            .into_response();
    };
    let mut new_config = current.clone();
    let Some(agent) = new_config.a2a.agents.get_mut(index) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "agent index disappeared"})),
        )
            .into_response();
    };
    if let Some(name) = request.name {
        agent.name = name.trim().to_string();
        if agent.name.is_empty() {
            agent.name = agent.id.clone();
        }
    }
    if let Some(trust_level) = request.trust_level {
        let trust_level = trust_level.trim().to_string();
        if let Err(message) = validate_trust_level(&trust_level) {
            return bad_request(message);
        }
        agent.trust_level = trust_level;
    }
    if let Some(skills) = request.allowed_skills {
        let skills = normalized_skills(skills);
        if let Some(card) = snapshot_for(agent, &cache).and_then(|snapshot| snapshot.card.as_ref())
            && let Err(message) = validate_skills_against_card(&skills, card)
        {
            return bad_request(message);
        }
        agent.allowed_skills = skills;
    }
    if let Some(profile) = request.auth_profile {
        let profile = profile.trim().to_string();
        if profile.is_empty() {
            agent.auth_profile = None;
        } else {
            if !new_config.a2a.auth_profiles.contains_key(&profile) {
                return bad_request(format!("auth profile '{profile}' is not configured"));
            }
            agent.auth_profile = Some(profile);
        }
    }
    if let Some(max_task_secs) = request.max_task_secs {
        if max_task_secs == 0 {
            return bad_request("max_task_secs must be at least 1");
        }
        agent.max_task_secs = max_task_secs;
    }
    if let Err(error) = new_config.save() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("failed to save configuration: {error}")})),
        )
            .into_response();
    }
    *state.config.lock() = new_config.clone();
    sync_a2a_tools(&state, &new_config);
    let updated = new_config.a2a.agents[index].clone();
    json_ok(json!({
        "status": "ok",
        "agent": agent_entry(&updated, &cache),
    }))
}

pub async fn handle_api_a2a_agent_refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let _guard = state.maintenance_lock.lock().await;
    let current = state.config.lock().clone();
    let Some(agent) = current
        .a2a
        .agents
        .iter()
        .find(|agent| agent.id == agent_id)
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("unknown A2A agent '{agent_id}'")})),
        )
            .into_response();
    };
    let mut cache = load_card_cache(&current);
    let existing = cache.cards.get(&agent_id).cloned();
    match discover_for_agent(&agent, current.a2a.clone()).await {
        Ok((card, updated_a2a)) => {
            if updated_a2a.allow_private_hosts != current.a2a.allow_private_hosts {
                let mut new_config = current.clone();
                new_config.a2a = updated_a2a;
                new_config.a2a.enabled = current.a2a.enabled;
                if let Err(error) = new_config.save() {
                    tracing::warn!(%error, "failed to persist A2A private-host trust update");
                } else {
                    *state.config.lock() = new_config.clone();
                    sync_a2a_tools(&state, &new_config);
                }
            }
            let snapshot = CardSnapshot {
                agent_card_url: agent.agent_card_url.clone(),
                fetched_at: Some(now_iso()),
                card: Some(card),
                last_error: None,
            };
            cache.cards.insert(agent_id.clone(), snapshot);
            if let Err(error) = save_card_cache(&current, &cache) {
                tracing::warn!(%error, "failed to persist A2A card cache");
            }
            json_ok(json!({
                "status": "ok",
                "agent": agent_entry(&agent, &cache),
            }))
        }
        Err(err) => {
            let snapshot = CardSnapshot {
                agent_card_url: agent.agent_card_url.clone(),
                fetched_at: existing.as_ref().and_then(|value| value.fetched_at.clone()),
                card: existing.and_then(|value| value.card),
                last_error: Some(CardErrorSnapshot {
                    category: err.category().to_string(),
                    message: err.to_string(),
                    at: now_iso(),
                }),
            };
            cache.cards.insert(agent_id.clone(), snapshot);
            if let Err(error) = save_card_cache(&current, &cache) {
                tracing::warn!(%error, "failed to persist A2A card cache");
            }
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "error": err.to_string(),
                    "category": err.category(),
                    "retryable": err.is_retryable(),
                    "agent": agent_entry(&agent, &cache),
                })),
            )
                .into_response()
        }
    }
}

pub async fn handle_api_a2a_agent_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let _guard = state.maintenance_lock.lock().await;
    let current = state.config.lock().clone();
    if !current.a2a.agents.iter().any(|agent| agent.id == agent_id) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("unknown A2A agent '{agent_id}'")})),
        )
            .into_response();
    }
    let mut new_config = current.clone();
    new_config.a2a.agents.retain(|agent| agent.id != agent_id);
    if let Err(error) = new_config.save() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("failed to save configuration: {error}")})),
        )
            .into_response();
    }
    *state.config.lock() = new_config.clone();
    sync_a2a_tools(&state, &new_config);
    let mut cache = load_card_cache(&current);
    cache.cards.remove(&agent_id);
    if let Err(error) = save_card_cache(&new_config, &cache) {
        tracing::warn!(%error, "failed to remove A2A card snapshot");
    }
    json_ok(json!({"status": "ok", "deleted": agent_id}))
}

#[derive(Debug, Default, Deserialize)]
pub struct TaskListQuery {
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub active: Option<bool>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct TaskEventsQuery {
    #[serde(default)]
    pub after_seq: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
pub struct TaskInputRequest {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub auth_retry: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct TaskApproveRequest {
    #[serde(default)]
    pub nonce: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct TaskRejectRequest {
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub nonce: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct TaskPruneRequest {
    #[serde(default)]
    pub older_than_days: Option<u64>,
}

fn task_error_response(error: A2aError) -> Response {
    let status = match error.category() {
        "invalid_arguments" | "invalid_state" => StatusCode::BAD_REQUEST,
        "store_error" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_GATEWAY,
    };
    (
        status,
        Json(json!({
            "error": error.to_string(),
            "category": error.category(),
            "retryable": error.is_retryable(),
        })),
    )
        .into_response()
}

/// GET /api/a2a/tasks — list persisted delegated tasks, newest first.
pub async fn handle_api_a2a_tasks_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TaskListQuery>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let runtime = match crate::a2a_runtime::A2aTaskRuntime::ensure(&state) {
        Ok(runtime) => runtime,
        Err(error) => return task_error_response(error),
    };
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0);
    match runtime.list_tasks_page(
        limit,
        offset,
        query.state.as_deref(),
        query.agent.as_deref(),
        query.active.unwrap_or(false),
    ) {
        Ok((tasks, total)) => json_ok(json!({
            "tasks": tasks,
            "total": total,
            "limit": limit,
            "offset": offset,
        })),
        Err(error) => task_error_response(error),
    }
}

/// GET /api/a2a/tasks/{id} — task record plus event log.
pub async fn handle_api_a2a_task_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<TaskEventsQuery>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let runtime = match crate::a2a_runtime::A2aTaskRuntime::ensure(&state) {
        Ok(runtime) => runtime,
        Err(error) => return task_error_response(error),
    };
    let task = match runtime.get_task(&task_id) {
        Ok(Some(task)) => task,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"error": format!("unknown A2A task '{task_id}'")})),
            )
                .into_response();
        }
        Err(error) => return task_error_response(error),
    };
    match runtime.list_events(&task_id, query.after_seq) {
        Ok(events) => json_ok(json!({"task": task, "events": events})),
        Err(error) => task_error_response(error),
    }
}

/// POST /api/a2a/tasks/{id}/cancel — cancel local and remote task.
pub async fn handle_api_a2a_task_cancel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let runtime = match crate::a2a_runtime::A2aTaskRuntime::ensure(&state) {
        Ok(runtime) => runtime,
        Err(error) => return task_error_response(error),
    };
    match runtime.cancel_task(&task_id).await {
        Ok(task) => json_ok(json!({"status": "ok", "task": task})),
        Err(error) => task_error_response(error),
    }
}

/// POST /api/a2a/tasks/{id}/input — answer input-required or retry auth-required task.
pub async fn handle_api_a2a_task_input(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Json(request): Json<TaskInputRequest>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let runtime = match crate::a2a_runtime::A2aTaskRuntime::ensure(&state) {
        Ok(runtime) => runtime,
        Err(error) => return task_error_response(error),
    };
    match runtime
        .continue_task(&task_id, &request.message, request.auth_retry)
        .await
    {
        Ok(task) => json_ok(json!({"status": "ok", "task": task})),
        Err(error) => task_error_response(error),
    }
}

/// POST /api/a2a/tasks/{id}/approve — approve a task paused for local approval.
pub async fn handle_api_a2a_task_approve(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Json(request): Json<TaskApproveRequest>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let runtime = match crate::a2a_runtime::A2aTaskRuntime::ensure(&state) {
        Ok(runtime) => runtime,
        Err(error) => return task_error_response(error),
    };
    match runtime
        .approve_task(&task_id, request.nonce.as_deref())
        .await
    {
        Ok(task) => json_ok(json!({"status": "ok", "task": task})),
        Err(error) => task_error_response(error),
    }
}

/// POST /api/a2a/tasks/{id}/reject — reject a task paused for local approval.
pub async fn handle_api_a2a_task_reject(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Json(request): Json<TaskRejectRequest>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let runtime = match crate::a2a_runtime::A2aTaskRuntime::ensure(&state) {
        Ok(runtime) => runtime,
        Err(error) => return task_error_response(error),
    };
    match runtime.reject_task(
        &task_id,
        request.reason.as_deref(),
        request.nonce.as_deref(),
    ) {
        Ok(task) => json_ok(json!({"status": "ok", "task": task})),
        Err(error) => task_error_response(error),
    }
}

/// DELETE /api/a2a/tasks/{id} — delete one terminal task and its events.
pub async fn handle_api_a2a_task_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let runtime = match crate::a2a_runtime::A2aTaskRuntime::ensure(&state) {
        Ok(runtime) => runtime,
        Err(error) => return task_error_response(error),
    };
    match runtime.delete_task(&task_id) {
        Ok(true) => json_ok(json!({"status": "ok", "deleted": task_id})),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("unknown A2A task '{task_id}'")})),
        )
            .into_response(),
        Err(error) => task_error_response(error),
    }
}

/// POST /api/a2a/tasks/prune — prune terminal tasks older than N days.
pub async fn handle_api_a2a_tasks_prune(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TaskPruneRequest>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let runtime = match crate::a2a_runtime::A2aTaskRuntime::ensure(&state) {
        Ok(runtime) => runtime,
        Err(error) => return task_error_response(error),
    };
    let days = request.older_than_days.unwrap_or(7);
    match runtime.prune_tasks(days) {
        Ok(deleted) => json_ok(json!({"status": "ok", "deleted": deleted})),
        Err(error) => task_error_response(error),
    }
}
