//! MCP (Model Context Protocol) client support.
//!
//! [`McpRegistry`] connects configured MCP servers, discovers their tools,
//! resources, and prompts, and exposes them through the regular [`Tool`] trait.
//! Tool calls always flow through the agent registry, hooks, approvals, and
//! security policy.

pub mod client;

pub use client::{MCP_PROTOCOL_VERSION, McpClient, McpToolDef};

use base64::Engine as _;
use clawseed_api::media::MediaRef;
use clawseed_api::tool::{Tool, ToolResult, ToolSpec};
use clawseed_api::tool_context::ToolContext;
use clawseed_api::tool_registry::ToolSource;
use clawseed_config::schema::{McpServerConfig, McpTransport};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_TOOL_TEXT_CHARS: usize = 256 * 1024;
const MAX_SEARCH_RESULTS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum McpServerState {
    Connected,
    Failed,
    Disabled,
}

/// Observable state of one configured MCP server.
#[derive(Debug, Clone, Serialize)]
pub struct McpServerStatus {
    pub name: String,
    pub transport: McpTransport,
    pub enabled: bool,
    pub state: McpServerState,
    pub tool_count: usize,
    pub supports_resources: bool,
    pub supports_prompts: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

struct McpServerRuntime {
    status: McpServerStatus,
    client: Option<Arc<McpClient>>,
    reconnect_attempts: u32,
    next_retry: Option<Instant>,
}

struct McpServerEntry {
    config: McpServerConfig,
    runtime: parking_lot::Mutex<McpServerRuntime>,
}

#[derive(Clone)]
enum McpOperation {
    Tool(String),
    ListResources,
    ReadResource,
    ListResourceTemplates,
    ListPrompts,
    GetPrompt,
}

#[derive(Clone)]
struct McpToolRoute {
    server: String,
    def: ToolSpec,
    operation: McpOperation,
}

struct ConnectedServer {
    client: Arc<McpClient>,
    defs: Vec<McpToolDef>,
    supports_resources: bool,
    supports_prompts: bool,
}

/// Registry of connected MCP servers and their discovered capabilities.
pub struct McpRegistry {
    servers: Vec<Arc<McpServerEntry>>,
    tools: parking_lot::RwLock<HashMap<String, McpToolRoute>>,
    sorted_tool_names: parking_lot::RwLock<Vec<String>>,
    workspace: Option<PathBuf>,
}

impl McpRegistry {
    pub fn empty() -> Self {
        Self {
            servers: Vec::new(),
            tools: parking_lot::RwLock::new(HashMap::new()),
            sorted_tool_names: parking_lot::RwLock::new(Vec::new()),
            workspace: None,
        }
    }

    /// Represent configured servers while the global `[mcp] enabled` switch is
    /// off: nothing is connected and every server reports `disabled`.
    pub fn disabled(servers: &[McpServerConfig]) -> Self {
        Self {
            servers: servers
                .iter()
                .map(|config| {
                    Arc::new(McpServerEntry {
                        config: config.clone(),
                        runtime: parking_lot::Mutex::new(McpServerRuntime {
                            status: McpServerStatus {
                                name: config.name.clone(),
                                transport: config.transport,
                                enabled: config.enabled,
                                state: McpServerState::Disabled,
                                tool_count: 0,
                                supports_resources: false,
                                supports_prompts: false,
                                last_error: None,
                            },
                            client: None,
                            reconnect_attempts: 0,
                            next_retry: None,
                        }),
                    })
                })
                .collect(),
            tools: parking_lot::RwLock::new(HashMap::new()),
            sorted_tool_names: parking_lot::RwLock::new(Vec::new()),
            workspace: None,
        }
    }

    pub async fn connect_all(servers: &[McpServerConfig]) -> anyhow::Result<Self> {
        Self::connect_all_with_workspace(servers, None).await
    }

    /// Connect every enabled server. Optional servers (`fail_on_startup_error =
    /// false`) that fail are recorded as failed and skipped; a required server
    /// failure returns an error.
    pub async fn connect_all_with_workspace(
        servers: &[McpServerConfig],
        workspace: Option<&Path>,
    ) -> anyhow::Result<Self> {
        let mut entries: Vec<Arc<McpServerEntry>> = Vec::with_capacity(servers.len());
        let mut routes: HashMap<String, McpToolRoute> = HashMap::new();
        for config in servers {
            if !config.enabled {
                entries.push(Arc::new(McpServerEntry {
                    config: config.clone(),
                    runtime: parking_lot::Mutex::new(McpServerRuntime {
                        status: McpServerStatus {
                            name: config.name.clone(),
                            transport: config.transport,
                            enabled: false,
                            state: McpServerState::Disabled,
                            tool_count: 0,
                            supports_resources: false,
                            supports_prompts: false,
                            last_error: None,
                        },
                        client: None,
                        reconnect_attempts: 0,
                        next_retry: None,
                    }),
                }));
                continue;
            }
            match connect_server(config, workspace).await {
                Ok(connected) => {
                    let mut server_routes = Vec::new();
                    insert_server_routes(&mut routes, &mut server_routes, config, &connected);
                    tracing::info!(
                        server = %config.name,
                        transport = ?config.transport,
                        tools = server_routes.len(),
                        resources = connected.supports_resources,
                        prompts = connected.supports_prompts,
                        "MCP server connected"
                    );
                    let tool_count = server_routes.len();
                    entries.push(Arc::new(McpServerEntry {
                        config: config.clone(),
                        runtime: parking_lot::Mutex::new(McpServerRuntime {
                            status: McpServerStatus {
                                name: config.name.clone(),
                                transport: config.transport,
                                enabled: true,
                                state: McpServerState::Connected,
                                tool_count,
                                supports_resources: connected.supports_resources,
                                supports_prompts: connected.supports_prompts,
                                last_error: None,
                            },
                            client: Some(connected.client),
                            reconnect_attempts: 0,
                            next_retry: None,
                        }),
                    }));
                }
                Err(error) => {
                    let message = format!("{error:#}");
                    if config.fail_on_startup_error {
                        anyhow::bail!("MCP server '{}' failed to start: {message}", config.name);
                    }
                    tracing::warn!(
                        server = %config.name,
                        error = %message,
                        "MCP server failed to connect; skipping"
                    );
                    entries.push(Arc::new(McpServerEntry {
                        config: config.clone(),
                        runtime: parking_lot::Mutex::new(McpServerRuntime {
                            status: McpServerStatus {
                                name: config.name.clone(),
                                transport: config.transport,
                                enabled: true,
                                state: McpServerState::Failed,
                                tool_count: 0,
                                supports_resources: false,
                                supports_prompts: false,
                                last_error: Some(message),
                            },
                            client: None,
                            reconnect_attempts: 0,
                            next_retry: None,
                        }),
                    }));
                }
            }
        }
        let mut sorted_tool_names: Vec<String> = routes.keys().cloned().collect();
        sorted_tool_names.sort();
        Ok(Self {
            servers: entries,
            tools: parking_lot::RwLock::new(routes),
            sorted_tool_names: parking_lot::RwLock::new(sorted_tool_names),
            workspace: workspace.map(Path::to_path_buf),
        })
    }

