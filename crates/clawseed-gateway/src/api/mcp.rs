use super::{AppState, require_auth};
use crate::mcp::reload_mcp;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
};
use clawseed_agent::mcp::McpServerStatus;
use clawseed_config::schema::{Config, McpReconnectConfig, McpServerConfig, McpTransport};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, Default)]
pub struct McpServerInput {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub transport: Option<McpTransport>,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub env: Option<BTreeMap<String, String>>,
    pub cwd: Option<String>,
    pub url: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub tool_call_timeout_ms: Option<u64>,
    pub fail_on_startup_error: Option<bool>,
    pub reconnect: Option<McpReconnectConfig>,
}

impl McpServerInput {
    fn apply(self, mut server: McpServerConfig) -> McpServerConfig {
        if let Some(name) = self.name {
            server.name = name.trim().to_string();
        }
        if let Some(enabled) = self.enabled {
            server.enabled = enabled;
        }
        if let Some(transport) = self.transport {
            server.transport = transport;
        }
        if let Some(command) = self.command {
            let trimmed = command.trim();
            server.command = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(args) = self.args {
            server.args = args;
        }
        if let Some(env) = self.env {
            server.env = env;
        }
        if let Some(cwd) = self.cwd {
            let trimmed = cwd.trim();
            server.cwd = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(url) = self.url {
            let trimmed = url.trim();
            server.url = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(headers) = self.headers {
            server.headers = headers;
        }
        if let Some(timeout) = self.tool_call_timeout_ms {
            server.tool_call_timeout_ms = timeout;
        }
        if let Some(fail) = self.fail_on_startup_error {
            server.fail_on_startup_error = fail;
        }
        if let Some(reconnect) = self.reconnect {
            server.reconnect = reconnect;
        }
        server
    }
}

#[derive(Debug, Deserialize)]
pub struct McpToolToggle {
    pub tool: String,
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct McpToolFiltersPatch {
    pub filters: Vec<String>,
}

fn api_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({
            "error": message.into(),
            "code": code,
        })),
    )
        .into_response()
}

fn server_tool_views(state: &AppState, server_name: &str) -> Vec<Value> {
    let registry = &state.tool_registry;
    let mut names = registry.all_tool_names();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let entry = registry.get_entry(&name)?;
            if !matches!(
                &entry.source,
                clawseed_api::tool_registry::ToolSource::Mcp { server } if server == server_name
            ) {
                return None;
            }
            let spec = registry.get_tool_unfiltered(&name).map(|tool| tool.spec());
            Some(json!({
                "name": name,
                "description": spec.as_ref().map(|spec| spec.description.clone()).unwrap_or_default(),
                "parameters": spec.as_ref().map(|spec| spec.parameters.clone()).unwrap_or_else(|| json!({})),
                "enabled": registry.is_tool_enabled(&name),
            }))
        })
        .collect()
}

fn server_view(
    state: &AppState,
    config: &McpServerConfig,
    status: Option<&McpServerStatus>,
) -> Value {
    let configured_env: Vec<&String> = config.env.keys().collect();
    let configured_headers: Vec<&String> = config.headers.keys().collect();
    let tool_filters = state
        .config
        .lock()
        .agent
        .mcp_tool_filters
        .get(&config.name)
        .cloned()
        .unwrap_or_default();
    json!({
        "name": config.name,
        "enabled": config.enabled,
        "transport": config.transport,
        "command": config.command,
        "args": config.args,
        "cwd": config.cwd,
        "url": config.url,
        "env_configured": !config.env.is_empty(),
        "headers_configured": !config.headers.is_empty(),
        "configured_env": configured_env,
        "configured_headers": configured_headers,
        "tool_call_timeout_ms": config.tool_call_timeout_ms,
        "fail_on_startup_error": config.fail_on_startup_error,
        "reconnect": config.reconnect,
        "status": status.map(|status| status.state),
        "tool_count": status.map(|status| status.tool_count).unwrap_or(0),
        "supports_resources": status.map(|status| status.supports_resources).unwrap_or(false),
        "supports_prompts": status.map(|status| status.supports_prompts).unwrap_or(false),
        "last_error": status.and_then(|status| status.last_error.clone()),
        "tool_filters": tool_filters,
        "tools": server_tool_views(state, &config.name),
    })
}

fn current_statuses(state: &AppState) -> Vec<McpServerStatus> {
    let registry = state.mcp_registry.read().clone();
    registry.server_statuses()
}

