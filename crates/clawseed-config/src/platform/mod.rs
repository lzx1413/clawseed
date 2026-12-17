//! Platform adapters for filesystem access policy.
//!
//! Core configuration and workspace policy stay platform-neutral. Adapters add
//! OS-specific roots and bind mounts without teaching core modules about any
//! particular platform.

use std::path::PathBuf;

use clawseed_api::tool_context::BindMount;

use crate::schema::Config;

pub mod android;
pub mod fs;

/// Additional filesystem access contributed by a platform adapter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlatformFilesystemAccess {
    /// Readable roots to add to the configured roots.
    pub extra_roots: Vec<PathBuf>,
    /// Writable roots to add alongside the configured writable roots.
    pub writable_roots: Vec<PathBuf>,
    /// Bind mounts exposed to isolated runtimes.
    pub mounts: Vec<BindMount>,
}

/// Platform-specific filesystem policy extension point.
pub trait FilesystemAccessAdapter: Send + Sync {
    fn augment(&self, config: &Config, access: &mut PlatformFilesystemAccess);
}

/// Adapter used when the platform adds no extra filesystem access.
pub struct NoopFilesystemAdapter;

impl FilesystemAccessAdapter for NoopFilesystemAdapter {
    fn augment(&self, _config: &Config, _access: &mut PlatformFilesystemAccess) {}
}

/// Active filesystem access adapter for this build target.
pub fn filesystem_access_adapter() -> &'static dyn FilesystemAccessAdapter {
    #[cfg(any(target_os = "android", feature = "android"))]
    {
        &android::AndroidFilesystemAdapter
    }
    #[cfg(not(any(target_os = "android", feature = "android")))]
    {
        &NoopFilesystemAdapter
    }
}

/// Compute platform-specific filesystem additions for `config`.
pub fn platform_filesystem_access(config: &Config) -> PlatformFilesystemAccess {
    let mut access = PlatformFilesystemAccess::default();
    filesystem_access_adapter().augment(config, &mut access);
    access
}
