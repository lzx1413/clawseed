//! ACP client filesystem and terminal bridges.
//!
//! These tools are only registered when the operator enables
//! `[acp].allow_client_fs` / `[acp].allow_client_terminal` and the client
//! advertises the matching capability during `initialize`. Path resolution
//! stays on the server side using the same workspace/root policy as built-in
//! tools, and every call still passes through the approval gate.

use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Weak;
use std::time::Duration;

use crate::{ServerState, normalize_path_display};

const CLIENT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ClientCapabilities {
    pub fs_read: bool,
    pub fs_write: bool,
    pub terminal: bool,
}

pub(crate) fn parse_client_capabilities(params: &Value) -> ClientCapabilities {
    let Some(caps) = params.get("clientCapabilities") else {
        return ClientCapabilities::default();
    };
    let fs = caps.get("fs");
    let fs_read = fs
        .and_then(|value| value.get("readTextFile"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let fs_write = fs
        .and_then(|value| value.get("writeTextFile"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let terminal = caps
        .get("terminal")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    ClientCapabilities {
        fs_read,
        fs_write,
        terminal,
    }
}

fn bridge_failure(message: impl Into<String>) -> ToolResult {
    ToolResult {
        media: Vec::new(),
        success: false,
        output: String::new(),
        error: Some(message.into()),
        presentation: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientPathAccess {
    Read,
    Write,
}

fn canonicalize_lenient(path: &Path) -> Result<std::path::PathBuf, ToolResult> {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return Ok(canonical);
    }
    let mut remainder: Vec<std::ffi::OsString> = Vec::new();
    let mut ancestor = path.to_path_buf();
    loop {
        let Some(parent) = ancestor
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        else {
            return Err(bridge_failure(format!(
                "Cannot resolve path {}: no existing ancestor",
                path.display()
            )));
        };
        if let Some(name) = ancestor.file_name() {
            remainder.push(name.to_os_string());
        }
        ancestor = parent.to_path_buf();
        if let Ok(mut canonical) = std::fs::canonicalize(&ancestor) {
            for part in remainder.iter().rev() {
                if part == ".." {
                    return Err(bridge_failure("Path traversal ('..') is not allowed."));
                }
                canonical.push(part);
            }
            return Ok(canonical);
        }
    }
}

fn resolve_client_path(
    path: &str,
    ctx: &dyn ToolContext,
    access: ClientPathAccess,
) -> Result<std::path::PathBuf, ToolResult> {
    if path.trim().is_empty() {
        return Err(bridge_failure("Path must not be empty."));
    }
    let raw = Path::new(path);
    if raw
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(bridge_failure("Path traversal ('..') is not allowed."));
    }
    let workspace = std::fs::canonicalize(ctx.workspace_dir())
        .unwrap_or_else(|_| ctx.workspace_dir().to_path_buf());
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        workspace.join(raw)
    };
    let canonical = canonicalize_lenient(&joined)?;
    let in_workspace = canonical.starts_with(&workspace);
    let in_allowed = ctx.allowed_roots().iter().any(|root| {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        canonical.starts_with(root)
    });
    if !in_workspace && !in_allowed {
        return Err(bridge_failure(format!("Path {path} is outside workspace")));
    }
    let writable = ctx.writable_roots().iter().any(|root| {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        canonical.starts_with(root)
    });
    if access == ClientPathAccess::Write && !in_workspace && !writable {
        return Err(bridge_failure(format!("Path {path} is not writable")));
    }
    Ok(canonical)
}

fn client_path(path: &Path) -> String {
    normalize_path_display(&path.to_string_lossy())
}

struct ClientBridge {
    state: Weak<ServerState>,
    session_id: String,
}

impl ClientBridge {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ToolResult> {
        let Some(state) = self.state.upgrade() else {
            return Err(bridge_failure("ACP server unavailable"));
        };
        state
            .request_client(&self.session_id, method, params, timeout)
            .await
            .map_err(|error| bridge_failure(error.message))
    }
}

pub(crate) struct ClientFileReadTool {
    bridge: ClientBridge,
}

impl ClientFileReadTool {
    fn new(state: &std::sync::Arc<ServerState>, session_id: &str) -> Self {
        Self {
            bridge: ClientBridge {
                state: std::sync::Arc::downgrade(state),
                session_id: session_id.to_string(),
            },
        }
    }
}

#[async_trait]
impl Tool for ClientFileReadTool {
    fn name(&self) -> &str {
        "file_read"
    }

    fn description(&self) -> &str {
        "Read the contents of a file through the ACP client filesystem"
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Path to the file" },
                "offset": { "type": "integer", "description": "Line offset to start from" },
                "limit": { "type": "integer", "description": "Maximum number of lines to read" }
            },
            "required": ["path"]
        })
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let path = args.get("path").and_then(Value::as_str).unwrap_or("");
        let canonical = match resolve_client_path(path, ctx, ClientPathAccess::Read) {
            Ok(path) => path,
            Err(result) => return Ok(result),
        };
        let response = match self
            .bridge
            .request(
                "fs/read_text_file",
                json!({
                    "sessionId": self.bridge.session_id,
                    "path": client_path(&canonical),
                }),
                CLIENT_REQUEST_TIMEOUT,
            )
            .await
        {
            Ok(value) => value,
            Err(result) => return Ok(result),
        };
        let Some(content) = response.get("content").and_then(Value::as_str) else {
            return Ok(bridge_failure(
                "Client fs/read_text_file response missing content",
            ));
        };
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize);
        let output = if offset == 0 && limit.is_none() {
            content.to_string()
        } else {
            let lines: Vec<&str> = content.split_inclusive('\n').collect();
            let start = offset.min(lines.len());
            let end = limit
                .map(|limit| start.saturating_add(limit).min(lines.len()))
                .unwrap_or(lines.len());
            lines[start..end].concat()
        };
        Ok(ToolResult {
            media: Vec::new(),
            success: true,
            output,
            error: None,
            presentation: None,
        })
    }
}

