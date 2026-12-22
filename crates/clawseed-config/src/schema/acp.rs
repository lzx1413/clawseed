//! ACP (Agent Client Protocol) adapter configuration.

use serde::{Deserialize, Serialize};

/// ACP stdio adapter configuration (`[acp]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpConfig {
    /// Whether the `clawseed acp` subcommand is allowed to start.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Maximum number of active ACP sessions.
    #[serde(default = "default_max_concurrent_sessions")]
    pub max_concurrent_sessions: usize,
    /// Permission request timeout; timeouts are treated as denial.
    #[serde(default = "default_permission_timeout_secs")]
    pub permission_timeout_secs: u64,
    /// Reserved for ACP-2 client filesystem capability.
    #[serde(default)]
    pub allow_client_fs: bool,
    /// Reserved for ACP-2 client terminal capability.
    #[serde(default)]
    pub allow_client_terminal: bool,
    /// Allow connecting stdio MCP servers provided by the ACP client.
    /// Disabled by default: spawning client-supplied commands bypasses the
    /// normal tool approval flow.
    #[serde(default)]
    pub allow_client_mcp: bool,
}

fn default_true() -> bool {
    true
}

fn default_max_concurrent_sessions() -> usize {
    2
}

fn default_permission_timeout_secs() -> u64 {
    120
}

impl Default for AcpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_concurrent_sessions: default_max_concurrent_sessions(),
            permission_timeout_secs: default_permission_timeout_secs(),
            allow_client_fs: false,
            allow_client_terminal: false,
            allow_client_mcp: false,
        }
    }
}