    pub fn tool_names(&self) -> Vec<String> {
        self.sorted_tool_names.read().clone()
    }

    pub fn get_tool_def(&self, name: &str) -> Option<ToolSpec> {
        self.tools.read().get(name).map(|route| route.def.clone())
    }

    pub fn tool_server(&self, name: &str) -> Option<String> {
        self.tools
            .read()
            .get(name)
            .map(|route| route.server.clone())
    }

    pub fn server_count(&self) -> usize {
        self.servers.len()
    }

    pub fn server_statuses(&self) -> Vec<McpServerStatus> {
        self.servers
            .iter()
            .map(|entry| entry.runtime.lock().status.clone())
            .collect()
    }

    fn server_entry(&self, name: &str) -> Option<Arc<McpServerEntry>> {
        self.servers
            .iter()
            .find(|entry| entry.config.name == name)
            .cloned()
    }

    fn unavailable_error(entry: &McpServerEntry) -> anyhow::Error {
        let runtime = entry.runtime.lock();
        let detail = runtime
            .status
            .last_error
            .as_deref()
            .map(|error| format!(": {error}"))
            .unwrap_or_default();
        anyhow::anyhow!("MCP server '{}' is unavailable{detail}", entry.config.name)
    }

    async fn reconnect_entry(
        &self,
        entry: &Arc<McpServerEntry>,
        update_routes: bool,
    ) -> anyhow::Result<Arc<McpClient>> {
        if !entry.config.enabled {
            anyhow::bail!("MCP server '{}' is disabled", entry.config.name);
        }
        match connect_server(&entry.config, self.workspace.as_deref()).await {
            Ok(connected) => {
                let tool_count = if update_routes {
                    let mut routes = self.tools.write();
                    routes.retain(|_, route| route.server != entry.config.name);
                    let mut names = Vec::new();
                    insert_server_routes(&mut routes, &mut names, &entry.config, &connected);
                    let mut sorted: Vec<String> = routes.keys().cloned().collect();
                    sorted.sort();
                    *self.sorted_tool_names.write() = sorted;
                    names.len()
                } else {
                    connected.defs.len()
                };
                {
                    let mut runtime = entry.runtime.lock();
                    runtime.status.state = McpServerState::Connected;
                    runtime.status.tool_count = tool_count;
                    runtime.status.supports_resources = connected.supports_resources;
                    runtime.status.supports_prompts = connected.supports_prompts;
                    runtime.status.last_error = None;
                    runtime.client = Some(Arc::clone(&connected.client));
                    runtime.reconnect_attempts = 0;
                    runtime.next_retry = None;
                }
                Ok(connected.client)
            }
            Err(error) => {
                let message = format!("{error:#}");
                let mut runtime = entry.runtime.lock();
                runtime.reconnect_attempts = runtime.reconnect_attempts.saturating_add(1);
                let delay_ms = entry
                    .config
                    .reconnect
                    .initial_delay_ms
                    .saturating_mul(1u64 << runtime.reconnect_attempts.min(10))
                    .min(entry.config.reconnect.max_delay_ms.max(1));
                runtime.next_retry = Some(Instant::now() + Duration::from_millis(delay_ms));
                runtime.status.state = McpServerState::Failed;
                runtime.status.last_error = Some(message);
                runtime.client = None;
                Err(anyhow::anyhow!(
                    "MCP server '{}' reconnect failed",
                    entry.config.name
                ))
            }
        }
    }

    /// Reconnect one server in place, updating its routes and status.
    pub async fn reconnect_server(&self, name: &str) -> anyhow::Result<McpServerStatus> {
        let entry = self
            .server_entry(name)
            .ok_or_else(|| anyhow::anyhow!("MCP server '{name}' not found"))?;
        self.reconnect_entry(&entry, true).await?;
        Ok(entry.runtime.lock().status.clone())
    }

    async fn refresh_entry_tools(&self, entry: &McpServerEntry, client: &Arc<McpClient>) {
        match client.list_tools().await {
            Ok(defs) => {
                let supports_resources = client.supports_capability("resources").await;
                let supports_prompts = client.supports_capability("prompts").await;
                let connected = ConnectedServer {
                    client: Arc::clone(client),
                    defs,
                    supports_resources,
                    supports_prompts,
                };
                let mut routes = self.tools.write();
                routes.retain(|_, route| route.server != entry.config.name);
                let mut names = Vec::new();
                insert_server_routes(&mut routes, &mut names, &entry.config, &connected);
                let mut sorted: Vec<String> = routes.keys().cloned().collect();
                sorted.sort();
                *self.sorted_tool_names.write() = sorted;
                let mut runtime = entry.runtime.lock();
                runtime.status.tool_count = names.len();
                runtime.status.supports_resources = supports_resources;
                runtime.status.supports_prompts = supports_prompts;
            }
            Err(error) => {
                tracing::warn!(
                    server = %entry.config.name,
                    error = %error,
                    "Failed to refresh MCP tools after list_changed notification"
                );
            }
        }
    }

    /// Execute an MCP tool or synthetic resource/prompt operation.
    pub async fn execute_tool(
        &self,
        name: &str,
        arguments: Value,
        ctx: &dyn ToolContext,
    ) -> anyhow::Result<ToolResult> {
        let route = self
            .tools
            .read()
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown MCP tool '{name}'"))?;
        let entry = self
            .server_entry(&route.server)
            .ok_or_else(|| anyhow::anyhow!("MCP server '{}' is not configured", route.server))?;
        let client = {
            let runtime = entry.runtime.lock();
            runtime.client.clone()
        }
        .ok_or_else(|| Self::unavailable_error(&entry))?;

        let first = self
            .execute_on_client(&route, &client, arguments.clone(), ctx)
            .await;
        if first.is_ok() && client.take_tools_changed() {
            self.refresh_entry_tools(&entry, &client).await;
        }
        match first {
            Ok(result) => Ok(result),
            Err(first_error) if entry.config.reconnect.enabled => {
                let should_try = {
                    let runtime = entry.runtime.lock();
                    runtime
                        .next_retry
                        .is_none_or(|retry_at| Instant::now() >= retry_at)
                };
                if !should_try {
                    return Err(first_error);
                }
                match self.reconnect_entry(&entry, true).await {
                    Ok(new_client) => self
                        .execute_on_client(&route, &new_client, arguments, ctx)
                        .await
                        .map_err(|retry_error| {
                            anyhow::anyhow!(
                                "MCP request failed ({first_error:#}); retry after reconnect failed: {retry_error:#}"
                            )
                        }),
                    Err(reconnect_error) => Err(anyhow::anyhow!(
                        "MCP request failed ({first_error:#}); {reconnect_error:#}"
                    )),
                }
            }
            Err(error) => Err(error),
        }
    }

