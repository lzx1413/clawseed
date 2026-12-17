//! Unix safe-file opener using `O_PATH`/`O_NOFOLLOW` on every component.

use std::fs::File;
use std::path::Path;

use clawseed_api::media::MediaError;

use super::SafeFileOpener;

pub(crate) struct UnixSafeFileOpener;

impl SafeFileOpener for UnixSafeFileOpener {
    fn open_relative(&self, root: &Path, rel: &Path) -> Result<File, MediaError> {
        use rustix::fs::{Mode, OFlags, openat};

        let mut names: Vec<&std::ffi::OsStr> = Vec::new();
        for part in rel.components() {
            let std::path::Component::Normal(name) = part else {
                return Err(MediaError::PathUnavailable);
            };
            names.push(name);
        }
        let mut dir = File::open(root).map_err(|_| MediaError::PathUnavailable)?;
        let Some((last, intermediates)) = names.split_last() else {
            return Ok(dir);
        };
        for name in intermediates {
            dir = openat(
                &dir,
                *name,
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| MediaError::PathUnavailable)?
            .into();
        }
        let file = openat(
            &dir,
            *last,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| MediaError::PathUnavailable)?;
        Ok(file.into())
    }

    fn open_absolute(&self, path: &Path) -> Result<File, MediaError> {
        use rustix::fs::{Mode, OFlags, open, openat};

        let mut names: Vec<&std::ffi::OsStr> = Vec::new();
        for part in path.components() {
            match part {
                std::path::Component::Normal(name) => names.push(name),
                std::path::Component::RootDir => {}
                _ => return Err(MediaError::PathUnavailable),
            }
        }
        // Every ancestor, including `/`, is opened `O_PATH`: traversal only
        // needs the search/execute bit. An `O_RDONLY` open would demand read
        // permission and fail on Android, where SELinux denies untrusted_app
        // `read` on the root directory (`rootfs`) and `/data` is
        // `drwxrwx--x system system` with no read bit for the app uid. Only the
        // final component is opened for reading.
        let mut dir: File = open("/", OFlags::PATH | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| MediaError::PathUnavailable)?
            .into();
        let Some((last, intermediates)) = names.split_last() else {
            return Ok(dir);
        };
        for name in intermediates {
            dir = openat(
                &dir,
                *name,
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| MediaError::PathUnavailable)?
            .into();
        }
        let file = openat(
            &dir,
            *last,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| MediaError::PathUnavailable)?;
        Ok(file.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// An execute-only ancestor must still be traversable: this is the Android
    /// shape of `/data`, which the app uid may enter but not read. Discriminates
    /// when the test process is not root (root bypasses DAC).
    #[test]
    fn nofollow_absolute_traverses_execute_only_ancestors() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let target = locked.join("edges.png");
        std::fs::write(&target, b"payload").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o111)).unwrap();
        let opened = UnixSafeFileOpener.open_absolute(&target);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut file = opened.expect("execute-only ancestors must be traversable");
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"payload");
    }

    /// `O_PATH` traversal must not weaken the symlink refusal.
    #[test]
    fn nofollow_absolute_rejects_symlinked_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("edges.png"), b"payload").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let err = UnixSafeFileOpener
            .open_absolute(&link.join("edges.png"))
            .unwrap_err();
        assert!(matches!(err, MediaError::PathUnavailable));
    }
}
