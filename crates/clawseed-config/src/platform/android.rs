//! Android filesystem access adapter.
//!
//! Android grants file-tool access to shared storage (`/storage/emulated/0`)
//! only after an explicit user grant, and exposes the app-private external
//! directory through the embedded gateway environment.

use std::path::{Path, PathBuf};

use clawseed_api::tool_context::BindMount;

use super::{FilesystemAccessAdapter, PlatformFilesystemAccess};
use crate::schema::Config;

const PHONE_ACCESS_ENV: &str = "CLAWSEED_FS_PHONE_ACCESS";
const EXTERNAL_DIR_ENV: &str = "CLAWSEED_FS_ANDROID_EXTERNAL_DIR";
const SHARED_STORAGE_STORE: &str = "/storage/emulated/0";
const PHONE_ACCESS_KEY: &str = "phone_access";

/// Android adapter for `FilesystemConfig.platform` extensions and environment.
pub struct AndroidFilesystemAdapter;

impl FilesystemAccessAdapter for AndroidFilesystemAdapter {
    fn augment(&self, config: &Config, access: &mut PlatformFilesystemAccess) {
        let phone_access_env = std::env::var(PHONE_ACCESS_ENV).ok();
        let external_dir_env = std::env::var_os(EXTERNAL_DIR_ENV).map(PathBuf::from);
        let additions = filesystem_access_from(
            phone_access_enabled(config, phone_access_env.as_deref()),
            Path::new(SHARED_STORAGE_STORE),
            external_dir_env.as_deref(),
        );
        access.extra_roots.extend(additions.extra_roots);
        access.writable_roots.extend(additions.writable_roots);
        access.mounts.extend(additions.mounts);
    }
}

/// Compute Android access additions from config extension, env values, and paths.
pub(crate) fn filesystem_access_from(
    phone_access: bool,
    shared_storage: &Path,
    external_dir: Option<&Path>,
) -> PlatformFilesystemAccess {
    let mut access = PlatformFilesystemAccess::default();
    if phone_access && let Ok(shared) = shared_storage.canonicalize() {
        add_root(&mut access, shared, "/sdcard");
    }
    if let Some(host) = external_dir.and_then(|dir| dir.canonicalize().ok()) {
        add_root(&mut access, host, "/external");
    }
    access
}

fn add_root(access: &mut PlatformFilesystemAccess, host: PathBuf, guest: &str) {
    access.extra_roots.push(host.clone());
    access.writable_roots.push(host.clone());
    access.mounts.push(BindMount {
        host,
        guest: guest.to_string(),
    });
}

/// Read `phone_access` from the platform extension table, with env override.
pub(crate) fn phone_access_enabled(config: &Config, env_value: Option<&str>) -> bool {
    match env_value {
        Some(value) => is_truthy(value),
        None => config
            .filesystem
            .platform
            .get(PHONE_ACCESS_KEY)
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
    }
}

fn is_truthy(value: &str) -> bool {
    value == "1" || value.eq_ignore_ascii_case("true")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_access_reads_platform_extension_and_env_override() {
        let config: Config = toml::from_str("[filesystem]\nphone_access = true\n").unwrap();
        assert!(phone_access_enabled(&config, None));
        assert!(!phone_access_enabled(&config, Some("0")));
        assert!(!phone_access_enabled(&config, Some("false")));
        assert!(phone_access_enabled(&config, Some("TRUE")));

        let disabled: Config = toml::from_str("[filesystem]\n").unwrap();
        assert!(!phone_access_enabled(&disabled, None));
    }

    #[test]
    fn external_dir_mounts_as_external_and_shared_storage_as_sdcard() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("shared");
        let external = tmp.path().join("external");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::create_dir_all(&external).unwrap();

        let access = filesystem_access_from(true, &shared, Some(&external));
        let shared_canon = shared.canonicalize().unwrap();
        let external_canon = external.canonicalize().unwrap();

        assert!(access.extra_roots.contains(&shared_canon));
        assert!(access.writable_roots.contains(&shared_canon));
        assert!(access.extra_roots.contains(&external_canon));
        assert!(access.writable_roots.contains(&external_canon));
        assert!(
            access
                .mounts
                .iter()
                .any(|mount| { mount.host == shared_canon && mount.guest == "/sdcard" })
        );
        assert!(
            access
                .mounts
                .iter()
                .any(|mount| { mount.host == external_canon && mount.guest == "/external" })
        );
    }

    #[test]
    fn phone_access_disabled_leaves_shared_storage_unmounted() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("shared");
        std::fs::create_dir_all(&shared).unwrap();

        let access = filesystem_access_from(false, &shared, None);
        assert!(access.extra_roots.is_empty());
        assert!(access.mounts.is_empty());
    }
}