    async fn execute_on_client(
        &self,
        route: &McpToolRoute,
        client: &Arc<McpClient>,
        arguments: Value,
        ctx: &dyn ToolContext,
    ) -> anyhow::Result<ToolResult> {
        match &route.operation {
            McpOperation::Tool(tool) => {
                let result = client.call_tool(tool, arguments).await?;
                map_tool_result(&route.server, tool, result, ctx).await
            }
            McpOperation::ListResources => {
                let resources = client.list_resources().await?;
                Ok(json_result(resources))
            }
            McpOperation::ListResourceTemplates => {
                let templates = client.list_resource_templates().await?;
                Ok(json_result(templates))
            }
            McpOperation::ReadResource => {
                let uri = arguments
                    .get("uri")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|uri| !uri.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("read_resource requires a non-empty uri"))?;
                let result = client.read_resource(uri).await?;
                map_resource_result(&route.server, result, ctx).await
            }
            McpOperation::ListPrompts => {
                let prompts = client.list_prompts().await?;
                Ok(json_result(prompts))
            }
            McpOperation::GetPrompt => {
                let name = arguments
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("get_prompt requires a non-empty name"))?;
                let prompt_arguments = arguments
                    .get("arguments")
                    .filter(|value| !value.is_null())
                    .cloned();
                if let Some(arguments) = &prompt_arguments
                    && !arguments.is_object()
                {
                    anyhow::bail!("get_prompt arguments must be an object");
                }
                let result = client.get_prompt(name, prompt_arguments).await?;
                map_prompt_result(&route.server, result, ctx).await
            }
        }
    }

    /// Raw JSON-RPC tool call, kept for direct callers and tests.
    pub async fn call_tool(&self, name: &str, arguments: Value) -> anyhow::Result<Value> {
        let route = self
            .tools
            .read()
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown MCP tool '{name}'"))?;
        let McpOperation::Tool(tool) = route.operation else {
            anyhow::bail!("MCP tool '{name}' is not a raw tools/call route");
        };
        let entry = self
            .server_entry(&route.server)
            .ok_or_else(|| anyhow::anyhow!("MCP server '{}' is not configured", route.server))?;
        let client = entry
            .runtime
            .lock()
            .client
            .clone()
            .ok_or_else(|| Self::unavailable_error(&entry))?;
        client.call_tool(&tool, arguments).await
    }

    fn connected_client(&self, server: &str) -> anyhow::Result<Arc<McpClient>> {
        let entry = self
            .server_entry(server)
            .ok_or_else(|| anyhow::anyhow!("MCP server '{server}' is not configured"))?;
        entry
            .runtime
            .lock()
            .client
            .clone()
            .ok_or_else(|| Self::unavailable_error(&entry))
    }

    pub async fn list_resources_for(&self, server: &str) -> anyhow::Result<Value> {
        self.connected_client(server)?.list_resources().await
    }

    pub async fn list_resource_templates_for(&self, server: &str) -> anyhow::Result<Value> {
        self.connected_client(server)?
            .list_resource_templates()
            .await
    }

    pub async fn read_resource_for(&self, server: &str, uri: &str) -> anyhow::Result<Value> {
        self.connected_client(server)?.read_resource(uri).await
    }

    pub async fn list_prompts_for(&self, server: &str) -> anyhow::Result<Value> {
        self.connected_client(server)?.list_prompts().await
    }

    pub async fn get_prompt_for(
        &self,
        server: &str,
        name: &str,
        arguments: Option<Value>,
    ) -> anyhow::Result<Value> {
        self.connected_client(server)?
            .get_prompt(name, arguments)
            .await
    }

    /// Build ready-to-register tool instances tagged with their MCP source.
    pub fn build_tools(self: &Arc<Self>) -> Vec<(Arc<dyn Tool>, ToolSource)> {
        let names = self.tool_names();
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            let Some(def) = self.get_tool_def(&name) else {
                continue;
            };
            let Some(server) = self.tool_server(&name) else {
                continue;
            };
            let wrapper: Arc<dyn Tool> = Arc::new(McpToolWrapper::new(name, def, Arc::clone(self)));
            out.push((wrapper, ToolSource::Mcp { server }));
        }
        out
    }
}

async fn connect_server(
    config: &McpServerConfig,
    workspace: Option<&Path>,
) -> anyhow::Result<ConnectedServer> {
    let (client, defs) = client::connect_config(config, workspace).await?;
    let supports_resources = client.supports_capability("resources").await;
    let supports_prompts = client.supports_capability("prompts").await;
    Ok(ConnectedServer {
        client,
        defs,
        supports_resources,
        supports_prompts,
    })
}

fn insert_server_routes(
    routes: &mut HashMap<String, McpToolRoute>,
    names: &mut Vec<String>,
    config: &McpServerConfig,
    connected: &ConnectedServer,
) {
    for def in &connected.defs {
        let full_name = qualified_tool_name(&config.name, &def.name);
        if routes.contains_key(&full_name) {
            tracing::warn!(
                server = %config.name,
                tool = %def.name,
                "MCP tool name conflicts with an existing MCP tool; skipping"
            );
            continue;
        }
        let spec = ToolSpec {
            name: full_name.clone(),
            description: tool_description(&config.name, def),
            parameters: def.input_schema.clone(),
        };
        routes.insert(
            full_name.clone(),
            McpToolRoute {
                server: config.name.clone(),
                def: spec,
                operation: McpOperation::Tool(def.name.clone()),
            },
        );
        names.push(full_name);
    }
    if connected.supports_resources {
        add_synthetic(
            routes,
            names,
            config,
            "list_resources",
            "List available resources from this MCP server",
            json!({"type": "object", "properties": {}}),
            McpOperation::ListResources,
        );
        add_synthetic(
            routes,
            names,
            config,
            "read_resource",
            "Read one MCP resource by URI",
            json!({
                "type": "object",
                "properties": {"uri": {"type": "string", "description": "Resource URI"}},
                "required": ["uri"]
            }),
            McpOperation::ReadResource,
        );
        add_synthetic(
            routes,
            names,
            config,
            "list_resource_templates",
            "List MCP resource URI templates from this server",
            json!({"type": "object", "properties": {}}),
            McpOperation::ListResourceTemplates,
        );
    }
    if connected.supports_prompts {
        add_synthetic(
            routes,
            names,
            config,
            "list_prompts",
            "List available prompts from this MCP server",
            json!({"type": "object", "properties": {}}),
            McpOperation::ListPrompts,
        );
        add_synthetic(
            routes,
            names,
            config,
            "get_prompt",
            "Render one MCP prompt by name",
            json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Prompt name"},
                    "arguments": {"type": "object", "description": "Prompt arguments"}
                },
                "required": ["name"]
            }),
            McpOperation::GetPrompt,
        );
    }
}

