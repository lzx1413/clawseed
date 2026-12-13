//! Host-provided plugin hot reload for tools.
//!
//! The gateway binds an implementation to each live session before a turn
//! runs; runtimes without plugin management (plain CLI, tests) leave it unset
//! and tools fall back to the documented restart path.

use async_trait::async_trait;

/// Result of a reload-and-admit request.
#[derive(Debug, Clone, Default)]
pub struct PluginReloadOutcome {
    /// Qualified names of all plugin tools registered after the reload.
    pub registered_tools: Vec<String>,
    /// Names newly added to the calling persona's tool admission list.
    pub admitted_tools: Vec<String>,
    /// Persona the admission was applied to; `None` when the host has no
    /// persona entry bound (reload still happened, admission was skipped).
    pub persona: Option<String>,
}

/// Reload installed plugins and admit one plugin's tools to the calling
/// session's persona.
///
/// Implementations must stop resident plugin sessions before re-discovering,
/// so a registered tool never keeps executing code that was replaced on disk.
#[async_trait]
pub trait PluginReloadHook: Send + Sync {
    /// Re-discover plugins from disk, swap the registered tools, and admit
    /// `plugin_id`'s tools to the bound persona. Live conversations pick up
    /// the new tools at their next turn boundary.
    async fn reload_and_admit(&self, plugin_id: &str) -> anyhow::Result<PluginReloadOutcome>;
}