#[allow(clippy::result_large_err)]
async fn persist_and_reload(
    state: &AppState,
    new_config: Config,
    previous_config: Config,
) -> Result<(), Response> {
    if let Err(error) = new_config.validate() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "invalid-config",
            format!("Invalid config: {error}"),
        ));
    }
    if let Err(error) = new_config.save() {
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "write-failed",
            format!("Failed to save config: {error}"),
        ));
    }
    *state.config.lock() = new_config;
    if let Err(error) = reload_mcp(state).await {
        let _ = previous_config.save();
        *state.config.lock() = previous_config;
        return Err(api_error(
            StatusCode::BAD_GATEWAY,
            "connect-failed",
            format!("MCP reload failed; previous config restored: {error:#}"),
        ));
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
fn persist_tool_filters(
    state: &AppState,
    new_config: Config,
    previous_config: Config,
) -> Result<(), Response> {
    if let Err(error) = new_config.save() {
        let _ = previous_config.save();
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "write-failed",
            format!("Failed to save config: {error}"),
        ));
    }
    let filters = new_config.agent.mcp_tool_filters.clone();
    *state.config.lock() = new_config;
    if let Some(registry) = state
        .tool_registry
        .as_any()
        .downcast_ref::<clawseed_agent::tool_registry::DefaultToolRegistry>()
    {
        registry.update_mcp_filters(filters);
    }
    state
        .tools_epoch
        .fetch_add(1, std::sync::atomic::Ordering::Release);
    Ok(())
}

/// GET /api/mcp/servers — list configured MCP servers and connection state.
pub async fn handle_api_mcp_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let config = state.config.lock().clone();
    let statuses = current_statuses(&state);
    let servers: Vec<Value> = config
        .mcp
        .servers
        .iter()
        .map(|server| {
            let status = statuses.iter().find(|status| status.name == server.name);
            server_view(&state, server, status)
        })
        .collect();
    Json(json!({
        "enabled": config.mcp.enabled,
        "deferred_loading": config.mcp.deferred_loading,
        "servers": servers,
    }))
    .into_response()
}

/// POST /api/mcp/servers — add one MCP server, persist, and connect.
pub async fn handle_api_mcp_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<McpServerInput>,
) -> Response {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let name = input
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let Some(name) = name else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "invalid-config",
            "MCP server name is required",
        );
    };
    let previous = state.config.lock().clone();
    if previous
        .mcp
        .servers
        .iter()
        .any(|server| server.name == name)
    {
        return api_error(
            StatusCode::CONFLICT,
            "duplicate-name",
            format!("MCP server '{name}' already exists"),
        );
    }
    let mut new_config = previous.clone();
    let server = input.apply(McpServerConfig {
        name,
        ..Default::default()
    });
    if server.enabled {
        new_config.mcp.enabled = true;
    }
    new_config.mcp.servers.push(server.clone());
    if let Err(response) = persist_and_reload(&state, new_config.clone(), previous).await {
        return response;
    }
    let statuses = current_statuses(&state);
    let status = statuses.iter().find(|status| status.name == server.name);
    let configured = new_config
        .mcp
        .servers
        .iter()
        .find(|candidate| candidate.name == server.name)
        .unwrap_or(&server);
    (
        StatusCode::CREATED,
        Json(json!({
            "status": "ok",
            "server": server_view(&state, configured, status),
        })),
    )
        .into_response()
}

/// PUT /api/mcp/servers/{name} — update one MCP server and reconnect.
pub async fn handle_api_mcp_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(input): Json<McpServerInput>,
) -> Response {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    if let Some(input_name) = input.name.as_deref()
        && input_name.trim() != name
    {
        return api_error(
            StatusCode::BAD_REQUEST,
            "invalid-config",
            "MCP server name cannot be changed by update; delete and recreate instead",
        );
    }
    let previous = state.config.lock().clone();
    let Some(index) = previous
        .mcp
        .servers
        .iter()
        .position(|server| server.name == name)
    else {
        return api_error(
            StatusCode::NOT_FOUND,
            "not-found",
            format!("MCP server '{name}' not found"),
        );
    };
    let mut new_config = previous.clone();
    let updated = input.apply(previous.mcp.servers[index].clone());
    if updated.enabled {
        new_config.mcp.enabled = true;
    }
    new_config.mcp.servers[index] = updated.clone();
    if let Err(response) = persist_and_reload(&state, new_config, previous).await {
        return response;
    }
    let statuses = current_statuses(&state);
    let status = statuses.iter().find(|status| status.name == updated.name);
    Json(json!({
        "status": "ok",
        "server": server_view(&state, &updated, status),
    }))
    .into_response()
}

/// DELETE /api/mcp/servers/{name} — remove an MCP server and disconnect it.
pub async fn handle_api_mcp_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let previous = state.config.lock().clone();
    let Some(index) = previous
        .mcp
        .servers
        .iter()
        .position(|server| server.name == name)
    else {
        return api_error(
            StatusCode::NOT_FOUND,
            "not-found",
            format!("MCP server '{name}' not found"),
        );
    };
    let mut new_config = previous.clone();
    new_config.mcp.servers.remove(index);
    new_config.agent.mcp_tool_filters.remove(&name);
    if let Err(response) = persist_and_reload(&state, new_config, previous).await {
        return response;
    }
    Json(json!({"status": "ok", "name": name})).into_response()
}