fn add_synthetic(
    routes: &mut HashMap<String, McpToolRoute>,
    names: &mut Vec<String>,
    config: &McpServerConfig,
    suffix: &str,
    description: &str,
    parameters: Value,
    operation: McpOperation,
) {
    let full_name = qualified_tool_name(&config.name, suffix);
    if routes.contains_key(&full_name) {
        tracing::warn!(
            server = %config.name,
            tool = %full_name,
            "MCP synthetic tool name conflicts with an existing tool; skipping"
        );
        return;
    }
    let spec = ToolSpec {
        name: full_name.clone(),
        description: format!("MCP tool {}.{}: {description}", config.name, suffix),
        parameters,
    };
    routes.insert(
        full_name.clone(),
        McpToolRoute {
            server: config.name.clone(),
            def: spec,
            operation,
        },
    );
    names.push(full_name);
}

pub fn sanitize_segment(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

pub fn qualified_tool_name(server: &str, tool: &str) -> String {
    format!(
        "mcp__{}__{}",
        sanitize_segment(server),
        sanitize_segment(tool)
    )
}

fn tool_description(server: &str, def: &McpToolDef) -> String {
    let description = def.description.trim();
    if description.is_empty() {
        format!("MCP tool {server}.{}", def.name)
    } else {
        format!("MCP tool {server}.{}: {description}", def.name)
    }
}

/// Build standalone tool wrappers for a session-scoped client (used by ACP).
pub fn tools_for_client(
    server: &str,
    client: Arc<McpClient>,
    defs: Vec<McpToolDef>,
) -> Vec<Box<dyn Tool>> {
    let mut seen = std::collections::HashSet::new();
    let mut tools: Vec<Box<dyn Tool>> = Vec::new();
    for def in defs {
        let name = qualified_tool_name(server, &def.name);
        if !seen.insert(name.clone()) {
            continue;
        }
        tools.push(Box::new(McpToolWrapper::from_client(
            server,
            &def,
            Arc::clone(&client),
        )));
    }
    tools
}

enum ToolBackend {
    Registry {
        registry: Arc<McpRegistry>,
        name: String,
    },
    Client {
        client: Arc<McpClient>,
        server: String,
        tool: String,
    },
}

/// MCP tool adapted to the ClawSeed [`Tool`] trait.
pub struct McpToolWrapper {
    name: String,
    spec: ToolSpec,
    backend: ToolBackend,
}

impl McpToolWrapper {
    pub fn new(name: String, def: ToolSpec, registry: Arc<McpRegistry>) -> Self {
        Self {
            spec: ToolSpec {
                name: name.clone(),
                description: def.description,
                parameters: def.parameters,
            },
            backend: ToolBackend::Registry {
                registry,
                name: name.clone(),
            },
            name,
        }
    }

    pub fn from_client(server: &str, def: &McpToolDef, client: Arc<McpClient>) -> Self {
        let name = qualified_tool_name(server, &def.name);
        let spec = ToolSpec {
            name: name.clone(),
            description: tool_description(server, def),
            parameters: def.input_schema.clone(),
        };
        Self {
            name,
            spec,
            backend: ToolBackend::Client {
                client,
                server: server.to_string(),
                tool: def.name.clone(),
            },
        }
    }
}

#[async_trait::async_trait]
impl Tool for McpToolWrapper {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.spec.description
    }

    fn parameters_schema(&self) -> Value {
        self.spec.parameters.clone()
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        match &self.backend {
            ToolBackend::Registry { registry, name } => {
                registry.execute_tool(name, args, ctx).await
            }
            ToolBackend::Client {
                client,
                server,
                tool,
            } => {
                let result = client.call_tool(tool, args).await?;
                map_tool_result(server, tool, result, ctx).await
            }
        }
    }
}

fn json_result(value: Value) -> ToolResult {
    let mut output = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    let chars: Vec<char> = output.chars().collect();
    if chars.len() > MAX_TOOL_TEXT_CHARS {
        output = chars.into_iter().take(MAX_TOOL_TEXT_CHARS).collect();
        output.push_str("\n\n[Output truncated]");
    }
    ToolResult {
        media: Vec::new(),
        success: true,
        output,
        error: None,
        presentation: None,
    }
}

async fn admit_bytes(
    ctx: &dyn ToolContext,
    name: &str,
    mime: &str,
    bytes: Vec<u8>,
) -> anyhow::Result<Option<MediaRef>> {
    let Some(admitter) = ctx.media_admitter() else {
        return Ok(None);
    };
    let mime = mime.to_string();
    let name = name.to_string();
    let media =
        tokio::task::spawn_blocking(move || admitter.admit_bytes(Some(&name), Some(&mime), &bytes))
            .await
            .map_err(|error| anyhow::anyhow!("MCP media admission task failed: {error}"))?
            .map_err(|error| anyhow::anyhow!("MCP media admission failed: {error}"))?;
    Ok(Some(media))
}

