//! MCP JSON-RPC client with `stdio` and `streamable-http` transports.
//!
//! The client performs the initialize / initialized handshake, paginates
//! `tools/list`, and forwards `tools/call` requests. Requests are serialized
//! per connection; responses are matched by JSON-RPC id and late or unrelated
//! messages are ignored.

#![cfg_attr(feature = "android", allow(dead_code, unused_imports))]

use clawseed_config::schema::{McpServerConfig, McpTransport};
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, Lines,
};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_STDERR_BYTES: usize = 4 * 1024;
const MAX_ERROR_BODY_BYTES: usize = 1024;
const MAX_SSE_BUFFER_BYTES: usize = 4 * 1024 * 1024;
const MAX_MCP_TOOLS: usize = 1024;
const MAX_TOOL_LIST_PAGES: usize = 100;

#[derive(Debug, Clone)]
pub struct McpToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

struct StdioIo {
    name: String,
    writer: Box<dyn AsyncWrite + Unpin + Send>,
    reader: Lines<BufReader<Box<dyn AsyncRead + Unpin + Send>>>,
    _child: Option<Child>,
    _guard: Option<Box<dyn std::any::Any + Send + Sync>>,
    stderr: Arc<StdMutex<Vec<u8>>>,
    tools_changed: Arc<AtomicBool>,
}

impl StdioIo {
    async fn write_line(&mut self, line: &str) -> anyhow::Result<()> {
        self.writer.write_all(line.as_bytes()).await?;
        self.writer.write_all(b"\n").await?;
        self.writer.flush().await?;
        Ok(())
    }

    fn stderr_tail(&self) -> String {
        let guard = self.stderr.lock().unwrap();
        String::from_utf8_lossy(&guard).trim().to_string()
    }

    async fn request(&mut self, id: u64, method: &str, params: Value) -> anyhow::Result<Value> {
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        self.write_line(&line).await?;
        loop {
            let Some(next) = self.reader.next_line().await? else {
                let stderr = self.stderr_tail();
                if stderr.is_empty() {
                    anyhow::bail!(
                        "MCP server '{}' closed stdout before responding to '{method}'",
                        self.name
                    );
                }
                anyhow::bail!(
                    "MCP server '{}' closed stdout before responding to '{method}': {stderr}",
                    self.name
                );
            };
            let trimmed = next.trim();
            if trimmed.is_empty() {
                continue;
            }
            let message: Value = match serde_json::from_str(trimmed) {
                Ok(message) => message,
                Err(error) => {
                    tracing::debug!(
                        server = %self.name,
                        %error,
                        "Ignoring non-JSON line from MCP server stdout"
                    );
                    continue;
                }
            };
            if let Some(server_method) = message.get("method").and_then(Value::as_str) {
                if server_method == "notifications/tools/list_changed" {
                    self.tools_changed.store(true, Ordering::Release);
                }
                if let Some(request_id) = message.get("id").cloned() {
                    let reply = if server_method == "ping" {
                        json!({"jsonrpc": "2.0", "id": request_id, "result": {}})
                    } else {
                        json!({
                            "jsonrpc": "2.0",
                            "id": request_id,
                            "error": {"code": -32601, "message": "Method not found"}
                        })
                    };
                    self.write_line(&serde_json::to_string(&reply)?).await?;
                }
                continue;
            }
            if let Some(result) = decode_response(&message, id, method)? {
                return Ok(result);
            }
        }
    }

    async fn notify(&mut self, method: &str, params: Value) -> anyhow::Result<()> {
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))?;
        self.write_line(&line).await
    }
}

struct HttpIo {
    name: String,
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    session_id: Option<String>,
    tools_changed: Arc<AtomicBool>,
}

