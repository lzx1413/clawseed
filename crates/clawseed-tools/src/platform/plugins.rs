//! Platform plugin runtime adapter boundary.
//!
//! CETP request/response handling stays in `plugins.rs`; spawning the resident
//! plugin process and its runtime guard belong to the active platform adapter.

use async_trait::async_trait;
use clawseed_api::tool_context::BindMount;
use std::path::{Path, PathBuf};
use tokio::process::Child;

pub(crate) struct PluginPermissions<'a> {
    pub(crate) workspace: &'a str,
    pub(crate) network: &'a str,
    pub(crate) environment: &'a [String],
}

pub(crate) struct PluginSpawnRequest<'a> {
    pub(crate) language: &'a str,
    pub(crate) entry: &'a Path,
    pub(crate) plugin_root: &'a Path,
    pub(crate) workspace: &'a Path,
    pub(crate) runtime_dir: Option<PathBuf>,
    pub(crate) plugin_id: &'a str,
    pub(crate) permissions: &'a PluginPermissions<'a>,
    pub(crate) mounts: &'a [BindMount],
}

/// Resources that must stay alive while a persistent plugin runs.
pub(crate) struct PluginRuntimeGuard {
    #[cfg(unix)]
    inner: crate::platform::linux::LinuxPluginGuard,
    #[cfg(not(unix))]
    _unsupported: (),
}

impl PluginRuntimeGuard {
    #[cfg(unix)]
    pub(crate) fn from_linux(inner: crate::platform::linux::LinuxPluginGuard) -> Self {
        Self { inner }
    }

    /// Host directory mounted at `/out`, or `None` when no runtime is active.
    pub(crate) fn out_dir(&self) -> Option<&Path> {
        #[cfg(unix)]
        {
            Some(self.inner.out_dir())
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// Host directory mounted at `/workspace`, if any.
    pub(crate) fn workspace_mount(&self) -> Option<&Path> {
        #[cfg(unix)]
        {
            self.inner.workspace_mount()
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

#[async_trait]
pub(crate) trait PluginRuntime: Send + Sync {
    async fn spawn(
        &self,
        request: PluginSpawnRequest<'_>,
    ) -> anyhow::Result<(Child, PluginRuntimeGuard)>;
}

#[cfg(not(unix))]
pub(crate) struct UnsupportedPluginRuntime;

#[cfg(not(unix))]
#[async_trait]
impl PluginRuntime for UnsupportedPluginRuntime {
    async fn spawn(
        &self,
        _request: PluginSpawnRequest<'_>,
    ) -> anyhow::Result<(Child, PluginRuntimeGuard)> {
        anyhow::bail!("no plugin runtime adapter is available for this platform")
    }
}
