//! MCP (Model Context Protocol) client support.
//!
//! [`McpRegistry`] connects configured MCP servers, discovers their tools, and
//! exposes them through the regular [`Tool`] trait. Tool calls always flow
//! through the agent registry, hooks, approvals, and security policy.

pub mod client;

pub use client::{MCP_PROTOCOL_VERSION, McpClient, McpToolDef};

use base64::Engine as _;
use clawseed_api::media::MediaRef;
use clawseed_api::tool::{Tool, ToolResult, ToolSpec};
use clawseed_api::tool_context::ToolContext;
use clawseed_api::tool_registry::ToolSource;
use clawseed_config::schema::{McpServerConfig, McpTransport};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

const MAX_TOOL_TEXT_CHARS: usize = 256 * 1024;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

struct McpServerEntry {
    status: McpServerStatus,
    client: Option<Arc<McpClient>>,
}

struct McpToolRoute {
    server: String,
    tool: String,
    def: ToolSpec,
}

/// Registry of connected MCP servers and their discovered tools.
pub struct McpRegistry {
    servers: Vec<McpServerEntry>,
    tools: HashMap<String, McpToolRoute>,
    sorted_tool_names: Vec<String>,
}

impl McpRegistry {
    pub fn empty() -> Self {
        Self {
            servers: Vec::new(),
            tools: HashMap::new(),
            sorted_tool_names: Vec::new(),
        }
    }

    /// Represent configured servers while the global `[mcp] enabled` switch is
    /// off: nothing is connected and every server reports `disabled`.
    pub fn disabled(servers: &[McpServerConfig]) -> Self {
        Self {
            servers: servers
                .iter()
                .map(|config| McpServerEntry {
                    status: McpServerStatus {
                        name: config.name.clone(),
                        transport: config.transport,
                        enabled: config.enabled,
                        state: McpServerState::Disabled,
                        tool_count: 0,
                        last_error: None,
                    },
                    client: None,
                })
                .collect(),
            tools: HashMap::new(),
            sorted_tool_names: Vec::new(),
        }
    }

    /// Connect every enabled server. Optional servers (`fail_on_startup_error =
    /// false`) that fail are recorded as failed and skipped; a required server
    /// failure returns an error.
    pub async fn connect_all(servers: &[McpServerConfig]) -> anyhow::Result<Self> {
        let mut entries: Vec<McpServerEntry> = Vec::with_capacity(servers.len());
        let mut tools: HashMap<String, McpToolRoute> = HashMap::new();
        for config in servers {
            if !config.enabled {
                entries.push(McpServerEntry {
                    status: McpServerStatus {
                        name: config.name.clone(),
                        transport: config.transport,
                        enabled: false,
                        state: McpServerState::Disabled,
                        tool_count: 0,
                        last_error: None,
                    },
                    client: None,
                });
                continue;
            }
            match client::connect_config(config).await {
                Ok((client, defs)) => {
                    let mut tool_count = 0usize;
                    for def in defs {
                        let full_name = qualified_tool_name(&config.name, &def.name);
                        if tools.contains_key(&full_name) {
                            tracing::warn!(
                                server = %config.name,
                                tool = %def.name,
                                "MCP tool name conflicts with an existing MCP tool; skipping"
                            );
                            continue;
                        }
                        let spec = ToolSpec {
                            name: full_name.clone(),
                            description: tool_description(&config.name, &def),
                            parameters: def.input_schema,
                        };
                        tools.insert(
                            full_name,
                            McpToolRoute {
                                server: config.name.clone(),
                                tool: def.name,
                                def: spec,
                            },
                        );
                        tool_count += 1;
                    }
                    tracing::info!(
                        server = %config.name,
                        transport = ?config.transport,
                        tools = tool_count,
                        "MCP server connected"
                    );
                    entries.push(McpServerEntry {
                        status: McpServerStatus {
                            name: config.name.clone(),
                            transport: config.transport,
                            enabled: true,
                            state: McpServerState::Connected,
                            tool_count,
                            last_error: None,
                        },
                        client: Some(client),
                    });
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
                    entries.push(McpServerEntry {
                        status: McpServerStatus {
                            name: config.name.clone(),
                            transport: config.transport,
                            enabled: true,
                            state: McpServerState::Failed,
                            tool_count: 0,
                            last_error: Some(message),
                        },
                        client: None,
                    });
                }
            }
        }
        let mut sorted_tool_names: Vec<String> = tools.keys().cloned().collect();
        sorted_tool_names.sort();
        Ok(Self {
            servers: entries,
            tools,
            sorted_tool_names,
        })
    }

    pub fn tool_names(&self) -> Vec<String> {
        self.sorted_tool_names.clone()
    }

    pub fn get_tool_def(&self, name: &str) -> Option<ToolSpec> {
        self.tools.get(name).map(|route| route.def.clone())
    }

    pub fn tool_server(&self, name: &str) -> Option<String> {
        self.tools.get(name).map(|route| route.server.clone())
    }

