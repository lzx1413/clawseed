//! Workspace registry types and path-safety helpers.
//!
//! A *workspace* is a user project directory the agent's file/shell tools
//! operate in. It is distinct from the *anchor* (`config.workspace_dir`),
//! which keeps internal state (memory, sessions.db, SOUL.md, skills) and
//! never moves when sessions bind to other workspaces.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A registered workspace entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    /// Stable identifier, `ws_<uuid>`.
    pub id: String,
    /// Canonical absolute directory path.
    pub path: PathBuf,
    /// Human-readable title shown in clients.
    pub title: String,
    /// When the workspace was registered.
    pub created_at: DateTime<Utc>,
    /// When the entry was last modified (e.g. renamed).
    pub updated_at: DateTime<Utc>,
}

impl Workspace {
    /// Create a new entry with a fresh id. `path` must already be canonical.
    pub fn new(path: PathBuf, title: String) -> Self {
        let now = Utc::now();
        Self {
            id: format!("ws_{}", uuid::Uuid::new_v4().simple()),
            path,
            title,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Canonicalize a directory path for registration or session binding.
///
/// The directory must exist; symlinks are resolved so later containment
/// checks cannot be bypassed through a link.
pub fn canonical_workspace_path(path: &Path) -> std::io::Result<PathBuf> {
    let canonical = path.canonicalize()?;
    if !canonical.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "workspace path is not a directory",
        ));
    }
    Ok(canonical)
}

/// Whether a canonical `path` lies within any of the canonical `roots`.
pub fn path_within_roots(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

/// Internal state directories under the anchor workspace must never be
/// registered as user workspaces (nor anything beneath them).
pub fn is_internal_state_path(path: &Path, anchor: &Path) -> bool {
    const INTERNAL: [&str; 4] = ["gateway", "memory", "user_model", "cron"];
    INTERNAL
        .iter()
        .any(|name| path.starts_with(anchor.join(name)))
}

/// Effective allowed roots for workspace registration and session cwd
/// binding: the anchor workspace plus any configured extra roots.
///
/// An empty `gateway.workspace_roots` therefore means "anchor only", and the
/// anchor itself is always allowed so the default workspace keeps working.
/// Non-existent configured roots are skipped.
pub fn effective_workspace_roots(config: &crate::schema::Config) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(anchor) = config.workspace_dir.canonicalize() {
        roots.push(anchor);
    }
    for root in &config.gateway.workspace_roots {
        if let Ok(canonical) = root.canonicalize()
            && !roots.contains(&canonical)
        {
            roots.push(canonical);
        }
    }
    roots
}

