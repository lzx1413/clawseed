//! SQLite-backed session persistence for the gateway.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use clawseed_agent::history::ContextCompaction;
use clawseed_api::{provider::ChatMessage, tool::ToolPresentation};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};

use super::session_backend::{PersistedMessage, SessionBackend, SessionMetadata, SessionState};

pub struct SqliteSessionBackend {
    pub(super) conn: Arc<Mutex<Connection>>,
    /// Content-addressed blob root (`<root>/<sha256[0:2]>/<sha256>`).
    pub(super) media_dir: std::path::PathBuf,
    pub(super) media_config: clawseed_config::schema::MediaConfig,
}

fn decode_attachments(
    json: String,
    column: usize,
) -> rusqlite::Result<Vec<clawseed_api::provider::ImageAttachment>> {
    serde_json::from_str(&json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn decode_media(
    json: String,
    column: usize,
) -> rusqlite::Result<Vec<clawseed_api::media::MediaRef>> {
    serde_json::from_str(&json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

impl SqliteSessionBackend {
    pub fn new(workspace_dir: &std::path::Path) -> anyhow::Result<Self> {
        let db_dir = workspace_dir.join("gateway");
        std::fs::create_dir_all(&db_dir)?;
        let db_path = db_dir.join("sessions.db");

        let conn = Connection::open(&db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                session_key     TEXT PRIMARY KEY,
                name            TEXT,
                state           TEXT NOT NULL DEFAULT 'idle',
                turn_id         TEXT,
                turn_started_at TEXT,
                user_id         TEXT,
                history_version INTEGER NOT NULL DEFAULT 0,
                archived_at     TEXT,
                pinned_at       TEXT,
                task_bound      INTEGER NOT NULL DEFAULT 0,
                created_at      TEXT NOT NULL,
                last_activity   TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS messages (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                session_key TEXT NOT NULL,
                role        TEXT NOT NULL,
                content     TEXT NOT NULL,
                created_at  TEXT NOT NULL,
                turn_id     TEXT,
                status      TEXT NOT NULL DEFAULT 'complete',
                FOREIGN KEY (session_key) REFERENCES sessions(session_key) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_key);

            -- media v2: immutable content-addressed objects. One row per
            -- distinct sha256; bytes live at <media_dir>/<sha[0:2]>/<sha>.
            CREATE TABLE IF NOT EXISTS media_objects (
                id           TEXT PRIMARY KEY,
                sha256       TEXT NOT NULL UNIQUE,
                kind         TEXT NOT NULL,
                mime         TEXT NOT NULL,
                bytes        INTEGER NOT NULL,
                width        INTEGER,
                height       INTEGER,
                duration_ms  INTEGER,
                name         TEXT NOT NULL,
                created_at   INTEGER NOT NULL,
                last_access  INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_media_objects_lru ON media_objects(last_access);

            -- Session-scoped ownership. This table is the access-control
            -- authority: a media_id is readable only through a live session
            -- that holds a reference to it.
            CREATE TABLE IF NOT EXISTS media_refs (
                media_id    TEXT NOT NULL,
                session_key TEXT NOT NULL,
                owner_kind  TEXT NOT NULL,
                owner_id    TEXT NOT NULL,
                name        TEXT,
                created_at  INTEGER NOT NULL,
                PRIMARY KEY (media_id, session_key, owner_kind, owner_id),
                FOREIGN KEY (media_id) REFERENCES media_objects(id) ON DELETE CASCADE,
                FOREIGN KEY (session_key) REFERENCES sessions(session_key) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_media_refs_session ON media_refs(session_key);

            -- Tool output snapshots. media_id NULL means path mode: the file
            -- stayed in the workspace and is streamed from `path` after
            -- re-validation.
            CREATE TABLE IF NOT EXISTS workspace_media (
                id          TEXT PRIMARY KEY,
                session_key TEXT NOT NULL,
                path        TEXT NOT NULL,
                sha256      TEXT NOT NULL,
                bytes       INTEGER NOT NULL,
                mime        TEXT NOT NULL,
                kind        TEXT NOT NULL,
                turn_id     TEXT,
                media_id    TEXT,
                created_at  INTEGER NOT NULL,
                FOREIGN KEY (session_key) REFERENCES sessions(session_key) ON DELETE CASCADE,
                FOREIGN KEY (media_id) REFERENCES media_objects(id)
            );
            CREATE INDEX IF NOT EXISTS idx_workspace_media_session ON workspace_media(session_key);

            CREATE TABLE IF NOT EXISTS media_derivatives (
                media_id   TEXT NOT NULL,
                variant    TEXT NOT NULL,
                sha256     TEXT NOT NULL,
                mime       TEXT NOT NULL,
                bytes      INTEGER NOT NULL,
                width      INTEGER,
                height     INTEGER,
                PRIMARY KEY (media_id, variant),
                FOREIGN KEY (media_id) REFERENCES media_objects(id) ON DELETE CASCADE
            );

            -- UI-only rich content, linked to the final assistant message.
            -- It is intentionally not part of messages.content, which is sent
            -- back to the LLM when a session is resumed.
            CREATE TABLE IF NOT EXISTS message_metrics (
                message_id INTEGER PRIMARY KEY,
                metrics_json TEXT NOT NULL,
                FOREIGN KEY (message_id) REFERENCES messages(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS message_presentations (
                message_id      INTEGER PRIMARY KEY,
                schema_version  INTEGER NOT NULL,
                presentation_json TEXT NOT NULL,
                FOREIGN KEY (message_id) REFERENCES messages(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS message_timelines (
                message_id      INTEGER PRIMARY KEY,
                timeline_json   TEXT NOT NULL,
                FOREIGN KEY (message_id) REFERENCES messages(id) ON DELETE CASCADE
            );

            -- Request-only compacted context. The original messages remain in
            -- `messages` so the UI and exports retain the complete transcript.
            CREATE TABLE IF NOT EXISTS session_compactions (
                session_key          TEXT PRIMARY KEY,
                summary              TEXT NOT NULL,
                source_chat_messages INTEGER NOT NULL,
                created_at           TEXT NOT NULL,
                FOREIGN KEY (session_key) REFERENCES sessions(session_key) ON DELETE CASCADE
            );

            -- Persona↔session binding (旁路表，不碰 sessions 主表 schema).
            -- Write-once from the client's perspective; on resume the stored
            -- value is authoritative and ignores the ?persona= query param.
            CREATE TABLE IF NOT EXISTS session_personas (
                session_key TEXT PRIMARY KEY,
                persona     TEXT
            );",
        )?;

        // Existing databases retain their messages; old records have no images.
        let has_attachments = {
            let mut stmt = conn.prepare("PRAGMA table_info(messages)")?;
            stmt.query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?
                .iter()
                .any(|name| name == "attachments_json")
        };
        if !has_attachments {
            conn.execute_batch(
                "ALTER TABLE messages ADD COLUMN attachments_json TEXT NOT NULL DEFAULT '[]';",
            )?;
        }

        // Media v2 retired the legacy files lane. Drop the column where the
        // bundled SQLite supports it (3.35+); older engines keep it unused.
        let _ = conn.execute_batch("ALTER TABLE messages DROP COLUMN files_json;");
        // media_objects/media_refs supersede the legacy asset tables.
        let _ = conn.execute_batch(
            "DROP TABLE IF EXISTS media_assets; DROP TABLE IF EXISTS image_attachments;",
        );

        let has_media = {
            let mut stmt = conn.prepare("PRAGMA table_info(messages)")?;
            stmt.query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?
                .iter()
                .any(|name| name == "media_json")
        };
        if !has_media {
            conn.execute_batch(
                "ALTER TABLE messages ADD COLUMN media_json TEXT NOT NULL DEFAULT '[]';",
            )?;
        }

        let has_user_id = {
            let mut stmt = conn.prepare("PRAGMA table_info(sessions)")?;
            stmt.query_map([], |row| row.get::<_, String>(1))?
                .filter_map(Result::ok)
                .any(|name| name == "user_id")
        };
        if !has_user_id {
            conn.execute_batch(
                "ALTER TABLE sessions ADD COLUMN user_id TEXT;
                 CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);",
            )?;
        } else {
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);",
            )?;
        }

        // Multi-workspace additive migration: per-session workspace binding
        // and delete tombstone. Legacy sessions keep NULL bindings.
        for column in [
            "workspace_id",
            "cwd",
            "deleted_at",
            "archived_at",
            "pinned_at",
        ] {
            let has_column = {
                let mut stmt = conn.prepare("PRAGMA table_info(sessions)")?;
                stmt.query_map([], |row| row.get::<_, String>(1))?
                    .filter_map(Result::ok)
                    .any(|name| name == column)
            };
            if !has_column {
                conn.execute_batch(&format!("ALTER TABLE sessions ADD COLUMN {column} TEXT;"))?;
            }
        }
        let has_task_bound = {
            let mut stmt = conn.prepare("PRAGMA table_info(sessions)")?;
            stmt.query_map([], |row| row.get::<_, String>(1))?
                .filter_map(Result::ok)
                .any(|name| name == "task_bound")
        };
        if !has_task_bound {
            conn.execute_batch(
                "ALTER TABLE sessions ADD COLUMN task_bound INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_sessions_workspace ON sessions(workspace_id);
             CREATE INDEX IF NOT EXISTS idx_sessions_archived ON sessions(archived_at);",
        )?;

        // History/turn metadata migration: per-turn status and committed
        // history watermark (used for reconnect reconciliation).
        let session_columns: std::collections::HashSet<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(sessions)")?;
            stmt.query_map([], |row| row.get::<_, String>(1))?
                .filter_map(Result::ok)
                .collect()
        };
        if !session_columns.contains("history_version") {
            conn.execute_batch(
                "ALTER TABLE sessions ADD COLUMN history_version INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        let message_columns: std::collections::HashSet<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(messages)")?;
            stmt.query_map([], |row| row.get::<_, String>(1))?
                .filter_map(Result::ok)
                .collect()
        };
        if !message_columns.contains("turn_id") {
            conn.execute_batch("ALTER TABLE messages ADD COLUMN turn_id TEXT;")?;
        }
        if !message_columns.contains("status") {
            conn.execute_batch(
                "ALTER TABLE messages ADD COLUMN status TEXT NOT NULL DEFAULT 'complete';",
            )?;
        }

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            media_dir: workspace_dir.join("media"),
            media_config: clawseed_config::schema::MediaConfig::default(),
        })
    }

    /// Apply media store configuration. Kept separate from [`Self::new`] so the
    /// many existing call sites keep working with plan defaults.
    pub fn with_media_config(
        mut self,
        workspace_dir: &std::path::Path,
        config: clawseed_config::schema::MediaConfig,
    ) -> Self {
        self.media_dir = config.resolve_blob_dir(workspace_dir);
        self.media_config = config;
        self
    }

    fn ensure_session(&self, conn: &Connection, session_key: &str) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO sessions (session_key, name, created_at, last_activity) VALUES (?1, ?2, ?3, ?4)",
            params![session_key, "新会话", now, now],
        )?;
        Self::ensure_not_deleted(conn, session_key)
    }

    /// Reject writes to a tombstoned session so an in-flight turn cannot
    /// resurrect it after deletion started.
    fn ensure_not_deleted(conn: &Connection, session_key: &str) -> anyhow::Result<()> {
        let deleted_at: Option<String> = conn
            .query_row(
                "SELECT deleted_at FROM sessions WHERE session_key = ?1",
                params![session_key],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if deleted_at.is_some() {
            anyhow::bail!("SESSION_DELETING: session is being deleted");
        }
        Ok(())
    }

    /// Idempotent tombstone write. Returns false when no session row exists.
    fn mark_deleted_inner(conn: &Connection, session_key: &str) -> anyhow::Result<bool> {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM sessions WHERE session_key = ?1",
                params![session_key],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(false);
        }
        conn.execute(
            "UPDATE sessions SET deleted_at = ?1 WHERE session_key = ?2 AND deleted_at IS NULL",
            params![Utc::now().to_rfc3339(), session_key],
        )?;
        Ok(true)
    }

    /// Remove transcript (FK-cascading presentations/metrics/timelines),
    /// persona binding, compaction and every media reference owned by the
    /// session. Blobs themselves are reclaimed later by `collect_media`, so
    /// content shared with a live session keeps working.
    fn purge_session_data_inner(conn: &Connection, session_key: &str) -> anyhow::Result<()> {
        conn.execute(
            "DELETE FROM messages WHERE session_key = ?1",
            params![session_key],
        )?;
        conn.execute(
            "DELETE FROM session_personas WHERE session_key = ?1",
            params![session_key],
        )?;
        conn.execute(
            "DELETE FROM session_compactions WHERE session_key = ?1",
            params![session_key],
        )?;
        conn.execute(
            "DELETE FROM media_refs WHERE session_key = ?1",
            params![session_key],
        )?;
        conn.execute(
            "DELETE FROM workspace_media WHERE session_key = ?1",
            params![session_key],
        )?;
        Ok(())
    }

    /// `extra_condition` is an optional additional SQL condition (e.g.
    /// "AND s.state = 'running'"); tombstoned sessions are always excluded.
    fn query_sessions_metadata(conn: &Connection, extra_condition: &str) -> Vec<SessionMetadata> {
        let sql = format!(
            "SELECT s.session_key, s.created_at, s.last_activity, s.name,
                    sp.persona, s.user_id,
                    (SELECT COUNT(*) FROM messages m WHERE m.session_key = s.session_key) as msg_count,
                    s.workspace_id, s.cwd, s.archived_at, s.pinned_at, s.task_bound
             FROM sessions s
             LEFT JOIN session_personas sp ON sp.session_key = s.session_key
             WHERE s.deleted_at IS NULL {extra_condition}
             ORDER BY s.last_activity DESC"
        );
        let mut stmt = match conn.prepare(&sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, usize>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<String>>(10)?,
                row.get::<_, i64>(11)?,
            ))
        }) else {
            return Vec::new();
        };
        let raw_rows: Vec<_> = rows.filter_map(Result::ok).collect();
        drop(stmt);
        raw_rows
            .into_iter()
            .filter_map(|r| {
                let (
                    key,
                    created_str,
                    activity_str,
                    name,
                    persona,
                    user_id,
                    msg_count,
                    workspace_id,
                    cwd,
                    archived_str,
                    pinned_str,
                    task_bound,
                ) = r;
                let created_at = DateTime::parse_from_rfc3339(&created_str)
                    .ok()?
                    .with_timezone(&Utc);
                let last_activity = DateTime::parse_from_rfc3339(&activity_str)
                    .ok()?
                    .with_timezone(&Utc);
                let archived_at = archived_str
                    .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                    .map(|dt| dt.with_timezone(&Utc));
                let pinned_at = pinned_str
                    .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                    .map(|dt| dt.with_timezone(&Utc));
                Some(SessionMetadata {
                    key,
                    created_at,
                    last_activity,
                    message_count: msg_count,
                    name,
                    persona,
                    user_id,
                    workspace_id,
                    cwd: cwd.map(std::path::PathBuf::from),
                    archived_at,
                    pinned_at,
                    task_bound: task_bound != 0,
                })
            })
            .collect()
    }
}

