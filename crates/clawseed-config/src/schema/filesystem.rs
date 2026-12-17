//! Filesystem access policy for tool execution (external storage roots).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// External storage roots granted to file tools beyond the session workspace.
///
/// These settings widen *file tool* access only; they are not a sandbox for
/// shell commands. Platform-specific keys in the same TOML section (for
/// example Android's `phone_access`) are preserved in `platform` and consumed
/// by the active platform adapter.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FilesystemConfig {
    /// Additional readable roots (absolute paths) for file tools.
    #[serde(default)]
    pub extra_roots: Vec<PathBuf>,

    /// Roots where file tools may write outside the session workspace.
    /// Must be a subset of the readable roots to have any effect.
    #[serde(default)]
    pub writable_roots: Vec<PathBuf>,

    /// Opaque platform-adapter settings kept across config load/save.
    #[serde(flatten)]
    pub platform: toml::Table,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_empty_and_toml_section_is_optional() {
        let fs = FilesystemConfig::default();
        assert!(fs.extra_roots.is_empty());
        assert!(fs.writable_roots.is_empty());
        assert!(fs.platform.is_empty());
        let parsed: FilesystemConfig = toml::from_str("").unwrap();
        assert!(parsed.platform.is_empty());
        let parsed: FilesystemConfig = toml::from_str(
            "phone_access = true\nextra_roots = [\"/sdcard\"]\nwritable_roots = [\"/sdcard/Download\"]\n",
        )
        .unwrap();
        assert_eq!(
            parsed
                .platform
                .get("phone_access")
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(parsed.extra_roots, vec![PathBuf::from("/sdcard")]);
        assert_eq!(
            parsed.writable_roots,
            vec![PathBuf::from("/sdcard/Download")]
        );
    }

    #[test]
    fn platform_settings_round_trip_through_toml() {
        let parsed: FilesystemConfig =
            toml::from_str("phone_access = true\nextra_roots = [\"/data\"]\n").unwrap();
        let serialized = toml::to_string(&parsed).unwrap();
        assert!(serialized.contains("phone_access = true"));
        let reparsed: FilesystemConfig = toml::from_str(&serialized).unwrap();
        assert_eq!(
            reparsed
                .platform
                .get("phone_access")
                .and_then(|v| v.as_bool()),
            Some(true)
        );
    }
}