impl HttpIo {
    fn apply_headers(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        request = request
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION);
        if let Some(session_id) = &self.session_id {
            request = request.header("Mcp-Session-Id", session_id);
        }
        for (name, value) in self.headers.iter() {
            request = request.header(name, value);
        }
        request
    }

    async fn request(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let request = self
            .apply_headers(self.client.post(&self.url))
            .timeout(timeout)
            .json(&payload);
        let response = request.send().await.map_err(|error| {
            anyhow::anyhow!(
                "MCP server '{}' request '{method}' failed: {error}",
                self.name
            )
        })?;
        if let Some(session_id) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
        {
            self.session_id = Some(session_id);
        }
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let body = truncate_chars(body.trim(), MAX_ERROR_BODY_BYTES);
            anyhow::bail!(
                "MCP server '{}' returned HTTP {status} for '{method}'{}",
                self.name,
                if body.is_empty() {
                    String::new()
                } else {
                    format!(": {body}")
                }
            );
        }
        let is_sse = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.to_ascii_lowercase().contains("text/event-stream"));
        if is_sse {
            return read_sse_response(response, id, method, &self.name, &self.tools_changed).await;
        }
        let body = response.bytes().await?;
        if body.is_empty() {
            anyhow::bail!(
                "MCP server '{}' returned an empty response for '{method}'",
                self.name
            );
        }
        let message: Value = serde_json::from_slice(&body).map_err(|error| {
            anyhow::anyhow!(
                "MCP server '{}' returned invalid JSON for '{method}': {error}",
                self.name
            )
        })?;
        if message.get("method").and_then(Value::as_str) == Some("notifications/tools/list_changed")
        {
            self.tools_changed.store(true, Ordering::Release);
        }
        decode_response(&message, id, method)?.ok_or_else(|| {
            anyhow::anyhow!(
                "MCP server '{}' returned an unexpected response id for '{method}'",
                self.name
            )
        })
    }

    async fn notify(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> anyhow::Result<()> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        let request = self
            .apply_headers(self.client.post(&self.url))
            .timeout(timeout)
            .json(&payload);
        let response = request.send().await.map_err(|error| {
            anyhow::anyhow!(
                "MCP server '{}' notification '{method}' failed: {error}",
                self.name
            )
        })?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            let body = truncate_chars(body.trim(), MAX_ERROR_BODY_BYTES);
            anyhow::bail!(
                "MCP server '{}' returned HTTP {status} for notification '{method}'{}",
                self.name,
                if body.is_empty() {
                    String::new()
                } else {
                    format!(": {body}")
                }
            );
        }
        Ok(())
    }
}

async fn read_sse_response(
    response: reqwest::Response,
    id: u64,
    method: &str,
    server_name: &str,
    tools_changed: &AtomicBool,
) -> anyhow::Result<Value> {
    let mut stream = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut data_lines: Vec<String> = Vec::new();
    let mut result: Option<Value> = None;

    let process_event = |data_lines: &mut Vec<String>,
                         result: &mut Option<Value>|
     -> anyhow::Result<()> {
        if data_lines.is_empty() {
            return Ok(());
        }
        let data = data_lines.join("\n");
        data_lines.clear();
        if data.trim().is_empty() {
            return Ok(());
        }
        let message: Value = serde_json::from_str(&data).map_err(|error| {
            anyhow::anyhow!(
                "MCP server '{server_name}' returned invalid SSE JSON for '{method}': {error}"
            )
        })?;
        if message.get("method").and_then(Value::as_str) == Some("notifications/tools/list_changed")
        {
            tools_changed.store(true, Ordering::Release);
        }
        if let Some(decoded) = decode_response(&message, id, method)? {
            *result = Some(decoded);
        }
        Ok(())
    };

    while result.is_none() {
        let Some(chunk) = stream.next().await else {
            break;
        };
        let chunk = chunk?;
        buffer.extend_from_slice(&chunk);
        if buffer.len() > MAX_SSE_BUFFER_BYTES {
            anyhow::bail!(
                "MCP server '{server_name}' SSE response for '{method}' exceeded {MAX_SSE_BUFFER_BYTES} bytes"
            );
        }
        while let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
            let mut line_bytes: Vec<u8> = buffer.drain(..=position).collect();
            line_bytes.pop();
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes).into_owned();
            if line.is_empty() {
                process_event(&mut data_lines, &mut result)?;
                if result.is_some() {
                    break;
                }
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            }
        }
    }
    if result.is_none() {
        process_event(&mut data_lines, &mut result)?;
    }
    result.ok_or_else(|| {
        anyhow::anyhow!(
            "MCP server '{server_name}' SSE stream ended without a response for '{method}'"
        )
    })
}

fn decode_response(message: &Value, id: u64, method: &str) -> anyhow::Result<Option<Value>> {
    if message.get("id") != Some(&json!(id)) {
        return Ok(None);
    }
    if let Some(error) = message.get("error")
        && !error.is_null()
    {
        let text = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| error.to_string());
        if let Some(code) = error.get("code").and_then(Value::as_i64) {
            anyhow::bail!("MCP error from {method} ({code}): {text}");
        }
        anyhow::bail!("MCP error from {method}: {text}");
    }
    Ok(Some(message.get("result").cloned().unwrap_or(Value::Null)))
}