#[async_trait]
impl SessionBackend for SqliteSessionBackend {
    fn resolve_images(
        &self,
        session_key: &str,
        user_id: &str,
        ids: &[String],
    ) -> anyhow::Result<Vec<clawseed_api::provider::ImageAttachment>> {
        // Media v2 ids (`med_*`, `wm_*`) resolve through the blob store.
        // Client order is preserved and unknown ids fail closed.
        let resolved: std::collections::HashMap<String, clawseed_api::provider::ImageAttachment> =
            SqliteSessionBackend::resolve_media_images(self, session_key, user_id, ids)?
                .into_iter()
                .map(|image| (image.id.clone(), image))
                .collect();
        ids.iter()
            .map(|id| {
                resolved.get(id).cloned().ok_or_else(|| {
                    anyhow::anyhow!("Image attachment is unavailable or belongs to another session")
                })
            })
            .collect()
    }

    // media v2: delegate to the inherent implementations in `crate::media`.
    // Fully-qualified calls keep resolution on the inherent methods.

    fn begin_media_upload(
        &self,
        session_key: &str,
        user_id: &str,
        name: Option<&str>,
        declared_mime: Option<&str>,
    ) -> Result<Box<dyn super::session_backend::MediaUploadHandle>, clawseed_api::media::MediaError>
    {
        let upload = SqliteSessionBackend::begin_media_upload(
            self,
            session_key,
            user_id,
            name,
            declared_mime,
        )?;
        Ok(Box::new(upload))
    }

    fn admit_media_bytes(
        &self,
        session_key: &str,
        user_id: &str,
        name: Option<&str>,
        declared_mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        SqliteSessionBackend::admit_media_bytes(
            self,
            session_key,
            user_id,
            name,
            declared_mime,
            bytes,
        )
    }

    fn open_media(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
    ) -> Result<(std::fs::File, clawseed_api::media::MediaRef), clawseed_api::media::MediaError>
    {
        SqliteSessionBackend::open_media(self, session_key, user_id, media_id)
    }

    fn media_metadata(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        SqliteSessionBackend::describe_media(self, session_key, user_id, media_id)
    }

    fn list_media(
        &self,
        session_key: &str,
        user_id: &str,
    ) -> Result<Vec<clawseed_api::media::MediaRef>, clawseed_api::media::MediaError> {
        SqliteSessionBackend::list_media(self, session_key, user_id)
    }

    fn delete_media_ref(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
    ) -> Result<bool, clawseed_api::media::MediaError> {
        SqliteSessionBackend::delete_media_ref(self, session_key, user_id, media_id)
    }

    fn cleanup_media(&self) -> anyhow::Result<usize> {
        Ok(SqliteSessionBackend::collect_media(
            self,
            &self.conn.lock(),
        )?)
    }

    fn open_media_thumbnail(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
    ) -> Result<(std::fs::File, String), clawseed_api::media::MediaError> {
        SqliteSessionBackend::open_media_thumbnail(self, session_key, user_id, media_id)
    }

    fn admit_tool_media_bytes(
        &self,
        session_key: &str,
        user_id: &str,
        owner_id: &str,
        name: Option<&str>,
        declared_mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        SqliteSessionBackend::admit_tool_media_bytes(
            self,
            session_key,
            user_id,
            owner_id,
            name,
            declared_mime,
            bytes,
        )
    }

