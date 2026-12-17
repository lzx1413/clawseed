//! Private credential file helpers.

use std::io;
use std::path::Path;

/// Restrict newly created credential files to the current user where supported.
pub(crate) fn apply_private_file_mode(opts: &mut tokio::fs::OpenOptions) {
    #[cfg(unix)]
    {
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    {
        let _ = opts;
    }
}

/// Write bytes to `path` as a private credential file.
pub(crate) async fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use tokio::io::AsyncWriteExt;

    let mut opts = tokio::fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    apply_private_file_mode(&mut opts);
    let mut file = opts.open(path).await?;
    file.write_all(bytes).await?;
    file.flush().await?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn private_file_is_created_with_owner_only_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile");
        write_private_file(&path, b"secret").await.unwrap();
        let mode = path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