/// File-tool roots and Linux runtime mounts derived from `[filesystem]` plus
/// the Android environment overrides.
///
/// Returns `(extra_roots, writable_roots, mounts)`:
/// - configured extra roots are readable; configured writable roots are also
///   writable; both are canonicalized and non-existent entries are skipped
/// - `filesystem.phone_access` (or `CLAWSEED_FS_PHONE_ACCESS=1` applied during
///   config load) exposes `/storage/emulated/0` as `/sdcard`
/// - `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` exposes the app-private external dir
///   as `/external`
/// - on desktop/server extra roots mount with `guest == host`
///
/// Mounts are bind-mount hints for the Linux runtime; they are not a write
/// sandbox (write restrictions live in the file-tool layer).
pub fn filesystem_policy(
    config: &crate::schema::Config,
) -> (
    Vec<PathBuf>,
    Vec<PathBuf>,
    Vec<clawseed_api::tool_context::LinuxMount>,
) {
    use clawseed_api::tool_context::LinuxMount;
    let mut extra_roots: Vec<PathBuf> = config
        .filesystem
        .extra_roots
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    let mut writable_roots: Vec<PathBuf> = config
        .filesystem
        .writable_roots
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    let mut mounts: Vec<LinuxMount> = extra_roots
        .iter()
        .map(|host| LinuxMount {
            guest: host.to_string_lossy().into_owned(),
            host: host.clone(),
        })
        .collect();
    if config.filesystem.phone_access
        && let Ok(shared) = Path::new("/storage/emulated/0").canonicalize()
    {
        if !extra_roots.contains(&shared) {
            extra_roots.push(shared.clone());
        }
        if !writable_roots.contains(&shared) {
            writable_roots.push(shared.clone());
        }
        mounts.push(LinuxMount {
            host: shared,
            guest: "/sdcard".to_string(),
        });
    }
    if let Ok(dir) = std::env::var("CLAWSEED_FS_ANDROID_EXTERNAL_DIR")
        && let Ok(host) = PathBuf::from(dir).canonicalize()
    {
        if !extra_roots.contains(&host) {
            extra_roots.push(host.clone());
        }
        if !writable_roots.contains(&host) {
            writable_roots.push(host.clone());
        }
        mounts.push(LinuxMount {
            host,
            guest: "/external".to_string(),
        });
    }
    (extra_roots, writable_roots, mounts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_ids_are_unique_and_prefixed() {
        let a = Workspace::new(PathBuf::from("/tmp/a"), "A".into());
        let b = Workspace::new(PathBuf::from("/tmp/b"), "B".into());
        assert!(a.id.starts_with("ws_"));
        assert_ne!(a.id, b.id);
        assert_eq!(a.created_at, a.updated_at);
    }

    #[test]
    fn canonical_path_requires_existing_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("project");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            canonical_workspace_path(&dir).unwrap(),
            dir.canonicalize().unwrap()
        );
        let file = dir.join("file.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(canonical_workspace_path(&file).is_err());
        assert!(canonical_workspace_path(&tmp.path().join("missing")).is_err());
    }

    #[test]
    fn containment_and_internal_state_checks() {
        let anchor = Path::new("/home/u/.clawseed/workspace");
        let roots = vec![anchor.to_path_buf(), PathBuf::from("/data/projects")];
        assert!(path_within_roots(Path::new("/data/projects/app"), &roots));
        assert!(path_within_roots(anchor, &roots));
        assert!(!path_within_roots(Path::new("/etc"), &roots));
        // Prefix lookalikes must not match.
        assert!(!path_within_roots(Path::new("/data/projects-evil"), &roots));

        assert!(is_internal_state_path(&anchor.join("gateway"), anchor));
        assert!(is_internal_state_path(&anchor.join("memory/sub"), anchor));
        assert!(is_internal_state_path(&anchor.join("cron"), anchor));
        assert!(is_internal_state_path(&anchor.join("user_model"), anchor));
        assert!(!is_internal_state_path(&anchor.join("projects"), anchor));
        assert!(!is_internal_state_path(
            Path::new("/data/projects/gateway"),
            anchor
        ));
    }

    #[test]
    fn effective_roots_default_to_anchor_and_dedupe() {
        let tmp = tempfile::tempdir().unwrap();
        let anchor = tmp.path().join("anchor");
        let extra = tmp.path().join("extra");
        std::fs::create_dir_all(&anchor).unwrap();
        std::fs::create_dir_all(&extra).unwrap();
        let mut config = crate::schema::Config {
            workspace_dir: anchor.clone(),
            ..Default::default()
        };
        // Empty list → anchor only.
        let roots = effective_workspace_roots(&config);
        assert_eq!(roots, vec![anchor.canonicalize().unwrap()]);
        // Configured roots are added; duplicates and missing dirs skipped.
        config.gateway.workspace_roots =
            vec![extra.clone(), anchor.clone(), tmp.path().join("missing")];
        let roots = effective_workspace_roots(&config);
        assert_eq!(
            roots,
            vec![
                anchor.canonicalize().unwrap(),
                extra.canonicalize().unwrap()
            ]
        );
    }

    #[test]
    fn workspace_serde_round_trip() {
        let ws = Workspace::new(PathBuf::from("/tmp/project"), "我的项目".into());
        let json = serde_json::to_string(&ws).unwrap();
        let back: Workspace = serde_json::from_str(&json).unwrap();
        assert_eq!(back.id, ws.id);
        assert_eq!(back.title, "我的项目");
        assert_eq!(back.path, ws.path);
    }
}