    fn admit_tool_media_path(
        &self,
        session_key: &str,
        user_id: &str,
        owner_id: &str,
        path: &std::path::Path,
        name: Option<&str>,
        declared_mime: Option<&str>,
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        SqliteSessionBackend::admit_tool_media_path(
            self,
            session_key,
            user_id,
            owner_id,
            path,
            name,
            declared_mime,
        )
    }

    fn snapshot_workspace_file(
        &self,
        session_key: &str,
        user_id: &str,
        workspace: &std::path::Path,
        path: &std::path::Path,
        turn_id: Option<&str>,
    ) -> Result<clawseed_api::media::MediaRef, clawseed_api::media::MediaError> {
        SqliteSessionBackend::snapshot_workspace_file(
            self,
            session_key,
            user_id,
            workspace,
            path,
            turn_id,
        )
    }

    fn open_workspace_media(
        &self,
        session_key: &str,
        user_id: &str,
        wm_id: &str,
    ) -> Result<(std::fs::File, clawseed_api::media::MediaRef), clawseed_api::media::MediaError>
    {
        SqliteSessionBackend::open_workspace_media(self, session_key, user_id, wm_id)
    }

    fn read_media_page(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
        start: u64,
        count: u64,
    ) -> Result<clawseed_api::media::MediaPage, clawseed_api::media::MediaError> {
        SqliteSessionBackend::read_media_page(self, session_key, user_id, media_id, start, count)
    }

    fn load(&self, session_key: &str) -> Vec<ChatMessage> {
        let conn = self.conn.lock();
        let mut stmt = match conn
            .prepare("SELECT role, content, attachments_json, media_json FROM messages WHERE session_key = ?1 ORDER BY id")
        {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map(params![session_key], |row| {
            Ok(ChatMessage {
                role: row.get(0)?,
                content: row.get(1)?,
                attachments: decode_attachments(row.get(2)?, 2)?,
                // Refs are restored verbatim; the media description is
                // re-expanded into model context at request time only.
                media: decode_media(row.get(3)?, 3)?,
                stable_prefix: None, // Not persisted; rebuilt by seed_history on resume
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    fn load_compaction(&self, session_key: &str) -> Option<ContextCompaction> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT summary, source_chat_messages FROM session_compactions WHERE session_key = ?1",
            params![session_key],
            |row| {
                Ok(ContextCompaction {
                    summary: row.get(0)?,
                    source_chat_messages: row.get(1)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    fn save_compaction(
        &self,
        session_key: &str,
        compaction: &ContextCompaction,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        self.ensure_session(&conn, session_key)?;
        conn.execute(
            "INSERT INTO session_compactions (session_key, summary, source_chat_messages, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(session_key) DO UPDATE SET
                summary = excluded.summary,
                source_chat_messages = excluded.source_chat_messages,
                created_at = excluded.created_at",
            params![
                session_key,
                compaction.summary,
                i64::try_from(compaction.source_chat_messages).unwrap_or(i64::MAX),
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    fn clear_compaction(&self, session_key: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM session_compactions WHERE session_key = ?1",
            params![session_key],
        )?;
        Ok(())
    }

    fn load_with_presentations(&self, session_key: &str) -> Vec<PersistedMessage> {
        let conn = self.conn.lock();
        let mut stmt = match conn.prepare(
            "SELECT m.id, m.role, m.content, p.presentation_json, m.attachments_json, stats.metrics_json, tl.timeline_json, m.media_json, m.turn_id, m.status
             FROM messages m
             LEFT JOIN message_presentations p ON p.message_id = m.id
             LEFT JOIN message_metrics stats ON stats.message_id = m.id
             LEFT JOIN message_timelines tl ON tl.message_id = m.id
             WHERE m.session_key = ?1
             ORDER BY m.id",
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map(params![session_key], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                decode_attachments(row.get(4)?, 4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                decode_media(row.get(7)?, 7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<String>>(9)?,
            ))
        }) else {
            return Vec::new();
        };

        rows.filter_map(|row| {
            let (
                id,
                role,
                content,
                presentation_json,
                attachments,
                metrics_json,
                timeline_json,
                media,
                turn_id,
                status,
            ) = row.ok()?;
            let presentation = presentation_json
                .as_deref()
                .and_then(|json| serde_json::from_str::<ToolPresentation>(json).ok());
            Some(PersistedMessage {
                id: Some(id),
                role,
                content,
                attachments,
                media,
                presentation,
                metrics: metrics_json
                    .as_deref()
                    .and_then(|json| serde_json::from_str(json).ok()),
                timeline: timeline_json
                    .as_deref()
                    .and_then(|json| serde_json::from_str(json).ok()),
                turn_id,
                status: status.unwrap_or_else(|| "complete".to_string()),
            })
        })
        .collect()
    }

    fn append(&self, session_key: &str, message: &ChatMessage) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        self.ensure_session(&conn, session_key)?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO messages (session_key, role, content, created_at, attachments_json, media_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![session_key, message.role, message.content, now, serde_json::to_string(&message.attachments)?, serde_json::to_string(&message.media)?],
        )?;
        conn.execute(
            "UPDATE sessions SET last_activity = ?1, history_version = history_version + 1 WHERE session_key = ?2",
            params![now, session_key],
        )?;
        Ok(())
    }

    fn update_last(&self, session_key: &str, message: &ChatMessage) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        conn.execute(
            "UPDATE messages SET content = ?1 WHERE id = (
                SELECT id FROM messages WHERE session_key = ?2 AND role = ?3 ORDER BY id DESC LIMIT 1
            )",
            params![message.content, session_key, message.role],
        )?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE sessions SET last_activity = ?1, history_version = history_version + 1 WHERE session_key = ?2",
            params![now, session_key],
        )?;
        Ok(())
    }

    fn update_last_user(&self, session_key: &str, message: &ChatMessage) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        conn.execute(
            "UPDATE messages SET content = ?1 WHERE id = (
                SELECT id FROM messages WHERE session_key = ?2 AND role = 'user' ORDER BY id DESC LIMIT 1
            )",
            params![message.content, session_key],
        )?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE sessions SET last_activity = ?1, history_version = history_version + 1 WHERE session_key = ?2",
            params![now, session_key],
        )?;
        Ok(())
    }

    fn update_last_user_content(&self, session_key: &str, content: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        conn.execute(
            "UPDATE messages SET content = ?1 WHERE id = (
                SELECT id FROM messages WHERE session_key = ?2 AND role = 'user' ORDER BY id DESC LIMIT 1
            )",
            params![content, session_key],
        )?;
        Ok(())
    }

    fn append_streaming_placeholder(
        &self,
        session_key: &str,
        turn_id: &str,
        content: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        self.ensure_session(&conn, session_key)?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO messages (session_key, role, content, created_at, attachments_json, media_json, turn_id, status) VALUES (?1, 'assistant', ?2, ?3, '[]', '[]', ?4, 'streaming')",
            params![session_key, content, now, turn_id],
        )?;
        conn.execute(
            "UPDATE sessions SET last_activity = ?1 WHERE session_key = ?2",
            params![now, session_key],
        )?;
        Ok(())
    }

    fn update_streaming_placeholder(
        &self,
        session_key: &str,
        turn_id: &str,
        content: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        conn.execute(
            "UPDATE messages SET content = ?1 WHERE id = (
                SELECT id FROM messages WHERE session_key = ?2 AND turn_id = ?3 AND status = 'streaming' ORDER BY id DESC LIMIT 1
            )",
            params![content, session_key, turn_id],
        )?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE sessions SET last_activity = ?1 WHERE session_key = ?2",
            params![now, session_key],
        )?;
        Ok(())
    }

