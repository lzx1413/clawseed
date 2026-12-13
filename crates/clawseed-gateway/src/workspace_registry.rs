//! Persistent workspace registry (`<anchor>/gateway/workspaces.json`).
//!
//! Maps stable `ws_<uuid>` ids to canonical project directories. The anchor
//! workspace (`config.workspace_dir`) is always present as the default entry.
//! Writes are atomic (tmp file + fsync + rename). Deleting an entry only
//! unregisters it; session bindings and files on disk are untouched.

use std::path::{Path, PathBuf};

use clawseed_config::workspace::{
    Workspace, canonical_workspace_path, is_internal_state_path, path_within_roots,
};
use serde::{Deserialize, Serialize};

/// Registry failures mapped to client-facing error codes.
#[derive(Debug)]
pub enum RegistryError {
    /// No entry with the given id.
    NotFound,
    /// Malformed request or unusable path.
    Invalid(String),
    /// Path outside the allowed roots or inside internal state.
    Forbidden,
    /// Filesystem failure while loading/persisting the registry.
    Io(std::io::Error),
}

impl RegistryError {
    /// Stable error code for API responses.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "WORKSPACE_NOT_FOUND",
            Self::Invalid(_) => "WORKSPACE_INVALID",
            Self::Forbidden => "WORKSPACE_FORBIDDEN",
            Self::Io(_) => "WORKSPACE_IO",
        }
    }
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "workspace not found"),
            Self::Invalid(msg) => write!(f, "{msg}"),
            Self::Forbidden => write!(f, "workspace path is not allowed"),
            Self::Io(e) => write!(f, "workspace registry I/O error: {e}"),
        }
    }
}

impl std::error::Error for RegistryError {}

impl From<std::io::Error> for RegistryError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Serialize, Deserialize)]
struct WorkspaceFile {
    version: u32,
    workspaces: Vec<Workspace>,
}

/// In-memory registry with optional JSON persistence.
pub struct WorkspaceRegistry {
    /// None = ephemeral (tests/degraded mode): mutations stay in memory.
    path: Option<PathBuf>,
    /// Canonical anchor path; its entry cannot be unregistered.
    anchor: PathBuf,
    workspaces: Vec<Workspace>,
}

impl WorkspaceRegistry {
    /// Non-persistent registry (tests, or degraded startup).
    pub fn ephemeral() -> Self {
        Self {
            path: None,
            anchor: PathBuf::new(),
            workspaces: Vec::new(),
        }
    }

    /// Load the registry from `registry_path`, creating it when missing.
    /// A corrupt file is logged and rebuilt rather than failing startup.
    pub fn load_or_init(anchor: &Path, registry_path: PathBuf) -> Result<Self, RegistryError> {
        let anchor = canonical_workspace_path(anchor)?;
        let mut workspaces = Vec::new();
        if registry_path.exists() {
            match std::fs::read_to_string(&registry_path)
                .map_err(RegistryError::Io)
                .and_then(|content| {
                    serde_json::from_str::<WorkspaceFile>(&content)
                        .map_err(|e| RegistryError::Invalid(format!("corrupt registry: {e}")))
                }) {
                Ok(file) => workspaces = file.workspaces,
                Err(e) => tracing::warn!(error = %e, "rebuilding workspace registry"),
            }
        }
        let mut reg = Self {
            path: Some(registry_path),
            anchor,
            workspaces,
        };
        reg.ensure_default()?;
        Ok(reg)
    }

