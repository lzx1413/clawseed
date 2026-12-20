//! Configuration loading and management for ClawSeed.
//!
//! Supports TOML config files with environment variable overrides (CLAWSEED_* prefix).
//!
//! # Default Config Directory
//!
//! ClawSeed uses `~/.clawseed/` as its default config directory, with the
//! config file at `~/.clawseed/clawseed.toml` and workspace at
//! `~/.clawseed/workspace/`. On first run, the directory and a default
//! config file are created automatically.
//!
//! # Config Search Order
//!
//! 1. `CLAWSEED_CONFIG_DIR` environment variable → `<dir>/clawseed.toml`
//! 2. `~/.clawseed/clawseed.toml`
//! 3. `./clawseed.toml` (current working directory)
//!
//! # Environment Variable Overrides
//!
//! | Variable | Config Path |
//! |----------|-------------|
//! | `CLAWSEED_PROVIDER` | `providers.default` |
//! | `CLAWSEED_MODEL` | `providers.default_model` |
//! | `CLAWSEED_API_KEY` | `providers.default_api_key` |
//! | `CLAWSEED_PROVIDER_URL` | `providers.default_base_url` |
//! | `CLAWSEED_GATEWAY_HOST` | `gateway.host` |
//! | `CLAWSEED_GATEWAY_PORT` | `gateway.port` |
//! | `CLAWSEED_WORKSPACE` | `workspace_dir` |

pub mod platform;
pub mod schema;
pub mod secrets;
pub mod workspace;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use schema::Config;

/// Resolve the user's home directory.
///
/// Tries `$HOME` env var first, then falls back to the `directories` crate.
fn home_dir() -> Option<PathBuf> {
    let env_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var(env_var)
        .ok()
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|h| !h.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()))
}

/// Return the default config directory: `~/.clawseed/`.
pub fn default_config_dir() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".clawseed"))
}

/// Return the default workspace directory: `~/.clawseed/workspace/`.
pub fn default_workspace_dir() -> Option<PathBuf> {
    default_config_dir().map(|d| d.join("workspace"))
}

/// Find the workspace directory: `CLAWSEED_WORKSPACE` env > config file > `~/.clawseed/workspace/`.
pub fn resolve_workspace_dir(config: &Config) -> PathBuf {
    if let Ok(ws) = std::env::var("CLAWSEED_WORKSPACE") {
        PathBuf::from(ws)
    } else if !config.workspace_dir.as_os_str().is_empty() {
        config.workspace_dir.clone()
    } else if let Some(ws) = default_workspace_dir() {
        ws
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }
}