async fn fetch_tools(state: &mut ClientState) -> anyhow::Result<Vec<McpToolDef>> {
    let mut defs = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_TOOL_LIST_PAGES {
        let params = match &cursor {
            Some(cursor) => json!({ "cursor": cursor }),
            None => json!({}),
        };
        let result = state.request("tools/list", params).await?;
        let tools = result
            .get("tools")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow::anyhow!("MCP tools/list response missing tools array"))?;
        for tool in tools {
            let Some(name) = tool
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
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
            if defs.len() > MAX_MCP_TOOLS {
                anyhow::bail!("MCP server advertised more than {MAX_MCP_TOOLS} tools");
            }
        }
        cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|next| !next.is_empty())
            .map(str::to_string);
        if cursor.is_none() {
            return Ok(defs);
        }
    }
    anyhow::bail!("MCP tools/list exceeded {MAX_TOOL_LIST_PAGES} pages")
}

enum Transport {
    Stdio(StdioIo),
    Http(HttpIo),
}

struct ClientState {
    transport: Transport,
    next_id: u64,
    timeout: Duration,
    capabilities: Value,
}

impl ClientState {
    async fn request(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let timeout = self.timeout;
        tokio::time::timeout(timeout, async {
            match &mut self.transport {
                Transport::Stdio(stdio) => stdio.request(id, method, params).await,
                Transport::Http(http) => http.request(id, method, params, timeout).await,
            }
        })
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "MCP request '{method}' timed out after {}ms",
                timeout.as_millis()
            )
        })?
    }

    async fn notify(&mut self, method: &str, params: Value) -> anyhow::Result<()> {
        let timeout = self.timeout;
        match &mut self.transport {
            Transport::Stdio(stdio) => stdio.notify(method, params).await,
            Transport::Http(http) => http.notify(method, params, timeout).await,
        }
    }
}

pub struct McpClient {
    inner: Mutex<ClientState>,
    tools_changed: Arc<AtomicBool>,
}

impl McpClient {
    async fn initialize(&self) -> anyhow::Result<Vec<McpToolDef>> {
        let mut state = self.inner.lock().await;
        let init = state
            .request(
                "initialize",
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {
                        "name": "clawseed",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
            )
            .await?;
        state.capabilities = init
            .get("capabilities")
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        state.notify("notifications/initialized", json!({})).await?;
        let has_tools = state
            .capabilities
            .get("tools")
            .is_some_and(|value| !value.is_null() && value.as_bool() != Some(false));
        if !has_tools {
            return Ok(Vec::new());
        }
        fetch_tools(&mut state).await
    }

    pub async fn supports_capability(&self, capability: &str) -> bool {
        self.inner
            .lock()
            .await
            .capabilities
            .get(capability)
            .is_some_and(|value| !value.is_null() && value.as_bool() != Some(false))
    }

    pub fn take_tools_changed(&self) -> bool {
        self.tools_changed.swap(false, Ordering::AcqRel)
    }

    pub async fn list_tools(&self) -> anyhow::Result<Vec<McpToolDef>> {
        let mut state = self.inner.lock().await;
        fetch_tools(&mut state).await
    }

    async fn paginated_list(&self, method: &str, result_key: &str) -> anyhow::Result<Value> {
        let mut state = self.inner.lock().await;
        let mut items: Vec<Value> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOL_LIST_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = state.request(method, params).await?;
            let page = result
                .get(result_key)
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    anyhow::anyhow!("MCP {method} response missing {result_key} array")
                })?;
            if items.len() + page.len() > MAX_MCP_TOOLS * 4 {
                anyhow::bail!("MCP {method} returned too many items");
            }
            items.extend(page.iter().cloned());
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|next| !next.is_empty())
                .map(str::to_string);
            if cursor.is_none() {
                return Ok(json!({ result_key: items }));
            }
        }
        anyhow::bail!("MCP {method} exceeded {MAX_TOOL_LIST_PAGES} pages")
    }

    pub async fn list_resources(&self) -> anyhow::Result<Value> {
        self.paginated_list("resources/list", "resources").await
    }

    pub async fn list_resource_templates(&self) -> anyhow::Result<Value> {
        self.paginated_list("resources/templates/list", "resourceTemplates")
            .await
    }

    pub async fn read_resource(&self, uri: &str) -> anyhow::Result<Value> {
        self.inner
            .lock()
            .await
            .request("resources/read", json!({ "uri": uri }))
            .await
    }

    pub async fn list_prompts(&self) -> anyhow::Result<Value> {
        self.paginated_list("prompts/list", "prompts").await
    }

    pub async fn get_prompt(&self, name: &str, arguments: Option<Value>) -> anyhow::Result<Value> {
        let mut params = json!({ "name": name });
        if let Some(arguments) = arguments {
            params["arguments"] = arguments;
        }
        self.inner.lock().await.request("prompts/get", params).await
    }

    pub async fn call_tool(&self, tool: &str, arguments: Value) -> anyhow::Result<Value> {
        self.inner
            .lock()
            .await
            .request(
                "tools/call",
                json!({
                    "name": tool,
                    "arguments": arguments,
                }),
            )
            .await
    }

    #[cfg(test)]
    pub(crate) async fn connect_io<R, W>(
        reader: R,
        writer: W,
        timeout: Duration,
    ) -> anyhow::Result<(Arc<Self>, Vec<McpToolDef>)>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let tools_changed = Arc::new(AtomicBool::new(false));
        let client = Arc::new(Self {
            inner: Mutex::new(ClientState {
                transport: Transport::Stdio(StdioIo {
                    name: "test".into(),
                    writer: Box::new(writer),
                    reader: BufReader::new(Box::new(reader) as Box<dyn AsyncRead + Unpin + Send>)
                        .lines(),
                    _child: None,
                    _guard: None,
                    stderr: Arc::new(StdMutex::new(Vec::new())),
                    tools_changed: Arc::clone(&tools_changed),
                }),
                next_id: 1,
                timeout,
                capabilities: json!({}),
            }),
            tools_changed,
        });
        let defs = client.initialize().await?;
        Ok((client, defs))
    }
}