async fn map_tool_result(
    server: &str,
    tool: &str,
    result: Value,
    ctx: &dyn ToolContext,
) -> anyhow::Result<ToolResult> {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    let mut media: Vec<MediaRef> = Vec::new();
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for item in content {
            match item.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        parts.push(text.to_string());
                    }
                }
                Some("image") => {
                    let data = item.get("data").and_then(Value::as_str).ok_or_else(|| {
                        anyhow::anyhow!("MCP image content from {server}.{tool} missing data")
                    })?;
                    let mime = item
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("application/octet-stream")
                        .to_string();
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .map_err(|error| {
                            anyhow::anyhow!(
                                "MCP image content from {server}.{tool} is not valid base64: {error}"
                            )
                        })?;
                    let Some(admitted) = admit_bytes(ctx, "mcp-image", &mime, bytes).await? else {
                        anyhow::bail!(
                            "MCP tool {server}.{tool} returned image content but session media storage is unavailable"
                        );
                    };
                    media.push(admitted);
                }
                Some("resource") => {
                    let resource = item.get("resource");
                    if let Some(text) = resource
                        .and_then(|resource| resource.get("text"))
                        .and_then(Value::as_str)
                    {
                        parts.push(text.to_string());
                    } else if let Some(blob) = resource
                        .and_then(|resource| resource.get("blob"))
                        .and_then(Value::as_str)
                    {
                        let uri = resource
                            .and_then(|resource| resource.get("uri"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let mime = resource
                            .and_then(|resource| resource.get("mimeType"))
                            .and_then(Value::as_str)
                            .unwrap_or("application/octet-stream")
                            .to_string();
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(blob)
                            .map_err(|error| {
                                anyhow::anyhow!(
                                    "MCP resource blob from {server}.{tool} is not valid base64: {error}"
                                )
                            })?;
                        if let Some(admitted) =
                            admit_bytes(ctx, "mcp-resource", &mime, bytes).await?
                        {
                            media.push(admitted);
                            parts.push(format!("[MCP resource: {uri}]"));
                        } else {
                            parts.push(format!("[MCP resource blob omitted: {uri} ({mime})]"));
                        }
                    } else if let Some(uri) = resource
                        .and_then(|resource| resource.get("uri"))
                        .and_then(Value::as_str)
                    {
                        parts.push(format!("[MCP resource: {uri}]"));
                    }
                }
                Some(other) => {
                    parts.push(format!("[{other} content omitted]"));
                }
                None => {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        parts.push(text.to_string());
                    }
                }
            }
        }
    }
    if parts.is_empty()
        && let Some(structured) = result.get("structuredContent")
    {
        parts.push(serde_json::to_string(structured).unwrap_or_else(|_| structured.to_string()));
    }
    let mut output = parts.join("\n");
    let chars: Vec<char> = output.chars().collect();
    if chars.len() > MAX_TOOL_TEXT_CHARS {
        output = chars.into_iter().take(MAX_TOOL_TEXT_CHARS).collect();
        output.push_str("\n\n[Output truncated]");
    }
    if is_error {
        if output.is_empty() {
            output = format!("MCP tool {server}.{tool} failed");
        }
        Ok(ToolResult {
            media,
            success: false,
            output: output.clone(),
            error: Some(output),
            presentation: None,
        })
    } else {
        Ok(ToolResult {
            media,
            success: true,
            output,
            error: None,
            presentation: None,
        })
    }
}

async fn map_resource_result(
    server: &str,
    result: Value,
    ctx: &dyn ToolContext,
) -> anyhow::Result<ToolResult> {
    let mut parts: Vec<String> = Vec::new();
    let mut media: Vec<MediaRef> = Vec::new();
    if let Some(contents) = result.get("contents").and_then(Value::as_array) {
        for item in contents {
            let uri = item.get("uri").and_then(Value::as_str).unwrap_or("");
            let mime = item
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("text/plain");
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                parts.push(text.to_string());
            } else if let Some(blob) = item.get("blob").and_then(Value::as_str) {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(blob)
                    .map_err(|error| {
                        anyhow::anyhow!("MCP resource from {server} is not valid base64: {error}")
                    })?;
                if mime.starts_with("text/") || mime.contains("json") || mime.contains("xml") {
                    parts.push(String::from_utf8_lossy(&bytes).into_owned());
                } else if mime.starts_with("image/")
                    || mime.starts_with("audio/")
                    || mime.starts_with("video/")
                {
                    if let Some(admitted) = admit_bytes(ctx, "mcp-resource", mime, bytes).await? {
                        media.push(admitted);
                        parts.push(format!("[MCP resource: {uri}]"));
                    } else {
                        parts.push(format!("[MCP resource blob omitted: {uri} ({mime})]"));
                    }
                } else {
                    parts.push(format!("[MCP resource blob omitted: {uri} ({mime})]"));
                }
            }
        }
    }
    if parts.is_empty() {
        return Ok(json_result(result));
    }
    let mut output = parts.join("\n");
    let chars: Vec<char> = output.chars().collect();
    if chars.len() > MAX_TOOL_TEXT_CHARS {
        output = chars.into_iter().take(MAX_TOOL_TEXT_CHARS).collect();
        output.push_str("\n\n[Output truncated]");
    }
    Ok(ToolResult {
        media,
        success: true,
        output,
        error: None,
        presentation: None,
    })
}

async fn map_prompt_result(
    server: &str,
    result: Value,
    ctx: &dyn ToolContext,
) -> anyhow::Result<ToolResult> {
    let mut parts: Vec<String> = Vec::new();
    let mut media: Vec<MediaRef> = Vec::new();
    if let Some(description) = result.get("description").and_then(Value::as_str)
        && !description.trim().is_empty()
    {
        parts.push(description.trim().to_string());
    }
    if let Some(messages) = result.get("messages").and_then(Value::as_array) {
        for message in messages {
            let role = message
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("user");
            let content = message.get("content");
            let mut texts = Vec::new();
            let mut blocks: Vec<&Value> = Vec::new();
            match content {
                Some(Value::String(text)) => texts.push(text.clone()),
                Some(Value::Array(items)) => blocks.extend(items.iter()),
                Some(block @ Value::Object(_)) => blocks.push(block),
                Some(other) if !other.is_null() => texts.push(other.to_string()),
                _ => {}
            }
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            texts.push(text.to_string());
                        }
                    }
                    Some("image") => {
                        let data = block.get("data").and_then(Value::as_str).unwrap_or("");
                        let mime = block
                            .get("mimeType")
                            .and_then(Value::as_str)
                            .unwrap_or("application/octet-stream");
                        match base64::engine::general_purpose::STANDARD.decode(data) {
                            Ok(bytes) => {
                                if let Some(admitted) =
                                    admit_bytes(ctx, "mcp-prompt-image", mime, bytes).await?
                                {
                                    media.push(admitted);
                                    texts.push("[image]".into());
                                } else {
                                    texts.push(format!("[image omitted: {mime}]"));
                                }
                            }
                            Err(_) => texts.push("[invalid image content omitted]".into()),
                        }
                    }
                    Some("resource") => {
                        let resource = block.get("resource");
                        if let Some(text) = resource
                            .and_then(|resource| resource.get("text"))
                            .and_then(Value::as_str)
                        {
                            texts.push(text.to_string());
                        } else if let Some(uri) = resource
                            .and_then(|resource| resource.get("uri"))
                            .and_then(Value::as_str)
                        {
                            texts.push(format!("[MCP resource: {uri}]"));
                        }
                    }
                    Some(other) => texts.push(format!("[{other} content omitted]")),
                    None => {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            texts.push(text.to_string());
                        }
                    }
                }
            }
            if !texts.is_empty() {
                parts.push(format!("## {role}\n{}", texts.join("\n")));
            }
        }
    }
    let mut output = parts.join("\n\n");
    let chars: Vec<char> = output.chars().collect();
    if chars.len() > MAX_TOOL_TEXT_CHARS {
        output = chars.into_iter().take(MAX_TOOL_TEXT_CHARS).collect();
        output.push_str("\n\n[Output truncated]");
    }
    if output.is_empty() {
        output = format!("MCP prompt from {server} returned no content");
    }
    Ok(ToolResult {
        media,
        success: true,
        output,
        error: None,
        presentation: None,
    })
}