pub(crate) struct ClientFileWriteTool {
    bridge: ClientBridge,
}

impl ClientFileWriteTool {
    fn new(state: &std::sync::Arc<ServerState>, session_id: &str) -> Self {
        Self {
            bridge: ClientBridge {
                state: std::sync::Arc::downgrade(state),
                session_id: session_id.to_string(),
            },
        }
    }
}

#[async_trait]
impl Tool for ClientFileWriteTool {
    fn name(&self) -> &str {
        "file_write"
    }

    fn description(&self) -> &str {
        "Write contents to a file through the ACP client filesystem"
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Path to the file to write" },
                "content": { "type": "string", "description": "The content to write to the file" }
            },
            "required": ["path", "content"]
        })
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let Some(path) = args.get("path").and_then(Value::as_str) else {
            return Ok(bridge_failure("Missing 'path' parameter"));
        };
        let Some(content) = args.get("content").and_then(Value::as_str) else {
            return Ok(bridge_failure("Missing 'content' parameter"));
        };
        let full_path = match resolve_client_path(path, ctx, ClientPathAccess::Write) {
            Ok(path) => path,
            Err(result) => return Ok(result),
        };
        match self
            .bridge
            .request(
                "fs/write_text_file",
                json!({
                    "sessionId": self.bridge.session_id,
                    "path": client_path(&full_path),
                    "content": content,
                }),
                CLIENT_REQUEST_TIMEOUT,
            )
            .await
        {
            Ok(_) => Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output: format!("Wrote {path}"),
                error: None,
                presentation: None,
            }),
            Err(result) => Ok(result),
        }
    }
}

pub(crate) struct ClientFileEditTool {
    bridge: ClientBridge,
}