    fn commit_assistant_turn(
        &self,
        session_key: &str,
        commit: &super::session_backend::AssistantTurnCommit<'_>,
    ) -> anyhow::Result<u64> {
        let mut conn = self.conn.lock();
        self.ensure_session(&conn, session_key)?;
        let tx = conn.transaction()?;
        Self::ensure_not_deleted(&tx, session_key)?;
        let now = Utc::now().to_rfc3339();
        let updated = if commit.placeholder_saved {
            tx.execute(
                "UPDATE messages SET content = ?1, status = ?2, turn_id = ?3 WHERE id = (
                    SELECT id FROM messages WHERE session_key = ?4 AND turn_id = ?5 AND status = 'streaming' ORDER BY id DESC LIMIT 1
                )",
                params![commit.content, commit.status, commit.turn_id, session_key, commit.turn_id],
            )?
        } else {
            0
        };
        let message_id = if updated > 0 {
            tx.query_row(
                "SELECT id FROM messages WHERE session_key = ?1 AND turn_id = ?2 ORDER BY id DESC LIMIT 1",
                params![session_key, commit.turn_id],
                |row| row.get::<_, i64>(0),
            )?
        } else {
            tx.execute(
                "INSERT INTO messages (session_key, role, content, created_at, attachments_json, media_json, turn_id, status) VALUES (?1, 'assistant', ?2, ?3, '[]', '[]', ?4, ?5)",
                params![session_key, commit.content, now, commit.turn_id, commit.status],
            )?;
            tx.last_insert_rowid()
        };
        if let Some(metrics) = commit.metrics {
            tx.execute(
                "INSERT INTO message_metrics (message_id, metrics_json) VALUES (?1, ?2)
                 ON CONFLICT(message_id) DO UPDATE SET metrics_json = excluded.metrics_json",
                params![message_id, serde_json::to_string(metrics)?],
            )?;
        }
        if let Some(presentation) = commit.presentation {
            crate::media::validate_presentation_media(&tx, session_key, presentation)
                .map_err(|error| anyhow::anyhow!("{}: {error}", error.code()))?;
            tx.execute(
                "INSERT INTO message_presentations (message_id, schema_version, presentation_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(message_id) DO UPDATE SET
                    schema_version = excluded.schema_version,
                    presentation_json = excluded.presentation_json",
                params![
                    message_id,
                    presentation.version,
                    serde_json::to_string(presentation)?
                ],
            )?;
        }
        if let Some(timeline) = commit.timeline {
            tx.execute(
                "INSERT INTO message_timelines (message_id, timeline_json) VALUES (?1, ?2)
                 ON CONFLICT(message_id) DO UPDATE SET timeline_json = excluded.timeline_json",
                params![message_id, serde_json::to_string(timeline)?],
            )?;
        }
        if let Some(enriched) = commit.enriched_user_content {
            tx.execute(
                "UPDATE messages SET content = ?1 WHERE id = (
                    SELECT id FROM messages WHERE session_key = ?2 AND role = 'user' ORDER BY id DESC LIMIT 1
                )",
                params![enriched, session_key],
            )?;
        }
        if let Some(compaction) = commit.compaction {
            tx.execute(
                "INSERT INTO session_compactions (session_key, summary, source_chat_messages, created_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_key) DO UPDATE SET
                    summary = excluded.summary,
                    source_chat_messages = excluded.source_chat_messages,
                    created_at = excluded.created_at",
                params![
                    session_key,
                    compaction.summary,
                    i64::try_from(compaction.source_chat_messages).unwrap_or(i64::MAX),
                    now,
                ],
            )?;
        }
        tx.execute(
            "UPDATE sessions SET last_activity = ?1, history_version = history_version + 1 WHERE session_key = ?2",
            params![now, session_key],
        )?;
        let version: i64 = tx.query_row(
            "SELECT history_version FROM sessions WHERE session_key = ?1",
            params![session_key],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok(version.max(0) as u64)
    }

    fn history_version(&self, session_key: &str) -> u64 {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT history_version FROM sessions WHERE session_key = ?1",
            params![session_key],
            |row| row.get::<_, i64>(0),
        )
        .map(|value| value.max(0) as u64)
        .unwrap_or(0)
    }

    fn recover_interrupted_sessions(&self) -> anyhow::Result<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut repaired: std::collections::HashSet<String> = std::collections::HashSet::new();
        {
            let mut stmt =
                tx.prepare("SELECT session_key FROM sessions WHERE state = 'running'")?;
            let keys: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .filter_map(Result::ok)
                .collect();
            for key in keys {
                tx.execute(
                    "UPDATE sessions SET state = 'idle', turn_id = NULL, turn_started_at = NULL WHERE session_key = ?1",
                    params![key],
                )?;
                repaired.insert(key);
            }
        }
        {
            let mut stmt = tx.prepare(
                "SELECT id, session_key, content FROM messages WHERE status = 'streaming'",
            )?;
            let streaming: Vec<(i64, String, String)> = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?
                .filter_map(Result::ok)
                .collect();
            for (id, key, content) in streaming {
                let interrupted = if content.is_empty() {
                    "[interrupted by error]".to_string()
                } else if content.ends_with("[interrupted by error]") {
                    content
                } else {
                    format!("{content}\n\n[interrupted by error]")
                };
                tx.execute(
                    "UPDATE messages SET content = ?1, status = 'interrupted' WHERE id = ?2",
                    params![interrupted, id],
                )?;
                repaired.insert(key);
            }
        }
        for key in &repaired {
            tx.execute(
                "UPDATE sessions SET history_version = history_version + 1 WHERE session_key = ?1",
                params![key],
            )?;
        }
        tx.commit()?;
        Ok(repaired.len())
    }

    fn set_last_assistant_metrics(
        &self,
        session_key: &str,
        metrics: &clawseed_api::provider::ResponseMetrics,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        conn.execute(
            "INSERT INTO message_metrics (message_id, metrics_json)
             SELECT id, ?2 FROM messages WHERE session_key = ?1 AND role = 'assistant'
             ORDER BY id DESC LIMIT 1
             ON CONFLICT(message_id) DO UPDATE SET metrics_json = excluded.metrics_json",
            params![session_key, serde_json::to_string(metrics)?],
        )?;
        Ok(())
    }

    fn set_last_assistant_presentation(
        &self,
        session_key: &str,
        presentation: &ToolPresentation,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        // A presentation is replayed to clients verbatim, so every media id it
        // carries must already belong to this session (media v2 auth).
        crate::media::validate_presentation_media(&conn, session_key, presentation)
            .map_err(|error| anyhow::anyhow!("{}: {error}", error.code()))?;
        let message_id: i64 = conn.query_row(
            "SELECT id FROM messages
             WHERE session_key = ?1 AND role = 'assistant'
             ORDER BY id DESC LIMIT 1",
            params![session_key],
            |row| row.get(0),
        )?;
        let json = serde_json::to_string(presentation)?;
        conn.execute(
            "INSERT INTO message_presentations (message_id, schema_version, presentation_json)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(message_id) DO UPDATE SET
                 schema_version = excluded.schema_version,
                 presentation_json = excluded.presentation_json",
            params![message_id, presentation.version, json],
        )?;
        Ok(())
    }

    fn update_media_job_status(
        &self,
        session_key: &str,
        job_id: &str,
        status: &str,
        error: Option<&str>,
    ) -> anyhow::Result<bool> {
        if !matches!(status, "running" | "done" | "failed") {
            anyhow::bail!("invalid media job status: {status}");
        }
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        let row: Option<(i64, String)> = conn
            .query_row(
                "SELECT m.id, p.presentation_json FROM messages m
                 JOIN message_presentations p ON p.message_id = m.id
                 WHERE m.session_key = ?1 AND m.role = 'assistant'
                 ORDER BY m.id DESC LIMIT 1",
                params![session_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((message_id, json)) = row else {
            return Ok(false);
        };
        let mut presentation: ToolPresentation = serde_json::from_str(&json)?;
        let mut updated = false;
        for block in &mut presentation.blocks {
            if let clawseed_api::tool::ContentBlock::Media {
                job_id: Some(card_job),
                status: card_status,
                error: card_error,
                ..
            } = block
                && card_job.as_str() == job_id
            {
                *card_status = Some(status.to_string());
                *card_error = error.map(str::to_string);
                updated = true;
            }
        }
        if !updated {
            return Ok(false);
        }
        presentation.validate()?;
        conn.execute(
            "UPDATE message_presentations
             SET schema_version = ?2, presentation_json = ?3 WHERE message_id = ?1",
            params![
                message_id,
                presentation.version,
                serde_json::to_string(&presentation)?
            ],
        )?;
        Ok(true)
    }

    fn set_last_assistant_timeline(
        &self,
        session_key: &str,
        timeline: &serde_json::Value,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        let message_id: i64 = conn.query_row(
            "SELECT id FROM messages
             WHERE session_key = ?1 AND role = 'assistant'
             ORDER BY id DESC LIMIT 1",
            params![session_key],
            |row| row.get(0),
        )?;
        conn.execute(
            "INSERT INTO message_timelines (message_id, timeline_json)
             VALUES (?1, ?2)
             ON CONFLICT(message_id) DO UPDATE SET timeline_json = excluded.timeline_json",
            params![message_id, serde_json::to_string(timeline)?],
        )?;
        Ok(())
    }

    fn list_sessions(&self) -> Vec<String> {
        let conn = self.conn.lock();
        let mut stmt = match conn.prepare(
            "SELECT session_key FROM sessions WHERE deleted_at IS NULL ORDER BY last_activity DESC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map([], |row| row.get(0)) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    fn list_sessions_with_metadata(&self) -> Vec<SessionMetadata> {
        let conn = self.conn.lock();
        Self::query_sessions_metadata(&conn, "")
    }

    fn delete_session(&self, session_key: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        if !Self::mark_deleted_inner(&conn, session_key)? {
            return Ok(false);
        }
        Self::purge_session_data_inner(&conn, session_key)?;
        Ok(true)
    }

    fn mark_session_deleted(&self, session_key: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        Self::mark_deleted_inner(&conn, session_key)
    }

    fn purge_session_data(&self, session_key: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::purge_session_data_inner(&conn, session_key)?;
        Ok(())
    }

    fn is_session_deleted(&self, session_key: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let deleted_at: Option<Option<String>> = conn
            .query_row(
                "SELECT deleted_at FROM sessions WHERE session_key = ?1",
                params![session_key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(matches!(deleted_at, Some(Some(_))))
    }

    fn bind_session_workspace(
        &self,
        session_key: &str,
        workspace_id: Option<&str>,
        cwd: &std::path::Path,
    ) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        self.ensure_session(&conn, session_key)?;
        let updated = conn.execute(
            "UPDATE sessions SET workspace_id = ?1, cwd = ?2
             WHERE session_key = ?3 AND cwd IS NULL AND deleted_at IS NULL",
            params![workspace_id, cwd.to_string_lossy(), session_key],
        )?;
        Ok(updated > 0)
    }

    fn get_session_workspace(
        &self,
        session_key: &str,
    ) -> anyhow::Result<Option<(Option<String>, Option<std::path::PathBuf>)>> {
        let conn = self.conn.lock();
        Ok(conn
            .query_row(
                "SELECT workspace_id, cwd FROM sessions WHERE session_key = ?1 AND deleted_at IS NULL",
                params![session_key],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?.map(std::path::PathBuf::from),
                    ))
                },
            )
            .optional()?)
    }

    fn set_session_name(&self, session_key: &str, name: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        self.ensure_session(&conn, session_key)?;
        conn.execute(
            "UPDATE sessions SET name = ?1 WHERE session_key = ?2",
            params![name, session_key],
        )?;
        Ok(())
    }

    fn get_session_name(&self, session_key: &str) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock();
        match conn.query_row(
            "SELECT name FROM sessions WHERE session_key = ?1",
            params![session_key],
            |row| row.get(0),
        ) {
            Ok(n) => Ok(n),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn set_session_archived(&self, session_key: &str, archived: bool) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        let value = archived.then(|| Utc::now().to_rfc3339());
        let updated = conn.execute(
            "UPDATE sessions SET archived_at = ?1 WHERE session_key = ?2 AND deleted_at IS NULL",
            params![value, session_key],
        )?;
        anyhow::ensure!(updated > 0, "session not found");
        Ok(())
    }

    fn set_session_pinned(&self, session_key: &str, pinned: bool) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        let value = pinned.then(|| Utc::now().to_rfc3339());
        let updated = conn.execute(
            "UPDATE sessions SET pinned_at = ?1 WHERE session_key = ?2 AND deleted_at IS NULL",
            params![value, session_key],
        )?;
        anyhow::ensure!(updated > 0, "session not found");
        Ok(())
    }

    fn set_session_task_bound(&self, session_key: &str, bound: bool) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        let updated = conn.execute(
            "UPDATE sessions SET task_bound = ?1 WHERE session_key = ?2 AND deleted_at IS NULL",
            params![i64::from(bound), session_key],
        )?;
        anyhow::ensure!(updated > 0, "session not found");
        Ok(())
    }

    fn set_session_state(
        &self,
        session_key: &str,
        state: &str,
        turn_id: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        self.ensure_session(&conn, session_key)?;
        let turn_started_at = turn_id.map(|_| Utc::now().to_rfc3339());
        conn.execute(
            "UPDATE sessions SET state = ?1, turn_id = ?2, turn_started_at = ?3 WHERE session_key = ?4",
            params![state, turn_id, turn_started_at, session_key],
        )?;
        Ok(())
    }

    fn get_session_state(&self, session_key: &str) -> anyhow::Result<Option<SessionState>> {
        let conn = self.conn.lock();
        match conn.query_row(
            "SELECT state, turn_id, turn_started_at, history_version FROM sessions WHERE session_key = ?1 AND deleted_at IS NULL",
            params![session_key],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        ) {
            Ok((state, turn_id, turn_started_str, history_version)) => {
                let turn_started_at = turn_started_str
                    .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                    .map(|dt| dt.with_timezone(&Utc));
                Ok(Some(SessionState {
                    state,
                    turn_id,
                    turn_started_at,
                    history_version: history_version.max(0) as u64,
                }))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn list_running_sessions(&self) -> Vec<SessionMetadata> {
        let conn = self.conn.lock();
        Self::query_sessions_metadata(&conn, "AND s.state = 'running'")
    }

    fn cleanup_stale(&self, ttl_hours: u32) -> anyhow::Result<usize> {
        let conn = self.conn.lock();
        let cutoff = (Utc::now() - chrono::Duration::hours(i64::from(ttl_hours))).to_rfc3339();
        // Tombstones only need to outlive in-flight turns; physically remove
        // them once they age out so the sessions table does not grow forever.
        let purged = conn.execute(
            "DELETE FROM sessions WHERE deleted_at IS NOT NULL AND deleted_at < ?1",
            params![cutoff],
        )?;
        // Archived sessions are user-retained history: only tombstones and
        // never-archived idle sessions are physically cleaned up here.
        let deleted = conn.execute(
            "DELETE FROM sessions
             WHERE last_activity < ?1 AND deleted_at IS NULL AND archived_at IS NULL",
            params![cutoff],
        )?;
        Ok(deleted + purged)
    }

    fn archive_stale(&self, ttl_hours: u32) -> anyhow::Result<usize> {
        let conn = self.conn.lock();
        let now = Utc::now();
        let cutoff = (now - chrono::Duration::hours(i64::from(ttl_hours))).to_rfc3339();
        let archived = conn.execute(
            "UPDATE sessions SET archived_at = ?1
             WHERE last_activity < ?2
               AND deleted_at IS NULL
               AND archived_at IS NULL
               AND pinned_at IS NULL
               AND task_bound = 0",
            params![now.to_rfc3339(), cutoff],
        )?;
        Ok(archived)
    }

    fn remove_last_assistant_turn(&self, session_key: &str) -> Option<String> {
        let conn = self.conn.lock();
        if Self::ensure_not_deleted(&conn, session_key).is_err() {
            return None;
        }
        // Find the last user message
        let last_user: Option<(i64, String)> = conn
            .query_row(
                "SELECT id, content FROM messages WHERE session_key = ?1 AND role = 'user' ORDER BY id DESC LIMIT 1",
                params![session_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok();
        let (user_id, user_content) = last_user?;
        // Delete all messages after the last user message (the assistant turn)
        let deleted = conn
            .execute(
                "DELETE FROM messages WHERE session_key = ?1 AND id > ?2",
                params![session_key, user_id],
            )
            .unwrap_or(0);
        let now = Utc::now().to_rfc3339();
        let increment = if deleted > 0 { 1 } else { 0 };
        let _ = conn.execute(
            "UPDATE sessions SET last_activity = ?1, history_version = history_version + ?2 WHERE session_key = ?3",
            params![now, increment, session_key],
        );
        Some(user_content)
    }

    fn set_session_persona(&self, session_key: &str, persona: Option<&str>) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        Self::ensure_not_deleted(&conn, session_key)?;
        match persona {
            Some(p) => {
                conn.execute(
                    "INSERT OR REPLACE INTO session_personas (session_key, persona) VALUES (?1, ?2)",
                    params![session_key, p],
                )?;
            }
            None => {
                conn.execute(
                    "DELETE FROM session_personas WHERE session_key = ?1",
                    params![session_key],
                )?;
            }
        }
        Ok(())
    }

    fn get_session_persona(&self, session_key: &str) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare("SELECT persona FROM session_personas WHERE session_key = ?1")?;
        let mut rows = stmt.query(params![session_key])?;
        Ok(rows
            .next()?
            .and_then(|r| r.get::<_, Option<String>>(0).ok())
            .flatten())
    }

    fn bind_session_user(&self, session_key: &str, user_id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        self.ensure_session(&conn, session_key)?;
        let existing = conn.query_row(
            "SELECT user_id FROM sessions WHERE session_key = ?1",
            params![session_key],
            |row| row.get::<_, Option<String>>(0),
        )?;
        if existing.as_deref().is_some_and(|owner| owner != user_id) {
            return Ok(false);
        }
        conn.execute(
            "UPDATE sessions SET user_id = ?1 WHERE session_key = ?2 AND user_id IS NULL",
            params![user_id, session_key],
        )?;
        Ok(true)
    }

    fn get_session_user(&self, session_key: &str) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock();
        Ok(conn
            .query_row(
                "SELECT user_id FROM sessions WHERE session_key = ?1",
                params![session_key],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_refs_survive_restart_and_expand_only_for_the_request() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        backend.bind_session_user("gw_a", "alice").unwrap();
        let doc = backend
            .admit_media_bytes(
                "gw_a",
                "alice",
                Some("notes.txt"),
                Some("text/plain"),
                b"hello media\n",
            )
            .unwrap();
        let mut message = ChatMessage::user("Summarize this");
        message.media = vec![doc.clone()];
        backend.append("gw_a", &message).unwrap();
        backend.append("gw_b", &ChatMessage::user("plain")).unwrap();
        drop(backend);
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        let loaded = backend.load("gw_a");
        assert_eq!(loaded[0].media, vec![doc.clone()]);
        // Durable content keeps the original question: the description is a
        // request-time projection, so resume cannot duplicate it.
        assert_eq!(loaded[0].content, "Summarize this");
        assert_eq!(
            backend.load_with_presentations("gw_a")[0].media,
            vec![doc.clone()]
        );
        assert!(backend.load("gw_b")[0].media.is_empty());
        let prompt = loaded[0].with_media_context();
        assert!(prompt.content.starts_with("Summarize this"));
        assert!(prompt.content.contains("media_read"));
        assert!(prompt.content.contains(&doc.media_id));
        assert!(prompt.content.contains("notes.txt"));
        assert_eq!(
            backend.load("gw_a")[0].with_media_context().content,
            prompt.content
        );
        let mut system = ChatMessage::system("system");
        system.media = vec![doc];
        assert_eq!(system.with_media_context().content, "system");
    }

    #[test]
    fn resolve_images_preserves_client_order_and_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        backend.bind_session_user("gw_a", "alice").unwrap();
        let png = |w, h| {
            let mut cursor = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(w, h)
                .write_to(&mut cursor, image::ImageFormat::Png)
                .unwrap();
            cursor.into_inner()
        };
        let first = backend
            .admit_media_bytes("gw_a", "alice", Some("cat.png"), None, &png(2, 3))
            .unwrap();
        let second = backend
            .admit_media_bytes("gw_a", "alice", Some("dog.png"), None, &png(3, 2))
            .unwrap();
        assert_ne!(first.media_id, second.media_id);
        let ids = vec![second.media_id.clone(), first.media_id.clone()];
        let resolved = backend.resolve_images("gw_a", "alice", &ids).unwrap();
        assert_eq!(
            resolved
                .iter()
                .map(|image| image.id.clone())
                .collect::<Vec<_>>(),
            ids
        );
        assert!(
            resolved
                .iter()
                .all(|image| image.resolved_path.as_ref().unwrap().is_file())
        );
        // Unknown ids fail closed, including retired legacy `att_*` ids.
        for unknown in ["med_nope", "att_nope"] {
            assert!(
                backend
                    .resolve_images("gw_a", "alice", &[unknown.to_string()])
                    .is_err()
            );
        }
    }

    use clawseed_api::tool::{ContentBlock, ToolPresentation};

    fn fresh_backend() -> SqliteSessionBackend {
        let tmp = tempfile::tempdir().unwrap();
        SqliteSessionBackend::new(tmp.path()).unwrap()
        // tmp keeps the temp dir alive for the test via the backend's open conn
    }

    #[test]
    fn context_compaction_round_trip_survives_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let compaction = ContextCompaction {
            summary: "deployment uses the blue environment".into(),
            source_chat_messages: 6,
        };
        {
            let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
            backend
                .save_compaction("gw_compaction", &compaction)
                .unwrap();
            assert_eq!(
                backend.load_compaction("gw_compaction"),
                Some(compaction.clone())
            );
        }
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        assert_eq!(backend.load_compaction("gw_compaction"), Some(compaction));
        backend.clear_compaction("gw_compaction").unwrap();
        assert_eq!(backend.load_compaction("gw_compaction"), None);
    }

    #[test]
    fn image_history_survives_reopen_enrichment_and_regeneration() {
        let tmp = tempfile::tempdir().unwrap();
        let mut message = ChatMessage::user("");
        message
            .attachments
            .push(clawseed_api::provider::ImageAttachment {
                id: "att_test".into(),
                mime_type: "image/png".into(),
                size_bytes: 128,
                width: 20,
                height: 30,
                resolved_path: Some(tmp.path().join("private.png")),
            });
        {
            let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
            backend.append("gw_images", &message).unwrap();
            backend
                .update_last_user("gw_images", &ChatMessage::user("enriched"))
                .unwrap();
            backend
                .append("gw_images", &ChatMessage::assistant("answer"))
                .unwrap();
            assert_eq!(
                backend.remove_last_assistant_turn("gw_images").as_deref(),
                Some("enriched")
            );
        }
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        let history = backend.load("gw_images");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].content, "enriched");
        message.attachments[0].resolved_path = None;
        assert_eq!(history[0].attachments, message.attachments);
        assert_eq!(
            backend.load_with_presentations("gw_images")[0].attachments,
            message.attachments
        );
        let conn = backend.conn.lock();
        let json: String = conn
            .query_row("SELECT attachments_json FROM messages", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(!json.contains("private.png"));
        assert!(!json.contains("base64"));
    }

    #[test]
    fn legacy_database_migrates_without_changing_text() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("gateway")).unwrap();
        let conn = Connection::open(tmp.path().join("gateway/sessions.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT, session_key TEXT NOT NULL,
            role TEXT NOT NULL, content TEXT NOT NULL, created_at TEXT NOT NULL
        ); INSERT INTO messages (session_key, role, content, created_at)
        VALUES ('gw_old', 'user', 'old text', '2026-09-09');",
        )
        .unwrap();
        drop(conn);
        for _ in 0..2 {
            let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
            let history = backend.load("gw_old");
            assert_eq!(history[0].content, "old text");
            assert!(history[0].attachments.is_empty());
        }
    }

    #[test]
    fn persona_binding_set_get_roundtrip() {
        let b = fresh_backend();
        let key = "gw_s1";
        b.set_session_persona(key, Some("nova")).unwrap();
        assert_eq!(b.get_session_persona(key).unwrap().as_deref(), Some("nova"));
    }

    #[test]
    fn metrics_survive_reopen_and_are_removed_with_regeneration() {
        let dir = tempfile::tempdir().unwrap();
        let key = "gw_metrics";
        let expected = clawseed_api::provider::ResponseMetrics {
            input_tokens: Some(100),
            output_tokens: Some(20),
            cached_input_tokens: Some(0),
            cache_hit_ratio: Some(0.0),
            output_tokens_per_second: Some(10.0),
            elapsed_ms: 2500,
        };
        {
            let backend = SqliteSessionBackend::new(dir.path()).unwrap();
            backend.append(key, &ChatMessage::user("question")).unwrap();
            backend
                .append(key, &ChatMessage::assistant("answer"))
                .unwrap();
            backend.set_last_assistant_metrics(key, &expected).unwrap();
            // Updating an existing metrics record is idempotent.
            backend.set_last_assistant_metrics(key, &expected).unwrap();
            assert!(
                !serde_json::to_string(&backend.load(key))
                    .unwrap()
                    .contains("elapsed_ms")
            );
        }
        let backend = SqliteSessionBackend::new(dir.path()).unwrap();
        let transcript = backend.load_with_presentations(key);
        assert!(transcript[0].metrics.is_none());
        assert_eq!(transcript[1].metrics, Some(expected));
        backend.remove_last_assistant_turn(key);
        let count: i64 = backend
            .conn
            .lock()
            .query_row("SELECT COUNT(*) FROM message_metrics", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn web_presentation_round_trips_and_stays_out_of_llm_history() {
        let backend = fresh_backend();
        let key = "gw_web_content";
        backend
            .append(key, &ChatMessage::user("draw a page"))
            .unwrap();
        backend
            .append(key, &ChatMessage::assistant("Here it is."))
            .unwrap();
        let presentation = ToolPresentation::new_v2(vec![ContentBlock::Web {
            kind: clawseed_api::tool::WebKind::Svg,
            title: Some("chart.svg".into()),
            content: "<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"4\"/></svg>".into(),
        }]);
        backend
            .set_last_assistant_presentation(key, &presentation)
            .unwrap();

        let llm_history = backend.load(key);
        assert_eq!(llm_history[1].content, "Here it is.");
        assert!(!llm_history[1].content.contains("<svg"));

        let transcript = backend.load_with_presentations(key);
        assert_eq!(transcript[1].presentation, Some(presentation));
    }

    #[test]
    fn presentation_round_trip_is_kept_out_of_llm_history() {
        let backend = fresh_backend();
        let key = "gw_rich_content";
        backend
            .append(key, &ChatMessage::user("find mars resources"))
            .unwrap();
        backend
            .append(key, &ChatMessage::assistant("Here are the results."))
            .unwrap();
        let presentation = ToolPresentation::new(vec![ContentBlock::SearchResults {
            query: "mars".into(),
            items: vec![],
        }]);
        backend
            .set_last_assistant_presentation(key, &presentation)
            .unwrap();

        let llm_history = backend.load(key);
        assert_eq!(llm_history[1].content, "Here are the results.");

        let transcript = backend.load_with_presentations(key);
        assert_eq!(transcript.len(), 2);
        assert_eq!(transcript[1].presentation, Some(presentation));
    }

    fn tiny_png() -> Vec<u8> {
        let image = image::RgbaImage::new(2, 2);
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn media_card(media_id: &str, job_id: Option<&str>, status: &str) -> ToolPresentation {
        ToolPresentation::new_v2(vec![ContentBlock::Media {
            kind: clawseed_api::media::MediaKind::Image,
            status: Some(status.into()),
            job_id: job_id.map(str::to_string),
            items: vec![clawseed_api::tool::PresentationMediaItem {
                media_id: Some(media_id.into()),
                ..Default::default()
            }],
            prompt: None,
            revised_prompt: None,
            error: None,
        }])
    }

    fn seed_session(backend: &SqliteSessionBackend, key: &str, user: &str) {
        backend.bind_session_user(key, user).unwrap();
        backend
            .append(key, &ChatMessage::user("draw a cat"))
            .unwrap();
        backend
            .append(key, &ChatMessage::assistant("here it is"))
            .unwrap();
    }

    fn seed_media_session(
        backend: &SqliteSessionBackend,
        key: &str,
        user: &str,
    ) -> clawseed_api::media::MediaRef {
        seed_session(backend, key, user);
        backend
            .admit_media_bytes(key, user, Some("cat.png"), None, &tiny_png())
            .unwrap()
    }

    #[test]
    fn v2_presentation_persists_only_session_owned_media() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        let media = seed_media_session(&backend, "gw_a", "alice");
        // gw_b holds no media, so gw_a's id is foreign to it.
        seed_session(&backend, "gw_b", "bob");

        let presentation = media_card(&media.media_id, None, "done");
        backend
            .set_last_assistant_presentation("gw_a", &presentation)
            .unwrap();
        let transcript = backend.load_with_presentations("gw_a");
        let stored = transcript[1].presentation.as_ref().unwrap();
        assert!(stored.is_v2());
        assert_eq!(stored.media_ids(), vec![media.media_id.as_str()]);
        assert_eq!(stored, &presentation);

        // The same card must not be persistable into another session, and the
        // rejected write must leave no presentation row behind.
        let error = backend
            .set_last_assistant_presentation("gw_b", &presentation)
            .unwrap_err()
            .to_string();
        assert!(error.contains("MEDIA_UNAVAILABLE"), "{error}");
        assert!(
            backend.load_with_presentations("gw_b")[1]
                .presentation
                .is_none()
        );

        // An invented id is rejected the same way.
        let forged = media_card("med_forged", None, "done");
        assert!(
            backend
                .set_last_assistant_presentation("gw_a", &forged)
                .is_err()
        );
    }

    #[test]
    fn workspace_snapshot_ids_are_accepted_in_presentations() {
        let tmp = tempfile::tempdir().unwrap();
        // Force path mode so the snapshot keeps a wm_ identity instead of a
        // copied blob, exercising the workspace_media ownership branch.
        let config = clawseed_config::schema::MediaConfig {
            snapshot_max_bytes: 1,
            ..Default::default()
        };
        let backend = SqliteSessionBackend::new(tmp.path())
            .unwrap()
            .with_media_config(tmp.path(), config);
        let media = seed_media_session(&backend, "gw_a", "alice");
        let workspace = tmp.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("report.png"), tiny_png()).unwrap();
        let snapshot = backend
            .snapshot_workspace_file(
                "gw_a",
                "alice",
                &workspace,
                std::path::Path::new("report.png"),
                None,
            )
            .unwrap();
        assert!(
            snapshot.media_id.starts_with("wm_"),
            "{}",
            snapshot.media_id
        );
        let mut presentation = media_card(&media.media_id, None, "done");
        if let ContentBlock::Media { items, .. } = &mut presentation.blocks[0] {
            items.push(clawseed_api::tool::PresentationMediaItem {
                media_id: Some(snapshot.media_id.clone()),
                ..Default::default()
            });
        }
        backend
            .set_last_assistant_presentation("gw_a", &presentation)
            .unwrap();
        assert_eq!(
            backend.load_with_presentations("gw_a")[1]
                .presentation
                .as_ref()
                .unwrap()
                .media_ids(),
            vec![media.media_id.as_str(), snapshot.media_id.as_str()]
        );
    }

    #[test]
    fn oversized_v2_presentation_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        seed_media_session(&backend, "gw_a", "alice");
        let blocks = (0..ToolPresentation::MAX_BLOCKS)
            .map(|_| ContentBlock::Markdown {
                text: "x".repeat(1024),
            })
            .collect();
        let presentation = ToolPresentation::new_v2(blocks);
        let error = backend
            .set_last_assistant_presentation("gw_a", &presentation)
            .unwrap_err()
            .to_string();
        assert!(error.contains("MEDIA_INVALID"), "{error}");
        assert!(
            backend.load_with_presentations("gw_a")[1]
                .presentation
                .is_none()
        );
    }

    #[test]
    fn tombstoned_session_rejects_presentation_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        let media = seed_media_session(&backend, "gw_a", "alice");
        backend.delete_session("gw_a").unwrap();
        // The session-level guard fires before the media layer; either way the
        // write is refused and nothing is persisted.
        let error = backend
            .set_last_assistant_presentation("gw_a", &media_card(&media.media_id, None, "done"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("SESSION_DELETING"), "{error}");
        assert!(
            backend
                .update_media_job_status("gw_a", "job_1", "done", None)
                .is_err()
        );
    }

    #[test]
    fn media_job_status_updates_the_same_card() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        let media = seed_media_session(&backend, "gw_a", "alice");
        backend
            .set_last_assistant_presentation(
                "gw_a",
                &media_card(&media.media_id, Some("job_1"), "running"),
            )
            .unwrap();

        assert!(
            backend
                .update_media_job_status("gw_a", "job_1", "done", None)
                .unwrap()
        );
        let transcript = backend.load_with_presentations("gw_a");
        let stored = transcript[1].presentation.as_ref().unwrap();
        let ContentBlock::Media {
            status,
            error,
            items,
            ..
        } = &stored.blocks[0]
        else {
            panic!("expected a media card");
        };
        assert_eq!(status.as_deref(), Some("done"));
        assert!(error.is_none());
        // The admitted identity survives the status update untouched.
        assert_eq!(items[0].media_id.as_deref(), Some(media.media_id.as_str()));

        assert!(
            backend
                .update_media_job_status("gw_a", "job_1", "failed", Some("cancelled"))
                .unwrap()
        );
        let stored = backend.load_with_presentations("gw_a")[1]
            .presentation
            .clone()
            .unwrap();
        let ContentBlock::Media { status, error, .. } = &stored.blocks[0] else {
            panic!("expected a media card");
        };
        assert_eq!(status.as_deref(), Some("failed"));
        assert_eq!(error.as_deref(), Some("cancelled"));

        // Unknown jobs and invalid statuses never rewrite the card.
        assert!(
            !backend
                .update_media_job_status("gw_a", "job_unknown", "done", None)
                .unwrap()
        );
        assert!(
            backend
                .update_media_job_status("gw_a", "job_1", "paused", None)
                .is_err()
        );
    }

    #[test]
    fn persona_binding_unset_returns_none() {
        let b = fresh_backend();
        assert!(b.get_session_persona("gw_never").unwrap().is_none());
    }

    #[test]
    fn persona_binding_clear_by_none() {
        let b = fresh_backend();
        let key = "gw_s2";
        b.set_session_persona(key, Some("nova")).unwrap();
        assert_eq!(b.get_session_persona(key).unwrap().as_deref(), Some("nova"));
        // Clearing with None removes the binding.
        b.set_session_persona(key, None).unwrap();
        assert!(b.get_session_persona(key).unwrap().is_none());
    }

    #[test]
    fn persona_binding_overwrite_same_key() {
        let b = fresh_backend();
        let key = "gw_s3";
        b.set_session_persona(key, Some("nova")).unwrap();
        b.set_session_persona(key, Some("analyst")).unwrap();
        assert_eq!(
            b.get_session_persona(key).unwrap().as_deref(),
            Some("analyst")
        );
    }

    #[test]
    fn persona_binding_keys_isolated() {
        let b = fresh_backend();
        b.set_session_persona("gw_a", Some("nova")).unwrap();
        b.set_session_persona("gw_b", Some("analyst")).unwrap();
        assert_eq!(
            b.get_session_persona("gw_a").unwrap().as_deref(),
            Some("nova")
        );
        assert_eq!(
            b.get_session_persona("gw_b").unwrap().as_deref(),
            Some("analyst")
        );
    }

    #[test]
    fn session_archive_and_pin_round_trip_and_survive_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        backend.append("gw_meta", &ChatMessage::user("hi")).unwrap();
        backend.append("gw_idle", &ChatMessage::user("yo")).unwrap();

        backend.set_session_archived("gw_meta", true).unwrap();
        backend.set_session_pinned("gw_meta", true).unwrap();
        assert!(backend.set_session_archived("gw_missing", true).is_err());
        assert!(backend.set_session_pinned("gw_missing", true).is_err());

        // Metadata survives reopening the database.
        drop(backend);
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        let meta = backend
            .list_sessions_with_metadata()
            .into_iter()
            .find(|meta| meta.key == "gw_meta")
            .unwrap();
        assert!(meta.archived_at.is_some());
        assert!(meta.pinned_at.is_some());

        // Inactive archived sessions are retained by the TTL sweep.
        let removed = backend.cleanup_stale(0).unwrap();
        assert_eq!(removed, 1);
        assert!(backend.list_sessions().contains(&"gw_meta".to_string()));
        assert!(!backend.list_sessions().contains(&"gw_idle".to_string()));

        // Unarchive/unpin.
        backend.set_session_archived("gw_meta", false).unwrap();
        backend.set_session_pinned("gw_meta", false).unwrap();
        let meta = backend
            .list_sessions_with_metadata()
            .into_iter()
            .find(|meta| meta.key == "gw_meta")
            .unwrap();
        assert!(meta.archived_at.is_none());
        assert!(meta.pinned_at.is_none());

        // Tombstoned sessions reject metadata writes.
        assert!(backend.delete_session("gw_meta").unwrap());
        assert!(backend.set_session_archived("gw_meta", true).is_err());
        assert!(backend.set_session_pinned("gw_meta", true).is_err());
    }

    #[test]
    fn archive_stale_skips_pinned_archived_and_deleted_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        for key in [
            "gw_old",
            "gw_new",
            "gw_pinned",
            "gw_archived",
            "gw_deleted",
            "gw_task",
        ] {
            backend.append(key, &ChatMessage::user("hi")).unwrap();
        }
        let old = (Utc::now() - chrono::Duration::hours(48)).to_rfc3339();
        {
            let conn = backend.conn.lock();
            conn.execute(
                "UPDATE sessions SET last_activity = ?1 WHERE session_key != 'gw_new'",
                params![old],
            )
            .unwrap();
        }
        backend.set_session_pinned("gw_pinned", true).unwrap();
        backend.set_session_archived("gw_archived", true).unwrap();
        backend.set_session_task_bound("gw_task", true).unwrap();
        backend.delete_session("gw_deleted").unwrap();

        let archived = backend.archive_stale(24).unwrap();
        assert_eq!(archived, 1);

        let metas = backend.list_sessions_with_metadata();
        let by_key = |key: &str| {
            metas
                .iter()
                .find(|meta| meta.key == key)
                .unwrap_or_else(|| panic!("missing {key}"))
        };
        assert!(by_key("gw_old").archived_at.is_some());
        assert!(by_key("gw_new").archived_at.is_none());
        assert!(by_key("gw_pinned").archived_at.is_none());
        assert!(by_key("gw_task").archived_at.is_none());
        assert!(by_key("gw_task").task_bound);
        assert!(by_key("gw_archived").archived_at.is_some());
        assert!(!metas.iter().any(|meta| meta.key == "gw_deleted"));

        // Idempotent: already archived rows are not counted again.
        assert_eq!(backend.archive_stale(24).unwrap(), 0);
    }

    #[test]
    fn legacy_sessions_table_gains_archive_pin_schema() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("gateway")).unwrap();
        {
            let conn = Connection::open(tmp.path().join("gateway/sessions.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE sessions (
                    session_key TEXT PRIMARY KEY,
                    name TEXT,
                    state TEXT NOT NULL DEFAULT 'idle',
                    turn_id TEXT,
                    turn_started_at TEXT,
                    created_at TEXT NOT NULL,
                    last_activity TEXT NOT NULL
                );
                INSERT INTO sessions (session_key, name, created_at, last_activity)
                VALUES ('gw_legacy', 'Old', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
            )
            .unwrap();
        }
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        let before = backend
            .list_sessions_with_metadata()
            .into_iter()
            .find(|meta| meta.key == "gw_legacy")
            .unwrap();
        assert!(before.archived_at.is_none());
        assert!(before.pinned_at.is_none());

        assert!(!before.task_bound);
        backend.set_session_archived("gw_legacy", true).unwrap();
        backend.set_session_pinned("gw_legacy", true).unwrap();
        backend.set_session_task_bound("gw_legacy", true).unwrap();
        let after = backend
            .list_sessions_with_metadata()
            .into_iter()
            .find(|meta| meta.key == "gw_legacy")
            .unwrap();
        assert!(after.archived_at.is_some());
        assert!(after.pinned_at.is_some());
        assert!(after.task_bound);

        assert!(backend.set_session_task_bound("gw_missing", true).is_err());
        assert!(backend.delete_session("gw_legacy").unwrap());
        assert!(backend.set_session_task_bound("gw_legacy", false).is_err());
    }

    #[test]
    fn delete_tombstone_blocks_late_writes_and_is_idempotent() {
        let backend = fresh_backend();
        let key = "gw_del";
        backend.append(key, &ChatMessage::user("hello")).unwrap();
        backend.set_session_persona(key, Some("nova")).unwrap();
        assert!(backend.delete_session(key).unwrap());
        // Tombstone retained: transcript/persona gone, session invisible.
        assert!(backend.load(key).is_empty());
        assert!(backend.get_session_persona(key).unwrap().is_none());
        assert!(backend.get_session_state(key).unwrap().is_none());
        assert!(!backend.list_sessions().contains(&key.to_string()));
        assert!(backend.is_session_deleted(key).unwrap());
        // Late writes from an in-flight turn must fail, not resurrect.
        assert!(
            backend
                .append(key, &ChatMessage::assistant("late"))
                .is_err()
        );
        assert!(
            backend
                .update_last(key, &ChatMessage::assistant("late"))
                .is_err()
        );
        assert!(
            backend
                .set_session_state(key, "running", Some("t1"))
                .is_err()
        );
        assert!(backend.set_session_persona(key, Some("late")).is_err());
        assert!(backend.bind_session_user(key, "u").is_err());
        assert!(backend.remove_last_assistant_turn(key).is_none());
        // Repeated delete stays successful and idempotent.
        assert!(backend.mark_session_deleted(key).unwrap());
        backend.purge_session_data(key).unwrap();
        assert!(backend.delete_session(key).unwrap());
        // Unknown session: nothing to mark.
        assert!(!backend.mark_session_deleted("gw_missing").unwrap());
        assert!(!backend.delete_session("gw_missing").unwrap());
    }

    #[test]
    fn workspace_binding_is_write_once_and_survives_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("project");
        std::fs::create_dir_all(&cwd).unwrap();
        {
            let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
            assert!(
                backend
                    .bind_session_workspace("gw_ws", Some("ws_a"), &cwd)
                    .unwrap()
            );
            // Second bind with different values is ignored.
            assert!(
                !backend
                    .bind_session_workspace("gw_ws", Some("ws_b"), tmp.path())
                    .unwrap()
            );
            let meta = backend.list_sessions_with_metadata();
            let entry = meta.iter().find(|m| m.key == "gw_ws").unwrap();
            assert_eq!(entry.workspace_id.as_deref(), Some("ws_a"));
            assert_eq!(entry.cwd.as_deref(), Some(cwd.as_path()));
        }
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        let (ws, stored) = backend.get_session_workspace("gw_ws").unwrap().unwrap();
        assert_eq!(ws.as_deref(), Some("ws_a"));
        assert_eq!(stored.as_deref(), Some(cwd.as_path()));
        // Tombstoned sessions expose no binding and reject new binds.
        backend.delete_session("gw_ws").unwrap();
        assert!(backend.get_session_workspace("gw_ws").unwrap().is_none());
        assert!(
            backend
                .bind_session_workspace("gw_ws", Some("ws_c"), &cwd)
                .is_err()
        );
    }

    #[test]
    fn purge_clears_compaction_and_running_list_hides_tombstones() {
        let backend = fresh_backend();
        let key = "gw_purge";
        backend.append(key, &ChatMessage::user("q")).unwrap();
        backend
            .set_session_state(key, "running", Some("turn"))
            .unwrap();
        backend
            .save_compaction(
                key,
                &ContextCompaction {
                    summary: "s".into(),
                    source_chat_messages: 1,
                },
            )
            .unwrap();
        assert_eq!(backend.list_running_sessions().len(), 1);
        backend.mark_session_deleted(key).unwrap();
        assert!(backend.list_running_sessions().is_empty());
        backend.purge_session_data(key).unwrap();
        assert!(backend.load_compaction(key).is_none());
        assert!(backend.load(key).is_empty());
    }

    #[test]
    fn session_user_binding_is_immutable() {
        let backend = fresh_backend();
        assert!(backend.bind_session_user("gw_a", "owner").unwrap());
        assert_eq!(
            backend.get_session_user("gw_a").unwrap().as_deref(),
            Some("owner")
        );
        assert!(!backend.bind_session_user("gw_a", "other").unwrap());
        assert_eq!(
            backend.get_session_user("gw_a").unwrap().as_deref(),
            Some("owner")
        );
    }
    #[test]
    fn history_version_tracks_committed_changes_not_streaming_placeholders() {
        use crate::session_backend::{AssistantTurnCommit, SessionBackend};
        let backend = fresh_backend();
        let key = "gw_ver";
        assert_eq!(SessionBackend::history_version(&backend, key), 0);
        backend.append(key, &ChatMessage::user("hi")).unwrap();
        assert_eq!(SessionBackend::history_version(&backend, key), 1);
        backend
            .append_streaming_placeholder(key, "t1", "partial")
            .unwrap();
        assert_eq!(SessionBackend::history_version(&backend, key), 1);
        backend
            .update_streaming_placeholder(key, "t1", "partial more")
            .unwrap();
        assert_eq!(SessionBackend::history_version(&backend, key), 1);
        let timeline = serde_json::json!({"version": 1, "events": []});
        let commit = AssistantTurnCommit {
            turn_id: "t1",
            content: "partial more done",
            status: "complete",
            placeholder_saved: true,
            metrics: None,
            presentation: None,
            timeline: Some(&timeline),
            enriched_user_content: Some("evolved"),
            compaction: None,
        };
        let version = backend.commit_assistant_turn(key, &commit).unwrap();
        assert_eq!(version, 2);
        assert_eq!(SessionBackend::history_version(&backend, key), 2);
        let messages = backend.load_with_presentations(key);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content, "evolved");
        assert_eq!(messages[1].content, "partial more done");
        assert_eq!(messages[1].turn_id.as_deref(), Some("t1"));
        assert_eq!(messages[1].status, "complete");
        assert!(messages[1].id.is_some());
    }

    #[test]
    fn startup_recovery_marks_running_and_streaming_interrupted() {
        use crate::session_backend::SessionBackend;
        let backend = fresh_backend();
        let key = "gw_recover";
        backend.append(key, &ChatMessage::user("question")).unwrap();
        backend
            .append_streaming_placeholder(key, "turn-1", "partial answer")
            .unwrap();
        backend
            .set_session_state(key, "running", Some("turn-1"))
            .unwrap();
        assert_eq!(backend.list_running_sessions().len(), 1);

        let repaired = backend.recover_interrupted_sessions().unwrap();
        assert_eq!(repaired, 1);
        let state = backend.get_session_state(key).unwrap().unwrap();
        assert_eq!(state.state, "idle");
        assert!(state.turn_id.is_none());
        let messages = backend.load_with_presentations(key);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].status, "interrupted");
        assert!(messages[1].content.contains("partial answer"));
        assert!(messages[1].content.contains("[interrupted by error]"));
        assert_eq!(backend.recover_interrupted_sessions().unwrap(), 0);
    }
}