/// POST /api/mcp/servers/{name}/reconnect — reconnect one MCP server.
pub async fn handle_api_mcp_reconnect(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let Some(server) = state
        .config
        .lock()
        .mcp
        .servers
        .iter()
        .find(|server| server.name == name)
        .cloned()
    else {
        return api_error(
            StatusCode::NOT_FOUND,
            "not-found",
            format!("MCP server '{name}' not found"),
        );
    };
    let registry = state.mcp_registry.read().clone();
    let status = match registry.reconnect_server(&name).await {
        Ok(status) => status,
        Err(error) => {
            return api_error(
                StatusCode::BAD_GATEWAY,
                "connect-failed",
                format!("MCP reconnect failed: {error:#}"),
            );
        }
    };
    Json(json!({
        "status": "ok",
        "server": server_view(&state, &server, Some(&status)),
    }))
    .into_response()
}

/// POST /api/mcp/reload — reconnect all configured MCP servers.
pub async fn handle_api_mcp_reload(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let registry = match reload_mcp(&state).await {
        Ok(registry) => registry,
        Err(error) => {
            return api_error(
                StatusCode::BAD_GATEWAY,
                "connect-failed",
                format!("MCP reload failed: {error:#}"),
            );
        }
    };
    let config = state.config.lock().clone();
    let statuses = registry.server_statuses();
    let servers: Vec<Value> = config
        .mcp
        .servers
        .iter()
        .map(|server| {
            let status = statuses.iter().find(|status| status.name == server.name);
            server_view(&state, server, status)
        })
        .collect();
    Json(json!({
        "status": "ok",
        "servers": servers,
    }))
    .into_response()
}

/// PATCH /api/mcp/servers/{name}/tools — enable or disable one MCP tool.
pub async fn handle_api_mcp_toggle_tool(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<McpToolToggle>,
) -> Response {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let previous = state.config.lock().clone();
    let Some(server) = previous
        .mcp
        .servers
        .iter()
        .find(|server| server.name == name)
        .cloned()
    else {
        return api_error(
            StatusCode::NOT_FOUND,
            "not-found",
            format!("MCP server '{name}' not found"),
        );
    };
    let prefix = format!("mcp__{name}__");
    let Some(short) = body.tool.strip_prefix(&prefix).map(str::to_string) else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "invalid-tool",
            format!(
                "Tool '{}' does not belong to MCP server '{name}'",
                body.tool
            ),
        );
    };
    if short.is_empty() {
        return api_error(
            StatusCode::BAD_REQUEST,
            "invalid-tool",
            "Tool name is empty",
        );
    }
    let mut new_config = previous.clone();
    let filters = new_config
        .agent
        .mcp_tool_filters
        .entry(name.clone())
        .or_default();
    if body.enabled {
        filters.retain(|pattern| pattern.strip_prefix('!') != Some(short.as_str()));
        let has_positive = filters.iter().any(|pattern| !pattern.starts_with('!'));
        if has_positive
            && !filters
                .iter()
                .filter(|pattern| !pattern.starts_with('!'))
                .any(|pattern| pattern == &short || pattern == "*")
        {
            filters.push(short);
        }
    } else {
        let negated = format!("!{short}");
        if !filters.iter().any(|pattern| pattern == &negated) {
            filters.push(negated);
        }
    }
    if filters.is_empty() {
        new_config.agent.mcp_tool_filters.remove(&name);
    }
    if let Err(response) = persist_tool_filters(&state, new_config, previous) {
        return response;
    }
    let statuses = current_statuses(&state);
    let status = statuses.iter().find(|status| status.name == name);
    Json(json!({
        "status": "ok",
        "server": server_view(&state, &server, status),
    }))
    .into_response()
}

/// PUT /api/mcp/servers/{name}/tool-filters — replace raw filter patterns.
pub async fn handle_api_mcp_set_tool_filters(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<McpToolFiltersPatch>,
) -> Response {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let previous = state.config.lock().clone();
    let Some(server) = previous
        .mcp
        .servers
        .iter()
        .find(|server| server.name == name)
        .cloned()
    else {
        return api_error(
            StatusCode::NOT_FOUND,
            "not-found",
            format!("MCP server '{name}' not found"),
        );
    };
    let mut new_config = previous.clone();
    let filters: Vec<String> = body
        .filters
        .into_iter()
        .map(|pattern| pattern.trim().to_string())
        .filter(|pattern| !pattern.is_empty())
        .collect();
    if filters.is_empty() {
        new_config.agent.mcp_tool_filters.remove(&name);
    } else {
        new_config
            .agent
            .mcp_tool_filters
            .insert(name.clone(), filters);
    }
    if let Err(response) = persist_tool_filters(&state, new_config, previous) {
        return response;
    }
    let statuses = current_statuses(&state);
    let status = statuses.iter().find(|status| status.name == name);
    Json(json!({
        "status": "ok",
        "server": server_view(&state, &server, status),
    }))
    .into_response()
}
