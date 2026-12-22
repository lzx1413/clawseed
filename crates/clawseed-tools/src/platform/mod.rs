//! Platform command adapter selection.
//!
//! The neutral command protocol lives in [`crate::command`]. This module wires
//! concrete execution adapters for the active target so protocol code never
//! branches on the host OS.

use std::sync::Arc;

use crate::command::{CommandBackend, CommandExecutor, CommandRuntime};

pub(crate) mod capabilities;
pub(crate) mod fs;
pub(crate) mod linux;
pub(crate) mod plugins;
#[cfg(unix)]
pub(crate) mod unix;
#[cfg(any(windows, test))]
pub(crate) mod windows;

/// Whether a local CETP plugin execution runtime is available on this target.
pub fn plugin_runtime_available() -> bool {
    cfg!(unix)
}

/// Active plugin runtime adapter for this target.
pub(crate) fn plugin_runtime() -> &'static dyn plugins::PluginRuntime {
    #[cfg(unix)]
    {
        &linux::LinuxPluginRuntime
    }
    #[cfg(not(unix))]
    {
        &plugins::UnsupportedPluginRuntime
    }
}

/// Platform-specific tool adapters available for the active runtime.
pub(crate) fn supplemental_tools() -> Vec<Box<dyn clawseed_api::tool::Tool>> {
    let runtime = command_runtime();
    let mut tools: Vec<Box<dyn clawseed_api::tool::Tool>> = Vec::new();
    if runtime.has_backend("linux") {
        tools.push(Box::new(crate::linux_exec::LinuxExecTool::new()));
        tools.push(Box::new(crate::linux_exec::RuntimeStatusTool::new()));
    }
    tools
}

/// Append platform system bind mounts required inside Linux guest runtimes.
pub(crate) fn append_linux_guest_system_mounts(cmd: &mut tokio::process::Command, tawcroot: bool) {
    #[cfg(any(target_os = "android", feature = "android"))]
    {
        if tawcroot {
            cmd.args(["-b", "/system:/system", "-b", "/apex:/apex"]);
        } else {
            cmd.args(["-b", "/system", "-b", "/apex"]);
        }
    }
    #[cfg(not(any(target_os = "android", feature = "android")))]
    {
        let _ = (cmd, tawcroot);
    }
}

/// Build the default command runtime from the adapters available on this target.
pub(crate) fn command_runtime() -> Arc<CommandRuntime> {
    command_runtime_with_shell(None)
}

/// Build the default runtime with an explicit Windows host shell backend.
pub(crate) fn command_runtime_with_shell(shell_backend: Option<String>) -> Arc<CommandRuntime> {
    let mut executors: Vec<Arc<dyn CommandExecutor>> = Vec::new();
    #[cfg(unix)]
    {
        executors.push(Arc::new(crate::shell::HostShellExecutor));
        executors.push(Arc::new(linux::LinuxCommandExecutor));
    }
    #[cfg(windows)]
    {
        executors.push(Arc::new(crate::shell::HostShellExecutor));
    }
    Arc::new(
        CommandRuntime::new(executors, CommandBackend::host()).with_shell_backend(shell_backend),
    )
}

/// Shared throttled progress buffer for shell stdout/stderr streaming.
#[derive(Clone)]
pub(crate) struct ShellProgress {
    reporter: clawseed_api::tool_context::ToolProgressReporter,
    state: std::sync::Arc<tokio::sync::Mutex<ShellProgressState>>,
}

struct ShellProgressState {
    text: String,
    last_emit: Option<std::time::Instant>,
}

const MAX_SHELL_PROGRESS_BYTES: usize = 64 * 1024;
const SHELL_PROGRESS_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

impl ShellProgress {
    pub(crate) fn new(reporter: clawseed_api::tool_context::ToolProgressReporter) -> Self {
        Self {
            reporter,
            state: std::sync::Arc::new(tokio::sync::Mutex::new(ShellProgressState {
                text: String::new(),
                last_emit: None,
            })),
        }
    }

    pub(crate) async fn push(&self, chunk: &str) {
        let mut state = self.state.lock().await;
        if state.text.len() >= MAX_SHELL_PROGRESS_BYTES {
            return;
        }
        let remaining = MAX_SHELL_PROGRESS_BYTES - state.text.len();
        let mut cut = chunk.len().min(remaining);
        while cut > 0 && !chunk.is_char_boundary(cut) {
            cut -= 1;
        }
        state.text.push_str(&chunk[..cut]);
        let now = std::time::Instant::now();
        if state
            .last_emit
            .is_none_or(|last| now.duration_since(last) >= SHELL_PROGRESS_INTERVAL)
        {
            state.last_emit = Some(now);
            let snapshot = state.text.clone();
            drop(state);
            (self.reporter)(snapshot);
        }
    }
}