    /// Guarantee the anchor workspace is registered (idempotent). Called at
    /// startup and after `PUT /api/config` changes `workspace_dir`.
    pub fn ensure_default(&mut self) -> Result<(), RegistryError> {
        if self.anchor.as_os_str().is_empty() {
            return Ok(());
        }
        if !self.workspaces.iter().any(|w| w.path == self.anchor) {
            let title = self
                .anchor
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "workspace".to_string());
            self.workspaces
                .insert(0, Workspace::new(self.anchor.clone(), title));
            self.save()?;
        }
        Ok(())
    }

    /// Update the anchor after a config change and register it if new.
    pub fn set_anchor(&mut self, anchor: &Path) -> Result<(), RegistryError> {
        self.anchor = canonical_workspace_path(anchor)?;
        self.ensure_default()
    }

    /// All entries, default first.
    pub fn list(&self) -> Vec<Workspace> {
        self.workspaces.clone()
    }

    /// Lookup by id (returns a clone).
    pub fn get(&self, id: &str) -> Option<Workspace> {
        self.workspaces.iter().find(|w| w.id == id).cloned()
    }

    /// Lookup by canonical path.
    pub fn find_by_path(&self, path: &Path) -> Option<Workspace> {
        self.workspaces.iter().find(|w| w.path == path).cloned()
    }

    /// Whether `id` names the default (anchor) entry.
    pub fn is_default(&self, id: &str) -> bool {
        self.get(id)
            .is_some_and(|w| !self.anchor.as_os_str().is_empty() && w.path == self.anchor)
    }

    /// The default (anchor) entry, when registered.
    pub fn default_workspace(&self) -> Option<Workspace> {
        if self.anchor.as_os_str().is_empty() {
            return None;
        }
        self.find_by_path(&self.anchor)
    }

    /// Register a directory. Canonical duplicates return the existing entry.
    /// `roots` are the effective allowed roots (anchor + configured extras).
    pub fn create(
        &mut self,
        path: &Path,
        title: Option<&str>,
        roots: &[PathBuf],
    ) -> Result<Workspace, RegistryError> {
        let canonical = canonical_workspace_path(path)
            .map_err(|e| RegistryError::Invalid(format!("invalid workspace path: {e}")))?;
        if is_internal_state_path(&canonical, &self.anchor) || !path_within_roots(&canonical, roots)
        {
            return Err(RegistryError::Forbidden);
        }
        if let Some(existing) = self.find_by_path(&canonical) {
            return Ok(existing);
        }
        let title = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                canonical
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| canonical.to_string_lossy().into_owned())
            });
        let ws = Workspace::new(canonical, title);
        self.workspaces.push(ws.clone());
        self.save()?;
        Ok(ws)
    }

    /// Rename an entry (title only; the path is immutable).
    pub fn rename(&mut self, id: &str, title: &str) -> Result<Workspace, RegistryError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(RegistryError::Invalid("title is required".to_string()));
        }
        let ws = self
            .workspaces
            .iter_mut()
            .find(|w| w.id == id)
            .ok_or(RegistryError::NotFound)?;
        ws.title = title.to_owned();
        ws.updated_at = chrono::Utc::now();
        let ws = ws.clone();
        self.save()?;
        Ok(ws)
    }

    /// Unregister an entry. The default (anchor) entry cannot be removed.
    /// Returns false when no entry had the id.
    pub fn delete(&mut self, id: &str) -> Result<bool, RegistryError> {
        if self.is_default(id) {
            return Err(RegistryError::Invalid(
                "the default workspace cannot be removed".to_string(),
            ));
        }
        let before = self.workspaces.len();
        self.workspaces.retain(|w| w.id != id);
        let removed = self.workspaces.len() < before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    /// Deterministic directory of a persona's auto-generated workspace
    /// (`<anchor>/personas/<slug-hash>`). The default persona has none.
    pub fn persona_workspace_path(&self, name: &str) -> PathBuf {
        self.anchor
            .join("personas")
            .join(persona_workspace_dirname(name))
    }

    /// Create and register a persona's workspace (idempotent). The default
    /// persona maps to the anchor workspace and yields None. An existing
    /// directory is reused as-is; its files are never overwritten.
    pub fn ensure_persona_workspace(
        &mut self,
        name: &str,
        roots: &[PathBuf],
    ) -> Result<Option<Workspace>, RegistryError> {
        if name == "default" || self.anchor.as_os_str().is_empty() {
            return Ok(None);
        }
        let path = self.persona_workspace_path(name);
        std::fs::create_dir_all(&path)?;
        self.create(&path, Some(name), roots).map(Some)
    }

    /// Unregister a persona's workspace when the persona is deleted.
    /// Files on disk are kept; returns whether an entry was removed.
    pub fn remove_persona_workspace(&mut self, name: &str) -> Result<bool, RegistryError> {
        if name == "default" || self.anchor.as_os_str().is_empty() {
            return Ok(false);
        }
        let path = self.persona_workspace_path(name);
        let canonical = canonical_workspace_path(&path).unwrap_or(path);
        let Some(ws) = self.find_by_path(&canonical) else {
            return Ok(false);
        };
        self.delete(&ws.id)
    }

    fn save(&self) -> Result<(), RegistryError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = WorkspaceFile {
            version: 1,
            workspaces: self.workspaces.clone(),
        };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|e| RegistryError::Invalid(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::File::open(&tmp)?.sync_all()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Resolved workspace binding for a session connection.
#[derive(Debug)]
pub struct SessionWorkspace {
    /// Registry id, when the directory is a registered workspace.
    pub workspace_id: Option<String>,
    /// Canonical tool working directory for the session.
    pub cwd: PathBuf,
    /// Registry title, when known.
    pub title: Option<String>,
}

/// Workspace binding failures mapped to client-facing error codes.
#[derive(Debug)]
pub enum BindError {
    /// Unknown workspace id, or the bound directory no longer exists.
    NotFound,
    /// `workspace_id` and `cwd` disagree on first bind.
    Conflict,
    /// Requested cwd is outside the allowed roots.
    Forbidden,
    /// Malformed path.
    Invalid(String),
    /// Session backend failure.
    Backend(String),
}

impl BindError {
    /// Stable error code for API/WebSocket responses.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "WORKSPACE_NOT_FOUND",
            Self::Conflict => "WORKSPACE_CONFLICT",
            Self::Forbidden => "WORKSPACE_FORBIDDEN",
            Self::Invalid(_) => "WORKSPACE_INVALID",
            Self::Backend(_) => "SESSION_BIND_FAILED",
        }
    }
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "workspace not found or no longer exists"),
            Self::Conflict => write!(f, "workspace_id and cwd refer to different directories"),
            Self::Forbidden => write!(f, "cwd is outside the allowed roots"),
            Self::Invalid(msg) => write!(f, "{msg}"),
            Self::Backend(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for BindError {}

/// Directory name for a persona's auto-generated workspace: a sanitized slug
/// of the persona name plus a short content hash, so distinct names never
/// collide (e.g. "My Bot" vs "my-bot") and unsafe characters cannot escape
/// the personas/ directory. Unicode letters (incl. CJK) are kept.
pub fn persona_workspace_dirname(name: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut slug = String::new();
    let mut prev_dash = false;
    for c in name.chars() {
        let c = if c.is_alphanumeric() || c == '-' || c == '_' {
            c
        } else {
            '-'
        };
        if c == '-' {
            if prev_dash || slug.is_empty() {
                continue;
            }
            prev_dash = true;
        } else {
            prev_dash = false;
        }
        slug.push(c);
        if slug.chars().count() >= 48 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "persona" } else { slug };
    let digest = Sha256::digest(name.as_bytes());
    format!("{slug}-{}", hex::encode(&digest[..4]))
}

/// Workspace id a new session should bind to when the client requested none:
/// the persona's auto-generated workspace, or None (default anchor) for the
/// default persona or a name without a config entry. Ensure failures are
/// logged and fall back to the anchor so chat keeps working.
pub fn persona_workspace_id_for_session(
    registry: &mut WorkspaceRegistry,
    config: &clawseed_config::schema::Config,
    persona: Option<&str>,
    roots: &[PathBuf],
) -> Option<String> {
    let name = persona.unwrap_or("default");
    if name == "default" || !config.agents.contains_key(name) {
        return None;
    }
    match registry.ensure_persona_workspace(name, roots) {
        Ok(ws) => ws.map(|w| w.id),
        Err(e) => {
            tracing::warn!(persona = %name, error = %e, "persona workspace ensure failed; binding default anchor");
            None
        }
    }
}

/// Resolve and persist the workspace binding for a session connection.
///
/// The stored binding is authoritative on resume: query parameters are
/// ignored, and a bound directory that no longer exists fails with
/// `WORKSPACE_NOT_FOUND` instead of silently falling back. On first bind the
/// request may name a registry id, a cwd within the allowed roots, or neither
/// (default anchor workspace). The binding is write-once.
pub fn resolve_session_workspace(
    backend: Option<&dyn crate::session_backend::SessionBackend>,
    registry: &WorkspaceRegistry,
    roots: &[PathBuf],
    session_key: &str,
    workspace_id: Option<&str>,
    cwd: Option<&str>,
) -> Result<SessionWorkspace, BindError> {
    if let Some(backend) = backend {
        let stored = backend
            .get_session_workspace(session_key)
            .map_err(|e| BindError::Backend(e.to_string()))?;
        if let Some((stored_id, Some(stored_cwd))) = stored {
            if !stored_cwd.is_dir() {
                return Err(BindError::NotFound);
            }
            let title = stored_id
                .as_deref()
                .and_then(|id| registry.get(id))
                .map(|w| w.title)
                .or_else(|| registry.find_by_path(&stored_cwd).map(|w| w.title));
            return Ok(SessionWorkspace {
                workspace_id: stored_id,
                cwd: stored_cwd,
                title,
            });
        }
    }

    let (id, path) = match (workspace_id, cwd) {
        (Some(id), requested_cwd) => {
            let ws = registry.get(id).ok_or(BindError::NotFound)?;
            if let Some(requested) = requested_cwd {
                let canonical = canonical_workspace_path(Path::new(requested))
                    .map_err(|e| BindError::Invalid(format!("invalid cwd: {e}")))?;
                if canonical != ws.path {
                    return Err(BindError::Conflict);
                }
            }
            (Some(ws.id.clone()), ws.path.clone())
        }
        (None, Some(requested)) => {
            let canonical = canonical_workspace_path(Path::new(requested))
                .map_err(|e| BindError::Invalid(format!("invalid cwd: {e}")))?;
            if !path_within_roots(&canonical, roots) {
                return Err(BindError::Forbidden);
            }
            (registry.find_by_path(&canonical).map(|w| w.id), canonical)
        }
        (None, None) => {
            let anchor = roots
                .first()
                .ok_or_else(|| BindError::Invalid("no workspace roots available".to_string()))?;
            (registry.find_by_path(anchor).map(|w| w.id), anchor.clone())
        }
    };
    if !path.is_dir() {
        return Err(BindError::NotFound);
    }
    let title = id
        .as_deref()
        .and_then(|i| registry.get(i))
        .map(|w| w.title)
        .or_else(|| registry.find_by_path(&path).map(|w| w.title));
    if let Some(backend) = backend {
        backend
            .bind_session_workspace(session_key, id.as_deref(), &path)
            .map_err(|e| BindError::Backend(e.to_string()))?;
    }
    Ok(SessionWorkspace {
        workspace_id: id,
        cwd: path,
        title,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
        let tmp = tempfile::tempdir().unwrap();
        let anchor = tmp.path().join("anchor");
        std::fs::create_dir_all(&anchor).unwrap();
        let roots = vec![anchor.canonicalize().unwrap()];
        (tmp, anchor, roots)
    }

    #[test]
    fn default_entry_is_created_and_persisted() {
        let (tmp, anchor, _roots) = setup();
        let file = tmp.path().join("gateway/workspaces.json");
        {
            let reg = WorkspaceRegistry::load_or_init(&anchor, file.clone()).unwrap();
            assert_eq!(reg.list().len(), 1);
            assert!(reg.is_default(&reg.list()[0].id));
        }
        // Reopen: no duplicate default entry.
        let reg = WorkspaceRegistry::load_or_init(&anchor, file).unwrap();
        assert_eq!(reg.list().len(), 1);
    }

    #[test]
    fn create_dedupes_and_enforces_roots() {
        let (tmp, anchor, roots) = setup();
        let mut reg = WorkspaceRegistry::ephemeral();
        reg.set_anchor(&anchor).unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        // Outside roots → forbidden.
        assert!(matches!(
            reg.create(&project, None, &roots),
            Err(RegistryError::Forbidden)
        ));
        // Inside roots (anchor subtree) → created, then deduped.
        let inside = anchor.join("project");
        std::fs::create_dir_all(&inside).unwrap();
        let a = reg.create(&inside, Some("我的项目"), &roots).unwrap();
        let b = reg.create(&inside, None, &roots).unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(a.title, "我的项目");
        // Internal state dirs are forbidden even inside roots.
        std::fs::create_dir_all(anchor.join("gateway")).unwrap();
        assert!(matches!(
            reg.create(&anchor.join("gateway"), None, &roots),
            Err(RegistryError::Forbidden)
        ));
        // Missing path → invalid.
        assert!(matches!(
            reg.create(&tmp.path().join("missing"), None, &roots),
            Err(RegistryError::Invalid(_))
        ));
    }

    #[test]
    fn rename_and_delete_semantics() {
        let (_tmp, anchor, roots) = setup();
        let mut reg = WorkspaceRegistry::ephemeral();
        reg.set_anchor(&anchor).unwrap();
        let inside = anchor.join("p");
        std::fs::create_dir_all(&inside).unwrap();
        let ws = reg.create(&inside, None, &roots).unwrap();
        let renamed = reg.rename(&ws.id, "  新名字  ").unwrap();
        assert_eq!(renamed.title, "新名字");
        assert!(renamed.updated_at >= renamed.created_at);
        assert!(matches!(
            reg.rename(&ws.id, "   "),
            Err(RegistryError::Invalid(_))
        ));
        assert!(matches!(
            reg.rename("ws_missing", "x"),
            Err(RegistryError::NotFound)
        ));
        // Default entry cannot be removed; regular entries can.
        let default_id = reg.list()[0].id.clone();
        assert!(matches!(
            reg.delete(&default_id),
            Err(RegistryError::Invalid(_))
        ));
        assert!(reg.delete(&ws.id).unwrap());
        assert!(!reg.delete(&ws.id).unwrap());
        // Files on disk are untouched by unregister.
        assert!(inside.exists());
    }

    #[test]
    fn mutations_survive_reload_and_corrupt_file_rebuilds() {
        let (tmp, anchor, roots) = setup();
        let file = tmp.path().join("gateway/workspaces.json");
        let inside = anchor.join("p");
        std::fs::create_dir_all(&inside).unwrap();
        let id = {
            let mut reg = WorkspaceRegistry::load_or_init(&anchor, file.clone()).unwrap();
            reg.create(&inside, Some("P"), &roots).unwrap().id
        };
        let reg = WorkspaceRegistry::load_or_init(&anchor, file.clone()).unwrap();
        assert_eq!(reg.list().len(), 2);
        assert!(reg.get(&id).is_some());
        // Corrupt JSON → rebuilt with default only.
        std::fs::write(&file, "{not json").unwrap();
        let reg = WorkspaceRegistry::load_or_init(&anchor, file).unwrap();
        assert_eq!(reg.list().len(), 1);
    }

    #[test]
    fn set_anchor_registers_new_default() {
        let (tmp, anchor, _roots) = setup();
        let mut reg = WorkspaceRegistry::ephemeral();
        reg.set_anchor(&anchor).unwrap();
        let new_anchor = tmp.path().join("anchor2");
        std::fs::create_dir_all(&new_anchor).unwrap();
        reg.set_anchor(&new_anchor).unwrap();
        assert_eq!(reg.list().len(), 2);
        assert!(
            reg.find_by_path(&new_anchor.canonicalize().unwrap())
                .is_some()
        );
    }

    #[test]
    fn persona_dirname_is_safe_deterministic_and_collision_free() {
        let a = persona_workspace_dirname("My Bot");
        assert_eq!(a, persona_workspace_dirname("My Bot"));
        assert_ne!(a, persona_workspace_dirname("my-bot"));
        assert!(a.starts_with("My-Bot-"));
        let evil = persona_workspace_dirname("../../etc/passwd");
        assert!(!evil.contains('/') && !evil.contains(".."));
        let cjk = persona_workspace_dirname("记忆管理员");
        assert!(cjk.starts_with("记忆管理员-"));
        assert!(persona_workspace_dirname("").starts_with("persona-"));
        assert!(persona_workspace_dirname("...").starts_with("persona-"));
    }

    #[test]
    fn ensure_persona_workspace_creates_registers_and_is_idempotent() {
        let (_tmp, anchor, roots) = setup();
        let mut reg = WorkspaceRegistry::ephemeral();
        reg.set_anchor(&anchor).unwrap();
        assert!(
            reg.ensure_persona_workspace("default", &roots)
                .unwrap()
                .is_none()
        );
        let ws = reg
            .ensure_persona_workspace("Memory Curator", &roots)
            .unwrap()
            .unwrap();
        assert!(ws.path.starts_with(anchor.join("personas")));
        assert!(ws.path.is_dir());
        assert_eq!(ws.title, "Memory Curator");
        let again = reg
            .ensure_persona_workspace("Memory Curator", &roots)
            .unwrap()
            .unwrap();
        assert_eq!(again.id, ws.id);
        assert_eq!(reg.list().len(), 2);
    }

    #[test]
    fn remove_persona_workspace_unregisters_but_keeps_files() {
        let (_tmp, anchor, roots) = setup();
        let mut reg = WorkspaceRegistry::ephemeral();
        reg.set_anchor(&anchor).unwrap();
        let ws = reg
            .ensure_persona_workspace("coder", &roots)
            .unwrap()
            .unwrap();
        let file = ws.path.join("keep.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(reg.remove_persona_workspace("coder").unwrap());
        assert!(reg.find_by_path(&ws.path).is_none());
        assert!(file.exists());
        assert!(!reg.remove_persona_workspace("coder").unwrap());
        assert!(!reg.remove_persona_workspace("default").unwrap());
        assert!(reg.default_workspace().is_some());
    }

    #[test]
    fn persona_session_resolution_skips_default_and_unknown() {
        let (_tmp, anchor, roots) = setup();
        let mut reg = WorkspaceRegistry::ephemeral();
        reg.set_anchor(&anchor).unwrap();
        let mut config = clawseed_config::schema::Config::default();
        config.agents.insert(
            "coder".to_string(),
            clawseed_config::schema::AgentEntryConfig::default(),
        );
        assert!(persona_workspace_id_for_session(&mut reg, &config, None, &roots).is_none());
        assert!(
            persona_workspace_id_for_session(&mut reg, &config, Some("default"), &roots).is_none()
        );
        assert!(
            persona_workspace_id_for_session(&mut reg, &config, Some("ghost"), &roots).is_none()
        );
        let id = persona_workspace_id_for_session(&mut reg, &config, Some("coder"), &roots)
            .expect("coder workspace");
        assert_eq!(reg.get(&id).unwrap().title, "coder");
        assert!(
            reg.find_by_path(&reg.persona_workspace_path("coder"))
                .is_some()
        );
    }
}
