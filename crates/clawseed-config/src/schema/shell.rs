//! Host shell execution configuration.

use serde::{Deserialize, Serialize};

/// Shell configuration (`[shell]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellConfig {
    /// Preferred host shell backend: `auto`, `git-bash`, `pwsh`, `powershell`,
    /// or `cmd`. Windows only; Unix/Android continue using the POSIX adapter.
    #[serde(default = "default_shell_backend")]
    pub backend: String,
}

fn default_shell_backend() -> String {
    "auto".to_string()
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            backend: default_shell_backend(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_auto_backend() {
        let config = ShellConfig::default();
        assert_eq!(config.backend, "auto");
        let parsed: ShellConfig = toml::from_str("").unwrap();
        assert_eq!(parsed.backend, "auto");
        let parsed: ShellConfig = toml::from_str("backend = \"pwsh\"").unwrap();
        assert_eq!(parsed.backend, "pwsh");
    }
}