impl ClientFileEditTool {
    fn new(state: &std::sync::Arc<ServerState>, session_id: &str) -> Self {
        Self {
            bridge: ClientBridge {
                state: std::sync::Arc::downgrade(state),
                session_id: session_id.to_string(),
            },
        }
    }
}

#[async_trait]
impl Tool for ClientFileEditTool {
    fn name(&self) -> &str {
        "file_edit"
    }

    fn description(&self) -> &str {
        "Edit a file through the ACP client filesystem by replacing an exact string"
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Path to the file to edit" },
                "old_string": { "type": "string", "description": "Exact string to replace" },
                "new_string": { "type": "string", "description": "Replacement string" }
            },
            "required": ["path", "old_string", "new_string"]
        })
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let Some(path) = args.get("path").and_then(Value::as_str) else {
            return Ok(bridge_failure("Missing 'path' parameter"));
        };
        let Some(old_string) = args.get("old_string").and_then(Value::as_str) else {
            return Ok(bridge_failure("Missing 'old_string' parameter"));
        };
        let Some(new_string) = args.get("new_string").and_then(Value::as_str) else {
            return Ok(bridge_failure("Missing 'new_string' parameter"));
        };
        let full_path = match resolve_client_path(path, ctx, ClientPathAccess::Write) {
            Ok(path) => path,
            Err(result) => return Ok(result),
        };
        let response = match self
            .bridge
            .request(
                "fs/read_text_file",
                json!({
                    "sessionId": self.bridge.session_id,
                    "path": client_path(&full_path),
                }),
                CLIENT_REQUEST_TIMEOUT,
            )
            .await
        {
            Ok(value) => value,
            Err(result) => return Ok(result),
        };
        let Some(content) = response.get("content").and_then(Value::as_str) else {
            return Ok(bridge_failure(
                "Client fs/read_text_file response missing content",
            ));
        };
        let count = content.matches(old_string).count();
        if count == 0 {
            return Ok(bridge_failure("old_string not found in file"));
        }
        if count > 1 {
            return Ok(bridge_failure(format!(
                "old_string found {count} times; must be unique"
            )));
        }
        let new_content = content.replacen(old_string, new_string, 1);
        match self
            .bridge
            .request(
                "fs/write_text_file",
                json!({
                    "sessionId": self.bridge.session_id,
                    "path": client_path(&full_path),
                    "content": new_content,
                }),
                CLIENT_REQUEST_TIMEOUT,
            )
            .await
        {
            Ok(_) => Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output: format!("Edited {path}"),
                error: None,
                presentation: None,
            }),
            Err(result) => Ok(result),
        }
    }
}

pub(crate) struct ClientShellTool {
    bridge: ClientBridge,
}

impl ClientShellTool {
    fn new(state: &std::sync::Arc<ServerState>, session_id: &str) -> Self {
        Self {
            bridge: ClientBridge {
                state: std::sync::Arc::downgrade(state),
                session_id: session_id.to_string(),
            },
        }
    }
}

/// Translate the user command into command + args for the ACP terminal.
fn terminal_command(command: &str) -> (&'static str, Vec<String>) {
    #[cfg(windows)]
    {
        (
            "cmd.exe",
            vec!["/D".into(), "/S".into(), "/C".into(), command.into()],
        )
    }
    #[cfg(not(windows))]
    {
        ("sh", vec!["-c".into(), command.into()])
    }
}

#[async_trait]
impl Tool for ClientShellTool {
    fn name(&self) -> &str {
        "shell"
    }

