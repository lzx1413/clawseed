//! Platform-neutral command execution protocol, executor registry, and tool plumbing.

use async_trait::async_trait;
use clawseed_api::tool::ToolResult;
use clawseed_api::tool_context::{BindMount, ToolContext, ToolProgressReporter};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

pub const MAX_SYNC_TIMEOUT_SECS: u64 = 300;
pub const MAX_BACKGROUND_TIMEOUT_SECS: u64 = 3600;
const DEFAULT_MAX_OUTPUT_BYTES: usize = 1_048_576;
const MAX_OUTPUT_BYTES: usize = 4 * 1_024 * 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandTermination {
    Exited,
    TimedOut,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub termination: CommandTermination,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Opaque command backend identifier.
///
/// Backends are supplied by registered [`CommandExecutor`] adapters, so the
/// protocol does not enumerate platform-specific runtime names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CommandBackend(String);

impl CommandBackend {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Default native workspace shell backend.
    pub fn host() -> Self {
        Self::new("host")
    }

    /// User-space Linux runtime backend when registered by the host adapter.
    pub fn linux() -> Self {
        Self::new("linux")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for CommandBackend {
    fn default() -> Self {
        Self::host()
    }
}

impl fmt::Display for CommandBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone)]
pub struct CommandOptions {
    pub backend: CommandBackend,
    pub timeout: Duration,
    pub max_output_bytes: usize,
}

/// Platform-neutral command execution request.
pub struct CommandRequest<'a> {
    pub command: &'a str,
    pub workspace: &'a Path,
    pub timeout: Duration,
    pub max_output_bytes: usize,
    pub cancel_rx: Option<watch::Receiver<bool>>,
    pub runtime_dir: Option<PathBuf>,
    pub mounts: &'a [BindMount],
    /// Configured host shell backend (`[shell].backend`) for Windows adapters.
    pub shell_backend: Option<&'a str>,
    /// Optional cumulative progress reporter for long-running commands.
    pub progress: Option<ToolProgressReporter>,
}

/// Concrete execution backend adapter (host shell, container runtime, etc.).
#[async_trait]
pub trait CommandExecutor: Send + Sync {
    /// Canonical backend id exposed in tool schemas.
    fn id(&self) -> &str;

    /// Optional legacy aliases accepted but not advertised in schemas.
    fn aliases(&self) -> &[&str] {
        &[]
    }

    /// Human-readable capability description for tool schemas.
    fn description(&self) -> &str;

    async fn execute(&self, request: CommandRequest<'_>) -> anyhow::Result<CommandOutput>;
}

/// Registry of command executor adapters for one runtime instance.
pub struct CommandRuntime {
    executors: Vec<Arc<dyn CommandExecutor>>,
    default_backend: CommandBackend,
    shell_backend: Option<String>,
}

impl CommandRuntime {
    pub fn new(executors: Vec<Arc<dyn CommandExecutor>>, default_backend: CommandBackend) -> Self {
        Self {
            executors,
            default_backend,
            shell_backend: None,
        }
    }

    /// Attach the configured host shell backend (used by the Windows adapter).
    pub fn with_shell_backend(mut self, shell_backend: Option<String>) -> Self {
        self.shell_backend = shell_backend;
        self
    }

    pub fn shell_backend(&self) -> Option<&str> {
        self.shell_backend.as_deref()
    }

    /// Default runtime assembled by the active platform adapter.
    pub fn standard() -> Arc<Self> {
        crate::platform::command_runtime()
    }

    /// Default runtime with an explicit host shell backend configuration.
    pub fn standard_with_shell(shell_backend: Option<String>) -> Arc<Self> {
        crate::platform::command_runtime_with_shell(shell_backend)
    }

    pub fn default_backend(&self) -> &CommandBackend {
        &self.default_backend
    }

    pub fn executors(&self) -> &[Arc<dyn CommandExecutor>] {
        &self.executors
    }

    /// Whether an executor for this canonical backend id is registered.
    pub fn has_backend(&self, backend_id: &str) -> bool {
        self.resolve_backend(backend_id).is_some()
    }

    /// Resolve a canonical backend id or adapter alias to the canonical id.
    pub fn resolve_backend(&self, raw: &str) -> Option<CommandBackend> {
        self.executors
            .iter()
            .find(|executor| executor.id() == raw || executor.aliases().contains(&raw))
            .map(|executor| CommandBackend::new(executor.id()))
    }

