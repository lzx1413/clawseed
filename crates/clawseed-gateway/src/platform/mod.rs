//! Platform adapters for gateway filesystem safety.

use std::fs::File;
use std::path::Path;

use clawseed_api::media::MediaError;

#[cfg(not(unix))]
mod fallback;
#[cfg(unix)]
mod unix;

/// Opens files without following symlinks on any path component.
pub(crate) trait SafeFileOpener: Send + Sync {
    fn open_relative(&self, root: &Path, rel: &Path) -> Result<File, MediaError>;
    fn open_absolute(&self, path: &Path) -> Result<File, MediaError>;
}

/// Active safe file opener for this target.
pub(crate) fn safe_file_opener() -> &'static dyn SafeFileOpener {
    #[cfg(unix)]
    {
        &unix::UnixSafeFileOpener
    }
    #[cfg(not(unix))]
    {
        &fallback::FallbackSafeFileOpener
    }
}
