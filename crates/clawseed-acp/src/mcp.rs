//! Minimal stdio MCP client used for ACP `mcpServers`.
//!
//! The client speaks newline-delimited JSON-RPC 2.0, performs the initialize /
//! initialized handshake, lists tools on connect, and adapts each MCP tool into
//! the ClawSeed `Tool` trait. Server processes are only started when
//! `[acp].allow_client_mcp = true`; child processes are killed on drop.

use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_TOOL_TEXT_CHARS: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct McpServerSpec {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub(crate) fn parse_server_specs(servers: &Value) -> Result<Vec<McpServerSpec>, String> {
    let list = servers
        .as_array()
        .ok_or_else(|| "mcpServers must be an array".to_string())?;
    let mut out = Vec::with_capacity(list.len());
    for (index, server) in list.iter().enumerate() {
        let Some(object) = server.as_object() else {
            return Err(format!("mcpServers[{index}] must be an object"));
        };
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| format!("mcpServers[{index}] missing name"))?
            .to_string();
        let command = object
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|command| !command.is_empty())
            .ok_or_else(|| format!("mcpServers[{index}] missing command"))?
            .to_string();
        let args = object
            .get("args")
            .and_then(Value::as_array)
            .map(|args| {
                args.iter()
                    .map(|arg| {
                        arg.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| format!("mcpServers[{index}] args must be strings"))
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?
            .unwrap_or_default();
        let env = parse_env(object.get("env"), index)?;
        out.push(McpServerSpec {
            name,
            command,
            args,
            env,
        });
    }
    Ok(out)
}

fn parse_env(value: Option<&Value>, index: usize) -> Result<Vec<(String, String)>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    if let Some(list) = value.as_array() {
        let mut env = Vec::with_capacity(list.len());
        for item in list {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("mcpServers[{index}] env entry missing name"))?;
            let value = item
                .get("value")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("mcpServers[{index}] env entry missing value"))?;
            env.push((name.to_string(), value.to_string()));
        }
        return Ok(env);
    }
    if let Some(map) = value.as_object() {
        return map
            .iter()
            .map(|(name, value)| {
                value
                    .as_str()
                    .map(|value| (name.clone(), value.to_string()))
                    .ok_or_else(|| format!("mcpServers[{index}] env values must be strings"))
            })
            .collect();
    }
    Err(format!(
        "mcpServers[{index}] env must be an array or object"
    ))
}

struct McpTransport {
    writer: Box<dyn AsyncWrite + Unpin + Send>,
    reader: Lines<BufReader<Box<dyn AsyncRead + Unpin + Send>>>,
}

struct McpConnection {
    transport: McpTransport,
    _child: Option<Child>,
    next_id: u64,
    timeout: Duration,
}

impl McpConnection {
    async fn request(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        self.transport.writer.write_all(line.as_bytes()).await?;
        self.transport.writer.write_all(b"\n").await?;
        self.transport.writer.flush().await?;
        loop {
            let next = tokio::time::timeout(self.timeout, self.transport.reader.next_line())
                .await
                .map_err(|_| anyhow::anyhow!("MCP request '{method}' timed out"))??;
            let Some(line) = next else {
                anyhow::bail!("MCP server closed stdout before responding to '{method}'");
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let message: Value = serde_json::from_str(trimmed)
                .map_err(|error| anyhow::anyhow!("MCP invalid JSON: {error}"))?;
            if message.get("id") != Some(&json!(id)) {
                // Notifications or late responses to other requests are ignored.
                continue;
            }
            if let Some(error) = message.get("error")
                && !error.is_null()
            {
                let text = error
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| error.to_string());
                anyhow::bail!("MCP error from {method}: {text}");
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn notify(&mut self, method: &str, params: Value) -> anyhow::Result<()> {
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))?;
        self.transport.writer.write_all(line.as_bytes()).await?;
        self.transport.writer.write_all(b"\n").await?;
        self.transport.writer.flush().await?;
        Ok(())
    }
}

pub(crate) struct McpClient {
    inner: Mutex<McpConnection>,
}

impl McpClient {
    async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.inner.lock().await.request(method, params).await
    }

