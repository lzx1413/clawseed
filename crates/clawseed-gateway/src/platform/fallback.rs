//! Portable safe-file opener fallback based on canonicalization.

use std::fs::File;
use std::path::Path;

use clawseed_api::media::MediaError;

use super::SafeFileOpener;

pub(crate) struct FallbackSafeFileOpener;

impl SafeFileOpener for FallbackSafeFileOpener {
    fn open_relative(&self, root: &Path, rel: &Path) -> Result<File, MediaError> {
        let target = root.join(rel);
        let canonical = target
            .canonicalize()
            .map_err(|_| MediaError::PathUnavailable)?;
        let root = root
            .canonicalize()
            .map_err(|_| MediaError::PathUnavailable)?;
        if !canonical.starts_with(root) {
            return Err(MediaError::PathUnavailable);
        }
        File::open(canonical).map_err(|_| MediaError::PathUnavailable)
    }

    fn open_absolute(&self, path: &Path) -> Result<File, MediaError> {
        File::open(path).map_err(|_| MediaError::PathUnavailable)
    }
}
