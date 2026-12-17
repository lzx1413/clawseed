//! Platform filesystem helpers for tool-side state files.

use std::fs::File;
use std::io;
use std::path::Path;

/// Restrict a private state directory to the current user where supported.
pub(crate) fn secure_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Acquire a non-blocking exclusive lock on an already-open lock file.
pub(crate) fn try_lock_exclusive(file: &File) -> io::Result<()> {
    // Rust's File::try_lock still returns Unsupported on Android. Use the
    // native flock operation there, matching std's Linux locking semantics.
    #[cfg(target_os = "android")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor remains open for the store's lifetime.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        file.try_lock().map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn secure_directory_sets_private_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("state");
        std::fs::create_dir(&nested).unwrap();
        secure_directory(&nested).unwrap();
        let mode = nested.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn exclusive_lock_rejects_second_holder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.lock");
        let first = File::create(&path).unwrap();
        try_lock_exclusive(&first).unwrap();
        let second = File::open(&path).unwrap();
        assert!(try_lock_exclusive(&second).is_err());
    }
}