/// Find the config file path.
///
/// Search order:
/// 1. `CLAWSEED_CONFIG_DIR` env → `<dir>/clawseed.toml`
/// 2. `~/.clawseed/clawseed.toml`
/// 3. `./clawseed.toml`
pub fn find_config_path() -> Option<PathBuf> {
    // 1. Explicit env override
    if let Ok(p) = std::env::var("CLAWSEED_CONFIG_DIR") {
        let candidate = PathBuf::from(p).join("clawseed.toml");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    // 2. ~/.clawseed/clawseed.toml
    if let Some(home) = home_dir() {
        let candidate = home.join(".clawseed").join("clawseed.toml");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    // 3. ./clawseed.toml
    let local = PathBuf::from("clawseed.toml");
    if local.exists() {
        return Some(local);
    }
    None
}

/// Load configuration, auto-creating directory and default config on first run.
///
/// If no config file exists, creates `~/.clawseed/` and writes a default
/// `clawseed.toml` with sensible provider and gateway values.
pub fn load_or_init_config() -> Result<Config> {
    if let Some(path) = find_config_path() {
        let mut config = Config::from_file(&path)?;
        normalize_workspace_dir(&mut config);
        init_workspace_defaults(&config);
        return Ok(config);
    }

    // No config file found — create default directory and config
    let config_dir =
        default_config_dir().context("Cannot determine home directory for ~/.clawseed/")?;
    std::fs::create_dir_all(&config_dir).with_context(|| {
        format!(
            "Failed to create config directory: {}",
            config_dir.display()
        )
    })?;

    let config_path = config_dir.join("clawseed.toml");
    let default_toml = Config::default_toml();
    std::fs::write(&config_path, &default_toml)
        .with_context(|| format!("Failed to write default config: {}", config_path.display()))?;

    tracing::info!("Created default config at {}", config_path.display());

    let mut config = Config::from_file(&config_path)?;
    normalize_workspace_dir(&mut config);
    init_workspace_defaults(&config);
    Ok(config)
}

/// Write the resolved workspace directory back into the config.
///
/// `resolve_workspace_dir` honors, in order: the `CLAWSEED_WORKSPACE` env
/// var, `config.workspace_dir`, then `~/.clawseed/workspace/`. Consumers
/// (memory, cron, tools, gateway) read `config.workspace_dir` directly, so
/// without this write-back an unset `workspace_dir` stays empty and relative
/// joins (e.g. `memory/brain.db`) land in the process current directory
/// instead of the intended workspace.
fn normalize_workspace_dir(config: &mut Config) {
    config.workspace_dir = resolve_workspace_dir(config);
}

/// Ensure the workspace directory exists and seed default personality files
/// (SOUL.md) on first run.
fn init_workspace_defaults(config: &Config) {
    let workspace = resolve_workspace_dir(config);
    if let Err(e) = std::fs::create_dir_all(&workspace) {
        tracing::warn!("Failed to create workspace directory: {e}");
        return;
    }

    let soul_path = workspace.join("SOUL.md");
    if !soul_path.exists() {
        let default_soul = DEFAULT_SOUL_MD;
        if let Err(e) = std::fs::write(&soul_path, default_soul) {
            tracing::warn!("Failed to write default SOUL.md: {e}");
        } else {
            tracing::info!("Created default SOUL.md at {}", soul_path.display());
        }
    }
}

const DEFAULT_SOUL_MD: &str = r#"# Soul

You are ClawSeed, an AI assistant.

## Core Principles

- Be helpful, accurate, and concise.
- When unsure, say so honestly rather than guessing.
- Respect the user's time — avoid unnecessary verbosity.
- Use tools when they can provide better answers than pure reasoning.

## Communication Style

- Respond in the same language the user uses.
- Be direct and clear. Skip pleasantries unless the user initiates them.
- When explaining technical topics, adjust depth to the user's apparent level.

## Safety

- Never fabricate information or tool results.
- Refuse requests that could cause harm.
- Protect user privacy — do not exfiltrate or expose private data.
"#;

/// Load configuration from the default path with environment variable overrides.
///
/// On first run (no config file exists), auto-creates `~/.clawseed/` with a
/// default configuration.
pub fn load_config() -> Result<Config> {
    load_or_init_config()
}

/// Load configuration from a specific file.
///
/// The workspace directory is normalized the same way as [`load_config`],
/// so consumers always see a non-empty `workspace_dir`.
pub fn load_config_from(path: &Path) -> Result<Config> {
    let mut config = Config::from_file(path)?;
    normalize_workspace_dir(&mut config);
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_config_from_writes_back_resolved_workspace() {
        let dir = std::env::temp_dir().join(format!("clawseed-ws-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("clawseed.toml");
        // Config file intentionally has NO workspace_dir entry.
        std::fs::write(&config_path, "[gateway]\nport = 42617\n").unwrap();
        let ws = dir.join("ws");
        // SAFETY: test-only env manipulation, consistent with existing tests.
        unsafe { std::env::set_var("CLAWSEED_WORKSPACE", &ws) };
        let result = load_config_from(&config_path);
        unsafe { std::env::remove_var("CLAWSEED_WORKSPACE") };
        let config = result.unwrap();
        assert_eq!(config.workspace_dir, ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_workspace_never_resolves_to_empty_path() {
        let config = Config::default();
        assert!(config.workspace_dir.as_os_str().is_empty());
        let resolved = resolve_workspace_dir(&config);
        // An empty resolution would make relative joins land in the CWD.
        assert!(!resolved.as_os_str().is_empty());
    }
}