/// Tracks which deferred MCP tool names have been activated for one agent.
pub struct ActivatedToolSet {
    activated: parking_lot::Mutex<HashSet<String>>,
}

impl ActivatedToolSet {
    pub fn new() -> Self {
        Self {
            activated: parking_lot::Mutex::new(HashSet::new()),
        }
    }

    pub fn activate(&self, name: &str) -> bool {
        self.activated.lock().insert(name.to_string())
    }

    pub fn is_activated(&self, name: &str) -> bool {
        self.activated.lock().contains(name)
    }

    pub fn len(&self) -> usize {
        self.activated.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.activated.lock().is_empty()
    }

    pub fn clear(&self) {
        self.activated.lock().clear();
    }
}

impl Default for ActivatedToolSet {
    fn default() -> Self {
        Self::new()
    }
}

/// Searchable catalog of MCP tools hidden until activated by `tool_search`.
pub struct DeferredMcpToolSet {
    specs: Vec<ToolSpec>,
}

impl DeferredMcpToolSet {
    pub async fn from_registry(registry: Arc<McpRegistry>) -> Self {
        let specs = registry
            .tool_names()
            .into_iter()
            .filter_map(|name| registry.get_tool_def(&name))
            .collect();
        Self { specs }
    }

    pub fn from_specs(specs: Vec<ToolSpec>) -> Self {
        Self { specs }
    }

    pub fn len(&self) -> usize {
        self.specs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<ToolSpec> {
        let tokens: Vec<String> = query
            .split_whitespace()
            .map(|token| token.to_ascii_lowercase())
            .filter(|token| !token.is_empty())
            .collect();
        if tokens.is_empty() {
            return Vec::new();
        }
        self.specs
            .iter()
            .filter(|spec| {
                let name = spec.name.to_ascii_lowercase();
                let description = spec.description.to_ascii_lowercase();
                tokens
                    .iter()
                    .all(|token| name.contains(token) || description.contains(token))
            })
            .take(limit)
            .cloned()
            .collect()
    }
}

/// Model-facing tool that searches deferred MCP tools and activates matches.
pub struct ToolSearchTool {
    deferred: DeferredMcpToolSet,
    activated: Arc<ActivatedToolSet>,
}

impl ToolSearchTool {
    pub fn new(deferred: DeferredMcpToolSet, activated: Arc<ActivatedToolSet>) -> Self {
        Self {
            deferred,
            activated,
        }
    }
}

#[async_trait::async_trait]
impl Tool for ToolSearchTool {
    fn name(&self) -> &str {
        "tool_search"
    }