    /// Connect over arbitrary async streams (used by tests).
    #[cfg(test)]
    async fn connect_io<R, W>(reader: R, writer: W) -> anyhow::Result<(Arc<Self>, Vec<McpToolDef>)>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let client = Arc::new(Self {
            inner: Mutex::new(McpConnection {
                transport: McpTransport {
                    writer: Box::new(writer),
                    reader: BufReader::new(Box::new(reader) as Box<dyn AsyncRead + Unpin + Send>)
                        .lines(),
                },
                _child: None,
                next_id: 1,
                timeout: DEFAULT_TIMEOUT,
            }),
        });
        let tools = client.initialize().await?;
        Ok((client, tools))
    }

    async fn initialize(&self) -> anyhow::Result<Vec<McpToolDef>> {
        self.request(
            "initialize",
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {
                    "name": "clawseed-acp",
                    "version": env!("CARGO_PKG_VERSION"),
                }
            }),
        )
        .await?;
        self.inner
            .lock()
            .await
            .notify("notifications/initialized", json!({}))
            .await?;
        let result = self.request("tools/list", json!({})).await?;
        parse_tools(&result)
    }

    async fn call_tool(&self, tool: &str, arguments: Value) -> anyhow::Result<Value> {
        self.request(
            "tools/call",
            json!({
                "name": tool,
                "arguments": arguments,
            }),
        )
        .await
    }
}

#[derive(Debug, Clone)]
struct McpToolDef {
    name: String,
    description: String,
    input_schema: Value,
}

fn parse_tools(result: &Value) -> anyhow::Result<Vec<McpToolDef>> {
    let tools = result
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("MCP tools/list response missing tools array"))?;
    let mut defs = Vec::new();
    for tool in tools {
        let Some(name) = tool
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let description = tool
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let input_schema = match tool.get("inputSchema") {
            Some(schema) if schema.is_object() => schema.clone(),
            _ => json!({"type": "object", "properties": {}}),
        };
        defs.push(McpToolDef {
            name: name.to_string(),
            description,
            input_schema,
        });
    }
    Ok(defs)
}

fn sanitize_segment(value: &str) -> String {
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

struct McpTool {
    name: String,
    description: String,
    parameters: Value,
    server_name: String,
    tool_name: String,
    client: Arc<McpClient>,
}

#[async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        self.parameters.clone()
    }

    async fn execute(&self, args: Value, _ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let result = self.client.call_tool(&self.tool_name, args).await?;
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut parts = Vec::new();
        if let Some(content) = result.get("content").and_then(Value::as_array) {
            for item in content {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(text) = item.get("text").and_then(Value::as_str) {
                            parts.push(text.to_string());
                        }
                    }
                    Some("resource") => {
                        if let Some(resource) = item.get("resource") {
                            if let Some(text) = resource.get("text").and_then(Value::as_str) {
                                parts.push(text.to_string());
                            } else if let Some(uri) = resource.get("uri").and_then(Value::as_str) {
                                parts.push(format!("[MCP resource: {uri}]"));
                            }
                        }
                    }
                    Some(other) => {
                        parts.push(format!("[{other}] {}", item));
                    }
                    None => parts.push(item.to_string()),
                }
            }
        }
        if parts.is_empty()
            && let Some(structured) = result.get("structuredContent")
        {
            parts
                .push(serde_json::to_string(structured).unwrap_or_else(|_| structured.to_string()));
        }
        let mut output = parts.join("\n");
        let chars: Vec<char> = output.chars().collect();
        if chars.len() > MAX_TOOL_TEXT_CHARS {
            output = chars.into_iter().take(MAX_TOOL_TEXT_CHARS).collect();
            output.push_str("\n\n[Output truncated]");
        }
        if output.is_empty() && is_error {
            output = format!("MCP tool {}.{} failed", self.server_name, self.tool_name);
        }
        if is_error {
            Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: output.clone(),
                error: Some(output),
                presentation: None,
            })
        } else {
            Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output,
                error: None,
                presentation: None,
            })
        }
    }
}

