//! Session backend trait for persisting gateway chat sessions.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use clawseed_agent::history::ContextCompaction;
use clawseed_api::provider::{ChatMessage, ImageAttachment};
use clawseed_api::tool::ToolPresentation;

/// A streaming media upload in progress.
///
/// Object-safe so a `dyn SessionBackend` can hand out a concrete ticket without
/// exposing its storage types. Dropping the handle discards staged bytes.
pub trait MediaUploadHandle: Send {
    /// Append a body chunk, enforcing the size ceiling as it arrives.
    fn write(&mut self, chunk: &[u8]) -> Result<(), clawseed_api::media::MediaError>;

    /// Validate, deduplicate and publish the upload.
    fn finish(
        self: Box<Self>,
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError>;
}

/// A persisted transcript entry. Presentation data is intentionally separate
/// from `ChatMessage`: it is rendered by clients but never sent back to an LLM.
#[derive(Debug, Clone)]
pub struct PersistedMessage {
    /// Stable row identity, when the backend exposes one.
    pub id: Option<i64>,
    pub role: String,
    pub content: String,
    pub attachments: Vec<ImageAttachment>,
    /// Media v2 references carried by the message. Restored verbatim for
    /// clients and re-expanded into model context only at request time.
    pub media: Vec<clawseed_api::media::MediaRef>,
    pub presentation: Option<ToolPresentation>,
    pub metrics: Option<clawseed_api::provider::ResponseMetrics>,
    /// UI-only thinking/tool timeline for the completed assistant turn.
    pub timeline: Option<serde_json::Value>,
    /// Turn that produced this message, when known.
    pub turn_id: Option<String>,
    /// Delivery status: `complete`, `streaming` or `interrupted`.
    pub status: String,
}

/// Atomic commit payload for a finished (or interrupted) assistant turn.
pub struct AssistantTurnCommit<'a> {
    pub turn_id: &'a str,
    pub content: &'a str,
    /// `complete` or `interrupted`.
    pub status: &'a str,
    /// Whether a `streaming` placeholder row was already written for this turn.
    pub placeholder_saved: bool,
    pub metrics: Option<&'a clawseed_api::provider::ResponseMetrics>,
    pub presentation: Option<&'a ToolPresentation>,
    pub timeline: Option<&'a serde_json::Value>,
    pub enriched_user_content: Option<&'a str>,
    pub compaction: Option<&'a ContextCompaction>,
}

/// Metadata for a persisted session.
#[derive(Debug, Clone)]
pub struct SessionMetadata {
    /// Session key (e.g. "gw_<uuid>").
    pub key: String,
    /// When the session was created.
    pub created_at: DateTime<Utc>,
    /// When the session was last active.
    pub last_activity: DateTime<Utc>,
    /// Number of messages in the session.
    pub message_count: usize,
    /// Optional human-readable name.
    pub name: Option<String>,
    /// Persona bound to this session, if any.
    pub persona: Option<String>,
    /// Authenticated user that owns this session.
    pub user_id: Option<String>,
    /// Workspace this session is bound to, if any.
    pub workspace_id: Option<String>,
    /// Canonical tool working directory bound to this session, if any.
    pub cwd: Option<std::path::PathBuf>,
    /// When the session was archived, if it is archived.
    pub archived_at: Option<DateTime<Utc>>,
    /// When the session was pinned, if it is pinned.
    pub pinned_at: Option<DateTime<Utc>>,
    /// True when the session is owned by a scheduled task and must never be
    /// archived (manually or by the auto-archive sweep).
    pub task_bound: bool,
}

/// Session state information.
#[derive(Debug, Clone)]
pub struct SessionState {
    /// Current state: "idle", "running", "error".
    pub state: String,
    /// ID of the current turn (if running).
    pub turn_id: Option<String>,
    /// When the current turn started (if running).
    pub turn_started_at: Option<DateTime<Utc>>,
    /// Committed history watermark; streaming placeholder updates do not bump it.
    pub history_version: u64,
}