    pub fn server_count(&self) -> usize {
        self.servers.len()
    }

    pub fn server_statuses(&self) -> Vec<McpServerStatus> {
        self.servers
            .iter()
            .map(|entry| entry.status.clone())
            .collect()
    }

    pub async fn call_tool(&self, name: &str, arguments: Value) -> anyhow::Result<Value> {
        let route = self
            .tools
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("unknown MCP tool '{name}'"))?;
        let entry = self
            .servers
            .iter()
            .find(|entry| entry.status.name == route.server)
            .ok_or_else(|| anyhow::anyhow!("MCP server '{}' is not configured", route.server))?;
        let client = entry.client.as_ref().ok_or_else(|| {
            let detail = entry
                .status
                .last_error
                .as_deref()
                .map(|error| format!(": {error}"))
                .unwrap_or_default();
            anyhow::anyhow!("MCP server '{}' is unavailable{detail}", route.server)
        })?;
        client.call_tool(&route.tool, arguments).await
    }

    /// Build ready-to-register tool instances tagged with their MCP source.
    pub fn build_tools(self: &Arc<Self>) -> Vec<(Arc<dyn Tool>, ToolSource)> {
        let mut out = Vec::with_capacity(self.sorted_tool_names.len());
        for name in &self.sorted_tool_names {
            let Some(def) = self.get_tool_def(name) else {
                continue;
            };
            let Some(server) = self.tool_server(name) else {
                continue;
            };
            let wrapper: Arc<dyn Tool> =
                Arc::new(McpToolWrapper::new(name.clone(), def, Arc::clone(self)));
            out.push((wrapper, ToolSource::Mcp { server }));
        }
        out
    }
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
        let (server, tool, result) = match &self.backend {
            ToolBackend::Registry { registry, name } => {
                let server = registry.tool_server(name).unwrap_or_else(|| name.clone());
                let tool = registry
                    .tools
                    .get(name)
                    .map(|route| route.tool.clone())
                    .unwrap_or_else(|| name.clone());
                let result = registry.call_tool(name, args).await?;
                (server, tool, result)
            }
            ToolBackend::Client {
                client,
                server,
                tool,
            } => {
                let result = client.call_tool(tool, args).await?;
                (server.clone(), tool.clone(), result)
            }
        };
        map_tool_result(&server, &tool, result, ctx).await
    }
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
                    let admitter = ctx.media_admitter().ok_or_else(|| {
                        anyhow::anyhow!(
                            "MCP tool {server}.{tool} returned image content but session media storage is unavailable"
                        )
                    })?;
                    let admit_mime = mime.clone();
                    let admitted = tokio::task::spawn_blocking(move || {
                        admitter.admit_bytes(Some("mcp-image"), Some(&admit_mime), &bytes)
                    })
                    .await
                    .map_err(|error| anyhow::anyhow!("MCP image admission task failed: {error}"))?
                    .map_err(|error| anyhow::anyhow!("MCP image admission failed: {error}"))?;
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
                        if let Some(admitter) = ctx.media_admitter() {
                            let bytes = base64::engine::general_purpose::STANDARD
                                .decode(blob)
                                .map_err(|error| {
                                    anyhow::anyhow!(
                                        "MCP resource blob from {server}.{tool} is not valid base64: {error}"
                                    )
                                })?;
                            let admit_mime = mime.clone();
                            let admitted = tokio::task::spawn_blocking(move || {
                                admitter.admit_bytes(
                                    Some("mcp-resource"),
                                    Some(&admit_mime),
                                    &bytes,
                                )
                            })
                            .await
                            .map_err(|error| {
                                anyhow::anyhow!("MCP resource admission task failed: {error}")
                            })?
                            .map_err(|error| {
                                anyhow::anyhow!("MCP resource admission failed: {error}")
                            })?;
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
    async fn direct_tools_execute_over_stdio_client() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};
        let (client_r, mut server_w) = duplex(64 * 1024);
        let (server_r, client_w) = duplex(64 * 1024);
        let mut server_reader = BufReader::new(server_r).lines();
        let server = tokio::spawn(async move {
            while let Ok(Some(line)) = server_reader.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                let method = message["method"].as_str().unwrap_or("");
                let id = message.get("id").cloned();
                let Some(id) = id else { continue };
                let result = match method {
                    "initialize" => json!({
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": {"tools": {}}
                    }),
                    "tools/list" => json!({"tools": [{
                        "name": "echo",
                        "description": "echo",
                        "inputSchema": {"type": "object"}
                    }]}),
                    "tools/call" => json!({"content": [{"type": "text", "text": "done"}]}),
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
        let tools = tools_for_client("srv", client, defs);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name(), "mcp__srv__echo");
        let result = tools[0].execute(json!({}), &Ctx::none()).await.unwrap();
        assert!(result.success);
        assert_eq!(result.output, "done");
        server.abort();
    }
}