pub(crate) async fn connect_stdio(
    spec: &McpServerSpec,
    cwd: &Path,
) -> anyhow::Result<(Arc<McpClient>, Vec<Box<dyn Tool>>)> {
    let mut command = Command::new(&spec.command);
    command
        .args(&spec.args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    for (name, value) in &spec.env {
        command.env(name, value);
    }
    let mut child = command
        .spawn()
        .map_err(|error| anyhow::anyhow!("failed to spawn MCP server '{}': {error}", spec.name))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("MCP server stdin unavailable"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("MCP server stdout unavailable"))?;
    let client = Arc::new(McpClient {
        inner: Mutex::new(McpConnection {
            transport: McpTransport {
                writer: Box::new(stdin),
                reader: BufReader::new(Box::new(stdout) as Box<dyn AsyncRead + Unpin + Send>)
                    .lines(),
            },
            _child: Some(child),
            next_id: 1,
            timeout: DEFAULT_TIMEOUT,
        }),
    });
    let defs = client
        .initialize()
        .await
        .map_err(|error| anyhow::anyhow!("MCP server '{}' handshake failed: {error}", spec.name))?;
    let tools: Vec<Box<dyn Tool>> = defs
        .into_iter()
        .map(|def| {
            let server = sanitize_segment(&spec.name);
            let tool = sanitize_segment(&def.name);
            let description = if def.description.trim().is_empty() {
                format!("MCP tool {}.{}", spec.name, def.name)
            } else {
                format!(
                    "MCP tool {}.{}: {}",
                    spec.name,
                    def.name,
                    def.description.trim()
                )
            };
            Box::new(McpTool {
                name: format!("mcp__{server}__{tool}"),
                description,
                parameters: def.input_schema,
                server_name: spec.name.clone(),
                tool_name: def.name,
                client: Arc::clone(&client),
            }) as Box<dyn Tool>
        })
        .collect();
    Ok((client, tools))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    async fn mock_server(
        mut reader: Lines<BufReader<tokio::io::DuplexStream>>,
        mut writer: tokio::io::DuplexStream,
    ) {
        while let Ok(Some(line)) = reader.next_line().await {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                break;
            };
            let Some(method) = message.get("method").and_then(Value::as_str) else {
                continue;
            };
            let id = message.get("id").cloned();
            let response = match method {
                "initialize" => {
                    json!({"protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {}})
                }
                "tools/list" => json!({"tools": [{
                    "name": "echo-tool",
                    "description": "Echo an input",
                    "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}
                }]}),
                "tools/call" => {
                    let name = message["params"]["name"].as_str().unwrap_or("");
                    let text = message["params"]["arguments"]["text"]
                        .as_str()
                        .unwrap_or("");
                    if name == "echo-tool" && text == "fail" {
                        json!({"isError": true, "content": [{"type": "text", "text": "boom"}]})
                    } else {
                        json!({"content": [{"type": "text", "text": text}]})
                    }
                }
                _ => json!({}),
            };
            if let Some(id) = id {
                let reply = json!({"jsonrpc": "2.0", "id": id, "result": response});
                if writer
                    .write_all(format!("{}\n", reply).as_bytes())
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    }

    struct Ctx;
    impl ToolContext for Ctx {
        fn workspace_dir(&self) -> &Path {
            Path::new(".")
        }
    }

    #[tokio::test]
    async fn connects_lists_and_calls_tools_over_stdio_jsonrpc() {
        let (client_r, server_w) = duplex(64 * 1024);
        let (server_r, client_w) = duplex(64 * 1024);
        let server = tokio::spawn(mock_server(BufReader::new(server_r).lines(), server_w));
        let (client, defs) = McpClient::connect_io(client_r, client_w).await.unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].name, "echo-tool");

        let tools = vec![Box::new(McpTool {
            name: format!("mcp__srv__{}", sanitize_segment(&defs[0].name)),
            description: defs[0].description.clone(),
            parameters: defs[0].input_schema.clone(),
            server_name: "srv".into(),
            tool_name: defs[0].name.clone(),
            client,
        }) as Box<dyn Tool>];
        assert_eq!(tools[0].name(), "mcp__srv__echo-tool");
        let result = tools[0]
            .execute(json!({"text": "hello mcp"}), &Ctx)
            .await
            .unwrap();
        assert!(result.success);
        assert_eq!(result.output, "hello mcp");
        let failed = tools[0]
            .execute(json!({"text": "fail"}), &Ctx)
            .await
            .unwrap();
        assert!(!failed.success);
        assert_eq!(failed.error.as_deref(), Some("boom"));
        drop(tools);
        server.abort();
    }

    #[tokio::test]
    async fn parses_mcp_server_env_arrays_and_objects() {
        let specs = parse_server_specs(&json!([
            {
                "name": "peer",
                "command": "node",
                "args": ["peer.js"],
                "env": [{"name": "A", "value": "1"}]
            },
            {
                "name": "peer2",
                "command": "node",
                "args": [],
                "env": {"B": "2"}
            }
        ]))
        .unwrap();
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].env, vec![("A".into(), "1".into())]);
        assert_eq!(specs[1].env, vec![("B".into(), "2".into())]);
        assert!(parse_server_specs(&json!([{"name": "bad"}])).is_err());
    }
}