pub async fn connect_stdio(
    config: &McpServerConfig,
    cwd_override: Option<&Path>,
) -> anyhow::Result<(Arc<McpClient>, Vec<McpToolDef>)> {
    connect_stdio_scoped(config, cwd_override, cwd_override).await
}

async fn connect_stdio_scoped(
    config: &McpServerConfig,
    cwd_override: Option<&Path>,
    workspace: Option<&Path>,
) -> anyhow::Result<(Arc<McpClient>, Vec<McpToolDef>)> {
    let _ = (workspace, cwd_override);
    #[cfg(all(feature = "android", unix))]
    {
        let (child, guard) = clawseed_tools::spawn_linux_mcp_stdio(config, workspace)
            .await
            .map_err(|error| {
                anyhow::anyhow!(
                    "MCP server '{}' failed to start in the Linux runtime: {error:#}",
                    config.name
                )
            })?;
        let guard: Option<Box<dyn std::any::Any + Send + Sync>> = Some(Box::new(guard));
        return connect_stdio_child(config, child, guard).await;
    }
    #[cfg(not(all(feature = "android", unix)))]
    {
        let child = spawn_host_stdio(config, cwd_override)?;
        connect_stdio_child(config, child, None).await
    }
}

#[cfg(not(all(feature = "android", unix)))]
fn spawn_host_stdio(
    config: &McpServerConfig,
    cwd_override: Option<&Path>,
) -> anyhow::Result<Child> {
    let command = config
        .command
        .as_deref()
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .ok_or_else(|| anyhow::anyhow!("MCP server '{}' has no command", config.name))?;
    let mut child_command = Command::new(command);
    child_command
        .args(&config.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = cwd_override {
        child_command.current_dir(cwd);
    } else if let Some(cwd) = config
        .cwd
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        child_command.current_dir(cwd);
    }
    for (name, value) in &config.env {
        child_command.env(name, value);
    }
    child_command
        .spawn()
        .map_err(|error| anyhow::anyhow!("failed to spawn MCP server '{}': {error}", config.name))
}