    fn backend_list(&self) -> String {
        self.executors
            .iter()
            .map(|executor| executor.id().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }

    async fn execute(
        &self,
        backend: &CommandBackend,
        request: CommandRequest<'_>,
    ) -> anyhow::Result<CommandOutput> {
        let executor = self
            .executors
            .iter()
            .find(|executor| executor.id() == backend.as_str())
            .ok_or_else(|| anyhow::anyhow!("unknown command backend: {backend}"))?;
        executor.execute(request).await
    }
}

impl CommandOptions {
    pub(crate) fn from_args(
        args: &Value,
        runtime: &CommandRuntime,
        default_backend: &CommandBackend,
        default_timeout_secs: u64,
        max_timeout_secs: u64,
    ) -> Result<Self, String> {
        let backend = match args.get("backend") {
            None => default_backend.clone(),
            Some(value) => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| format!("backend must be one of: {}", runtime.backend_list()))?;
                runtime
                    .resolve_backend(raw)
                    .ok_or_else(|| format!("backend must be one of: {}", runtime.backend_list()))?
            }
        };
        let timeout = match args.get("timeout_secs") {
            None => default_timeout_secs,
            Some(value) => value
                .as_u64()
                .filter(|value| (1..=max_timeout_secs).contains(value))
                .ok_or("timeout_secs is outside the supported range")?,
        };
        let max_output_bytes = match args.get("max_output_bytes") {
            None => DEFAULT_MAX_OUTPUT_BYTES,
            Some(value) => value
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .filter(|value| (1024..=MAX_OUTPUT_BYTES).contains(value))
                .ok_or("max_output_bytes must be between 1024 and 4194304")?,
        };
        Ok(Self {
            backend,
            timeout: Duration::from_secs(timeout),
            max_output_bytes,
        })
    }
}

pub(crate) fn command_schema(runtime: &CommandRuntime, max_timeout_secs: u64) -> Value {
    let backends: Vec<&str> = runtime
        .executors()
        .iter()
        .map(|executor| executor.id())
        .collect();
    let backend_details = runtime
        .executors()
        .iter()
        .map(|executor| format!("{}: {}", executor.id(), executor.description()))
        .collect::<Vec<_>>()
        .join("; ");
    let default_backend = runtime.default_backend().as_str();
    json!({
        "type": "object",
        "properties": {
            "command": {"type": "string", "description": "Shell command to run in the workspace"},
            "backend": {
                "type": "string",
                "enum": backends,
                "default": default_backend,
                "description": format!("Command backend. {backend_details}. Default: {default_backend}.")
            },
            "timeout_secs": {"type": "integer", "minimum": 1, "maximum": max_timeout_secs},
            "max_output_bytes": {"type": "integer", "minimum": 1024, "maximum": MAX_OUTPUT_BYTES}
        },
        "required": ["command"],
        "additionalProperties": false
    })
}

pub(crate) fn failure(message: impl Into<String>) -> ToolResult {
    ToolResult {
        media: Vec::new(),
        success: false,
        output: String::new(),
        error: Some(message.into()),
        presentation: None,
    }
}

