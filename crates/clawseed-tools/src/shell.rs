//! Host shell tool and platform-neutral executor adapter.

use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::Value;
use std::sync::Arc;

use crate::command::{
    CommandBackend, CommandExecutor, CommandOutput, CommandRequest, CommandRuntime,
    MAX_SYNC_TIMEOUT_SECS,
};

const SHELL_TIMEOUT_SECS: u64 = 30;

/// Build a host shell command for callers outside the tool runtime (cron).
pub fn host_shell_command(
    command: &str,
    workspace: &std::path::Path,
) -> anyhow::Result<tokio::process::Command> {
    #[cfg(windows)]
    {
        Ok(crate::platform::windows::command_for_script(
            None, command, workspace,
        ))
    }
    #[cfg(unix)]
    {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c").arg(command).current_dir(workspace);
        Ok(cmd)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (command, workspace);
        anyhow::bail!("host shell execution is not supported on this platform")
    }
}

pub struct ShellTool {
    runtime: Arc<CommandRuntime>,
}

impl ShellTool {
    pub fn new() -> Self {
        Self::with_runtime(CommandRuntime::standard())
    }

    pub fn with_runtime(runtime: Arc<CommandRuntime>) -> Self {
        Self { runtime }
    }
}

impl Default for ShellTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for ShellTool {
    fn name(&self) -> &str {
        "shell"
    }
    fn description(&self) -> &str {
        "Run a workspace command in the default shell backend. Use the `backend` argument to choose another available command backend. Use background_run for asynchronous tasks."
    }
    fn parameters_schema(&self) -> Value {
        crate::command::command_schema(&self.runtime, MAX_SYNC_TIMEOUT_SECS)
    }
    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        crate::command::execute_sync(
            args,
            ctx,
            &self.runtime,
            &CommandBackend::host(),
            SHELL_TIMEOUT_SECS,
            None,
        )
        .await
    }
}

/// Native workspace shell executor adapter.
pub struct HostShellExecutor;

#[async_trait]
impl CommandExecutor for HostShellExecutor {
    fn id(&self) -> &str {
        "host"
    }

    /// Legacy name used by earlier Android/native tool calls.
    fn aliases(&self) -> &[&str] {
        &["android"]
    }

    fn description(&self) -> &str {
        "native workspace shell"
    }

    async fn execute(&self, request: CommandRequest<'_>) -> anyhow::Result<CommandOutput> {
        #[cfg(unix)]
        {
            crate::platform::unix::run_shell_command_with_progress(
                request.command,
                request.workspace,
                request.timeout,
                request.max_output_bytes,
                request.cancel_rx,
                request.progress,
            )
            .await
        }
        #[cfg(windows)]
        {
            crate::platform::windows::run_shell_command_with_progress(
                request.command,
                request.workspace,
                request.timeout,
                request.max_output_bytes,
                request.cancel_rx,
                request.shell_backend,
                request.progress,
            )
            .await
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = request;
            anyhow::bail!("command execution is not supported on this platform")
        }
    }
}