async fn connect_stdio_child(
    config: &McpServerConfig,
    mut child: Child,
    guard: Option<Box<dyn std::any::Any + Send + Sync>>,
) -> anyhow::Result<(Arc<McpClient>, Vec<McpToolDef>)> {
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("MCP server '{}' stdin unavailable", config.name))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("MCP server '{}' stdout unavailable", config.name))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow::anyhow!("MCP server '{}' stderr unavailable", config.name))?;
    let stderr_buffer = Arc::new(StdMutex::new(Vec::new()));
    let stderr_task_buffer = Arc::clone(&stderr_buffer);
    tokio::spawn(async move {
        let mut stderr = stderr;
        let mut chunk = [0u8; 1024];
        loop {
            match stderr.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    let mut guard = stderr_task_buffer.lock().unwrap();
                    guard.extend_from_slice(&chunk[..count]);
                    let len = guard.len();
                    if len > MAX_STDERR_BYTES {
                        guard.drain(..len - MAX_STDERR_BYTES);
                    }
                }
            }
        }
    });
    let timeout = Duration::from_millis(config.tool_call_timeout_ms.max(1));
    let tools_changed = Arc::new(AtomicBool::new(false));
    let client = Arc::new(McpClient {
        inner: Mutex::new(ClientState {
            transport: Transport::Stdio(StdioIo {
                name: config.name.clone(),
                writer: Box::new(stdin),
                reader: BufReader::new(Box::new(stdout) as Box<dyn AsyncRead + Unpin + Send>)
                    .lines(),
                _child: Some(child),
                _guard: guard,
                stderr: stderr_buffer,
                tools_changed: Arc::clone(&tools_changed),
            }),
            next_id: 1,
            timeout,
            capabilities: json!({}),
        }),
        tools_changed,
    });
    let defs = client.initialize().await.map_err(|error| {
        anyhow::anyhow!("MCP server '{}' handshake failed: {error}", config.name)
    })?;
    Ok((client, defs))
}

pub async fn connect_streamable_http(
    config: &McpServerConfig,
) -> anyhow::Result<(Arc<McpClient>, Vec<McpToolDef>)> {
    let url = config
        .url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| anyhow::anyhow!("MCP server '{}' has no url", config.name))?;
    let mut headers = HeaderMap::new();
    for (name, value) in &config.headers {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| anyhow::anyhow!("invalid MCP header name '{name}': {error}"))?;
        let header_value = HeaderValue::from_str(value)
            .map_err(|error| anyhow::anyhow!("invalid MCP header value for '{name}': {error}"))?;
        headers.insert(header_name, header_value);
    }
    let client = reqwest::Client::builder()
        .build()
        .map_err(|error| anyhow::anyhow!("failed to build HTTP client for MCP: {error}"))?;
    let timeout = Duration::from_millis(config.tool_call_timeout_ms.max(1));
    let tools_changed = Arc::new(AtomicBool::new(false));
    let mcp_client = Arc::new(McpClient {
        inner: Mutex::new(ClientState {
            transport: Transport::Http(HttpIo {
                name: config.name.clone(),
                client,
                url: url.to_string(),
                headers,
                session_id: None,
                tools_changed: Arc::clone(&tools_changed),
            }),
            next_id: 1,
            timeout,
            capabilities: json!({}),
        }),
        tools_changed,
    });
    let defs = mcp_client.initialize().await.map_err(|error| {
        anyhow::anyhow!("MCP server '{}' handshake failed: {error}", config.name)
    })?;
    Ok((mcp_client, defs))
}

pub async fn connect_config(
    config: &McpServerConfig,
    workspace: Option<&Path>,
) -> anyhow::Result<(Arc<McpClient>, Vec<McpToolDef>)> {
    match config.transport {
        McpTransport::Stdio => connect_stdio_scoped(config, None, workspace).await,
        McpTransport::StreamableHttp => connect_streamable_http(config).await,
    }
}