    fn description(&self) -> &str {
        "Search and activate deferred MCP tools by name or keywords. Activated tools become available on the next model call."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Keywords or tool name (for example: github issue search)"
                }
            },
            "required": ["query"]
        })
    }

    async fn execute(&self, args: Value, _ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|query| !query.is_empty())
            .ok_or_else(|| anyhow::anyhow!("tool_search requires a non-empty query"))?;
        let matches = self.deferred.search(query, MAX_SEARCH_RESULTS);
        if matches.is_empty() {
            return Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output: format!(
                    "No MCP tools matched '{query}'. Try another keyword or a tool name like mcp__server__tool."
                ),
                error: None,
                presentation: None,
            });
        }
        for spec in &matches {
            self.activated.activate(&spec.name);
        }
        let mut output = format!(
            "Activated {} MCP tool(s); they are available on the next model call:\n",
            matches.len()
        );
        for spec in &matches {
            let description: String = spec.description.chars().take(240).collect();
            output.push_str(&format!(
                "- {}: {} (parameters: {})\n",
                spec.name,
                description,
                serde_json::to_string(&spec.parameters).unwrap_or_else(|_| "{}".into())
            ));
        }
        let chars: Vec<char> = output.chars().collect();
        if chars.len() > MAX_TOOL_TEXT_CHARS {
            output = chars.into_iter().take(MAX_TOOL_TEXT_CHARS).collect();
            output.push_str("\n\n[Output truncated]");
        }
        Ok(ToolResult {
            media: Vec::new(),
            success: true,
            output,
            error: None,
            presentation: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_api::media::{MediaAdmitter, MediaError, MediaKind, MediaPage, MediaRef};
    use clawseed_config::schema::McpServerConfig;
    use serde_json::json;
    use std::path::Path;
    use std::sync::Mutex;

    struct Ctx {
        admitter: Option<Arc<dyn MediaAdmitter>>,
    }

    impl Ctx {
        fn none() -> Self {
            Self { admitter: None }
        }
    }

    impl ToolContext for Ctx {
        fn workspace_dir(&self) -> &Path {
            Path::new(".")
        }
        fn media_admitter(&self) -> Option<Arc<dyn MediaAdmitter>> {
            self.admitter.clone()
        }
    }

    #[derive(Clone)]
    struct AdmittedCall {
        name: Option<String>,
        mime: Option<String>,
        bytes: Vec<u8>,
    }

    struct MockAdmitter {
        calls: Mutex<Vec<AdmittedCall>>,
    }

    impl MediaAdmitter for MockAdmitter {
        fn admit_bytes(
            &self,
            name: Option<&str>,
            declared_mime: Option<&str>,
            bytes: &[u8],
        ) -> Result<MediaRef, MediaError> {
            self.calls.lock().unwrap().push(AdmittedCall {
                name: name.map(str::to_string),
                mime: declared_mime.map(str::to_string),
                bytes: bytes.to_vec(),
            });
            Ok(MediaRef {
                media_id: "med_test".into(),
                kind: MediaKind::Image,
                mime: declared_mime.unwrap_or("image/png").into(),
                bytes: bytes.len() as u64,
                width: None,
                height: None,
                duration_ms: None,
                name: name.unwrap_or("mcp-image").into(),
                sha256: "00".into(),
                offloaded: false,
            })
        }
        fn snapshot_path(
            &self,
            _path: &Path,
            _turn_id: Option<&str>,
        ) -> Result<MediaRef, MediaError> {
            Err(MediaError::UnsupportedType)
        }
        fn read_page(
            &self,
            _media_id: &str,
            _start: u64,
            _count: u64,
        ) -> Result<MediaPage, MediaError> {
            Err(MediaError::UnsupportedType)
        }
        fn admit_file(
            &self,
            _path: &Path,
            _name: Option<&str>,
            _declared_mime: Option<&str>,
        ) -> Result<MediaRef, MediaError> {
            Err(MediaError::UnsupportedType)
        }
        fn admit_workspace_file(
            &self,
            _root: &Path,
            _path: &Path,
            _turn_id: Option<&str>,
        ) -> Result<MediaRef, MediaError> {
            Err(MediaError::UnsupportedType)
        }
        fn resolve(&self, _media_id: &str) -> Result<(std::fs::File, MediaRef), MediaError> {
            Err(MediaError::UnsupportedType)
        }
    }

    #[test]
    fn tool_naming_is_namespaced_and_sanitized() {
        assert_eq!(
            qualified_tool_name("my server", "read-file.v2"),
            "mcp__my_server__read-file_v2"
        );
    }

    #[tokio::test]
    async fn result_mapping_handles_text_error_structured_and_images() {
        let ctx = Ctx::none();
        let ok = map_tool_result(
            "srv",
            "echo",
            json!({"content": [{"type": "text", "text": "hello"}]}),
            &ctx,
        )
        .await
        .unwrap();
        assert!(ok.success);
        assert_eq!(ok.output, "hello");
        assert!(ok.error.is_none());

        let failed = map_tool_result(
            "srv",
            "echo",
            json!({"isError": true, "content": [{"type": "text", "text": "boom"}]}),
            &ctx,
        )
        .await
        .unwrap();
        assert!(!failed.success);
        assert_eq!(failed.error.as_deref(), Some("boom"));

        let structured = map_tool_result(
            "srv",
            "echo",
            json!({"structuredContent": {"answer": 42}}),
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(structured.output, "{\"answer\":42}");

        let error = map_tool_result(
            "srv",
            "echo",
            json!({"content": [{"type": "image", "data": "aGVsbG8=", "mimeType": "image/png"}]}),
            &ctx,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("media storage"), "{error}");
    }

    #[tokio::test]
    async fn result_mapping_admits_images_with_media_storage() {
        let admitter = Arc::new(MockAdmitter {
            calls: Mutex::new(Vec::new()),
        });
        let ctx = Ctx {
            admitter: Some(admitter.clone()),
        };
        let result = map_tool_result(
            "srv",
            "image",
            json!({"content": [
                {"type": "text", "text": "caption"},
                {"type": "image", "data": "aGVsbG8=", "mimeType": "image/png"}
            ]}),
            &ctx,
        )
        .await
        .unwrap();
        assert!(result.success);
        assert_eq!(result.output, "caption");
        assert_eq!(result.media.len(), 1);
        let calls = admitter.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].bytes, b"hello");
        assert_eq!(calls[0].name.as_deref(), Some("mcp-image"));
        assert_eq!(calls[0].mime.as_deref(), Some("image/png"));
    }

    #[tokio::test]
    async fn resource_and_prompt_result_mapping() {
        let ctx = Ctx::none();
        let resource = map_resource_result(
            "srv",
            json!({"contents": [{"uri": "file:///a.txt", "mimeType": "text/plain", "text": "hello"}]}),
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(resource.output, "hello");

        let prompt = map_prompt_result(
            "srv",
            json!({"description": "greeting", "messages": [
                {"role": "user", "content": {"type": "text", "text": "hi"}}
            ]}),
            &ctx,
        )
        .await
        .unwrap();
        assert!(prompt.output.contains("## user"));
        assert!(prompt.output.contains("hi"));
    }

    #[tokio::test]
    async fn optional_failed_server_is_recorded_and_required_failure_errors() {
        let optional = McpServerConfig {
            name: "broken".into(),
            command: Some("/nonexistent/clawseed-mcp-server".into()),
            tool_call_timeout_ms: 1000,
            ..Default::default()
        };
        let registry = McpRegistry::connect_all(std::slice::from_ref(&optional))
            .await
            .unwrap();
        let statuses = registry.server_statuses();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].state, McpServerState::Failed);
        assert!(statuses[0].last_error.is_some());

        let required = McpServerConfig {
            fail_on_startup_error: true,
            ..optional
        };
        let error = McpRegistry::connect_all(std::slice::from_ref(&required))
            .await
            .err()
            .expect("required server failure should error");
        assert!(error.to_string().contains("broken"));
    }

    #[tokio::test]
    async fn disabled_server_is_reported_without_connecting() {
        let disabled = McpServerConfig {
            name: "off".into(),
            enabled: false,
            command: Some("/nonexistent/clawseed-mcp-server".into()),
            ..Default::default()
        };
        let registry = McpRegistry::connect_all(std::slice::from_ref(&disabled))
            .await
            .unwrap();
        let statuses = registry.server_statuses();
        assert_eq!(statuses[0].state, McpServerState::Disabled);
        assert!(registry.tool_names().is_empty());
    }

    #[tokio::test]
    async fn registry_exposes_and_executes_resource_and_prompt_tools() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};

        let (client_r, mut server_w) = duplex(64 * 1024);
        let (server_r, client_w) = duplex(64 * 1024);
        let mut reader = BufReader::new(server_r).lines();
        let server = tokio::spawn(async move {
            while let Ok(Some(line)) = reader.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                let Some(method) = message.get("method").and_then(Value::as_str) else {
                    continue;
                };
                let Some(id) = message.get("id").cloned() else {
                    continue;
                };
                let result = match method {
                    "initialize" => json!({
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": {"tools": {}, "resources": {}, "prompts": {}}
                    }),
                    "tools/list" => json!({"tools": []}),
                    "resources/list" => {
                        json!({"resources": [{"uri": "file:///doc", "name": "doc"}]})
                    }
                    "resources/read" => json!({"contents": [{
                        "uri": message["params"]["uri"], "mimeType": "text/plain", "text": "body"
                    }]}),
                    "resources/templates/list" => json!({"resourceTemplates": []}),
                    "prompts/list" => json!({"prompts": [{"name": "greet"}]}),
                    "prompts/get" => json!({
                        "messages": [{"role": "user", "content": {"type": "text", "text": "hi"}}]
                    }),
                    _ => json!({}),
                };
                let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                let _ = server_w.write_all(format!("{reply}\n").as_bytes()).await;
            }
        });
        let (client, defs) =
            McpClient::connect_io(client_r, client_w, std::time::Duration::from_secs(5))
                .await
                .unwrap();
        let config = McpServerConfig {
            name: "srv".into(),
            command: Some("unused".into()),
            ..Default::default()
        };
        let connected = ConnectedServer {
            client: Arc::clone(&client),
            defs,
            supports_resources: true,
            supports_prompts: true,
        };
        let mut routes = HashMap::new();
        let mut names = Vec::new();
        insert_server_routes(&mut routes, &mut names, &config, &connected);
        assert_eq!(
            names,
            vec![
                "mcp__srv__list_resources",
                "mcp__srv__read_resource",
                "mcp__srv__list_resource_templates",
                "mcp__srv__list_prompts",
                "mcp__srv__get_prompt",
            ]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
        );
        let tool_count = names.len();
        names.sort();
        let entry = Arc::new(McpServerEntry {
            config: config.clone(),
            runtime: parking_lot::Mutex::new(McpServerRuntime {
                status: McpServerStatus {
                    name: "srv".into(),
                    transport: McpTransport::Stdio,
                    enabled: true,
                    state: McpServerState::Connected,
                    tool_count,
                    supports_resources: true,
                    supports_prompts: true,
                    last_error: None,
                },
                client: Some(client),
                reconnect_attempts: 0,
                next_retry: None,
            }),
        });
        let registry = McpRegistry {
            servers: vec![entry],
            tools: parking_lot::RwLock::new(routes),
            sorted_tool_names: parking_lot::RwLock::new(names),
            workspace: None,
        };
        let ctx = Ctx::none();
        let resources = registry
            .execute_tool("mcp__srv__list_resources", json!({}), &ctx)
            .await
            .unwrap();
        assert!(resources.output.contains("file:///doc"));
        let resource = registry
            .execute_tool(
                "mcp__srv__read_resource",
                json!({"uri": "file:///doc"}),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(resource.output, "body");
        let prompts = registry
            .execute_tool("mcp__srv__list_prompts", json!({}), &ctx)
            .await
            .unwrap();
        assert!(prompts.output.contains("greet"));
        let prompt = registry
            .execute_tool(
                "mcp__srv__get_prompt",
                json!({"name": "greet", "arguments": {"who": "x"}}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(prompt.output.contains("hi"));
        let missing = registry
            .execute_tool("mcp__srv__read_resource", json!({}), &ctx)
            .await
            .unwrap_err();
        assert!(missing.to_string().contains("uri"), "{missing}");
        server.abort();
    }

    #[tokio::test]
    async fn registry_reconnects_after_transport_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let call_attempts = Arc::new(AtomicUsize::new(0));
        let attempts = Arc::clone(&call_attempts);
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let attempts = Arc::clone(&attempts);
                tokio::spawn(async move {
                    let mut buffer = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let header_end;
                    loop {
                        let Ok(read) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if read == 0 {
                            return;
                        }
                        buffer.extend_from_slice(&chunk[..read]);
                        if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = pos + 4;
                            break;
                        }
                    }
                    let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while buffer.len() < header_end + length {
                        let Ok(read) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if read == 0 {
                            break;
                        }
                        buffer.extend_from_slice(&chunk[..read]);
                    }
                    let body = &buffer[header_end..buffer.len().min(header_end + length)];
                    let message: Value = serde_json::from_slice(body).unwrap_or_default();
                    let Some(id) = message.get("id").cloned() else {
                        let _ = socket.write_all(b"HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
                        return;
                    };
                    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
                    if method == "tools/call" && attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                        let _ = socket.write_all(b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 4\r\nconnection: close\r\n\r\nfail").await;
                        return;
                    }
                    let result = match method {
                        "initialize" => json!({
                            "protocolVersion": MCP_PROTOCOL_VERSION,
                            "capabilities": {"tools": {}}
                        }),
                        "tools/list" => json!({"tools": [{
                            "name": "echo", "description": "echo",
                            "inputSchema": {"type": "object"}
                        }]}),
                        "tools/call" => json!({"content": [{"type": "text", "text": "recovered"}]}),
                        _ => json!({}),
                    };
                    let payload = json!({"jsonrpc": "2.0", "id": id, "result": result});
                    let body = serde_json::to_string(&payload).unwrap();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        let config = McpServerConfig {
            name: "flaky".into(),
            transport: McpTransport::StreamableHttp,
            url: Some(format!("http://{addr}/mcp")),
            tool_call_timeout_ms: 5_000,
            ..Default::default()
        };
        let registry = McpRegistry::connect_all(std::slice::from_ref(&config))
            .await
            .unwrap();
        let result = registry
            .execute_tool("mcp__flaky__echo", json!({}), &Ctx::none())
            .await
            .unwrap();
        assert!(result.success);
        assert_eq!(result.output, "recovered");
        assert_eq!(call_attempts.load(Ordering::SeqCst), 2);
        let statuses = registry.server_statuses();
        assert_eq!(statuses[0].state, McpServerState::Connected);
        server.abort();
    }

    #[tokio::test]
    async fn deferred_search_activates_matching_tools() {
        let deferred = DeferredMcpToolSet::from_specs(vec![
            ToolSpec {
                name: "mcp__docs__search_docs".into(),
                description: "Search documentation".into(),
                parameters: json!({"type": "object"}),
            },
            ToolSpec {
                name: "mcp__docs__write_docs".into(),
                description: "Write documentation".into(),
                parameters: json!({"type": "object"}),
            },
        ]);
        let activated = Arc::new(ActivatedToolSet::new());
        let tool = ToolSearchTool::new(deferred, activated.clone());
        let result = tool
            .execute(json!({"query": "search docs"}), &Ctx::none())
            .await
            .unwrap();
        assert!(result.success);
        assert!(result.output.contains("mcp__docs__search_docs"));
        assert!(activated.is_activated("mcp__docs__search_docs"));
        assert!(!activated.is_activated("mcp__docs__write_docs"));
    }
}