pub(crate) async fn execute_sync(
    args: Value,
    ctx: &dyn ToolContext,
    runtime: &CommandRuntime,
    default_backend: &CommandBackend,
    default_timeout_secs: u64,
    runtime_dir: Option<PathBuf>,
) -> anyhow::Result<ToolResult> {
    let Some(command) = args
        .get("command")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(failure("command_required"));
    };
    let options = match CommandOptions::from_args(
        &args,
        runtime,
        default_backend,
        default_timeout_secs,
        MAX_SYNC_TIMEOUT_SECS,
    ) {
        Ok(options) => options,
        Err(error) => return Ok(failure(error)),
    };
    let timeout_secs = options.timeout.as_secs();
    let result = match run_workspace_command(
        runtime,
        command,
        ctx.workspace_dir(),
        options,
        None,
        runtime_dir,
        ctx.bind_mounts(),
        ctx.progress_reporter(),
    )
    .await
    {
        Ok(result) => result,
        Err(error) => return Ok(failure(error.to_string())),
    };
    let error = match result.termination {
        CommandTermination::TimedOut => {
            Some(format!("Command timed out after {timeout_secs} seconds"))
        }
        CommandTermination::Cancelled => Some("Command was cancelled".into()),
        CommandTermination::Exited if result.exit_code != Some(0) => {
            Some(if result.stderr.is_empty() {
                format!("Command exited with code {:?}", result.exit_code)
            } else {
                result.stderr
            })
        }
        CommandTermination::Exited => None,
    };
    Ok(ToolResult {
        media: Vec::new(),
        success: error.is_none(),
        output: result.stdout,
        error,
        presentation: None,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_workspace_command(
    runtime: &CommandRuntime,
    command: &str,
    workspace: &Path,
    options: CommandOptions,
    cancel_rx: Option<watch::Receiver<bool>>,
    runtime_dir: Option<PathBuf>,
    mounts: &[BindMount],
    progress: Option<ToolProgressReporter>,
) -> anyhow::Result<CommandOutput> {
    if cancel_rx.as_ref().is_some_and(|cancel| *cancel.borrow()) {
        return Ok(CommandOutput {
            termination: CommandTermination::Cancelled,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
        });
    }
    anyhow::ensure!(
        workspace.is_dir(),
        "workspace is not a directory: {}",
        workspace.display()
    );
    runtime
        .execute(
            &options.backend,
            CommandRequest {
                command,
                workspace,
                timeout: options.timeout,
                max_output_bytes: options.max_output_bytes,
                cancel_rx,
                runtime_dir,
                mounts,
                shell_backend: runtime.shell_backend(),
                progress,
            },
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_backend_and_limits_without_falling_back() {
        let runtime = CommandRuntime::standard();
        let default = CommandBackend::host();
        let parse = |args| CommandOptions::from_args(&args, &runtime, &default, 30, 300);
        assert_eq!(parse(json!({})).unwrap().backend, CommandBackend::host());
        assert_eq!(
            parse(json!({"backend":"android"})).unwrap().backend,
            CommandBackend::host()
        );
        #[cfg(unix)]
        {
            assert_eq!(
                parse(json!({"backend":"linux"})).unwrap().backend,
                CommandBackend::linux()
            );
        }
        #[cfg(windows)]
        {
            assert!(parse(json!({"backend":"linux"})).is_err());
        }
        for args in [
            json!({"backend":"unknown"}),
            json!({"backend":null}),
            json!({"timeout_secs":0}),
            json!({"timeout_secs":301}),
            json!({"timeout_secs":1.5}),
            json!({"max_output_bytes":1023}),
        ] {
            assert!(parse(args).is_err());
        }
    }

    #[test]
    fn schema_advertises_registered_backends_only() {
        let runtime = CommandRuntime::new(
            vec![Arc::new(crate::shell::HostShellExecutor)],
            CommandBackend::host(),
        );
        let schema = command_schema(&runtime, 30);
        assert_eq!(
            schema["properties"]["backend"]["enum"],
            json!(["host"]),
            "android is an accepted alias, not an advertised backend"
        );
        assert_eq!(schema["properties"]["backend"]["default"], "host");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn synchronous_tools_share_backend_routing_and_do_not_fall_back() {
        use clawseed_api::tool::Tool;
        let (runtime, context) = crate::platform::linux::tests::fake_runtime();
        let shell = crate::shell::ShellTool::new();
        for backend in [None, Some("host"), Some("android")] {
            let mut args = json!({"command":"printf host"});
            if let Some(backend) = backend {
                args["backend"] = json!(backend);
            }
            let result = shell.execute(args, &context).await.unwrap();
            assert!(result.success, "{result:?}");
            assert_eq!(result.output, "host");
            assert!(!runtime.path().join("launched").exists());
        }
        let command_runtime = CommandRuntime::standard();
        let result = execute_sync(
            json!({"command":"printf linux", "backend":"linux"}),
            &context,
            &command_runtime,
            &CommandBackend::host(),
            30,
            Some(runtime.path().into()),
        )
        .await
        .unwrap();
        assert!(result.success, "{result:?}");
        assert_eq!(result.output, "linux");
        assert!(runtime.path().join("launched").exists());
        let missing = tempfile::tempdir().unwrap();
        let result = execute_sync(
            json!({"command":"touch should-not-run", "backend":"linux"}),
            &context,
            &command_runtime,
            &CommandBackend::host(),
            30,
            Some(missing.path().into()),
        )
        .await
        .unwrap();
        assert!(!result.success);
        assert!(!context.workspace_dir().join("should-not-run").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancellation_before_dispatch_never_starts_a_process() {
        let workspace = tempfile::tempdir().unwrap();
        let runtime = CommandRuntime::standard();
        for backend in [CommandBackend::host(), CommandBackend::linux()] {
            let (_sender, receiver) = watch::channel(true);
            let output = run_workspace_command(
                &runtime,
                "touch should-not-run",
                workspace.path(),
                CommandOptions {
                    backend,
                    timeout: Duration::from_secs(1),
                    max_output_bytes: 1024,
                },
                Some(receiver),
                None,
                &[],
                None,
            )
            .await
            .unwrap();
            assert_eq!(output.termination, CommandTermination::Cancelled);
            assert!(!workspace.path().join("should-not-run").exists());
        }
    }
}