fn truncate_chars(value: impl AsRef<str>, max_chars: usize) -> String {
    let value = value.as_ref();
    let mut chars = value.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    fn mock_response(message: &Value) -> String {
        format!("{}\n", serde_json::to_string(message).unwrap())
    }

    async fn mock_stdio_server(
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
                "initialize" => json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": { "tools": {}, "resources": {}, "prompts": {} }
                }),
                "tools/list" => json!({"tools": [{
                    "name": "echo-tool",
                    "description": "Echo an input",
                    "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}
                }]}),
                "resources/list" => json!({"resources": [{
                    "uri": "file:///doc.txt", "name": "doc", "mimeType": "text/plain"
                }]}),
                "resources/read" => json!({"contents": [{
                    "uri": message["params"]["uri"], "mimeType": "text/plain", "text": "doc body"
                }]}),
                "resources/templates/list" => json!({"resourceTemplates": []}),
                "prompts/list" => json!({"prompts": [{
                    "name": "greet", "description": "Greeting prompt"
                }]}),
                "prompts/get" => json!({
                    "description": "Greeting prompt",
                    "messages": [{"role": "user", "content": {"type": "text", "text": "hello there"}}]
                }),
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
                    .write_all(mock_response(&reply).as_bytes())
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    }

    #[tokio::test]
    async fn stdio_handshake_lists_and_calls_tools() {
        let (client_r, server_w) = duplex(64 * 1024);
        let (server_r, client_w) = duplex(64 * 1024);
        let server = tokio::spawn(mock_stdio_server(
            BufReader::new(server_r).lines(),
            server_w,
        ));
        let (client, defs) = McpClient::connect_io(client_r, client_w, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].name, "echo-tool");
        let result = client
            .call_tool("echo-tool", json!({"text": "hello mcp"}))
            .await
            .unwrap();
        assert_eq!(result["content"][0]["text"], "hello mcp");
        let failed = client
            .call_tool("echo-tool", json!({"text": "fail"}))
            .await
            .unwrap();
        assert_eq!(failed["isError"], true);
        server.abort();
    }

    #[tokio::test]
    async fn stdio_declares_capabilities_and_reads_resources_and_prompts() {
        let (client_r, server_w) = duplex(64 * 1024);
        let (server_r, client_w) = duplex(64 * 1024);
        let server = tokio::spawn(mock_stdio_server(
            BufReader::new(server_r).lines(),
            server_w,
        ));
        let (client, defs) = McpClient::connect_io(client_r, client_w, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(defs.len(), 1);
        assert!(client.supports_capability("tools").await);
        assert!(client.supports_capability("resources").await);
        assert!(client.supports_capability("prompts").await);
        assert!(!client.supports_capability("logging").await);
        let resources = client.list_resources().await.unwrap();
        assert_eq!(resources["resources"][0]["name"], "doc");
        let resource = client.read_resource("file:///doc.txt").await.unwrap();
        assert_eq!(resource["contents"][0]["text"], "doc body");
        let templates = client.list_resource_templates().await.unwrap();
        assert_eq!(templates["resourceTemplates"].as_array().unwrap().len(), 0);
        let prompts = client.list_prompts().await.unwrap();
        assert_eq!(prompts["prompts"][0]["name"], "greet");
        let prompt = client
            .get_prompt("greet", Some(json!({"who": "x"})))
            .await
            .unwrap();
        assert_eq!(prompt["messages"][0]["content"]["text"], "hello there");
        assert!(!client.take_tools_changed());
        server.abort();
    }

    #[tokio::test]
    async fn stdio_records_tools_list_changed_notification() {
        let (client_r, mut server_w) = duplex(64 * 1024);
        let (server_r, client_w) = duplex(64 * 1024);
        let mut server_reader = BufReader::new(server_r).lines();
        let server = tokio::spawn(async move {
            while let Ok(Some(line)) = server_reader.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                let Some(method) = message.get("method").and_then(Value::as_str) else {
                    continue;
                };
                if method == "notifications/initialized" {
                    continue;
                }
                let id = message.get("id").cloned().unwrap();
                let result = match method {
                    "initialize" => json!({
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": {"tools": {}}
                    }),
                    "tools/list" => json!({"tools": [{"name": "echo"}]}),
                    "tools/call" => {
                        let note =
                            json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"});
                        let _ = server_w.write_all(format!("{note}\n").as_bytes()).await;
                        json!({"content": [{"type": "text", "text": "ok"}]})
                    }
                    _ => json!({}),
                };
                let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                let _ = server_w.write_all(mock_response(&reply).as_bytes()).await;
            }
        });
        let (client, _) = McpClient::connect_io(client_r, client_w, Duration::from_secs(5))
            .await
            .unwrap();
        client.call_tool("echo", json!({})).await.unwrap();
        assert!(client.take_tools_changed());
        assert!(!client.take_tools_changed());
        server.abort();
    }

    async fn mock_http_server(
        listener: tokio::net::TcpListener,
        sse: bool,
        seen_session: Arc<StdMutex<Vec<String>>>,
    ) {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let seen_session = Arc::clone(&seen_session);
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
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        (name.eq_ignore_ascii_case("content-length"))
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while buffer.len() < header_end + content_length {
                    let Ok(read) = socket.read(&mut chunk).await else {
                        return;
                    };
                    if read == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                }
                if let Some(session) = headers.lines().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("mcp-session-id")
                        .then(|| value.trim().to_string())
                }) {
                    seen_session.lock().unwrap().push(session);
                }
                let body = &buffer[header_end..buffer.len().min(header_end + content_length)];
                let message: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                let method = message.get("method").and_then(Value::as_str).unwrap_or("");
                let id = message.get("id").cloned();
                let Some(id) = id else {
                    let response =
                        "HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                    let _ = socket.write_all(response.as_bytes()).await;
                    return;
                };
                let result = match method {
                    "initialize" => json!({
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": {"tools": {}}
                    }),
                    "tools/list" => json!({"tools": [{
                        "name": "ping",
                        "description": "ping tool",
                        "inputSchema": {"type": "object"}
                    }]}),
                    "tools/call" => json!({"content": [{"type": "text", "text": "pong"}]}),
                    _ => json!({}),
                };
                let payload = json!({"jsonrpc": "2.0", "id": id, "result": result});
                let response = if sse {
                    let event = format!(
                        "event: message\ndata: {}\n\n",
                        serde_json::to_string(&payload).unwrap()
                    );
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nmcp-session-id: session-1\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{}",
                        event.len(),
                        event
                    )
                } else {
                    let body = serde_json::to_string(&payload).unwrap();
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nmcp-session-id: session-1\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    )
                };
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    }

    #[tokio::test]
    async fn streamable_http_uses_json_and_session_id() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let server = tokio::spawn(mock_http_server(listener, false, Arc::clone(&seen)));
        let config = McpServerConfig {
            name: "http-peer".into(),
            transport: McpTransport::StreamableHttp,
            url: Some(format!("http://{addr}/mcp")),
            tool_call_timeout_ms: 5_000,
            ..Default::default()
        };
        let (client, defs) = connect_streamable_http(&config).await.unwrap();
        assert_eq!(defs.len(), 1);
        let result = client.call_tool("ping", json!({})).await.unwrap();
        assert_eq!(result["content"][0]["text"], "pong");
        assert!(seen.lock().unwrap().iter().any(|s| s == "session-1"));
        server.abort();
    }

    #[tokio::test]
    async fn streamable_http_accepts_sse_responses() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let server = tokio::spawn(mock_http_server(listener, true, Arc::clone(&seen)));
        let config = McpServerConfig {
            name: "sse-peer".into(),
            transport: McpTransport::StreamableHttp,
            url: Some(format!("http://{addr}/mcp")),
            tool_call_timeout_ms: 5_000,
            ..Default::default()
        };
        let (client, defs) = connect_streamable_http(&config).await.unwrap();
        assert_eq!(defs.len(), 1);
        let result = client.call_tool("ping", json!({})).await.unwrap();
        assert_eq!(result["content"][0]["text"], "pong");
        server.abort();
    }

    #[tokio::test]
    async fn stdio_timeout_reports_method() {
        let (client_r, mut server_w) = duplex(64 * 1024);
        let (server_r, client_w) = duplex(64 * 1024);
        let mut server_reader = BufReader::new(server_r).lines();
        let server = tokio::spawn(async move {
            while let Ok(Some(line)) = server_reader.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                let Some(method) = message.get("method").and_then(Value::as_str) else {
                    continue;
                };
                if method == "notifications/initialized" {
                    continue;
                }
                if method == "tools/call" {
                    // Deliberately never reply to the tool call.
                    continue;
                }
                let id = message.get("id").cloned().unwrap();
                let result = match method {
                    "initialize" => json!({
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": {"tools": {}}
                    }),
                    "tools/list" => json!({"tools": []}),
                    _ => json!({}),
                };
                let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                let _ = server_w.write_all(mock_response(&reply).as_bytes()).await;
            }
        });
        let (client, _) = McpClient::connect_io(client_r, client_w, Duration::from_millis(100))
            .await
            .unwrap();
        let error = client
            .call_tool("echo", json!({}))
            .await
            .expect_err("call should time out");
        assert!(error.to_string().contains("tools/call"), "{error}");
        server.abort();
    }
}