/// Trait for session persistence backends.
#[async_trait]
pub trait SessionBackend: Send + Sync + 'static {
    /// Store a media payload in the session-owned asset store and return its
    /// client-facing asset ID and detected MIME type.
    fn resolve_images(
        &self,
        _session_key: &str,
        _user_id: &str,
        ids: &[String],
    ) -> anyhow::Result<Vec<ImageAttachment>> {
        anyhow::ensure!(
            ids.is_empty(),
            "Image attachments are not supported by this session backend"
        );
        Ok(Vec::new())
    }

    // ── media v2 ────────────────────────────────────────────────────
    // Backends without a blob store keep the defaults below, which report the
    // capability as unavailable instead of silently accepting bytes.

    /// Begin a streaming upload. The returned handle must be driven to
    /// `finish` or dropped; dropping discards the staged bytes.
    fn begin_media_upload(
        &self,
        _session_key: &str,
        _user_id: &str,
        _name: Option<&str>,
        _declared_mime: Option<&str>,
    ) -> Result<Box<dyn MediaUploadHandle>, clawseed_api::media::MediaError> {
        Err(clawseed_api::media::MediaError::StorageFailed(
            "Media storage is not supported by this session backend".into(),
        ))
    }

    /// Admit an in-memory payload and return its opaque identity.
    fn admit_media_bytes(
        &self,
        _session_key: &str,
        _user_id: &str,
        _name: Option<&str>,
        _declared_mime: Option<&str>,
        _bytes: &[u8],
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        Err(clawseed_api::media::MediaError::StorageFailed(
            "media storage is not supported by this session backend".into(),
        ))
    }

    /// Open a media blob for reading, enforcing session ownership.
    fn open_media(
        &self,
        _session_key: &str,
        _user_id: &str,
        _media_id: &str,
    ) -> Result<(std::fs::File, clawseed_api::media::MediaRef), clawseed_api::media::MediaError>
    {
        Err(clawseed_api::media::MediaError::NotFound)
    }

    /// Read media metadata without opening the blob or touching last access.
    fn media_metadata(
        &self,
        _session_key: &str,
        _user_id: &str,
        _media_id: &str,
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        Err(clawseed_api::media::MediaError::NotFound)
    }

    /// List media referenced by a session, newest first.
    fn list_media(
        &self,
        _session_key: &str,
        _user_id: &str,
    ) -> Result<Vec<clawseed_api::media::MediaRef>, clawseed_api::media::MediaError> {
        Err(clawseed_api::media::MediaError::StorageFailed(
            "media storage is not supported by this session backend".into(),
        ))
    }

    /// Drop this session's reference to a media object.
    fn delete_media_ref(
        &self,
        _session_key: &str,
        _user_id: &str,
        _media_id: &str,
    ) -> Result<bool, clawseed_api::media::MediaError> {
        Ok(false)
    }

    /// Reclaim unreferenced media blobs: grace period first, then LRU over
    /// budget. Returns the number of objects removed. Referenced objects are
    /// never evicted.
    fn cleanup_media(&self) -> anyhow::Result<usize> {
        Ok(0)
    }

    /// Open a cached thumbnail, generating it on first request.
    fn open_media_thumbnail(
        &self,
        _session_key: &str,
        _user_id: &str,
        _media_id: &str,
    ) -> Result<(std::fs::File, String), clawseed_api::media::MediaError> {
        Err(clawseed_api::media::MediaError::NotFound)
    }

    /// Admit bytes produced by a tool, referenced as `tool_result`.
    fn admit_tool_media_bytes(
        &self,
        _session_key: &str,
        _user_id: &str,
        _owner_id: &str,
        _name: Option<&str>,
        _declared_mime: Option<&str>,
        _bytes: &[u8],
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        Err(clawseed_api::media::MediaError::StorageFailed(
            "media storage is not supported by this session backend".into(),
        ))
    }

    /// Admit a host-local file produced by a tool (e.g. a plugin output).
    fn admit_tool_media_path(
        &self,
        _session_key: &str,
        _user_id: &str,
        _owner_id: &str,
        _path: &std::path::Path,
        _name: Option<&str>,
        _declared_mime: Option<&str>,
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        Err(clawseed_api::media::MediaError::StorageFailed(
            "media storage is not supported by this session backend".into(),
        ))
    }

    /// Snapshot a workspace file into session media (copy or path mode).
    fn snapshot_workspace_file(
        &self,
        _session_key: &str,
        _user_id: &str,
        _workspace: &std::path::Path,
        _path: &std::path::Path,
        _turn_id: Option<&str>,
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        Err(clawseed_api::media::MediaError::StorageFailed(
            "media storage is not supported by this session backend".into(),
        ))
    }

    /// Open a workspace snapshot (`wm_*`) for reading.
    fn open_workspace_media(
        &self,
        _session_key: &str,
        _user_id: &str,
        _wm_id: &str,
    ) -> Result<(std::fs::File, clawseed_api::media::MediaRef), clawseed_api::media::MediaError>
    {
        Err(clawseed_api::media::MediaError::NotFound)
    }

    /// Read one text page of a document by media id.
    fn read_media_page(
        &self,
        _session_key: &str,
        _user_id: &str,
        _media_id: &str,
        _start: u64,
        _count: u64,
    ) -> Result<clawseed_api::media::MediaPage, clawseed_api::media::MediaError> {
        Err(clawseed_api::media::MediaError::StorageFailed(
            "media storage is not supported by this session backend".into(),
        ))
    }

    /// Load all messages for a session.
    fn load(&self, session_key: &str) -> Vec<ChatMessage>;

    /// Load the request-only context compaction for a session, if present.
    /// The full transcript remains available through [`Self::load`].
    fn load_compaction(&self, _session_key: &str) -> Option<ContextCompaction> {
        None
    }

    /// Persist the request-only context compaction for a session.
    fn save_compaction(
        &self,
        _session_key: &str,
        _compaction: &ContextCompaction,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// Remove a stale request-only context compaction.
    fn clear_compaction(&self, _session_key: &str) -> anyhow::Result<()> {
        Ok(())
    }

    /// Load transcript entries for client history, including optional UI-only
    /// rich-content data. Backends that do not support it remain compatible.
    fn load_with_presentations(&self, session_key: &str) -> Vec<PersistedMessage> {
        self.load(session_key)
            .into_iter()
            .map(|message| PersistedMessage {
                id: None,
                role: message.role,
                content: message.content,
                attachments: message.attachments,
                media: message.media,
                presentation: None,
                metrics: None,
                timeline: None,
                turn_id: None,
                status: "complete".to_string(),
            })
            .collect()
    }

    /// Append a message to a session.
    fn append(&self, session_key: &str, message: &ChatMessage) -> anyhow::Result<()>;

    /// Update the last assistant message in a session (for streaming partial content).
    fn update_last(&self, session_key: &str, message: &ChatMessage) -> anyhow::Result<()>;

    /// Write or update the streaming assistant placeholder for [turn_id].
    /// Crash-recovery projection only: must not bump `history_version`.
    fn append_streaming_placeholder(
        &self,
        session_key: &str,
        _turn_id: &str,
        content: &str,
    ) -> anyhow::Result<()> {
        self.append(session_key, &ChatMessage::assistant(content))
    }

    /// Update the streaming placeholder for [turn_id] without bumping
    /// `history_version`.
    fn update_streaming_placeholder(
        &self,
        session_key: &str,
        _turn_id: &str,
        content: &str,
    ) -> anyhow::Result<()> {
        self.update_last(session_key, &ChatMessage::assistant(content))
    }

    /// Commit a finished or interrupted assistant turn (plus UI-only metadata,
    /// enriched user content and compaction) and bump `history_version`.
    /// Implementations should make this atomic so clients never observe a
    /// half-written turn.
    fn commit_assistant_turn(
        &self,
        session_key: &str,
        commit: &AssistantTurnCommit<'_>,
    ) -> anyhow::Result<u64> {
        let assistant = ChatMessage::assistant(commit.content);
        if commit.placeholder_saved {
            self.update_last(session_key, &assistant)?;
        } else {
            self.append(session_key, &assistant)?;
        }
        if let Some(metrics) = commit.metrics {
            let _ = self.set_last_assistant_metrics(session_key, metrics);
        }
        if let Some(presentation) = commit.presentation {
            let _ = self.set_last_assistant_presentation(session_key, presentation);
        }
        if let Some(timeline) = commit.timeline {
            let _ = self.set_last_assistant_timeline(session_key, timeline);
        }
        if let Some(enriched) = commit.enriched_user_content {
            let _ = self.update_last_user(session_key, &ChatMessage::user(enriched));
        }
        if let Some(compaction) = commit.compaction {
            let _ = self.save_compaction(session_key, compaction);
        }
        Ok(self.history_version(session_key))
    }

    /// Committed history watermark for a session (0 for backends without one).
    fn history_version(&self, _session_key: &str) -> u64 {
        0
    }

    /// Startup recovery: sessions left `running` become idle and unfinished
    /// `streaming` assistant placeholders are marked `interrupted` without
    /// replaying any work. Returns the number of repaired sessions.
    fn recover_interrupted_sessions(&self) -> anyhow::Result<usize> {
        Ok(0)
    }

    /// Update the last user message in a session (to persist enriched content
    /// — timestamp prefix + memory context — so session resume preserves prompt
    /// cache fidelity).
    fn update_last_user(&self, session_key: &str, message: &ChatMessage) -> anyhow::Result<()>;

    /// Update the last user message's enriched content without advancing
    /// `history_version`. Used mid-turn (before the assistant commit), so
    /// streaming snapshots do not treat the turn as committed yet.
    fn update_last_user_content(&self, session_key: &str, content: &str) -> anyhow::Result<()> {
        self.update_last_user(session_key, &ChatMessage::user(content))
    }

    /// Store client-facing rich content for the last assistant message in a
    /// completed turn. The plain assistant content remains the LLM history.
    fn set_last_assistant_presentation(
        &self,
        _session_key: &str,
        _presentation: &ToolPresentation,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// Advance a background media job card inside the last assistant
    /// presentation (`running` → `done`/`failed`). Returns false when no card
    /// carries that job id. Media ids are untouched, so ownership is unchanged.
    fn update_media_job_status(
        &self,
        _session_key: &str,
        _job_id: &str,
        _status: &str,
        _error: Option<&str>,
    ) -> anyhow::Result<bool> {
        Ok(false)
    }

    /// Store UI-only response metrics without adding them to model context.
    fn set_last_assistant_metrics(
        &self,
        _session_key: &str,
        _metrics: &clawseed_api::provider::ResponseMetrics,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// Store the UI-only thinking/tool timeline for the last assistant message.
    fn set_last_assistant_timeline(
        &self,
        _session_key: &str,
        _timeline: &serde_json::Value,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// List all session keys.
    fn list_sessions(&self) -> Vec<String>;

    /// List sessions with metadata.
    fn list_sessions_with_metadata(&self) -> Vec<SessionMetadata>;

    /// Delete a session. Returns true if the session existed.
    fn delete_session(&self, session_key: &str) -> anyhow::Result<bool>;

    /// Write the deletion tombstone for a session. After this succeeds every
    /// mutator (`append`, `update_last`, `set_session_state`, …) must reject
    /// the session so an in-flight turn cannot resurrect it. Idempotent:
    /// returns true when the session row exists (already tombstoned included),
    /// false when there is no such session.
    fn mark_session_deleted(&self, session_key: &str) -> anyhow::Result<bool> {
        self.delete_session(session_key)
    }

    /// Remove transcript, persona binding, compaction and media rows/files for
    /// a tombstoned session. The tombstone row itself is retained so repeated
    /// deletes stay idempotent and late writes keep failing.
    fn purge_session_data(&self, _session_key: &str) -> anyhow::Result<()> {
        Ok(())
    }

    /// Whether the session has a deletion tombstone.
    fn is_session_deleted(&self, _session_key: &str) -> anyhow::Result<bool> {
        Ok(false)
    }

    /// Bind a session to a workspace (write-once). Returns true when a new
    /// binding was written; an existing binding is authoritative and is never
    /// overwritten. Backends without workspace support keep returning false.
    fn bind_session_workspace(
        &self,
        _session_key: &str,
        _workspace_id: Option<&str>,
        _cwd: &std::path::Path,
    ) -> anyhow::Result<bool> {
        Ok(false)
    }

    /// Read the stored `(workspace_id, cwd)` binding for a live session.
    /// Returns None when the session does not exist or is tombstoned.
    fn get_session_workspace(
        &self,
        _session_key: &str,
    ) -> anyhow::Result<Option<(Option<String>, Option<std::path::PathBuf>)>> {
        Ok(None)
    }

    /// Set a human-readable name for a session.
    fn set_session_name(&self, session_key: &str, name: &str) -> anyhow::Result<()>;

    /// Get the human-readable name for a session.
    fn get_session_name(&self, session_key: &str) -> anyhow::Result<Option<String>>;

    /// Archive or restore a session. Archived sessions stay searchable and
    /// keep their memory; they only leave the active history list.
    fn set_session_archived(&self, _session_key: &str, _archived: bool) -> anyhow::Result<()> {
        Ok(())
    }

    /// Pin or unpin a session in the history list.
    fn set_session_pinned(&self, _session_key: &str, _pinned: bool) -> anyhow::Result<()> {
        Ok(())
    }

    /// Mark a session as owned by a scheduled task (excluded from archiving).
    fn set_session_task_bound(&self, _session_key: &str, _bound: bool) -> anyhow::Result<()> {
        Ok(())
    }

    /// Set the session state.
    fn set_session_state(
        &self,
        session_key: &str,
        state: &str,
        turn_id: Option<&str>,
    ) -> anyhow::Result<()>;

    /// Get the session state.
    fn get_session_state(&self, session_key: &str) -> anyhow::Result<Option<SessionState>>;

    /// List sessions currently in "running" state.
    fn list_running_sessions(&self) -> Vec<SessionMetadata>;

    /// Clean up sessions older than the given TTL in hours.
    fn cleanup_stale(&self, ttl_hours: u32) -> anyhow::Result<usize>;

    /// Archive active, unpinned, non-task sessions unused for the given hours.
    /// Returns the number of newly archived sessions.
    fn archive_stale(&self, _ttl_hours: u32) -> anyhow::Result<usize> {
        Ok(0)
    }

    /// Remove all messages after the last user message (inclusive).
    /// Returns the content of that last user message, or None if no user message exists.
    fn remove_last_assistant_turn(&self, session_key: &str) -> Option<String>;

    /// Bind a persona to a session (persona↔session binding persistence).
    ///
    /// `persona = None` clears the binding. The binding is write-once from the
    /// client's perspective: once set, `get_session_persona` is authoritative
    /// on resume and the client cannot change it by passing a different
    /// `?persona=` query param (see `ws::handle_socket`).
    fn set_session_persona(&self, session_key: &str, persona: Option<&str>) -> anyhow::Result<()>;

    /// Read the persona bound to a session, if any.
    fn get_session_persona(&self, session_key: &str) -> anyhow::Result<Option<String>>;

    /// Bind a session to a user. Returns false if another user already owns it.
    fn bind_session_user(&self, _session_key: &str, _user_id: &str) -> anyhow::Result<bool> {
        Ok(true)
    }

    /// Read the authenticated user bound to a session.
    fn get_session_user(&self, _session_key: &str) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
}
