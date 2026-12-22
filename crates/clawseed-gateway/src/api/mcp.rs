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

fn server_view(config: &McpServerConfig, status: Option<&McpServerStatus>) -> Value {
    let configured_env: Vec<&String> = config.env.keys().collect();
    let configured_headers: Vec<&String> = config.headers.keys().collect();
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
        "last_error": status.and_then(|status| status.last_error.clone()),
    })
}

fn current_statuses(state: &AppState) -> Vec<McpServerStatus> {
    let registry = state.mcp_registry.read().clone();
    registry.server_statuses()
}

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
            server_view(server, status)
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
            "server": server_view(configured, status),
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
        "server": server_view(&updated, status),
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
    if let Err(response) = persist_and_reload(&state, new_config, previous).await {
        return response;
    }
    Json(json!({"status": "ok", "name": name})).into_response()
}

/// POST /api/mcp/servers/{name}/reconnect — reconnect configured MCP servers.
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
    let registry = match reload_mcp(&state).await {
        Ok(registry) => registry,
        Err(error) => {
            return api_error(
                StatusCode::BAD_GATEWAY,
                "connect-failed",
                format!("MCP reconnect failed: {error:#}"),
            );
        }
    };
    let statuses = registry.server_statuses();
    let status = statuses.iter().find(|status| status.name == name);
    Json(json!({
        "status": "ok",
        "server": server_view(&server, status),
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
            server_view(server, status)
        })
        .collect();
    Json(json!({
        "status": "ok",
        "servers": servers,
    }))
    .into_response()
}
