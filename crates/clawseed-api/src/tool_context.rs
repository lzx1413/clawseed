//! ToolContext — the execution context for tool runs.
//!
//! Provides the workspace directory and other environment info
//! that tools may need during execution.

use std::path::{Path, PathBuf};

use crate::user_profile::UserContext;

/// A bind mount exposed to the local Linux runtime: `host` directory on the
/// gateway filesystem appears as `guest` path inside the runtime.
#[derive(Debug, Clone)]
pub struct LinuxMount {
    /// Directory on the host (gateway) filesystem.
    pub host: PathBuf,
    /// Absolute path inside the Linux runtime.
    pub guest: String,
}

/// Core trait for tool execution context.
pub trait ToolContext: Send + Sync {
    /// The workspace directory for file operations.
    fn workspace_dir(&self) -> &Path;

    /// Anchor workspace holding internal state (memory, skills, SOUL.md).
    /// Defaults to the tool workspace for runtimes without separation.
    fn home_dir(&self) -> &Path {
        self.workspace_dir()
    }

    /// Canonical roots file tools may read beyond the workspace itself.
    fn allowed_roots(&self) -> &[PathBuf] {
        &[]
    }

    /// Roots file tools may write outside the workspace itself.
    fn writable_roots(&self) -> &[PathBuf] {
        &[]
    }

    /// Bind mounts for the local Linux runtime (empty when unavailable).
    fn linux_mounts(&self) -> &[LinuxMount] {
        &[]
    }

    /// Authenticated user/session identity supplied by the transport.
    fn user_context(&self) -> Option<&UserContext> {
        None
    }

    /// Namespace assigned by the runtime after persona resolution.
    fn knowledge_namespace(&self) -> &str {
        "default"
    }

    /// Identifier of the agent turn currently executing this tool.
    fn turn_id(&self) -> Option<&str> {
        None
    }

    /// Provider-assigned identifier of the current tool call.
    fn tool_call_id(&self) -> Option<&str> {
        None
    }

    /// Images attached to the current user turn with request-local source paths.
    /// Extensions may use these paths only for the current tool invocation.
    fn image_attachments(&self) -> &[crate::provider::ImageAttachment] {
        &[]
    }
}
