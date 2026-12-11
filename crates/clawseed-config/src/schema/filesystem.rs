//! Filesystem access policy for tool execution (external storage roots).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// External storage roots granted to file tools beyond the session workspace.
///
/// These settings widen *file tool* access only; they are not a sandbox for
/// shell commands. On Android the embedded gateway sets `phone_access` after
/// the user grants shared-storage permission, and passes the app-specific
/// external directory through `CLAWSEED_FS_ANDROID_EXTERNAL_DIR`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FilesystemConfig {
    /// Android: grant file tools access to shared external storage
    /// (`/storage/emulated/0`, mounted as `/sdcard` in the Linux runtime).
    #[serde(default)]
    pub phone_access: bool,

    /// Additional readable roots (absolute paths) for file tools.
    #[serde(default)]
    pub extra_roots: Vec<PathBuf>,

    /// Roots where file tools may write outside the session workspace.
    /// Must be a subset of the readable roots to have any effect.
    #[serde(default)]
    pub writable_roots: Vec<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_empty_and_toml_section_is_optional() {
        let fs = FilesystemConfig::default();
        assert!(!fs.phone_access);
        assert!(fs.extra_roots.is_empty());
        assert!(fs.writable_roots.is_empty());
        let parsed: FilesystemConfig = toml::from_str("").unwrap();
        assert!(!parsed.phone_access);
        let parsed: FilesystemConfig = toml::from_str(
            "phone_access = true\nextra_roots = [\"/sdcard\"]\nwritable_roots = [\"/sdcard/Download\"]\n",
        )
        .unwrap();
        assert!(parsed.phone_access);
        assert_eq!(parsed.extra_roots, vec![PathBuf::from("/sdcard")]);
        assert_eq!(
            parsed.writable_roots,
            vec![PathBuf::from("/sdcard/Download")]
        );
    }
}