    fn description(&self) -> &str {
        "Run a workspace command in the ACP client terminal"
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": { "type": "string", "description": "Shell command to run in the workspace" },
                "backend": { "type": "string", "enum": ["host"], "default": "host" },
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 300 },
                "max_output_bytes": { "type": "integer", "minimum": 1024, "maximum": 4194304 }
            },
            "required": ["command"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let Some(command) = args
            .get("command")
            .and_then(Value::as_str)
            .filter(|command| !command.trim().is_empty())
        else {
            return Ok(bridge_failure("command_required"));
        };
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(30)
            .clamp(1, 300);
        let (program, shell_args) = terminal_command(command);
        let created = match self
            .bridge
            .request(
                "terminal/create",
                json!({
                    "sessionId": self.bridge.session_id,
                    "command": program,
                    "args": shell_args,
                    "cwd": client_path(ctx.workspace_dir()),
                }),
                CLIENT_REQUEST_TIMEOUT,
            )
            .await
        {
            Ok(value) => value,
            Err(result) => return Ok(result),
        };
        let Some(terminal_id) = created.get("terminalId").and_then(Value::as_str) else {
            return Ok(bridge_failure(
                "Client terminal/create response missing terminalId",
            ));
        };
        let terminal_id = terminal_id.to_string();
        let wait = self
            .bridge
            .request(
                "terminal/wait_for_exit",
                json!({
                    "sessionId": self.bridge.session_id,
                    "terminalId": terminal_id,
                }),
                Duration::from_secs(timeout_secs),
            )
            .await;
        let wait = match wait {
            Ok(value) => value,
            Err(result) => {
                let _ = self
                    .bridge
                    .request(
                        "terminal/kill",
                        json!({
                            "sessionId": self.bridge.session_id,
                            "terminalId": terminal_id,
                        }),
                        Duration::from_secs(2),
                    )
                    .await;
                let _ = self
                    .bridge
                    .request(
                        "terminal/release",
                        json!({
                            "sessionId": self.bridge.session_id,
                            "terminalId": terminal_id,
                        }),
                        Duration::from_secs(2),
                    )
                    .await;
                return Ok(result);
            }
        };
        let output_response = self
            .bridge
            .request(
                "terminal/output",
                json!({
                    "sessionId": self.bridge.session_id,
                    "terminalId": terminal_id,
                }),
                Duration::from_secs(5),
            )
            .await;
        let _ = self
            .bridge
            .request(
                "terminal/release",
                json!({
                    "sessionId": self.bridge.session_id,
                    "terminalId": terminal_id,
                }),
                Duration::from_secs(5),
            )
            .await;
        let (output, status_exit_code) = match output_response {
            Ok(value) => (
                value
                    .get("output")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                value
                    .get("exitStatus")
                    .and_then(|status| status.get("exitCode"))
                    .and_then(Value::as_i64),
            ),
            Err(result) => return Ok(result),
        };
        let exit_code = wait
            .get("exitCode")
            .and_then(Value::as_i64)
            .or(status_exit_code);
        let success = exit_code == Some(0);
        Ok(ToolResult {
            media: Vec::new(),
            success,
            output: output.clone(),
            error: if success {
                None
            } else {
                Some(match exit_code {
                    Some(code) => format!("Command exited with code {code}"),
                    None => "Command terminated without an exit code".into(),
                })
            },
            presentation: None,
        })
    }
}

pub(crate) fn client_tools(
    state: &std::sync::Arc<ServerState>,
    session_id: &str,
    caps: ClientCapabilities,
) -> Vec<Box<dyn Tool>> {
    let mut tools: Vec<Box<dyn Tool>> = Vec::new();
    let fs_enabled = state.config.acp.allow_client_fs;
    let fs_read = fs_enabled && caps.fs_read;
    let fs_write = fs_enabled && caps.fs_write;
    if fs_read {
        tools.push(Box::new(ClientFileReadTool::new(state, session_id)));
    }
    if fs_write {
        tools.push(Box::new(ClientFileWriteTool::new(state, session_id)));
        if fs_read {
            tools.push(Box::new(ClientFileEditTool::new(state, session_id)));
        }
    }
    if state.config.acp.allow_client_terminal && caps.terminal {
        tools.push(Box::new(ClientShellTool::new(state, session_id)));
    }
    tools
}
