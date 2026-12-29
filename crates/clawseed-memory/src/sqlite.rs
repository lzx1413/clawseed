use super::embeddings::EmbeddingProvider;
use super::traits::{ExportFilter, Memory, MemoryCategory, MemoryEntry};
use super::vector;
use anyhow::Context;
use async_trait::async_trait;
use chrono::Local;
use clawseed_api::knowledge::LOCAL_OWNER_USER_ID;
use clawseed_api::memory_traits::{
    EmbeddingRepairStatus, MemoryQuery, MemoryScope, MergeStrategy, SearchMode,
};
use parking_lot::Mutex;
use rusqlite::{Connection, TransactionBehavior, params};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use uuid::Uuid;

/// Maximum allowed open timeout (seconds) to avoid unreasonable waits.
const SQLITE_OPEN_TIMEOUT_CAP_SECS: u64 = 300;

/// Two independent processes may both open a fresh database. SQLite can return BUSY
/// immediately when both try to upgrade the journal mode, bypassing its busy handler.
pub(crate) fn enable_wal(conn: &Connection) -> rusqlite::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Err(err)
                if err.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                    && std::time::Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

/// Escape LIKE wildcards so a search term is matched literally.
fn escape_like(term: &str) -> String {
    term.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

const REPAIR_IDLE: u8 = 0;
const REPAIR_RUNNING: u8 = 1;
const REPAIR_COMPLETED: u8 = 2;
const REPAIR_FAILED: u8 = 3;

#[derive(Default)]
struct RepairProgress {
    state: AtomicU8,
    total: AtomicUsize,
    processed: AtomicUsize,
    failed: AtomicUsize,
    error: Mutex<Option<String>>,
}

/// SQLite-backed persistent memory — the brain
///
/// Full-stack search engine:
/// - **Vector DB**: embeddings stored as BLOB, cosine similarity search
/// - **Keyword Search**: FTS5 virtual table with BM25 scoring
/// - **Hybrid Merge**: weighted fusion of vector + keyword results
/// - **Embedding Cache**: LRU-evicted cache to avoid redundant API calls
/// - **Safe Reindex**: temp DB → seed → sync → atomic swap → rollback
pub struct SqliteMemory {
    conn: Arc<Mutex<Connection>>,
    _db_path: PathBuf,
    embedder: Arc<dyn EmbeddingProvider>,
    embedding_version: String,
    _vector_weight: f32,
    _keyword_weight: f32,
    cache_max: usize,
    search_mode: SearchMode,
    merge_strategy: MergeStrategy,
    defer_embedding: bool,
    entity_boost_weight: f32,
    temporal_boost_weight: f32,
    recency_boost_weight: f32,
    legacy_retrieval: bool,
    needs_backfill: bool,
    pending_embeds: Arc<AtomicUsize>,
    indexing: Arc<AtomicBool>,
    index_failed: AtomicBool,
    repair: Arc<RepairProgress>,
    lazy_backfill: AtomicBool,
    self_weak: std::sync::OnceLock<std::sync::Weak<SqliteMemory>>,
}

impl SqliteMemory {
    /// Return the embedding dimensions (0 = no embedding, vector search disabled).
    pub fn dimensions(&self) -> usize {
        self.embedder.dimensions()
    }

    /// True when existing memory embeddings have a different dimension than
    /// the current embedder and need background re-embedding.
    pub fn needs_backfill(&self) -> bool {
        self.needs_backfill
    }

    /// Configure additive ranking weights for entity, temporal, and recency signals.
    pub fn with_signal_weights(mut self, entity: f32, temporal: f32, recency: f32) -> Self {
        self.entity_boost_weight = entity.clamp(0.0, 1.0);
        self.temporal_boost_weight = temporal.clamp(0.0, 1.0);
        self.recency_boost_weight = recency.clamp(0.0, 1.0);
        self
    }

    /// Restore the pre-upgrade keyword matching/fusion behavior (A/B only).
    pub fn with_legacy_retrieval(mut self, legacy: bool) -> Self {
        self.legacy_retrieval = legacy;
        self
    }

    pub fn new(workspace_dir: &Path) -> anyhow::Result<Self> {
        Self::with_embedder(
            workspace_dir,
            Arc::new(super::embeddings::NoopEmbedding),
            0.7,
            0.3,
            10_000,
            None,
            SearchMode::default(),
            MergeStrategy::default(),
            false, // NoopEmbedding → no deferral
        )
    }

    /// Open the same workspace database bound to a trusted user identity.
    pub fn new_for_user(workspace_dir: &Path, user_id: &str) -> anyhow::Result<Self> {
        Self::with_embedder_path(
            &workspace_dir.join("memory/brain.db"),
            user_id,
            Arc::new(super::embeddings::NoopEmbedding),
            0.7,
            0.3,
            10_000,
            None,
            SearchMode::default(),
            MergeStrategy::default(),
            false,
        )
    }

    /// Like `new`, but stores data in `{db_name}.db` instead of `brain.db`.
    pub fn new_named(workspace_dir: &Path, db_name: &str) -> anyhow::Result<Self> {
        let db_path = workspace_dir.join("memory").join(format!("{db_name}.db"));
        Self::with_embedder_path(
            &db_path,
            LOCAL_OWNER_USER_ID,
            Arc::new(super::embeddings::NoopEmbedding),
            0.7,
            0.3,
            10_000,
            None,
            SearchMode::default(),
            MergeStrategy::default(),
            false, // NoopEmbedding → no deferral
        )
    }

    /// Build SQLite memory with optional open timeout.
    ///
    /// If `open_timeout_secs` is `Some(n)`, opening the database is limited to `n` seconds
    /// (capped at 300). Useful when the DB file may be locked or on slow storage.
    /// `None` = wait indefinitely (default).
    #[allow(clippy::too_many_arguments)]
    pub fn with_embedder(
        workspace_dir: &Path,
        embedder: Arc<dyn EmbeddingProvider>,
        vector_weight: f32,
        keyword_weight: f32,
        cache_max: usize,
        open_timeout_secs: Option<u64>,
        search_mode: SearchMode,
        merge_strategy: MergeStrategy,
        defer_embedding: bool,
    ) -> anyhow::Result<Self> {
        let db_path = workspace_dir.join("memory").join("brain.db");
        Self::with_embedder_path(
            &db_path,
            LOCAL_OWNER_USER_ID,
            embedder,
            vector_weight,
            keyword_weight,
            cache_max,
            open_timeout_secs,
            search_mode,
            merge_strategy,
            defer_embedding,
        )
    }

    /// Build SQLite memory with an explicit database path and embedder.
    #[allow(clippy::too_many_arguments)]
    fn with_embedder_path(
        db_path: &Path,
        user_id: &str,
        embedder: Arc<dyn EmbeddingProvider>,
        vector_weight: f32,
        keyword_weight: f32,
        cache_max: usize,
        open_timeout_secs: Option<u64>,
        search_mode: SearchMode,
        merge_strategy: MergeStrategy,
        defer_embedding: bool,
    ) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        anyhow::ensure!(!user_id.trim().is_empty(), "missing memory user");
        let mut conn = Self::open_connection(db_path, open_timeout_secs)?;
        let user_id = user_id.to_owned();
        conn.create_scalar_function(
            "memory_user",
            0,
            rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            move |_| Ok(user_id.clone()),
        )?;

        // ── Production-grade PRAGMA tuning ──────────────────────
        // WAL mode: concurrent reads during writes, crash-safe
        // normal sync: 2× write speed, still durable on WAL
        // mmap 8 MB: let the OS page-cache serve hot reads
        // cache 2 MB: keep ~500 hot pages in-process
        // temp_store memory: temp tables never hit disk
        enable_wal(&conn)?;
        conn.execute_batch(
            "PRAGMA synchronous  = NORMAL;
             PRAGMA mmap_size    = 8388608;
             PRAGMA cache_size   = -2000;
             PRAGMA temp_store   = MEMORY;
             PRAGMA foreign_keys = ON;",
        )?;

        Self::init_schema(&mut conn)?;

        let dims = embedder.dimensions();
        let embedding_version = embedder.version();
        let expected_bytes = i64::try_from(dims.saturating_mul(4)).unwrap_or(i64::MAX);
        let needs_backfill = if dims > 0 {
            // Embedding cache entries from a different dimension/model are not
            // reusable; drop them so the next write recomputes with this model.
            conn.execute(
                "DELETE FROM embedding_cache WHERE length(embedding) != ?1 OR version != ?2",
                params![expected_bytes, embedding_version],
            )?;
            // Drop incompatible vectors so the memory rows stay readable by
            // keyword search and become eligible for lazy backfill.
            let cleared = conn.execute(
                "UPDATE memories SET embedding = NULL, embedding_content_hash = NULL, embedding_version = NULL
                 WHERE embedding IS NOT NULL AND (
                    length(embedding) != ?1
                    OR (embedding_version IS NOT NULL AND embedding_version != ?2)
                 )",
                params![expected_bytes, embedding_version],
            )?;
            cleared > 0
        } else {
            false
        };

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            _db_path: db_path.to_path_buf(),
            embedder,
            embedding_version,
            _vector_weight: vector_weight,
            _keyword_weight: keyword_weight,
            cache_max,
            search_mode,
            merge_strategy,
            defer_embedding,
            entity_boost_weight: 0.15,
            temporal_boost_weight: 0.15,
            recency_boost_weight: 0.05,
            legacy_retrieval: false,
            needs_backfill,
            indexing: Arc::new(AtomicBool::new(false)),
            index_failed: AtomicBool::new(false),
            repair: Arc::new(RepairProgress::default()),
            lazy_backfill: AtomicBool::new(false),
            self_weak: std::sync::OnceLock::new(),
            pending_embeds: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// Open SQLite connection, optionally with a timeout (for locked/slow storage).
    fn open_connection(
        db_path: &Path,
        open_timeout_secs: Option<u64>,
    ) -> anyhow::Result<Connection> {
        let path_buf = db_path.to_path_buf();

        let conn = if let Some(secs) = open_timeout_secs {
            let capped = secs.min(SQLITE_OPEN_TIMEOUT_CAP_SECS);
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let result = Connection::open(&path_buf);
                let _ = tx.send(result);
            });
            match rx.recv_timeout(Duration::from_secs(capped)) {
                Ok(Ok(c)) => c,
                Ok(Err(e)) => return Err(e).context("SQLite failed to open database"),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    anyhow::bail!("SQLite connection open timed out after {} seconds", capped);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    anyhow::bail!("SQLite open thread exited unexpectedly");
                }
            }
        } else {
            Connection::open(&path_buf).context("SQLite failed to open database")?
        };

        Ok(conn)
    }

    /// Initialize all tables: memories, FTS5, `embedding_cache`.
    ///
    /// `PRAGMA user_version` is written as 3 even though the table shape is
    /// version 4 (the `keywords` column). 2.4.0 rejects any `user_version`
    /// above 3, so keeping it at 3 lets an older build open the same
    /// `brain.db` after a downgrade. The keywords shape is detected from the
    /// columns instead of the pragma; future schema changes must do the same
    /// (or introduce explicit metadata).
    fn init_schema(conn: &mut Connection) -> anyhow::Result<()> {
        const SCHEMA_VERSION: i64 = 4;
        // Highest value 2.4.0 accepts; see the method docs.
        const COMPAT_USER_VERSION: i64 = 3;
        const MEMORY_TABLE: &str = "CREATE TABLE memories (
                id                     TEXT PRIMARY KEY,
                key                    TEXT NOT NULL,
                content                TEXT NOT NULL,
                category               TEXT NOT NULL DEFAULT 'core',
                embedding              BLOB,
                created_at             TEXT NOT NULL,
                updated_at             TEXT NOT NULL,
                session_id             TEXT,
                namespace              TEXT NOT NULL DEFAULT 'default',
                importance             REAL DEFAULT 0.5,
                superseded_by          TEXT,
                embedding_content_hash TEXT DEFAULT NULL,
                embedding_version      TEXT,
                user_id                TEXT NOT NULL DEFAULT 'owner',
                source_status          TEXT NOT NULL DEFAULT 'unlinked',
                keywords               TEXT NOT NULL DEFAULT '[]',
                event_date             TEXT,
                UNIQUE(user_id, namespace, key)
            );";
        const MEMORY_INDEX_SCHEMA: &str =
            "CREATE INDEX IF NOT EXISTS idx_memories_category ON memories(category);
             CREATE INDEX IF NOT EXISTS idx_memories_key ON memories(key);
             CREATE INDEX IF NOT EXISTS idx_memories_session ON memories(session_id);
             CREATE INDEX IF NOT EXISTS idx_memories_namespace ON memories(namespace);
             CREATE INDEX IF NOT EXISTS idx_memories_scope_category
                 ON memories(user_id, namespace, category, session_id);";
        const MEMORY_FTS_SCHEMA: &str =
            "CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
                 key, content, keywords, content=memories, content_rowid=rowid
             );";
        const MEMORY_TRIGGER_SCHEMA: &str =
            "CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
                 INSERT INTO memories_fts(rowid, key, content, keywords)
                 VALUES (new.rowid, new.key, new.content, new.keywords);
             END;
             CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
                 INSERT INTO memories_fts(memories_fts, rowid, key, content, keywords)
                 VALUES ('delete', old.rowid, old.key, old.content, old.keywords);
             END;
             CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories BEGIN
                 INSERT INTO memories_fts(memories_fts, rowid, key, content, keywords)
                 VALUES ('delete', old.rowid, old.key, old.content, old.keywords);
                 INSERT INTO memories_fts(rowid, key, content, keywords)
                 VALUES (new.rowid, new.key, new.content, new.keywords);
             END;";

        // Serialize schema inspection with migration so a second opener cannot
        // mistake a just-migrated multi-user database for an owner-only one.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        anyhow::ensure!(
            version <= SCHEMA_VERSION,
            "unsupported memory schema {version}"
        );
        if version < COMPAT_USER_VERSION {
            if tx.table_exists(None, "memories")? {
                for (column, definition) in [
                    ("namespace", "TEXT DEFAULT 'default'"),
                    ("session_id", "TEXT"),
                    ("importance", "REAL DEFAULT 0.5"),
                    ("superseded_by", "TEXT"),
                    ("embedding_content_hash", "TEXT"),
                    ("embedding_version", "TEXT"),
                    ("keywords", "TEXT NOT NULL DEFAULT '[]'"),
                    ("event_date", "TEXT"),
                ] {
                    if !tx.column_exists(None, "memories", column)? {
                        tx.execute_batch(&format!(
                            "ALTER TABLE memories ADD COLUMN {column} {definition}"
                        ))?;
                    }
                }
                tx.execute_batch(
                    "DROP TRIGGER IF EXISTS memories_ai;
                    DROP TRIGGER IF EXISTS memories_ad;
                    DROP TRIGGER IF EXISTS memories_au;
                    DROP TABLE IF EXISTS memories_fts;
                    ALTER TABLE memories RENAME TO legacy_memories;",
                )?;
                tx.execute_batch(MEMORY_TABLE)?;
                tx.execute_batch("INSERT INTO memories
                    (id,key,content,category,embedding,created_at,updated_at,session_id,namespace,
                     importance,superseded_by,embedding_content_hash,source_status,keywords)
                    SELECT id,key,content,category,embedding,created_at,updated_at,session_id,
                     COALESCE(namespace,'default'),importance,superseded_by,embedding_content_hash,'legacy_unknown',
                     COALESCE(keywords,'[]')
                    FROM legacy_memories;")?;
                let valid: bool = tx.query_row("SELECT
                    (SELECT count(*) FROM memories) = (SELECT count(*) FROM legacy_memories)
                    AND NOT EXISTS(SELECT id, COALESCE(namespace,'default'), key FROM legacy_memories
                    EXCEPT SELECT id, namespace, key FROM memories WHERE user_id='owner')", [], |r| r.get(0))?;
                anyhow::ensure!(valid, "memory identity migration failed");
                tx.execute_batch("DROP TABLE legacy_memories;")?;
            } else {
                tx.execute_batch(MEMORY_TABLE)?;
            }
            // Cache entries can be reconstructed, but retain the owner's existing vectors.
            if tx.table_exists(None, "embedding_cache")? {
                tx.execute_batch("ALTER TABLE embedding_cache RENAME TO legacy_cache")?;
            }
            tx.execute_batch(
                "CREATE TABLE embedding_cache (
                user_id TEXT NOT NULL, content_hash TEXT NOT NULL, embedding BLOB NOT NULL,
                created_at TEXT NOT NULL, accessed_at TEXT NOT NULL,
                version TEXT NOT NULL DEFAULT '', PRIMARY KEY(user_id, content_hash))",
            )?;
            if tx.table_exists(None, "legacy_cache")? {
                let accessed = if tx.column_exists(None, "legacy_cache", "accessed_at")? {
                    "accessed_at"
                } else {
                    "created_at"
                };
                tx.execute_batch(&format!(
                    "INSERT INTO embedding_cache (user_id, content_hash, embedding, created_at, accessed_at)
                    SELECT 'owner', content_hash, embedding, created_at, {accessed} FROM legacy_cache;
                    DROP TABLE legacy_cache;"
                ))?;
            }
            tx.execute_batch(
                "CREATE INDEX idx_cache_accessed ON embedding_cache(user_id, accessed_at)",
            )?;
            tx.execute_batch(MEMORY_INDEX_SCHEMA)?;
            tx.execute_batch(MEMORY_FTS_SCHEMA)?;
            tx.execute_batch(MEMORY_TRIGGER_SCHEMA)?;
            tx.execute_batch(
                "INSERT INTO memories_fts(memories_fts) VALUES('rebuild');
                INSERT INTO memories_fts(memories_fts,rank) VALUES('integrity-check',1)",
            )?;
        } else {
            // 2.4.0 and later already have the v3 tables. Add the keywords
            // column and refresh the FTS index only when it is missing.
            if !tx.column_exists(None, "memories", "keywords")? {
                tx.execute_batch(
                    "ALTER TABLE memories ADD COLUMN keywords TEXT NOT NULL DEFAULT '[]'",
                )?;
            }
            if !tx.column_exists(None, "memories", "event_date")? {
                tx.execute_batch("ALTER TABLE memories ADD COLUMN event_date TEXT")?;
            }
            if !tx.column_exists(None, "memories", "embedding_version")? {
                tx.execute_batch("ALTER TABLE memories ADD COLUMN embedding_version TEXT")?;
            }
            tx.execute_batch(MEMORY_INDEX_SCHEMA)?;
            let fts_has_keywords: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('memories_fts') WHERE name = 'keywords')",
                [],
                |row| row.get(0),
            )?;
            if !fts_has_keywords {
                tx.execute_batch(
                    "DROP TRIGGER IF EXISTS memories_ai;
                     DROP TRIGGER IF EXISTS memories_ad;
                     DROP TRIGGER IF EXISTS memories_au;
                     DROP TABLE IF EXISTS memories_fts;",
                )?;
                tx.execute_batch(MEMORY_FTS_SCHEMA)?;
                tx.execute_batch(MEMORY_TRIGGER_SCHEMA)?;
                tx.execute_batch(
                    "INSERT INTO memories_fts(memories_fts) VALUES('rebuild');
                     INSERT INTO memories_fts(memories_fts,rank) VALUES('integrity-check',1)",
                )?;
            } else {
                // Recreate triggers only when they still index two columns.
                let triggers_current = ["memories_ai", "memories_ad", "memories_au"]
                    .into_iter()
                    .all(|trigger| {
                        tx.query_row(
                            "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
                            [trigger],
                            |row| row.get::<_, String>(0),
                        )
                        .is_ok_and(|sql| sql.contains("keywords"))
                    });
                if !triggers_current {
                    tx.execute_batch(
                        "DROP TRIGGER IF EXISTS memories_ai;
                         DROP TRIGGER IF EXISTS memories_ad;
                         DROP TRIGGER IF EXISTS memories_au;",
                    )?;
                    tx.execute_batch(MEMORY_TRIGGER_SCHEMA)?;
                }
            }
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS embedding_cache (
                    user_id TEXT NOT NULL, content_hash TEXT NOT NULL, embedding BLOB NOT NULL,
                    created_at TEXT NOT NULL, accessed_at TEXT NOT NULL,
                    version TEXT NOT NULL DEFAULT '',
                    PRIMARY KEY(user_id, content_hash));
                 CREATE INDEX IF NOT EXISTS idx_cache_accessed
                    ON embedding_cache(user_id, accessed_at);",
            )?;
            if !tx.column_exists(None, "embedding_cache", "version")? {
                tx.execute_batch(
                    "ALTER TABLE embedding_cache ADD COLUMN version TEXT NOT NULL DEFAULT ''",
                )?;
            }
        }
        tx.pragma_update(None, "user_version", COMPAT_USER_VERSION)?;
        if !tx.table_exists(None, "memory_maintenance_pending")? {
            tx.execute_batch(include_str!("maintenance_schema.sql"))?;
        }
        tx.commit()?;

        let rows: Vec<(String, String)> = {
            let mut stmt = conn.prepare(
                "SELECT id, content FROM memories WHERE user_id = memory_user() AND embedding IS NOT NULL AND embedding_content_hash IS NULL",
            )?;

            stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, content) in rows {
            let hash = Self::content_hash(&content);
            conn.execute(
                "UPDATE memories SET embedding_content_hash = ?1 WHERE user_id = memory_user()
                 AND id = ?2 AND content = ?3 AND embedding_content_hash IS NULL",
                params![hash, id, content],
            )?;
        }

        Ok(())
    }

    fn category_to_str(cat: &MemoryCategory) -> String {
        match cat {
            MemoryCategory::Core => "core".into(),
            MemoryCategory::Daily => "daily".into(),
            MemoryCategory::Conversation => "conversation".into(),
            MemoryCategory::Custom(name) => name.clone(),
        }
    }

    fn str_to_category(s: &str) -> MemoryCategory {
        match s {
            "core" => MemoryCategory::Core,
            "daily" => MemoryCategory::Daily,
            "conversation" => MemoryCategory::Conversation,
            other => MemoryCategory::Custom(other.to_string()),
        }
    }

    /// Decode the `keywords` column, which stores a JSON array of strings.
    /// Unreadable values degrade to no keywords rather than failing the query.
    fn parse_keywords(raw: Option<String>) -> Vec<String> {
        raw.and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .unwrap_or_default()
    }

    /// Deterministic content hash for embedding cache.
    /// Uses SHA-256 (truncated) instead of DefaultHasher, which is
    /// explicitly documented as unstable across Rust versions.
    pub fn content_hash(text: &str) -> String {
        use sha2::{Digest, Sha256};
        let hash = Sha256::digest(text.as_bytes());
        // First 8 bytes → 16 hex chars, matching previous format length
        format!(
            "{:016x}",
            u64::from_be_bytes(
                hash[..8]
                    .try_into()
                    .expect("SHA-256 always produces >= 8 bytes")
            )
        )
    }

    /// Provide access to the connection for advanced queries (e.g. retrieval pipeline).
    pub fn connection(&self) -> &Arc<Mutex<Connection>> {
        &self.conn
    }

    /// Number of pending deferred embedding tasks.
    pub fn pending_embeds_count(&self) -> usize {
        self.pending_embeds.load(Ordering::Relaxed)
    }

    /// Wait for all pending deferred embedding tasks to complete (up to `timeout_secs`).
    pub async fn drain_pending_embeds(&self, timeout_secs: u64) {
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(timeout_secs);
        while self.pending_embeds.load(Ordering::Relaxed) > 0 {
            if tokio::time::Instant::now() >= deadline {
                tracing::warn!(
                    "drain_pending_embeds timed out after {timeout_secs}s, {} tasks still pending",
                    self.pending_embeds.load(Ordering::Relaxed)
                );
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    /// Spawn a background task to compute and fill a deferred embedding.
    ///
    /// The content_hash guards against stale updates: if the content has changed
    /// by the time the embedding is ready, the UPDATE affects 0 rows and the
    /// task silently discards the result.
    fn spawn_deferred_embedding(
        &self,
        namespace: String,
        key: String,
        content: String,
        content_hash: String,
    ) {
        self.pending_embeds.fetch_add(1, Ordering::Relaxed);
        let embedder = self.embedder.clone();
        let conn = self.conn.clone();
        let pending = self.pending_embeds.clone();
        let embedding_version = self.embedding_version.clone();
        #[allow(clippy::cast_possible_wrap)]
        let cache_max = self.cache_max as i64;

        tokio::spawn(async move {
            // Phase 1: async embedding computation
            let embedding_result = embedder.embed_one(&content).await;
            let key_for_log = key.clone();

            match embedding_result {
                Ok(emb) => {
                    let bytes = vector::vec_to_bytes(&emb);
                    // Phase 2: blocking DB update
                    let updated = tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
                        let conn = conn.lock();
                        let now = Local::now().to_rfc3339();
                        // Cache the computed vector even if the row content has
                        // since changed; it is still valid for this content hash.
                        conn.execute(
                            "INSERT OR REPLACE INTO embedding_cache (user_id, content_hash, embedding, created_at, accessed_at, version)
                             VALUES (memory_user(), ?1, ?2, ?3, ?4, ?5)",
                            params![content_hash, bytes, now, now, embedding_version],
                        )?;
                        conn.execute(
                            "DELETE FROM embedding_cache WHERE user_id = memory_user() AND content_hash IN (
                                SELECT content_hash FROM embedding_cache WHERE user_id = memory_user()
                                ORDER BY accessed_at ASC
                                LIMIT MAX(0, (SELECT COUNT(*) FROM embedding_cache WHERE user_id = memory_user()) - ?1)
                            )",
                            params![cache_max],
                        )?;
                        let affected = conn.execute(
                            "UPDATE memories SET embedding = ?1, embedding_version = ?2 WHERE user_id = memory_user() AND namespace = ?3 AND key = ?4 AND embedding_content_hash = ?5",
                            params![bytes, embedding_version, namespace, key, content_hash],
                        )?;
                        Ok(affected)
                    })
                    .await;

                    match updated {
                        Ok(Ok(n)) if n > 0 => {
                            tracing::debug!("deferred embedding filled for key={key_for_log}");
                        }
                        Ok(Ok(_)) => {
                            // content_hash mismatch — content changed, silently discard
                            tracing::debug!(
                                "deferred embedding discarded for key={key_for_log} (content changed)"
                            );
                        }
                        Ok(Err(e)) => {
                            tracing::warn!(
                                "deferred embedding DB write failed for key={key_for_log}: {e}"
                            );
                        }
                        Err(e) => {
                            tracing::warn!(
                                "deferred embedding blocking task failed for key={key_for_log}: {e}"
                            );
                        }
                    }
                }
                Err(e) => {
                    // Embedding computation failed — leave NULL, backfill will retry later
                    tracing::warn!(
                        "deferred embedding computation failed for key={key_for_log}: {e}"
                    );
                }
            }

            pending.fetch_sub(1, Ordering::Relaxed);
        });
    }

    /// Read an embedding from the cache without triggering model inference.
    pub async fn get_cached_embedding(&self, text: &str) -> anyhow::Result<Option<Vec<f32>>> {
        if self.embedder.dimensions() == 0 {
            return Ok(None);
        }
        let hash = Self::content_hash(text);
        let now = Local::now().to_rfc3339();
        let expected_bytes = self.embedder.dimensions().saturating_mul(4);
        let version = self.embedding_version.clone();
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<Option<Vec<f32>>> {
            let conn = conn.lock();
            let mut stmt = conn.prepare(
                "SELECT embedding FROM embedding_cache WHERE user_id = memory_user() AND content_hash = ?1 AND version = ?2",
            )?;
            let blob: Option<Vec<u8>> = stmt.query_row(params![hash, version], |row| row.get(0)).ok();
            if let Some(bytes) = blob {
                if bytes.len() != expected_bytes {
                    conn.execute(
                        "DELETE FROM embedding_cache WHERE user_id = memory_user() AND content_hash = ?1",
                        params![hash],
                    )?;
                    return Ok(None);
                }
                conn.execute(
                    "UPDATE embedding_cache SET accessed_at = ?1 WHERE user_id = memory_user() AND content_hash = ?2",
                    params![now, hash],
                )?;
                return Ok(Some(vector::bytes_to_vec(&bytes)));
            }
            conn.execute(
                "DELETE FROM embedding_cache WHERE user_id = memory_user() AND content_hash = ?1 AND version != ?2",
                params![hash, version],
            )?;
            Ok(None)
        })
        .await?
    }

    /// Get embedding from cache, or compute + cache it
    pub async fn get_or_compute_embedding(&self, text: &str) -> anyhow::Result<Option<Vec<f32>>> {
        if self.embedder.dimensions() == 0 {
            return Ok(None); // Noop embedder
        }

        let hash = Self::content_hash(text);
        let now = Local::now().to_rfc3339();
        let version = self.embedding_version.clone();

        if let Some(cached) = self.get_cached_embedding(text).await? {
            return Ok(Some(cached));
        }

        // Compute embedding (async I/O)
        let embedding = self.embedder.embed_one(text).await?;
        let bytes = vector::vec_to_bytes(&embedding);

        // Store in cache + LRU eviction (offloaded to blocking thread)
        let conn = self.conn.clone();
        #[allow(clippy::cast_possible_wrap)]
        let cache_max = self.cache_max as i64;
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let conn = conn.lock();
            conn.execute(
                "INSERT OR REPLACE INTO embedding_cache (user_id, content_hash, embedding, created_at, accessed_at, version)
                 VALUES (memory_user(), ?1, ?2, ?3, ?4, ?5)",
                params![hash, bytes, now, now, version],
            )?;
            conn.execute(
                "DELETE FROM embedding_cache WHERE user_id = memory_user() AND content_hash IN (
                    SELECT content_hash FROM embedding_cache WHERE user_id = memory_user()
                    ORDER BY accessed_at ASC
                    LIMIT MAX(0, (SELECT COUNT(*) FROM embedding_cache WHERE user_id = memory_user()) - ?1)
                )",
                params![cache_max],
            )?;
            Ok(())
        })
        .await??;

        Ok(Some(embedding))
    }

    /// FTS5 BM25 keyword search
    pub fn fts5_search(
        conn: &Connection,
        query: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<(String, f32)>> {
        // Escape FTS5 special chars and build query
        let fts_query: String = query
            .split_whitespace()
            .map(|w| format!("\"{w}\""))
            .collect::<Vec<_>>()
            .join(" OR ");

        if fts_query.is_empty() {
            return Ok(Vec::new());
        }

        let sql = "SELECT m.id, bm25(memories_fts) as score
                   FROM memories_fts f
                   JOIN memories m ON m.rowid = f.rowid
                   WHERE m.user_id = memory_user() AND memories_fts MATCH ?1
                   ORDER BY score
                   LIMIT ?2";

        let mut stmt = conn.prepare(sql)?;
        #[allow(clippy::cast_possible_wrap)]
        let limit_i64 = limit as i64;

        let rows = stmt.query_map(params![fts_query, limit_i64], |row| {
            let id: String = row.get(0)?;
            let score: f64 = row.get(1)?;
            // BM25 returns negative scores (lower = better), negate for ranking
            #[allow(clippy::cast_possible_truncation)]
            Ok((id, (-score) as f32))
        })?;

        let mut results = Vec::new();
        for row in rows {
            results.push(row?);
        }
        Ok(results)
    }

    /// Vector similarity search: scan embeddings and compute cosine similarity.
    ///
    /// Optional `category` and `session_id` filters reduce full-table scans
    /// when the caller already knows the scope of relevant memories.
    pub fn vector_search(
        conn: &Connection,
        query_embedding: &[f32],
        limit: usize,
        category: Option<&str>,
        session_id: Option<&str>,
    ) -> anyhow::Result<Vec<(String, f32)>> {
        let expected_bytes =
            i64::try_from(query_embedding.len().saturating_mul(4)).unwrap_or(i64::MAX);
        let mut sql = "SELECT id, embedding FROM memories WHERE user_id = memory_user() AND embedding IS NOT NULL AND length(embedding) = ?1".to_string();
        let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(expected_bytes)];
        let mut idx = 2;

        if let Some(cat) = category {
            let _ = write!(sql, " AND category = ?{idx}");
            param_values.push(Box::new(cat.to_string()));
            idx += 1;
        }
        if let Some(sid) = session_id {
            let _ = write!(sql, " AND session_id = ?{idx}");
            param_values.push(Box::new(sid.to_string()));
        }

        let mut stmt = conn.prepare(&sql)?;
        let params_ref: Vec<&dyn rusqlite::types::ToSql> =
            param_values.iter().map(AsRef::as_ref).collect();
        let rows = stmt.query_map(params_ref.as_slice(), |row| {
            let id: String = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            Ok((id, blob))
        })?;

        let mut scored: Vec<(String, f32)> = Vec::new();
        for row in rows {
            let (id, blob) = row?;
            let emb = vector::bytes_to_vec(&blob);
            let sim = vector::cosine_similarity(query_embedding, &emb);
            if sim > 0.0 {
                scored.push((id, sim));
            }
        }

        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.truncate(limit);
        Ok(scored)
    }

    /// Safe reindex: rebuild FTS5 + embeddings with rollback on failure
    pub async fn reindex(&self) -> anyhow::Result<usize> {
        // Step 1: Rebuild FTS5
        {
            let conn = self.conn.clone();
            tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                let conn = conn.lock();
                conn.execute_batch("INSERT INTO memories_fts(memories_fts) VALUES('rebuild');")?;
                Ok(())
            })
            .await??;
        }

        // Step 2: Re-embed all memories that lack embeddings
        if self.embedder.dimensions() == 0 {
            return Ok(0);
        }
        let expected_bytes =
            i64::try_from(self.embedder.dimensions().saturating_mul(4)).unwrap_or(i64::MAX);
        let version = self.embedding_version.clone();

        let conn = self.conn.clone();
        let version_for_query = version.clone();
        let entries: Vec<(String, String)> = tokio::task::spawn_blocking(move || {
            let conn = conn.lock();
            let mut stmt = conn
                .prepare("SELECT id, content FROM memories WHERE user_id = memory_user() AND (embedding IS NULL OR length(embedding) != ?1 OR embedding_version IS NULL OR embedding_version != ?2)")?;
            let rows = stmt.query_map(params![expected_bytes, version_for_query], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            Ok::<_, anyhow::Error>(rows.filter_map(std::result::Result::ok).collect())
        })
        .await??;

        let mut count = 0;
        for (id, content) in &entries {
            if let Ok(Some(emb)) = self.get_or_compute_embedding(content).await {
                let bytes = vector::vec_to_bytes(&emb);
                let conn = self.conn.clone();
                let id = id.clone();
                let version = version.clone();
                let content_hash = Self::content_hash(content);
                tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                    let conn = conn.lock();
                    conn.execute(
                        "UPDATE memories SET embedding = ?1, embedding_version = ?2, embedding_content_hash = ?3 WHERE user_id = memory_user() AND id = ?4 AND (embedding IS NULL OR length(embedding) != ?5 OR embedding_version IS NULL OR embedding_version != ?2)",
                        params![bytes, version, content_hash, id, expected_bytes],
                    )?;
                    Ok(())
                })
                .await??;
                count += 1;
            }
        }

        Ok(count)
    }

    /// Remember that startup backfill is wanted, but wait until the first
    /// real semantic operation before touching missing embeddings (and thus
    /// before lazily loading the embedding model).
    pub(crate) fn arm_lazy_backfill(self: &Arc<Self>) {
        let _ = self.self_weak.set(Arc::downgrade(self));
        self.lazy_backfill.store(true, Ordering::Release);
    }

    fn maybe_start_lazy_backfill(&self) {
        if !self.lazy_backfill.swap(false, Ordering::AcqRel) {
            return;
        }
        if let Some(memory) = self.self_weak.get().and_then(std::sync::Weak::upgrade) {
            memory.start_backfill();
        }
    }

    pub(crate) fn start_backfill(self: &Arc<Self>) {
        if self
            .indexing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let memory = self.clone();
        tokio::spawn(async move {
            if let Err(error) = memory.backfill_embeddings(100).await {
                tracing::warn!(%error, "Memory index preparation failed");
                memory.index_failed.store(true, Ordering::Release);
            }
            memory.indexing.store(false, Ordering::Release);
        });
    }

    /// Backfill embeddings for memories that lack them.
    ///
    /// Processes `batch_size` memories at a time to avoid API rate limits
    /// and long blocking operations. Returns the total number of memories
    /// that were successfully embedded.
    pub async fn backfill_embeddings(&self, batch_size: usize) -> anyhow::Result<usize> {
        if self.embedder.dimensions() == 0 {
            return Ok(0);
        }
        let expected_bytes =
            i64::try_from(self.embedder.dimensions().saturating_mul(4)).unwrap_or(i64::MAX);
        let version = self.embedding_version.clone();

        let mut total_count = 0;

        loop {
            let conn = self.conn.clone();
            let version_for_query = version.clone();
            let entries: Vec<(String, String)> = tokio::task::spawn_blocking(move || {
                let conn = conn.lock();
                let mut stmt = conn
                    .prepare("SELECT id, content FROM memories WHERE user_id = memory_user() AND (embedding IS NULL OR length(embedding) != ?1 OR embedding_version IS NULL OR embedding_version != ?2) LIMIT ?3")?;
                let rows = stmt.query_map(params![expected_bytes, version_for_query, batch_size], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                Ok::<_, anyhow::Error>(rows.filter_map(std::result::Result::ok).collect())
            })
            .await??;

            if entries.is_empty() {
                break;
            }

            let batch_len = entries.len();
            let mut batch_count = 0;

            for (id, content) in &entries {
                if let Ok(Some(emb)) = self.get_or_compute_embedding(content).await {
                    let bytes = vector::vec_to_bytes(&emb);
                    let conn = self.conn.clone();
                    let id = id.clone();
                    let content = content.clone();
                    let version = version.clone();
                    let content_hash = Self::content_hash(&content);
                    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                        let conn = conn.lock();
                        conn.execute(
                            "UPDATE memories SET embedding = ?1, embedding_version = ?2, embedding_content_hash = ?3 WHERE user_id = memory_user() AND id = ?4 AND content = ?5 AND (embedding IS NULL OR length(embedding) != ?6 OR embedding_version IS NULL OR embedding_version != ?2)",
                            params![bytes, version, content_hash, id, content, expected_bytes],
                        )?;
                        Ok(())
                    })
                    .await??;
                    batch_count += 1;
                }
            }

            anyhow::ensure!(
                batch_count == batch_len,
                "Unable to embed all memories in batch"
            );
            total_count += batch_count;
            tracing::info!(
                "Backfill batch: embedded {batch_count}/{batch_len} memories (total: {total_count})"
            );

            // If we got fewer entries than batch_size, we've exhausted all NULL rows.
            if entries.len() < batch_size {
                break;
            }
        }

        Ok(total_count)
    }

    fn repair_state_label(&self) -> &'static str {
        match self.repair.state.load(Ordering::Acquire) {
            REPAIR_RUNNING => "running",
            REPAIR_COMPLETED => "completed",
            REPAIR_FAILED => "failed",
            REPAIR_IDLE => "idle",
            _ => "idle",
        }
    }

    fn repair_snapshot_with_state(&self, state: &str, pending: usize) -> EmbeddingRepairStatus {
        EmbeddingRepairStatus {
            state: state.to_string(),
            processed: self.repair.processed.load(Ordering::Acquire),
            total: self.repair.total.load(Ordering::Acquire),
            failed: self.repair.failed.load(Ordering::Acquire),
            pending,
            error: self.repair.error.lock().clone(),
        }
    }

    fn repair_snapshot(&self, pending: usize) -> EmbeddingRepairStatus {
        let state = self.repair_state_label();
        self.repair_snapshot_with_state(state, pending)
    }

    async fn pending_embedding_count(&self) -> usize {
        if self.embedder.dimensions() == 0 {
            return 0;
        }
        let conn = self.conn.clone();
        let version = self.embedding_version.clone();
        let expected_bytes =
            i64::try_from(self.embedder.dimensions().saturating_mul(4)).unwrap_or(i64::MAX);
        tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
            let conn = conn.lock();
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM memories WHERE user_id = memory_user() AND (
                    embedding IS NULL OR length(embedding) != ?1
                    OR embedding_version IS NULL OR embedding_version != ?2
                 )",
                params![expected_bytes, version],
                |row| row.get(0),
            )?;
            Ok(usize::try_from(count).unwrap_or(0))
        })
        .await
        .ok()
        .and_then(std::result::Result::ok)
        .unwrap_or(0)
    }

    /// Snapshot of the current embedding repair progress plus the number of
    /// rows that still require repair under the active embedding version.
    pub async fn embedding_repair_status_snapshot(&self) -> EmbeddingRepairStatus {
        if self.embedder.dimensions() == 0 {
            return EmbeddingRepairStatus::idle(0);
        }
        // Capture the lifecycle state before counting pending rows. The repair
        // worker persists row updates before publishing a terminal state with
        // Release ordering, so a snapshot that observes "completed" must take
        // its pending count afterwards; otherwise the worker can finish in
        // between and produce a torn "completed + pending > 0" view.
        let state = self.repair_state_label();
        let pending = self.pending_embedding_count().await;
        self.repair_snapshot_with_state(state, pending)
    }

    /// Start (or resume) repairing embeddings that are missing or do not
    /// match the active embedding version. Runs in the background and returns
    /// immediately; progress is exposed via `embedding_repair_status_snapshot`.
    pub async fn start_embedding_repair(&self) -> anyhow::Result<EmbeddingRepairStatus> {
        if self.embedder.dimensions() == 0 {
            anyhow::bail!("embedding provider is not configured");
        }
        if self.repair.state.load(Ordering::Acquire) == REPAIR_RUNNING {
            return Ok(self.embedding_repair_status_snapshot().await);
        }
        if self
            .indexing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            if self.repair.state.load(Ordering::Acquire) == REPAIR_RUNNING {
                return Ok(self.embedding_repair_status_snapshot().await);
            }
            anyhow::bail!("memory indexing is already in progress");
        }

        let expected_bytes =
            i64::try_from(self.embedder.dimensions().saturating_mul(4)).unwrap_or(i64::MAX);
        let version = self.embedding_version.clone();
        let conn = self.conn.clone();
        let version_for_query = version.clone();
        let entries_result =
            tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<(String, String)>> {
                let conn = conn.lock();
                let mut stmt = conn.prepare(
                    "SELECT id, content FROM memories WHERE user_id = memory_user() AND (
                    embedding IS NULL OR length(embedding) != ?1
                    OR embedding_version IS NULL OR embedding_version != ?2
                 )",
                )?;
                let rows = stmt.query_map(params![expected_bytes, version_for_query], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                Ok(rows.filter_map(std::result::Result::ok).collect())
            })
            .await;
        let entries = match entries_result {
            Ok(Ok(entries)) => entries,
            Ok(Err(error)) => {
                self.indexing.store(false, Ordering::Release);
                return Err(error);
            }
            Err(error) => {
                self.indexing.store(false, Ordering::Release);
                anyhow::bail!("embedding repair query task failed: {error}");
            }
        };

        let total = entries.len();
        *self.repair.error.lock() = None;
        self.repair.total.store(total, Ordering::Release);
        self.repair.processed.store(0, Ordering::Release);
        self.repair.failed.store(0, Ordering::Release);
        if entries.is_empty() {
            self.repair.state.store(REPAIR_COMPLETED, Ordering::Release);
            self.indexing.store(false, Ordering::Release);
            return Ok(self.repair_snapshot(0));
        }
        self.repair.state.store(REPAIR_RUNNING, Ordering::Release);

        let embedder = self.embedder.clone();
        let repair = self.repair.clone();
        let indexing = self.indexing.clone();
        let memory_conn = self.conn.clone();
        tokio::spawn(async move {
            let mut failure = None;
            for (id, content) in entries {
                let content_hash = SqliteMemory::content_hash(&content);
                let result = match embedder.embed_one(&content).await {
                    Ok(emb) => {
                        let bytes = vector::vec_to_bytes(&emb);
                        let conn = memory_conn.clone();
                        let version = version.clone();
                        let id = id.clone();
                        let content = content.clone();
                        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                            let conn = conn.lock();
                            conn.execute(
                                "UPDATE memories SET embedding = ?1, embedding_version = ?2, embedding_content_hash = ?3
                                 WHERE user_id = memory_user() AND id = ?4 AND content = ?5",
                                params![bytes, version, content_hash, id, content],
                            )?;
                            Ok(())
                        })
                        .await
                        .map_err(|error| anyhow::anyhow!("embedding repair write task failed: {error}"))
                        .and_then(|result| result)
                    }
                    Err(error) => Err(error),
                };
                match result {
                    Ok(()) => {
                        repair.processed.fetch_add(1, Ordering::Release);
                    }
                    Err(error) => {
                        repair.failed.fetch_add(1, Ordering::Release);
                        failure = Some(error.to_string());
                        break;
                    }
                }
            }
            if let Some(error) = failure {
                *repair.error.lock() = Some(error);
                repair.state.store(REPAIR_FAILED, Ordering::Release);
            } else {
                repair.state.store(REPAIR_COMPLETED, Ordering::Release);
            }
            indexing.store(false, Ordering::Release);
        });

        Ok(self.repair_snapshot(total))
    }

    /// Shared write path for every store variant.
    ///
    /// `keywords` is `None` to keep the keywords already stored under the key,
    /// or `Some` to replace them.
    #[allow(clippy::too_many_arguments)]
    async fn store_internal(
        &self,
        key: &str,
        content: &str,
        category: MemoryCategory,
        session_id: Option<&str>,
        namespace: Option<&str>,
        importance: Option<f64>,
        keywords: Option<&[String]>,
        event_date: Option<&str>,
    ) -> anyhow::Result<()> {
        let embedder_enabled = self.embedder.dimensions() > 0;
        let (cached_embedding, defer) = if embedder_enabled && self.defer_embedding {
            let cached = self.get_cached_embedding(content).await?;
            let defer = cached.is_none();
            (cached, defer)
        } else {
            (self.get_or_compute_embedding(content).await?, false)
        };
        let embedding_version = cached_embedding
            .as_ref()
            .map(|_| self.embedding_version.clone());
        let embedding_bytes = cached_embedding.map(|emb| vector::vec_to_bytes(&emb));

        let conn = self.conn.clone();
        let key = key.to_string();
        let content = content.to_string();
        let sid = session_id.map(String::from);
        let ns = namespace.unwrap_or("default").to_string();
        let imp = importance.unwrap_or(0.5);
        let content_hash = Self::content_hash(&content);
        let keywords_json = keywords.map(serde_json::to_string).transpose()?;
        let replace_keywords = keywords.is_some();
        let event_date = event_date
            .map(super::temporal::normalize_event_date)
            .unwrap_or(None);
        let deferred = (
            ns.clone(),
            key.clone(),
            content.clone(),
            content_hash.clone(),
        );

        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let conn = conn.lock();
            let now = Local::now().to_rfc3339();
            let cat = Self::category_to_str(&category);
            let id = Uuid::new_v4().to_string();

            conn.execute(
                "INSERT INTO memories (user_id, id, key, content, category, embedding, created_at, updated_at, session_id, namespace, importance, embedding_content_hash, keywords, event_date, embedding_version)
                 VALUES (memory_user(), ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, COALESCE(?12, '[]'), ?13, ?14)
                 ON CONFLICT(user_id, namespace, key) DO UPDATE SET
                    content = excluded.content,
                    category = excluded.category,
                    embedding = excluded.embedding,
                    embedding_version = excluded.embedding_version,
                    updated_at = excluded.updated_at,
                    session_id = excluded.session_id,
                    namespace = excluded.namespace,
                    importance = excluded.importance,
                    embedding_content_hash = excluded.embedding_content_hash,
                    keywords = CASE WHEN ?15 THEN excluded.keywords ELSE memories.keywords END,
                    event_date = COALESCE(excluded.event_date, memories.event_date)",
                params![
                    id,
                    key,
                    content,
                    cat,
                    embedding_bytes,
                    now,
                    now,
                    sid,
                    ns,
                    imp,
                    content_hash,
                    keywords_json,
                    event_date,
                    embedding_version,
                    replace_keywords
                ],
            )?;
            Ok(())
        })
        .await??;

        if defer {
            let (ns, key, content, content_hash) = deferred;
            self.spawn_deferred_embedding(ns, key, content, content_hash);
        }
        Ok(())
    }
}

impl SqliteMemory {
    /// Scoped recall with an optional reference date (`YYYY-MM-DD`) used to
    /// resolve relative time expressions in the query.
    async fn recall_scoped_at_impl(
        &self,
        query: MemoryQuery<'_>,
        reference_date: Option<&str>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        if query.limit == 0 {
            return Ok(Vec::new());
        }

        let query_is_empty = query.query.trim().is_empty();
        let mut effective_mode = query.search_mode.unwrap_or(self.search_mode);
        if !query_is_empty && effective_mode != SearchMode::Bm25 {
            self.maybe_start_lazy_backfill();
        }
        if effective_mode == SearchMode::Hybrid && self.indexing.load(Ordering::Acquire) {
            effective_mode = SearchMode::Bm25;
        }
        let query_embedding = if query_is_empty || effective_mode == SearchMode::Bm25 {
            None
        } else {
            self.get_or_compute_embedding(query.query).await?
        };

        let conn = self.conn.clone();
        let query_text = query.query.to_string();
        let namespace = query.scope.namespace.to_string();
        let category = query.category.map(Self::category_to_str);
        let session_id = query.scope.session_id.map(String::from);
        let since = query.since.map(String::from);
        let until = query.until.map(String::from);
        let exclude_ids = serde_json::to_string(query.exclude_ids)?;
        let exclude_keys = serde_json::to_string(query.exclude_keys)?;
        let minimum = query.min_relevance_score;
        let limit = query.limit;
        let merge_strategy = self.merge_strategy.clone();
        let reference_date = reference_date.map(str::to_string);
        let legacy_retrieval = self.legacy_retrieval;
        let (entity_boost_weight, temporal_boost_weight, recency_boost_weight) = if legacy_retrieval
        {
            (0.0, 0.0, 0.0)
        } else {
            (
                self.entity_boost_weight,
                self.temporal_boost_weight,
                self.recency_boost_weight,
            )
        };

        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<MemoryEntry>> {
            let conn = conn.lock();
            #[allow(clippy::cast_possible_wrap)]
            let candidate_limit = limit.saturating_mul(2) as i64;

            let map_entry = |row: &rusqlite::Row<'_>| -> rusqlite::Result<MemoryEntry> {
                Ok(MemoryEntry {
                    id: row.get(0)?,
                    key: row.get(1)?,
                    content: row.get(2)?,
                    category: Self::str_to_category(&row.get::<_, String>(3)?),
                    timestamp: row.get(4)?,
                    session_id: row.get(5)?,
                    score: None,
                    namespace: row.get(6)?,
                    importance: row.get(7)?,
                    superseded_by: row.get(8)?,
                    embedding: None,
                    keywords: Self::parse_keywords(row.get(9)?),
                })
            };

            if query_text.trim().is_empty() {
                if minimum.is_some() {
                    return Ok(Vec::new());
                }
                let mut stmt = conn.prepare(
                    "SELECT id, key, content, category, created_at, session_id, namespace,
                            importance, superseded_by, keywords
                     FROM memories
                     WHERE user_id = memory_user() AND superseded_by IS NULL
                       AND namespace = ?1
                       AND (?2 IS NULL OR category = ?2)
                       AND (?3 IS NULL OR session_id = ?3)
                       AND (?4 IS NULL OR created_at >= ?4)
                       AND (?5 IS NULL OR created_at <= ?5)
                       AND NOT EXISTS (SELECT 1 FROM json_each(?6) WHERE value = memories.id)
                       AND NOT EXISTS (SELECT 1 FROM json_each(?7) WHERE value = memories.key)
                     ORDER BY updated_at DESC, key ASC
                     LIMIT ?8",
                )?;
                let rows = stmt.query_map(
                    params![
                        namespace,
                        category,
                        session_id,
                        since,
                        until,
                        exclude_ids,
                        exclude_keys,
                        candidate_limit
                    ],
                    map_entry,
                )?;
                return rows
                    .take(limit)
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(Into::into);
            }

            let lexical_query = if legacy_retrieval {
                super::relevance::LexicalQuery::new_legacy(&query_text)
            } else {
                super::relevance::LexicalQuery::new(&query_text)
            };
            let mut lexical_scores = std::collections::HashMap::new();
            let mut candidate_masks: std::collections::HashMap<String, Vec<usize>> =
                std::collections::HashMap::new();
            // Per id: (term coverage, best BM25). Weighted coverage ranks
            // candidates; BM25 breaks ties.
            let mut keyword_candidates: std::collections::HashMap<String, (f32, f32)> =
                std::collections::HashMap::new();
            if effective_mode != SearchMode::Embedding {
                // With a relevance floor the SQL ordering (bm25 / updated_at)
                // does not match the coverage score used for gating, so the cap
                // must be looser than the candidate pool. It still has to be
                // bounded: the CJK pass is a LIKE '%term%' scan no index can
                // serve, so an unbounded LIMIT reads every matching row in the
                // table on every recall. 8x the pool leaves room for coverage
                // scoring to reorder without letting a common term drag the
                // whole table into memory. Trade-off: CJK matches are capped by
                // recency, so a very old matching row can be missed. An early
                // break is not an option -- SQL order is not coverage order, so
                // it would truncate before the reordering done below.
                let row_limit = if minimum.is_some() {
                    candidate_limit.saturating_mul(8)
                } else {
                    candidate_limit
                };
                let mut consider = |id: String, bm25: f32, score: f64, mask: Vec<usize>| {
                    lexical_scores.insert(id.clone(), score);
                    let keep = !legacy_retrieval
                        || minimum.is_none_or(|minimum| score > 0.0 && score >= minimum);
                    if keep {
                        #[allow(clippy::cast_possible_truncation)]
                        let coverage = score as f32;
                        candidate_masks.insert(id.clone(), mask);
                        let best = keyword_candidates.entry(id).or_insert((coverage, bm25));
                        best.0 = best.0.max(coverage);
                        best.1 = best.1.max(bm25);
                    }
                };

                // Latin terms go through the FTS index.
                let fts_terms = lexical_query
                    .terms()
                    .iter()
                    .map(String::as_str)
                    .filter(|term| !super::relevance::has_cjk(term))
                    .collect::<Vec<_>>();
                if !fts_terms.is_empty() {
                    let fts_query = fts_terms
                        .iter()
                        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
                        .collect::<Vec<_>>()
                        .join(" OR ");
                    let mut stmt = conn.prepare(
                        "SELECT m.id, bm25(memories_fts) AS score, m.key, m.content, m.keywords
                         FROM memories_fts f
                         JOIN memories m ON m.rowid = f.rowid
                         WHERE m.user_id = memory_user() AND memories_fts MATCH ?1
                           AND m.superseded_by IS NULL
                           AND m.namespace = ?2
                           AND (?3 IS NULL OR m.category = ?3)
                           AND (?4 IS NULL OR m.session_id = ?4)
                           AND (?5 IS NULL OR m.created_at >= ?5)
                           AND (?6 IS NULL OR m.created_at <= ?6)
                           AND NOT EXISTS (SELECT 1 FROM json_each(?7) WHERE value = m.id)
                           AND NOT EXISTS (SELECT 1 FROM json_each(?8) WHERE value = m.key)
                         ORDER BY score, m.updated_at DESC, m.key ASC
                         LIMIT ?9",
                    )?;
                    let rows = stmt.query_map(
                        params![
                            fts_query,
                            namespace,
                            category,
                            session_id,
                            since,
                            until,
                            exclude_ids,
                            exclude_keys,
                            row_limit
                        ],
                        |row| {
                            let score: f64 = row.get(1)?;
                            #[allow(clippy::cast_possible_truncation)]
                            Ok((
                                row.get::<_, String>(0)?,
                                (-score) as f32,
                                row.get::<_, String>(2)?,
                                row.get::<_, String>(3)?,
                                Self::parse_keywords(row.get(4)?),
                            ))
                        },
                    )?;
                    for row in rows {
                        let (id, bm25, key, content, keywords) = row?;
                        let mask = lexical_query.matched_indices(&key, &content, &keywords);
                        #[allow(clippy::cast_precision_loss)]
                        let score = mask.len() as f64 / lexical_query.terms().len().max(1) as f64;
                        consider(id, bm25, score, mask);
                    }
                }

                // FTS5's unicode61 tokenizer keeps a whole Chinese run as one
                // token, so segmented Chinese terms would never match it. Find
                // them as substrings of the key, content, and keywords instead.
                let cjk_terms = lexical_query
                    .terms()
                    .iter()
                    .map(String::as_str)
                    .filter(|term| super::relevance::has_cjk(term))
                    .collect::<Vec<_>>();
                if !cjk_terms.is_empty() {
                    let mut sql = String::from(
                        "SELECT id, key, content, keywords FROM memories
                         WHERE user_id = memory_user() AND superseded_by IS NULL AND (",
                    );
                    let mut values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
                    for (index, term) in cjk_terms.iter().enumerate() {
                        if index > 0 {
                            sql.push_str(" OR ");
                        }
                        let idx = values.len() + 1;
                        let _ = write!(
                            sql,
                            "content LIKE ?{idx} ESCAPE '\\' OR key LIKE ?{idx} ESCAPE '\\' OR keywords LIKE ?{idx} ESCAPE '\\'"
                        );
                        values.push(Box::new(format!("%{}%", escape_like(term))));
                    }
                    let mut idx = values.len() + 1;
                    let _ = write!(sql, ") AND namespace = ?{idx}");
                    values.push(Box::new(namespace.clone()));
                    idx += 1;
                    let _ = write!(sql, " AND (?{idx} IS NULL OR category = ?{idx})");
                    values.push(Box::new(category.clone()));
                    idx += 1;
                    let _ = write!(sql, " AND (?{idx} IS NULL OR session_id = ?{idx})");
                    values.push(Box::new(session_id.clone()));
                    idx += 1;
                    let _ = write!(sql, " AND (?{idx} IS NULL OR created_at >= ?{idx})");
                    values.push(Box::new(since.clone()));
                    idx += 1;
                    let _ = write!(sql, " AND (?{idx} IS NULL OR created_at <= ?{idx})");
                    values.push(Box::new(until.clone()));
                    idx += 1;
                    let _ = write!(
                        sql,
                        " AND NOT EXISTS (SELECT 1 FROM json_each(?{idx}) WHERE value = memories.id)"
                    );
                    values.push(Box::new(exclude_ids.clone()));
                    idx += 1;
                    let _ = write!(
                        sql,
                        " AND NOT EXISTS (SELECT 1 FROM json_each(?{idx}) WHERE value = memories.key)"
                    );
                    values.push(Box::new(exclude_keys.clone()));
                    idx += 1;
                    let _ = write!(sql, " ORDER BY updated_at DESC, key ASC LIMIT ?{idx}");
                    values.push(Box::new(row_limit));

                    let mut stmt = conn.prepare(&sql)?;
                    let params_ref: Vec<&dyn rusqlite::types::ToSql> =
                        values.iter().map(AsRef::as_ref).collect();
                    let rows = stmt.query_map(params_ref.as_slice(), |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            Self::parse_keywords(row.get(3)?),
                        ))
                    })?;
                    for row in rows {
                        let (id, key, content, keywords) = row?;
                        let mask = lexical_query.matched_indices(&key, &content, &keywords);
                        #[allow(clippy::cast_precision_loss)]
                        let score = mask.len() as f64 / lexical_query.terms().len().max(1) as f64;
                        // A substring hit has no BM25; coverage ranks it alone.
                        consider(id, 0.0, score, mask);
                    }
                }
            }
            // Weight matched terms by inverse document frequency across the
            // candidate pool: a rare matching term carries more evidence than
            // a generic one. Raw coverage stays in lexical_scores for gating.
            let term_count = lexical_query.terms().len().max(1);
            let mut document_frequency = vec![0usize; term_count];
            for mask in candidate_masks.values() {
                for &index in mask {
                    document_frequency[index] += 1;
                }
            }
            let pool = keyword_candidates.len() as f64;
            let idf: Vec<f64> = document_frequency
                .iter()
                .map(|&count| ((pool + 1.0) / (count as f64 + 1.0)).ln() + 1.0)
                .collect();
            let total_idf = idf.iter().sum::<f64>().max(f64::EPSILON);
            let max_bm25 = keyword_candidates
                .values()
                .map(|(_, bm25)| *bm25)
                .fold(0.0_f32, f32::max);
            let mut ranked: Vec<(String, f32, f32)> = keyword_candidates
                .into_iter()
                .map(|(id, (coverage, bm25))| {
                    let weighted = candidate_masks
                        .get(&id)
                        .map(|mask| mask.iter().map(|&index| idf[index]).sum::<f64>() / total_idf)
                        .unwrap_or(f64::from(coverage));
                    let normalized_bm25 = if max_bm25 > f32::EPSILON {
                        f64::from(bm25 / max_bm25)
                    } else {
                        0.0
                    };
                    let score = if legacy_retrieval {
                        f64::from(coverage)
                    } else {
                        0.7 * weighted + 0.3 * normalized_bm25
                    };
                    #[allow(clippy::cast_possible_truncation)]
                    (id, score as f32, bm25)
                })
                .collect();
            ranked.sort_by(|left, right| {
                right
                    .1
                    .partial_cmp(&left.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        right
                            .2
                            .partial_cmp(&left.2)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| left.0.cmp(&right.0))
            });
            ranked.truncate(limit.saturating_mul(2));
            let keyword_results: Vec<(String, f32)> = ranked
                .into_iter()
                .map(|(id, coverage, _)| (id, coverage))
                .collect();

            let vector_results = if effective_mode == SearchMode::Bm25 {
                Vec::new()
            } else if let Some(ref query_embedding) = query_embedding {
                let expected_bytes =
                    i64::try_from(query_embedding.len().saturating_mul(4)).unwrap_or(i64::MAX);
                let mut stmt = conn.prepare(
                    "SELECT id, embedding
                     FROM memories
                     WHERE user_id = memory_user() AND embedding IS NOT NULL
                       AND length(embedding) = ?8
                       AND superseded_by IS NULL
                       AND namespace = ?1
                       AND (?2 IS NULL OR category = ?2)
                       AND (?3 IS NULL OR session_id = ?3)
                       AND (?4 IS NULL OR created_at >= ?4)
                       AND (?5 IS NULL OR created_at <= ?5)
                       AND NOT EXISTS (SELECT 1 FROM json_each(?6) WHERE value = memories.id)
                       AND NOT EXISTS (SELECT 1 FROM json_each(?7) WHERE value = memories.key)",
                )?;
                let rows = stmt.query_map(
                    params![
                        namespace,
                        category,
                        session_id,
                        since,
                        until,
                        exclude_ids,
                        exclude_keys,
                        expected_bytes
                    ],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
                )?;
                let mut scored = rows
                    .collect::<rusqlite::Result<Vec<_>>>()?
                    .into_iter()
                    .filter_map(|(id, bytes)| {
                        let score = vector::cosine_similarity(
                            query_embedding,
                            &vector::bytes_to_vec(&bytes),
                        );
                        (score > 0.0).then_some((id, score))
                    })
                    .collect::<Vec<_>>();
                scored.sort_by(|left, right| {
                    right
                        .1
                        .partial_cmp(&left.1)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| left.0.cmp(&right.0))
                });
                scored.truncate(limit.saturating_mul(2));
                scored
            } else {
                Vec::new()
            };

            // Entity-match candidates: a query naming a proper entity can
            // surface a memory that neither lexical coverage nor vector
            // similarity caught. Latin entities match whole words; CJK ones
            // match substrings just like the Chinese lexical path.
            let query_entities = if entity_boost_weight > 0.0
                && effective_mode != SearchMode::Embedding
            {
                super::entities::extract_entities(&query_text)
            } else {
                Vec::new()
            };
            let mut entity_scores: std::collections::HashMap<String, f32> =
                std::collections::HashMap::new();
            if !query_entities.is_empty() {
                for entity in query_entities.iter().take(8) {
                    let pattern = super::entities::like_pattern(entity);
                    let mut stmt = conn.prepare(
                        "SELECT id, key, content, keywords
                         FROM memories
                         WHERE user_id = memory_user() AND superseded_by IS NULL
                           AND (lower(content) LIKE ?1 ESCAPE '\\' OR lower(keywords) LIKE ?1 ESCAPE '\\' OR lower(key) LIKE ?1 ESCAPE '\\')
                           AND namespace = ?2
                           AND (?3 IS NULL OR category = ?3)
                           AND (?4 IS NULL OR session_id = ?4)
                           AND (?5 IS NULL OR created_at >= ?5)
                           AND (?6 IS NULL OR created_at <= ?6)
                           AND NOT EXISTS (SELECT 1 FROM json_each(?7) WHERE value = memories.id)
                           AND NOT EXISTS (SELECT 1 FROM json_each(?8) WHERE value = memories.key)
                         ORDER BY updated_at DESC, key ASC
                         LIMIT ?9",
                    )?;
                    let rows = stmt.query_map(
                        params![
                            pattern,
                            namespace,
                            category,
                            session_id,
                            since,
                            until,
                            exclude_ids,
                            exclude_keys,
                            candidate_limit
                        ],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                Self::parse_keywords(row.get(3)?),
                            ))
                        },
                    )?;
                    for row in rows {
                        let (id, key, content, keywords) = row?;
                        if super::entities::entity_match_score(
                            std::slice::from_ref(entity),
                            &key,
                            &content,
                            &keywords,
                        ) > 0.0
                        {
                            *entity_scores.entry(id).or_insert(0.0) += 1.0;
                        }
                    }
                }
                let total = query_entities.len() as f32;
                for score in entity_scores.values_mut() {
                    *score = (*score / total).min(1.0);
                }
            }

            let query_range = super::temporal::query_date_range(
                &query_text,
                super::temporal::reference_date(reference_date.as_deref()),
            );
            let query_span_days = query_range
                .map(|(start, end)| (end - start).num_days() + 1)
                .unwrap_or(0);
            let temporal_evidence = if query_span_days <= 31 {
                0.65
            } else if query_span_days <= 92 {
                0.5
            } else {
                0.3
            };
            let now_date = super::temporal::reference_date(reference_date.as_deref());

            // Time expressions also act as a candidate path: a narrow range
            // can surface dated memories with no lexical overlap at all.
            let mut temporal_candidates: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            if temporal_boost_weight > 0.0
                && let Some((start, end)) = query_range
            {
                let start_s = start.format("%Y-%m-%d").to_string();
                let end_s = end.format("%Y-%m-%d").to_string();
                let temporal_limit = candidate_limit.max(200);
                let mut stmt = conn.prepare(
                    "SELECT id FROM memories
                     WHERE user_id = memory_user() AND superseded_by IS NULL
                       AND (
                         (event_date IS NOT NULL AND event_date >= ?1 AND event_date <= ?2)
                         OR (event_date IS NULL AND substr(created_at, 1, 10) >= ?1 AND substr(created_at, 1, 10) <= ?2)
                       )
                       AND namespace = ?3
                       AND (?4 IS NULL OR category = ?4)
                       AND (?5 IS NULL OR session_id = ?5)
                       AND (?6 IS NULL OR created_at >= ?6)
                       AND (?7 IS NULL OR created_at <= ?7)
                       AND NOT EXISTS (SELECT 1 FROM json_each(?8) WHERE value = memories.id)
                       AND NOT EXISTS (SELECT 1 FROM json_each(?9) WHERE value = memories.key)
                     ORDER BY importance DESC, updated_at DESC, key ASC
                     LIMIT ?10",
                )?;
                let rows = stmt.query_map(
                    params![
                        start_s,
                        end_s,
                        namespace,
                        category,
                        session_id,
                        since,
                        until,
                        exclude_ids,
                        exclude_keys,
                        temporal_limit
                    ],
                    |row| row.get::<_, String>(0),
                )?;
                for row in rows {
                    temporal_candidates.insert(row?);
                }
            }

            // Fuse candidates first. Ranking scores (especially RRF) are not
            // relevance scores, and filtering must precede the final result limit.
            let merge_limit = vector_results.len() + keyword_results.len();
            let mut merged = if vector_results.is_empty() {
                keyword_results
                    .into_iter()
                    .map(|(id, score)| vector::ScoredResult {
                        id,
                        vector_score: None,
                        keyword_score: Some(score),
                        final_score: score,
                    })
                    .collect::<Vec<_>>()
            } else if keyword_results.is_empty() {
                vector_results
                    .into_iter()
                    .map(|(id, score)| vector::ScoredResult {
                        id,
                        vector_score: Some(score),
                        keyword_score: None,
                        final_score: score,
                    })
                    .collect::<Vec<_>>()
            } else {
                match merge_strategy {
                    MergeStrategy::Rrf { k } => {
                        vector::rrf_merge(&vector_results, &keyword_results, k, merge_limit)
                    }
                    MergeStrategy::Weighted {
                        vector_weight,
                        keyword_weight,
                    } => vector::hybrid_merge(
                        &vector_results,
                        &keyword_results,
                        vector_weight,
                        keyword_weight,
                        merge_limit,
                    ),
                }
            };
            for id in entity_scores.keys() {
                if !merged.iter().any(|entry| &entry.id == id) {
                    merged.push(vector::ScoredResult {
                        id: id.clone(),
                        vector_score: None,
                        keyword_score: None,
                        final_score: 0.0,
                    });
                }
            }
            for id in &temporal_candidates {
                if !merged.iter().any(|entry| &entry.id == id) {
                    merged.push(vector::ScoredResult {
                        id: id.clone(),
                        vector_score: None,
                        keyword_score: None,
                        final_score: 0.0,
                    });
                }
            }
            let relevance = |entry: &vector::ScoredResult| -> f64 {
                // Entity matches only boost ordering; relevance evidence stays
                // lexical, semantic, or a matched narrow time range so a
                // common name cannot bypass the configured relevance floor.
                let base = f64::from(entry.vector_score.unwrap_or_default())
                    .max(lexical_scores.get(&entry.id).copied().unwrap_or_default());
                if temporal_candidates.contains(&entry.id) {
                    base.max(temporal_evidence)
                } else {
                    base
                }
            };
            if let Some(minimum) = minimum {
                merged.retain(|entry| relevance(entry) > 0.0 && relevance(entry) >= minimum);
            }

            let mut results = Vec::with_capacity(limit);
            if !merged.is_empty() {
                let placeholders = (1..=merged.len())
                    .map(|index| format!("?{index}"))
                    .collect::<Vec<_>>()
                    .join(",");
                let sql = format!(
                    "SELECT id, key, content, category, created_at, session_id, namespace,
                            importance, superseded_by, keywords, event_date
                     FROM memories WHERE user_id = memory_user() AND id IN ({placeholders})"
                );
                let mut stmt = conn.prepare(&sql)?;
                let values = merged
                    .iter()
                    .map(|entry| entry.id.clone())
                    .collect::<Vec<_>>();
                let params = values
                    .iter()
                    .map(|value| value as &dyn rusqlite::types::ToSql)
                    .collect::<Vec<_>>();
                let entries = stmt
                    .query_map(params.as_slice(), |row| {
                        let entry = map_entry(row)?;
                        let event_date: Option<String> = row.get(10)?;
                        let id = entry.id.clone();
                        Ok((id, (entry, event_date)))
                    })?
                    .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;

                let is_rrf = matches!(merge_strategy, MergeStrategy::Rrf { .. });
                let max_fusion = merged
                    .iter()
                    .map(|entry| entry.final_score)
                    .fold(0.0_f32, f32::max);
                let mut ranked: Vec<(f64, f32, String, MemoryEntry, f64)> =
                    Vec::with_capacity(merged.len());
                for scored in merged {
                    let Some((entry, event_date)) = entries.get(&scored.id) else {
                        continue;
                    };
                    let fusion = if is_rrf {
                        if max_fusion > f32::EPSILON {
                            f64::from(scored.final_score / max_fusion)
                        } else {
                            0.0
                        }
                    } else {
                        f64::from(scored.final_score)
                    };
                    let entity =
                        f64::from(entity_scores.get(&scored.id).copied().unwrap_or_default());
                    let temporal_match = query_range
                        .and_then(|(start, end)| {
                            super::temporal::memory_date(
                                event_date.as_deref(),
                                &entry.timestamp,
                                &entry.content,
                            )
                            .filter(|date| *date >= start && *date <= end)
                            .map(|_| 1.0)
                        })
                        .unwrap_or(0.0);
                    let recency = super::temporal::recency_score(
                        event_date.as_deref().unwrap_or(entry.timestamp.as_str()),
                        now_date,
                    );
                    let temporal_conf = if temporal_match > 0.0 && temporal_boost_weight > 0.0 {
                        temporal_evidence
                    } else {
                        0.0
                    };
                    let base = fusion.max(temporal_conf);
                    let rank = base
                        + f64::from(entity_boost_weight) * entity
                        + f64::from(temporal_boost_weight) * temporal_match
                        + f64::from(recency_boost_weight) * recency;
                    let rel = relevance(&scored).max(temporal_conf);
                    ranked.push((rank, scored.final_score, scored.id, entry.clone(), rel));
                }
                ranked.sort_by(|left, right| {
                    right
                        .0
                        .partial_cmp(&left.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| {
                            right
                                .1
                                .partial_cmp(&left.1)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| left.2.cmp(&right.2))
                });
                ranked.truncate(limit);
                results = Vec::with_capacity(ranked.len());
                for (_, _, _, mut entry, rel) in ranked {
                    entry.score = Some(rel);
                    results.push(entry);
                }
            }

            if results.is_empty() && effective_mode != SearchMode::Embedding {
                let literal = query_text
                    .trim()
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                let pattern = format!("%{literal}%");
                let mut stmt = conn.prepare(
                    "SELECT id, key, content, category, created_at, session_id, namespace,
                            importance, superseded_by, keywords
                     FROM memories
                     WHERE user_id = memory_user() AND superseded_by IS NULL
                       AND (content LIKE ?1 ESCAPE '\\' OR key LIKE ?1 ESCAPE '\\' OR keywords LIKE ?1 ESCAPE '\\')
                       AND namespace = ?2
                       AND (?3 IS NULL OR category = ?3)
                       AND (?4 IS NULL OR session_id = ?4)
                       AND (?5 IS NULL OR created_at >= ?5)
                       AND (?6 IS NULL OR created_at <= ?6)
                       AND NOT EXISTS (SELECT 1 FROM json_each(?7) WHERE value = memories.id)
                       AND NOT EXISTS (SELECT 1 FROM json_each(?8) WHERE value = memories.key)
                     ORDER BY updated_at DESC, key ASC
                     LIMIT ?9",
                )?;
                let rows = stmt.query_map(
                    params![
                        pattern,
                        namespace,
                        category,
                        session_id,
                        since,
                        until,
                        exclude_ids,
                        exclude_keys,
                        candidate_limit
                    ],
                    map_entry,
                )?;
                results = rows
                    .collect::<rusqlite::Result<Vec<_>>>()?
                    .into_iter()
                    .filter_map(|mut entry| {
                        let score = lexical_query.score(&entry.key, &entry.content, &entry.keywords);
                        entry.score = Some(score);
                        minimum
                            .is_none_or(|minimum| score > 0.0 && score >= minimum)
                            .then_some(entry)
                    })
                    .take(limit)
                    .collect();
            }

            Ok(results)
        })
        .await?
    }
}

#[async_trait]
impl Memory for SqliteMemory {
    fn semantic_search_status(&self) -> &'static str {
        if self.dimensions() == 0 || self.search_mode == SearchMode::Bm25 {
            "keyword"
        } else if self.indexing.load(Ordering::Acquire) {
            "indexing"
        } else if self.index_failed.load(Ordering::Acquire) {
            "failed"
        } else {
            "ready"
        }
    }

    async fn embedding_repair_status(&self) -> EmbeddingRepairStatus {
        self.embedding_repair_status_snapshot().await
    }

    async fn repair_embeddings(&self) -> anyhow::Result<EmbeddingRepairStatus> {
        self.start_embedding_repair().await
    }

    fn name(&self) -> &str {
        "sqlite"
    }

    async fn store(
        &self,
        key: &str,
        content: &str,
        category: MemoryCategory,
        session_id: Option<&str>,
    ) -> anyhow::Result<()> {
        self.store_with_metadata(
            key,
            content,
            category,
            session_id,
            Some("default"),
            Some(0.5),
        )
        .await
    }

    async fn organize(&self) -> anyhow::Result<super::traits::MaintenanceStats> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || super::maintenance::organize(&conn)).await?
    }

    async fn top_core_memories(&self, limit: usize) -> anyhow::Result<Vec<MemoryEntry>> {
        self.top_core_memories_scoped("default", limit).await
    }

    async fn top_core_memories_scoped(
        &self,
        namespace: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        let conn = self.conn.clone();
        let namespace = namespace.to_string();

        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<MemoryEntry>> {
            let conn = conn.lock();
            let mut stmt = conn.prepare(
                "SELECT id, key, content, category, created_at, session_id, namespace,
                        importance, superseded_by, keywords
                 FROM memories
                 WHERE user_id = memory_user() AND namespace = ?1 AND category = 'core' AND superseded_by IS NULL
                 ORDER BY importance DESC, updated_at DESC, key ASC
                 LIMIT ?2",
            )?;
            #[allow(clippy::cast_possible_wrap)]
            let rows = stmt.query_map(params![namespace, limit as i64], |row| {
                Ok(MemoryEntry {
                    id: row.get(0)?,
                    key: row.get(1)?,
                    content: row.get(2)?,
                    category: Self::str_to_category(&row.get::<_, String>(3)?),
                    timestamp: row.get(4)?,
                    session_id: row.get(5)?,
                    score: None,
                    namespace: row.get(6)?,
                    importance: row.get(7)?,
                    superseded_by: row.get(8)?,
                    embedding: None,
                    keywords: Self::parse_keywords(row.get(9)?),
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Into::into)
        })
        .await?
    }

    /// Recall memories with embedding vectors included.
    ///
    /// Same as `recall()` but populates the `embedding` field on each entry.
    /// Used by conflict detection (Phase E) which needs embeddings for
    /// cosine similarity computation.
    async fn recall_with_embeddings(
        &self,
        query: &str,
        limit: usize,
        session_id: Option<&str>,
        since: Option<&str>,
        until: Option<&str>,
        search_mode: Option<SearchMode>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        self.recall_scoped_with_embeddings(MemoryQuery {
            query,
            scope: MemoryScope {
                namespace: "default",
                session_id,
            },
            category: None,
            since,
            until,
            limit,
            min_relevance_score: None,
            search_mode,
            exclude_ids: &[],
            exclude_keys: &[],
        })
        .await
    }

    async fn recall_scoped_with_embeddings(
        &self,
        query: MemoryQuery<'_>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        let entries = self.recall_scoped(query).await?;

        if entries.is_empty() || self.embedder.dimensions() == 0 {
            return Ok(entries);
        }

        let ids: Vec<String> = entries.iter().map(|e| e.id.clone()).collect();
        let conn = self.conn.clone();

        let embeddings_map: std::collections::HashMap<String, Vec<f32>> =
            tokio::task::spawn_blocking(move || -> anyhow::Result<std::collections::HashMap<String, Vec<f32>>> {
                let conn = conn.lock();

                // Build IN clause with placeholders
                let placeholders: String = ids
                    .iter()
                    .enumerate()
                    .map(|(i, _)| format!("?{}", i + 1))
                    .collect::<Vec<_>>()
                    .join(",");
                let sql = format!(
                    "SELECT id, embedding FROM memories WHERE user_id = memory_user() AND id IN ({placeholders}) AND embedding IS NOT NULL"
                );
                let mut stmt = conn.prepare(&sql)?;
                let params: Vec<String> = ids;
                let params_ref: Vec<&dyn rusqlite::types::ToSql> = params
                    .iter()
                    .map(|id| id as &dyn rusqlite::types::ToSql)
                    .collect();

                let mut map = std::collections::HashMap::new();
                let rows = stmt.query_map(params_ref.as_slice(), |row| {
                    let id: String = row.get(0)?;
                    let blob: Vec<u8> = row.get(1)?;
                    Ok((id, vector::bytes_to_vec(&blob)))
                })?;
                for row in rows {
                    let (id, emb) = row?;
                    map.insert(id, emb);
                }
                Ok(map)
            })
            .await??;

        let mut entries = entries;
        for entry in &mut entries {
            if let Some(emb) = embeddings_map.get(&entry.id) {
                entry.embedding = Some(emb.clone());
            }
        }
        Ok(entries)
    }

    async fn recall(
        &self,
        query: &str,
        limit: usize,
        session_id: Option<&str>,
        since: Option<&str>,
        until: Option<&str>,
        search_mode: Option<SearchMode>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        self.recall_scoped(MemoryQuery {
            query,
            scope: MemoryScope {
                namespace: "default",
                session_id,
            },
            category: None,
            since,
            until,
            limit,
            min_relevance_score: None,
            search_mode,
            exclude_ids: &[],
            exclude_keys: &[],
        })
        .await
    }

    async fn get(&self, key: &str) -> anyhow::Result<Option<MemoryEntry>> {
        self.get_scoped(MemoryScope::default(), key).await
    }

    async fn get_scoped(
        &self,
        scope: MemoryScope<'_>,
        key: &str,
    ) -> anyhow::Result<Option<MemoryEntry>> {
        let conn = self.conn.clone();
        let key = key.to_string();
        let namespace = scope.namespace.to_string();
        let session_id = scope.session_id.map(String::from);

        tokio::task::spawn_blocking(move || -> anyhow::Result<Option<MemoryEntry>> {
            let conn = conn.lock();
            let mut stmt = conn.prepare(
                "SELECT id, key, content, category, created_at, session_id, namespace, importance, superseded_by, keywords
                 FROM memories
                 WHERE user_id = memory_user() AND namespace = ?1 AND key = ?2 AND (?3 IS NULL OR session_id = ?3)",
            )?;

            let mut rows = stmt.query_map(params![namespace, key, session_id], |row| {
                Ok(MemoryEntry {
                    id: row.get(0)?,
                    key: row.get(1)?,
                    content: row.get(2)?,
                    category: Self::str_to_category(&row.get::<_, String>(3)?),
                    timestamp: row.get(4)?,
                    session_id: row.get(5)?,
                    score: None,
                    namespace: row.get::<_, Option<String>>(6)?.unwrap_or_else(|| "default".into()),
                    importance: row.get(7)?,
                    superseded_by: row.get(8)?,
                    embedding: None,
                    keywords: Self::parse_keywords(row.get(9)?),
                })
            })?;

            match rows.next() {
                Some(Ok(entry)) => Ok(Some(entry)),
                _ => Ok(None),
            }
        })
        .await?
    }

    async fn list(
        &self,
        category: Option<&MemoryCategory>,
        session_id: Option<&str>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        self.list_scoped(
            MemoryScope {
                namespace: "default",
                session_id,
            },
            category,
        )
        .await
    }

    async fn list_scoped(
        &self,
        scope: MemoryScope<'_>,
        category: Option<&MemoryCategory>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        const DEFAULT_LIST_LIMIT: i64 = 1000;
        let conn = self.conn.clone();
        let namespace = scope.namespace.to_string();
        let session_id = scope.session_id.map(String::from);
        let category = category.map(Self::category_to_str);

        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<MemoryEntry>> {
            let conn = conn.lock();
            let mut stmt = conn.prepare(
                "SELECT id, key, content, category, created_at, session_id, namespace,
                        importance, superseded_by, keywords
                 FROM memories
                 WHERE user_id = memory_user() AND superseded_by IS NULL
                   AND namespace = ?1
                   AND (?2 IS NULL OR category = ?2)
                   AND (?3 IS NULL OR session_id = ?3)
                 ORDER BY updated_at DESC, key ASC
                 LIMIT ?4",
            )?;
            let rows = stmt.query_map(
                params![namespace, category, session_id, DEFAULT_LIST_LIMIT],
                |row| {
                    Ok(MemoryEntry {
                        id: row.get(0)?,
                        key: row.get(1)?,
                        content: row.get(2)?,
                        category: Self::str_to_category(&row.get::<_, String>(3)?),
                        timestamp: row.get(4)?,
                        session_id: row.get(5)?,
                        score: None,
                        namespace: row.get(6)?,
                        importance: row.get(7)?,
                        superseded_by: row.get(8)?,
                        embedding: None,
                        keywords: Self::parse_keywords(row.get(9)?),
                    })
                },
            )?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Into::into)
        })
        .await?
    }

    async fn forget(&self, key: &str) -> anyhow::Result<bool> {
        self.forget_scoped(MemoryScope::default(), key).await
    }

    async fn forget_scoped(&self, scope: MemoryScope<'_>, key: &str) -> anyhow::Result<bool> {
        let conn = self.conn.clone();
        let key = key.to_string();
        let namespace = scope.namespace.to_string();
        let session_id = scope.session_id.map(String::from);

        tokio::task::spawn_blocking(move || -> anyhow::Result<bool> {
            let conn = conn.lock();
            let affected = if let Some(session_id) = session_id {
                conn.execute(
                    "DELETE FROM memories WHERE user_id = memory_user() AND namespace = ?1 AND key = ?2 AND session_id = ?3",
                    params![namespace, key, session_id],
                )?
            } else {
                conn.execute(
                    "DELETE FROM memories WHERE user_id = memory_user() AND namespace = ?1 AND key = ?2",
                    params![namespace, key],
                )?
            };
            Ok(affected > 0)
        })
        .await?
    }

    async fn purge_namespace(&self, namespace: &str) -> anyhow::Result<usize> {
        let conn = self.conn.clone();
        let namespace = namespace.to_string();

        tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
            let conn = conn.lock();
            let affected = conn.execute(
                "DELETE FROM memories WHERE user_id = memory_user() AND namespace = ?1",
                params![namespace],
            )?;
            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
            Ok(affected)
        })
        .await?
    }

    async fn purge_session(&self, session_id: &str) -> anyhow::Result<usize> {
        let conn = self.conn.clone();
        let session_id = session_id.to_string();

        tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
            let conn = conn.lock();
            let affected = conn.execute(
                "DELETE FROM memories WHERE user_id = memory_user() AND session_id = ?1",
                params![session_id],
            )?;
            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
            Ok(affected)
        })
        .await?
    }

    async fn count(&self) -> anyhow::Result<usize> {
        let conn = self.conn.clone();

        tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
            let conn = conn.lock();
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM memories WHERE user_id = memory_user()",
                [],
                |row| row.get(0),
            )?;
            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
            Ok(count as usize)
        })
        .await?
    }

    async fn health_check(&self) -> bool {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || conn.lock().execute_batch("SELECT 1").is_ok())
            .await
            .unwrap_or(false)
    }

    async fn export(&self, filter: &ExportFilter) -> anyhow::Result<Vec<MemoryEntry>> {
        let conn = self.conn.clone();
        let filter = filter.clone();

        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<MemoryEntry>> {
            let conn = conn.lock();
            let mut sql =
                "SELECT id, key, content, category, created_at, session_id, namespace, importance, superseded_by, keywords \
                 FROM memories WHERE user_id = memory_user()"
                    .to_string();
            let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
            let mut idx = 1;

            if let Some(ref ns) = filter.namespace {
                let _ = write!(sql, " AND namespace = ?{idx}");
                param_values.push(Box::new(ns.clone()));
                idx += 1;
            }
            if let Some(ref sid) = filter.session_id {
                let _ = write!(sql, " AND session_id = ?{idx}");
                param_values.push(Box::new(sid.clone()));
                idx += 1;
            }
            if let Some(ref cat) = filter.category {
                let _ = write!(sql, " AND category = ?{idx}");
                param_values.push(Box::new(Self::category_to_str(cat)));
                idx += 1;
            }
            if let Some(ref since) = filter.since {
                let _ = write!(sql, " AND created_at >= ?{idx}");
                param_values.push(Box::new(since.clone()));
                idx += 1;
            }
            if let Some(ref until) = filter.until {
                let _ = write!(sql, " AND created_at <= ?{idx}");
                param_values.push(Box::new(until.clone()));
                let _ = idx;
            }
            sql.push_str(" ORDER BY created_at ASC");

            let mut stmt = conn.prepare(&sql)?;
            let params_ref: Vec<&dyn rusqlite::types::ToSql> =
                param_values.iter().map(AsRef::as_ref).collect();
            let rows = stmt.query_map(params_ref.as_slice(), |row| {
                Ok(MemoryEntry {
                    id: row.get(0)?,
                    key: row.get(1)?,
                    content: row.get(2)?,
                    category: Self::str_to_category(&row.get::<_, String>(3)?),
                    timestamp: row.get(4)?,
                    session_id: row.get(5)?,
                    score: None,
                    namespace: row.get::<_, Option<String>>(6)?.unwrap_or_else(|| "default".into()),
                    importance: row.get(7)?,
                    superseded_by: row.get(8)?,
                    embedding: None,
                    keywords: Self::parse_keywords(row.get(9)?),
                })
            })?;

            let mut results = Vec::new();
            for row in rows {
                results.push(row?);
            }
            Ok(results)
        })
        .await?
    }

    async fn recall_namespaced(
        &self,
        namespace: &str,
        query: &str,
        limit: usize,
        session_id: Option<&str>,
        since: Option<&str>,
        until: Option<&str>,
        search_mode: Option<SearchMode>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        self.recall_scoped(MemoryQuery {
            query,
            scope: MemoryScope {
                namespace,
                session_id,
            },
            category: None,
            since,
            until,
            limit,
            min_relevance_score: None,
            search_mode,
            exclude_ids: &[],
            exclude_keys: &[],
        })
        .await
    }

    async fn recall_scoped(&self, query: MemoryQuery<'_>) -> anyhow::Result<Vec<MemoryEntry>> {
        self.recall_scoped_at_impl(query, None).await
    }

    async fn recall_scoped_at(
        &self,
        query: MemoryQuery<'_>,
        reference_date: Option<&str>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        self.recall_scoped_at_impl(query, reference_date).await
    }

    async fn store_with_metadata(
        &self,
        key: &str,
        content: &str,
        category: MemoryCategory,
        session_id: Option<&str>,
        namespace: Option<&str>,
        importance: Option<f64>,
    ) -> anyhow::Result<()> {
        // No keywords supplied: keep whatever the key already carries.
        self.store_internal(
            key, content, category, session_id, namespace, importance, None, None,
        )
        .await
    }

    async fn store_with_keywords(
        &self,
        key: &str,
        content: &str,
        category: MemoryCategory,
        session_id: Option<&str>,
        namespace: Option<&str>,
        importance: Option<f64>,
        keywords: &[String],
    ) -> anyhow::Result<()> {
        let keywords = super::relevance::normalize_keywords(keywords);
        self.store_internal(
            key,
            content,
            category,
            session_id,
            namespace,
            importance,
            Some(&keywords),
            None,
        )
        .await
    }

    async fn store_with_details(
        &self,
        key: &str,
        content: &str,
        category: MemoryCategory,
        session_id: Option<&str>,
        namespace: Option<&str>,
        importance: Option<f64>,
        keywords: &[String],
        event_date: Option<&str>,
    ) -> anyhow::Result<()> {
        let keywords = super::relevance::normalize_keywords(keywords);
        self.store_internal(
            key,
            content,
            category,
            session_id,
            namespace,
            importance,
            Some(&keywords),
            event_date,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn temp_sqlite() -> (TempDir, SqliteMemory) {
        let tmp = TempDir::new().unwrap();
        let mem = SqliteMemory::new(tmp.path()).unwrap();
        (tmp, mem)
    }

    #[tokio::test]
    async fn organize_defers_a_concurrent_edit_until_the_next_run() -> anyhow::Result<()> {
        let (_tmp, mem) = temp_sqlite();
        let key = crate::maintenance::summary_key("SQLite");
        mem.store(&key, "SQLite", MemoryCategory::Core, None)
            .await?;
        mem.store("primary-db", "Redis", MemoryCategory::Core, None)
            .await?;
        let cutoff = mem.conn.lock().query_row(
            "SELECT max(seq) FROM memory_maintenance_pending",
            [],
            |row| row.get(0),
        )?;
        mem.store("primary-db", "SQLite", MemoryCategory::Core, None)
            .await?;
        let stats = crate::maintenance::organize_through(&mem.conn, cutoff)?;
        assert_eq!((stats.inspected, stats.removed_duplicates), (1, 0));
        assert!(mem.get(&key).await?.is_some());
        let stats = mem.organize().await?;
        assert_eq!((stats.inspected, stats.removed_duplicates), (1, 1));
        assert_eq!(mem.get("primary-db").await?.unwrap().content, "SQLite");
        Ok(())
    }

    #[tokio::test]
    async fn sqlite_name() {
        let (_tmp, mem) = temp_sqlite();
        assert_eq!(mem.name(), "sqlite");
    }

    #[tokio::test]
    async fn sqlite_health() {
        let (_tmp, mem) = temp_sqlite();
        assert!(mem.health_check().await);
    }

    #[tokio::test]
    async fn sqlite_store_and_get() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("user_lang", "Prefers Rust", MemoryCategory::Core, None)
            .await
            .unwrap();

        let entry = mem.get("user_lang").await.unwrap();
        assert!(entry.is_some());
        let entry = entry.unwrap();
        assert_eq!(entry.key, "user_lang");
        assert_eq!(entry.content, "Prefers Rust");
        assert_eq!(entry.category, MemoryCategory::Core);
    }

    #[tokio::test]
    async fn sqlite_store_upsert() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("pref", "likes Rust", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("pref", "loves Rust", MemoryCategory::Core, None)
            .await
            .unwrap();

        let entry = mem.get("pref").await.unwrap().unwrap();
        assert_eq!(entry.content, "loves Rust");
        assert_eq!(mem.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn sqlite_recall_keyword() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "Rust is fast and safe", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "Python is interpreted", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store(
            "c",
            "Rust has zero-cost abstractions",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();

        let results = mem
            .recall("Rust", 10, None, None, None, None)
            .await
            .unwrap();
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .all(|r| r.content.to_lowercase().contains("rust"))
        );
    }

    #[tokio::test]
    async fn sqlite_recall_multi_keyword() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "Rust is fast", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "Rust is safe and fast", MemoryCategory::Core, None)
            .await
            .unwrap();

        let results = mem
            .recall("fast safe", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(!results.is_empty());
        // Entry with both keywords should score higher
        assert!(results[0].content.contains("safe") && results[0].content.contains("fast"));
    }

    #[tokio::test]
    async fn sqlite_recall_no_match() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "Rust rocks", MemoryCategory::Core, None)
            .await
            .unwrap();
        let results = mem
            .recall("javascript", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn sqlite_forget() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("temp", "temporary data", MemoryCategory::Conversation, None)
            .await
            .unwrap();
        assert_eq!(mem.count().await.unwrap(), 1);

        let removed = mem.forget("temp").await.unwrap();
        assert!(removed);
        assert_eq!(mem.count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn sqlite_forget_nonexistent() {
        let (_tmp, mem) = temp_sqlite();
        let removed = mem.forget("nope").await.unwrap();
        assert!(!removed);
    }

    #[tokio::test]
    async fn sqlite_list_all() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "one", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "two", MemoryCategory::Daily, None)
            .await
            .unwrap();
        mem.store("c", "three", MemoryCategory::Conversation, None)
            .await
            .unwrap();

        let all = mem.list(None, None).await.unwrap();
        assert_eq!(all.len(), 3);
    }

    #[tokio::test]
    async fn sqlite_list_by_category() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "core1", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "core2", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("c", "daily1", MemoryCategory::Daily, None)
            .await
            .unwrap();

        let core = mem.list(Some(&MemoryCategory::Core), None).await.unwrap();
        assert_eq!(core.len(), 2);

        let daily = mem.list(Some(&MemoryCategory::Daily), None).await.unwrap();
        assert_eq!(daily.len(), 1);
    }

    #[tokio::test]
    async fn sqlite_count_empty() {
        let (_tmp, mem) = temp_sqlite();
        assert_eq!(mem.count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn sqlite_get_nonexistent() {
        let (_tmp, mem) = temp_sqlite();
        assert!(mem.get("nope").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn sqlite_db_persists() {
        let tmp = TempDir::new().unwrap();

        {
            let mem = SqliteMemory::new(tmp.path()).unwrap();
            mem.store("persist", "I survive restarts", MemoryCategory::Core, None)
                .await
                .unwrap();
        }

        // Reopen
        let mem2 = SqliteMemory::new(tmp.path()).unwrap();
        let entry = mem2.get("persist").await.unwrap();
        assert!(entry.is_some());
        assert_eq!(entry.unwrap().content, "I survive restarts");
    }

    #[tokio::test]
    async fn sqlite_category_roundtrip() {
        let (_tmp, mem) = temp_sqlite();
        let categories = [
            MemoryCategory::Core,
            MemoryCategory::Daily,
            MemoryCategory::Conversation,
            MemoryCategory::Custom("project".into()),
        ];

        for (i, cat) in categories.iter().enumerate() {
            mem.store(&format!("k{i}"), &format!("v{i}"), cat.clone(), None)
                .await
                .unwrap();
        }

        for (i, cat) in categories.iter().enumerate() {
            let entry = mem.get(&format!("k{i}")).await.unwrap().unwrap();
            assert_eq!(&entry.category, cat);
        }
    }

    // ── FTS5 search tests ────────────────────────────────────────

    #[tokio::test]
    async fn fts5_bm25_ranking() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "a",
            "Rust is a systems programming language",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        mem.store(
            "b",
            "Python is great for scripting",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        mem.store(
            "c",
            "Rust and Rust and Rust everywhere",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();

        let results = mem
            .recall("Rust", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(results.len() >= 2);
        // All results should contain "Rust"
        for r in &results {
            assert!(
                r.content.to_lowercase().contains("rust"),
                "Expected 'rust' in: {}",
                r.content
            );
        }
    }

    #[tokio::test]
    async fn fts5_multi_word_query() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "The quick brown fox jumps", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "A lazy dog sleeps", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("c", "The quick dog runs fast", MemoryCategory::Core, None)
            .await
            .unwrap();

        let results = mem
            .recall("quick dog", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(!results.is_empty());
        // "The quick dog runs fast" matches both terms
        assert!(results[0].content.contains("quick"));
    }

    #[tokio::test]
    async fn recall_empty_query_returns_recent_entries() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "data", MemoryCategory::Core, None)
            .await
            .unwrap();
        // Empty query = time-only mode: returns recent entries
        let results = mem.recall("", 10, None, None, None, None).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "a");
    }

    #[tokio::test]
    async fn recall_whitespace_query_returns_recent_entries() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "data", MemoryCategory::Core, None)
            .await
            .unwrap();
        // Whitespace-only query = time-only mode: returns recent entries
        let results = mem.recall("   ", 10, None, None, None, None).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "a");
    }

    // ── Embedding cache tests ────────────────────────────────────

    #[test]
    fn content_hash_deterministic() {
        let h1 = SqliteMemory::content_hash("hello world");
        let h2 = SqliteMemory::content_hash("hello world");
        assert_eq!(h1, h2);
    }

    #[test]
    fn content_hash_different_inputs() {
        let h1 = SqliteMemory::content_hash("hello");
        let h2 = SqliteMemory::content_hash("world");
        assert_ne!(h1, h2);
    }

    // ── Schema tests ─────────────────────────────────────────────

    #[tokio::test]
    async fn schema_has_fts5_table() {
        let (_tmp, mem) = temp_sqlite();
        let conn = mem.conn.lock();
        // FTS5 table should exist
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='memories_fts'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn schema_has_embedding_cache() {
        let (_tmp, mem) = temp_sqlite();
        let conn = mem.conn.lock();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='embedding_cache'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn schema_memories_has_embedding_column() {
        let (_tmp, mem) = temp_sqlite();
        let conn = mem.conn.lock();
        // Check that embedding column exists by querying it
        let result = conn.execute_batch("SELECT embedding FROM memories LIMIT 0");
        assert!(result.is_ok());
    }

    // ── FTS5 sync trigger tests ──────────────────────────────────

    #[tokio::test]
    async fn fts5_syncs_on_insert() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "test_key",
            "unique_searchterm_xyz",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();

        let conn = mem.conn.lock();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH '\"unique_searchterm_xyz\"'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn fts5_syncs_on_delete() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "del_key",
            "deletable_content_abc",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        mem.forget("del_key").await.unwrap();

        let conn = mem.conn.lock();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH '\"deletable_content_abc\"'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn fts5_syncs_on_update() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "upd_key",
            "original_content_111",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        mem.store("upd_key", "updated_content_222", MemoryCategory::Core, None)
            .await
            .unwrap();

        let conn = mem.conn.lock();
        // Old content should not be findable
        let old: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH '\"original_content_111\"'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(old, 0);

        // New content should be findable
        let new: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH '\"updated_content_222\"'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(new, 1);
    }

    // ── Open timeout tests ────────────────────────────────────────

    #[test]
    fn open_with_timeout_succeeds_when_fast() {
        let tmp = TempDir::new().unwrap();
        let embedder = Arc::new(super::super::embeddings::NoopEmbedding);
        let mem = SqliteMemory::with_embedder(
            tmp.path(),
            embedder,
            0.7,
            0.3,
            1000,
            Some(5),
            SearchMode::default(),
            MergeStrategy::default(),
            false,
        );
        assert!(
            mem.is_ok(),
            "open with 5s timeout should succeed on fast path"
        );
        assert_eq!(mem.unwrap().name(), "sqlite");
    }

    #[tokio::test]
    async fn open_with_timeout_store_recall_unchanged() {
        let tmp = TempDir::new().unwrap();
        let mem = SqliteMemory::with_embedder(
            tmp.path(),
            Arc::new(super::super::embeddings::NoopEmbedding),
            0.7,
            0.3,
            1000,
            Some(2),
            SearchMode::default(),
            MergeStrategy::default(),
            false,
        )
        .unwrap();
        mem.store(
            "timeout_key",
            "value with timeout",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        let entry = mem.get("timeout_key").await.unwrap().unwrap();
        assert_eq!(entry.content, "value with timeout");
    }

    // ── With-embedder constructor test ───────────────────────────

    #[test]
    fn with_embedder_noop() {
        let tmp = TempDir::new().unwrap();
        let embedder = Arc::new(super::super::embeddings::NoopEmbedding);
        let mem = SqliteMemory::with_embedder(
            tmp.path(),
            embedder,
            0.7,
            0.3,
            1000,
            None,
            SearchMode::default(),
            MergeStrategy::default(),
            false,
        );
        assert!(mem.is_ok());
        assert_eq!(mem.unwrap().name(), "sqlite");
    }

    // ── Reindex test ─────────────────────────────────────────────

    #[tokio::test]
    async fn reindex_rebuilds_fts() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("r1", "reindex test alpha", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("r2", "reindex test beta", MemoryCategory::Core, None)
            .await
            .unwrap();

        // Reindex should succeed (noop embedder → 0 re-embedded)
        let count = mem.reindex().await.unwrap();
        assert_eq!(count, 0);

        // FTS should still work after rebuild
        let results = mem
            .recall("reindex", 10, None, None, None, None)
            .await
            .unwrap();
        assert_eq!(results.len(), 2);
    }

    // ── Recall limit test ────────────────────────────────────────

    #[tokio::test]
    async fn recall_respects_limit() {
        let (_tmp, mem) = temp_sqlite();
        for i in 0..20 {
            mem.store(
                &format!("k{i}"),
                &format!("common keyword item {i}"),
                MemoryCategory::Core,
                None,
            )
            .await
            .unwrap();
        }

        let results = mem
            .recall("common keyword", 5, None, None, None, None)
            .await
            .unwrap();
        assert!(results.len() <= 5);
    }

    // ── Score presence test ──────────────────────────────────────

    #[tokio::test]
    async fn recall_results_have_scores() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("s1", "scored result test", MemoryCategory::Core, None)
            .await
            .unwrap();

        let results = mem
            .recall("scored", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(!results.is_empty());
        for r in &results {
            assert!(r.score.is_some(), "Expected score on result: {:?}", r.key);
        }
    }

    // ── Edge cases: FTS5 special characters ──────────────────────

    #[tokio::test]
    async fn recall_with_quotes_in_query() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("q1", "He said hello world", MemoryCategory::Core, None)
            .await
            .unwrap();
        // Quotes in query should not crash FTS5
        let results = mem
            .recall("\"hello\"", 10, None, None, None, None)
            .await
            .unwrap();
        // May or may not match depending on FTS5 escaping, but must not error
        assert!(results.len() <= 10);
    }

    #[tokio::test]
    async fn recall_with_asterisk_in_query() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a1", "wildcard test content", MemoryCategory::Core, None)
            .await
            .unwrap();
        let results = mem
            .recall("wild*", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(results.len() <= 10);
    }

    #[tokio::test]
    async fn recall_with_parentheses_in_query() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("p1", "function call test", MemoryCategory::Core, None)
            .await
            .unwrap();
        let results = mem
            .recall("function()", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(results.len() <= 10);
    }

    #[tokio::test]
    async fn recall_with_sql_injection_attempt() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("safe", "normal content", MemoryCategory::Core, None)
            .await
            .unwrap();
        // Should not crash or leak data
        let results = mem
            .recall("'; DROP TABLE memories; --", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(results.len() <= 10);
        // Table should still exist
        assert_eq!(mem.count().await.unwrap(), 1);
    }

    // ── Edge cases: store ────────────────────────────────────────

    #[tokio::test]
    async fn store_empty_content() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("empty", "", MemoryCategory::Core, None)
            .await
            .unwrap();
        let entry = mem.get("empty").await.unwrap().unwrap();
        assert_eq!(entry.content, "");
    }

    #[tokio::test]
    async fn store_empty_key() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("", "content for empty key", MemoryCategory::Core, None)
            .await
            .unwrap();
        let entry = mem.get("").await.unwrap().unwrap();
        assert_eq!(entry.content, "content for empty key");
    }

    #[tokio::test]
    async fn store_very_long_content() {
        let (_tmp, mem) = temp_sqlite();
        let long_content = "x".repeat(100_000);
        mem.store("long", &long_content, MemoryCategory::Core, None)
            .await
            .unwrap();
        let entry = mem.get("long").await.unwrap().unwrap();
        assert_eq!(entry.content.len(), 100_000);
    }

    #[tokio::test]
    async fn store_unicode_and_emoji() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "emoji_key_🦀",
            "こんにちは 🚀 Ñoño",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        let entry = mem.get("emoji_key_🦀").await.unwrap().unwrap();
        assert_eq!(entry.content, "こんにちは 🚀 Ñoño");
    }

    #[tokio::test]
    async fn store_content_with_newlines_and_tabs() {
        let (_tmp, mem) = temp_sqlite();
        let content = "line1\nline2\ttab\rcarriage\n\nnewparagraph";
        mem.store("whitespace", content, MemoryCategory::Core, None)
            .await
            .unwrap();
        let entry = mem.get("whitespace").await.unwrap().unwrap();
        assert_eq!(entry.content, content);
    }

    // ── Edge cases: recall ───────────────────────────────────────

    #[tokio::test]
    async fn recall_single_character_query() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "x marks the spot", MemoryCategory::Core, None)
            .await
            .unwrap();
        // Single char may not match FTS5 but LIKE fallback should work
        let results = mem.recall("x", 10, None, None, None, None).await.unwrap();
        // Should not crash; may or may not find results
        assert!(results.len() <= 10);
    }

    #[tokio::test]
    async fn recall_limit_zero() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "some content", MemoryCategory::Core, None)
            .await
            .unwrap();
        let results = mem.recall("some", 0, None, None, None, None).await.unwrap();
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn recall_limit_one() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "matching content alpha", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "matching content beta", MemoryCategory::Core, None)
            .await
            .unwrap();
        let results = mem
            .recall("matching content", 1, None, None, None, None)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
    }

    #[tokio::test]
    async fn recall_matches_by_key_not_just_content() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "rust_preferences",
            "User likes systems programming",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        // "rust" appears in key but not content — LIKE fallback checks key too
        let results = mem
            .recall("rust", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(!results.is_empty(), "Should match by key");
    }

    #[tokio::test]
    async fn recall_unicode_query() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("jp", "日本語のテスト", MemoryCategory::Core, None)
            .await
            .unwrap();
        let results = mem
            .recall("日本語", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(!results.is_empty());
    }

    // ── Edge cases: schema idempotency ───────────────────────────

    #[tokio::test]
    async fn schema_idempotent_reopen() {
        let tmp = TempDir::new().unwrap();
        {
            let mem = SqliteMemory::new(tmp.path()).unwrap();
            mem.store("k1", "v1", MemoryCategory::Core, None)
                .await
                .unwrap();
        }
        // Open again — init_schema runs again on existing DB
        let mem2 = SqliteMemory::new(tmp.path()).unwrap();
        let entry = mem2.get("k1").await.unwrap();
        assert!(entry.is_some());
        assert_eq!(entry.unwrap().content, "v1");
        // Store more data — should work fine
        mem2.store("k2", "v2", MemoryCategory::Daily, None)
            .await
            .unwrap();
        assert_eq!(mem2.count().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn schema_triple_open() {
        let tmp = TempDir::new().unwrap();
        let _m1 = SqliteMemory::new(tmp.path()).unwrap();
        let _m2 = SqliteMemory::new(tmp.path()).unwrap();
        let m3 = SqliteMemory::new(tmp.path()).unwrap();
        assert!(m3.health_check().await);
    }

    // ── Edge cases: forget + FTS5 consistency ────────────────────

    #[tokio::test]
    async fn forget_then_recall_no_ghost_results() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "ghost",
            "phantom memory content",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        mem.forget("ghost").await.unwrap();
        let results = mem
            .recall("phantom memory", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(
            results.is_empty(),
            "Deleted memory should not appear in recall"
        );
    }

    #[tokio::test]
    async fn forget_and_re_store_same_key() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("cycle", "version 1", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.forget("cycle").await.unwrap();
        mem.store("cycle", "version 2", MemoryCategory::Core, None)
            .await
            .unwrap();
        let entry = mem.get("cycle").await.unwrap().unwrap();
        assert_eq!(entry.content, "version 2");
        assert_eq!(mem.count().await.unwrap(), 1);
    }

    // ── Edge cases: reindex ──────────────────────────────────────

    #[tokio::test]
    async fn reindex_empty_db() {
        let (_tmp, mem) = temp_sqlite();
        let count = mem.reindex().await.unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn reindex_twice_is_safe() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("r1", "reindex data", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.reindex().await.unwrap();
        let count = mem.reindex().await.unwrap();
        assert_eq!(count, 0); // Noop embedder → nothing to re-embed
        // Data should still be intact
        let results = mem
            .recall("reindex", 10, None, None, None, None)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
    }

    // ── Edge cases: content_hash ─────────────────────────────────

    #[test]
    fn content_hash_empty_string() {
        let h = SqliteMemory::content_hash("");
        assert!(!h.is_empty());
        assert_eq!(h.len(), 16); // 16 hex chars
    }

    #[test]
    fn content_hash_unicode() {
        let h1 = SqliteMemory::content_hash("🦀");
        let h2 = SqliteMemory::content_hash("🦀");
        assert_eq!(h1, h2);
        let h3 = SqliteMemory::content_hash("🚀");
        assert_ne!(h1, h3);
    }

    #[test]
    fn content_hash_long_input() {
        let long = "a".repeat(1_000_000);
        let h = SqliteMemory::content_hash(&long);
        assert_eq!(h.len(), 16);
    }

    // ── Edge cases: category helpers ─────────────────────────────

    #[test]
    fn category_roundtrip_custom_with_spaces() {
        let cat = MemoryCategory::Custom("my custom category".into());
        let s = SqliteMemory::category_to_str(&cat);
        assert_eq!(s, "my custom category");
        let back = SqliteMemory::str_to_category(&s);
        assert_eq!(back, cat);
    }

    #[test]
    fn category_roundtrip_empty_custom() {
        let cat = MemoryCategory::Custom(String::new());
        let s = SqliteMemory::category_to_str(&cat);
        assert_eq!(s, "");
        let back = SqliteMemory::str_to_category(&s);
        assert_eq!(back, MemoryCategory::Custom(String::new()));
    }

    // ── Edge cases: list ─────────────────────────────────────────

    #[tokio::test]
    async fn list_custom_category() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "c1",
            "custom1",
            MemoryCategory::Custom("project".into()),
            None,
        )
        .await
        .unwrap();
        mem.store(
            "c2",
            "custom2",
            MemoryCategory::Custom("project".into()),
            None,
        )
        .await
        .unwrap();
        mem.store("c3", "other", MemoryCategory::Core, None)
            .await
            .unwrap();

        let project = mem
            .list(Some(&MemoryCategory::Custom("project".into())), None)
            .await
            .unwrap();
        assert_eq!(project.len(), 2);
    }

    #[tokio::test]
    async fn list_empty_db() {
        let (_tmp, mem) = temp_sqlite();
        let all = mem.list(None, None).await.unwrap();
        assert!(all.is_empty());
    }

    // ── Bulk deletion tests ───────────────────────────────────────

    #[tokio::test]
    async fn sqlite_purge_namespace_removes_all_matching_entries() {
        let (_tmp, mem) = temp_sqlite();
        mem.store_with_metadata("a1", "data1", MemoryCategory::Core, None, Some("ns1"), None)
            .await
            .unwrap();
        mem.store_with_metadata("a2", "data2", MemoryCategory::Core, None, Some("ns1"), None)
            .await
            .unwrap();
        mem.store_with_metadata("b1", "data3", MemoryCategory::Core, None, Some("ns2"), None)
            .await
            .unwrap();

        let count = mem.purge_namespace("ns1").await.unwrap();
        assert_eq!(count, 2);
        assert_eq!(mem.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn sqlite_purge_namespace_preserves_other_namespaces() {
        let (_tmp, mem) = temp_sqlite();
        mem.store_with_metadata("a1", "data1", MemoryCategory::Core, None, Some("ns1"), None)
            .await
            .unwrap();
        mem.store_with_metadata("b1", "data2", MemoryCategory::Core, None, Some("ns2"), None)
            .await
            .unwrap();
        mem.store("c1", "data3", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("d1", "data4", MemoryCategory::Daily, None)
            .await
            .unwrap();

        let count = mem.purge_namespace("ns1").await.unwrap();
        assert_eq!(count, 1);
        assert_eq!(mem.count().await.unwrap(), 3);

        let remaining = mem.list(None, None).await.unwrap();
        assert!(remaining.iter().all(|e| e.namespace != "ns1"));
    }

    #[tokio::test]
    async fn sqlite_purge_namespace_returns_count() {
        let (_tmp, mem) = temp_sqlite();
        for i in 0..5 {
            mem.store_with_metadata(
                &format!("k{i}"),
                "data",
                MemoryCategory::Core,
                None,
                Some("target"),
                None,
            )
            .await
            .unwrap();
        }

        let count = mem.purge_namespace("target").await.unwrap();
        assert_eq!(count, 5);
    }

    #[tokio::test]
    async fn sqlite_purge_session_removes_all_matching_entries() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a1", "data1", MemoryCategory::Core, Some("sess-a"))
            .await
            .unwrap();
        mem.store("a2", "data2", MemoryCategory::Core, Some("sess-a"))
            .await
            .unwrap();
        mem.store("b1", "data3", MemoryCategory::Core, Some("sess-b"))
            .await
            .unwrap();

        let count = mem.purge_session("sess-a").await.unwrap();
        assert_eq!(count, 2);
        assert_eq!(mem.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn sqlite_purge_session_preserves_other_sessions() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a1", "data1", MemoryCategory::Core, Some("sess-a"))
            .await
            .unwrap();
        mem.store("b1", "data2", MemoryCategory::Core, Some("sess-b"))
            .await
            .unwrap();
        mem.store("c1", "data3", MemoryCategory::Core, None)
            .await
            .unwrap();

        let count = mem.purge_session("sess-a").await.unwrap();
        assert_eq!(count, 1);
        assert_eq!(mem.count().await.unwrap(), 2);

        let remaining = mem.list(None, None).await.unwrap();
        assert!(
            remaining
                .iter()
                .all(|e| e.session_id.as_deref() != Some("sess-a"))
        );
    }

    #[tokio::test]
    async fn sqlite_purge_session_returns_count() {
        let (_tmp, mem) = temp_sqlite();
        for i in 0..3 {
            mem.store(
                &format!("k{i}"),
                "data",
                MemoryCategory::Core,
                Some("target-sess"),
            )
            .await
            .unwrap();
        }

        let count = mem.purge_session("target-sess").await.unwrap();
        assert_eq!(count, 3);
    }

    #[tokio::test]
    async fn sqlite_purge_namespace_empty_namespace_is_noop() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "data", MemoryCategory::Core, None)
            .await
            .unwrap();

        let count = mem.purge_namespace("").await.unwrap();
        assert_eq!(count, 0);
        assert_eq!(mem.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn sqlite_purge_session_empty_session_is_noop() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "data", MemoryCategory::Core, Some("sess"))
            .await
            .unwrap();

        let count = mem.purge_session("").await.unwrap();
        assert_eq!(count, 0);
        assert_eq!(mem.count().await.unwrap(), 1);
    }

    // ── Session isolation ─────────────────────────────────────────

    #[tokio::test]
    async fn store_and_recall_with_session_id() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("k1", "session A fact", MemoryCategory::Core, Some("sess-a"))
            .await
            .unwrap();
        mem.store("k2", "session B fact", MemoryCategory::Core, Some("sess-b"))
            .await
            .unwrap();
        mem.store("k3", "no session fact", MemoryCategory::Core, None)
            .await
            .unwrap();

        // Recall with session-a filter returns only session-a entry
        let results = mem
            .recall("fact", 10, Some("sess-a"), None, None, None)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "k1");
        assert_eq!(results[0].session_id.as_deref(), Some("sess-a"));
    }

    #[tokio::test]
    async fn recall_no_session_filter_returns_all() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("k1", "alpha fact", MemoryCategory::Core, Some("sess-a"))
            .await
            .unwrap();
        mem.store("k2", "beta fact", MemoryCategory::Core, Some("sess-b"))
            .await
            .unwrap();
        mem.store("k3", "gamma fact", MemoryCategory::Core, None)
            .await
            .unwrap();

        // Recall without session filter returns all matching entries
        let results = mem
            .recall("fact", 10, None, None, None, None)
            .await
            .unwrap();
        assert_eq!(results.len(), 3);
    }

    #[tokio::test]
    async fn cross_session_recall_isolation() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "secret",
            "session A secret data",
            MemoryCategory::Core,
            Some("sess-a"),
        )
        .await
        .unwrap();

        // Session B cannot see session A data
        let results = mem
            .recall("secret", 10, Some("sess-b"), None, None, None)
            .await
            .unwrap();
        assert!(results.is_empty());

        // Session A can see its own data
        let results = mem
            .recall("secret", 10, Some("sess-a"), None, None, None)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
    }

    #[tokio::test]
    async fn list_with_session_filter() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("k1", "a1", MemoryCategory::Core, Some("sess-a"))
            .await
            .unwrap();
        mem.store("k2", "a2", MemoryCategory::Conversation, Some("sess-a"))
            .await
            .unwrap();
        mem.store("k3", "b1", MemoryCategory::Core, Some("sess-b"))
            .await
            .unwrap();
        mem.store("k4", "none1", MemoryCategory::Core, None)
            .await
            .unwrap();

        // List with session-a filter
        let results = mem.list(None, Some("sess-a")).await.unwrap();
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .all(|e| e.session_id.as_deref() == Some("sess-a"))
        );

        // List with session-a + category filter
        let results = mem
            .list(Some(&MemoryCategory::Core), Some("sess-a"))
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "k1");
    }

    #[tokio::test]
    async fn schema_migration_idempotent_on_reopen() {
        let tmp = TempDir::new().unwrap();

        // First open: creates schema + migration
        {
            let mem = SqliteMemory::new(tmp.path()).unwrap();
            mem.store("k1", "before reopen", MemoryCategory::Core, Some("sess-x"))
                .await
                .unwrap();
        }

        // Second open: migration runs again but is idempotent
        {
            let mem = SqliteMemory::new(tmp.path()).unwrap();
            let results = mem
                .recall("reopen", 10, Some("sess-x"), None, None, None)
                .await
                .unwrap();
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].key, "k1");
            assert_eq!(results[0].session_id.as_deref(), Some("sess-x"));
        }
    }

    #[tokio::test]
    async fn keywords_round_trip_keep_and_replace() {
        let (_tmp, mem) = temp_sqlite();
        mem.store_with_keywords(
            "k1",
            "用户每天早上喝一杯拿铁",
            MemoryCategory::Core,
            None,
            None,
            Some(0.9),
            &["咖啡".into(), "饮品".into(), "咖啡".into()],
        )
        .await
        .unwrap();
        let entry = mem.get("k1").await.unwrap().unwrap();
        assert_eq!(entry.keywords, vec!["咖啡", "饮品"]);
        assert_eq!(entry.importance, Some(0.9));

        // A metadata-only overwrite keeps the stored keywords.
        mem.store_with_metadata(
            "k1",
            "用户每天早上喝一杯拿铁",
            MemoryCategory::Core,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let entry = mem.get("k1").await.unwrap().unwrap();
        assert_eq!(entry.keywords, vec!["咖啡", "饮品"]);

        // Supplying keywords replaces them.
        mem.store_with_keywords(
            "k1",
            "用户每天早上喝一杯拿铁",
            MemoryCategory::Core,
            None,
            None,
            None,
            &["拿铁".into()],
        )
        .await
        .unwrap();
        let entry = mem.get("k1").await.unwrap().unwrap();
        assert_eq!(entry.keywords, vec!["拿铁"]);
    }

    #[tokio::test]
    async fn chinese_terms_match_content_and_keywords() {
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "drink",
            "用户每天早上喝一杯拿铁咖啡",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        // The content never says 咖啡; the keyword bridges the gap.
        mem.store_with_keywords(
            "hobby",
            "用户喜欢户外运动",
            MemoryCategory::Core,
            None,
            None,
            None,
            &["咖啡".into()],
        )
        .await
        .unwrap();
        mem.store("other", "用户喜欢喝茶", MemoryCategory::Core, None)
            .await
            .unwrap();

        let results = mem
            .recall_scoped(MemoryQuery {
                query: "咖啡",
                scope: MemoryScope::default(),
                category: None,
                since: None,
                until: None,
                limit: 10,
                min_relevance_score: Some(0.5),
                search_mode: Some(SearchMode::Bm25),
                exclude_ids: &[],
                exclude_keys: &[],
            })
            .await
            .unwrap();
        let mut keys: Vec<&str> = results.iter().map(|entry| entry.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["drink", "hobby"]);
        assert!(results.iter().all(|entry| entry.score == Some(1.0)));
    }

    #[tokio::test]
    async fn chinese_filler_does_not_match_unrelated_memories() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("trip", "用户去年春天去了里斯本", MemoryCategory::Core, None)
            .await
            .unwrap();

        let results = mem
            .recall_scoped(MemoryQuery {
                query: "帮我查一下那个咖啡豆的产地",
                scope: MemoryScope::default(),
                category: None,
                since: None,
                until: None,
                limit: 10,
                min_relevance_score: Some(0.5),
                search_mode: Some(SearchMode::Bm25),
                exclude_ids: &[],
                exclude_keys: &[],
            })
            .await
            .unwrap();
        assert!(results.is_empty(), "unexpected hits: {results:?}");
    }

    #[tokio::test]
    async fn mixed_script_query_ranks_by_coverage_and_keeps_latin_hits() {
        // A query mixing a Latin term with a CJK term. The Latin term is
        // deliberately high document-frequency so its BM25 rank collapses
        // towards zero, which is where comparing BM25 against CJK coverage
        // used to decide wrongly.
        let (_tmp, mem) = temp_sqlite();
        mem.store(
            "aaa_full",
            "SQLite database 配置",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        // FTS-only hits: coverage 1/3, BM25 rank ~1e-6.
        for i in 0..20 {
            mem.store(
                &format!("latin_{i:02}"),
                &format!("sqlite mention {i}"),
                MemoryCategory::Core,
                None,
            )
            .await
            .unwrap();
        }
        // CJK-only hits: coverage 1/3, no BM25 rank at all.
        for i in 0..5 {
            mem.store(
                &format!("cjk_{i}"),
                &format!("配置{i}"),
                MemoryCategory::Core,
                None,
            )
            .await
            .unwrap();
        }
        // limit=2 truncates the candidate pool to 4. Both partial groups share
        // coverage 1/3, so the BM25 tie-break must keep the measurable Latin
        // hits ahead of the zero-rank CJK ones; ranking by raw BM25 instead
        // evicted every Latin hit in favour of CJK rows of equal coverage.
        let results = mem
            .recall_scoped(MemoryQuery {
                query: "sqlite 配置",
                scope: MemoryScope::default(),
                category: None,
                since: None,
                until: None,
                limit: 2,
                min_relevance_score: Some(0.3),
                search_mode: Some(SearchMode::Bm25),
                exclude_ids: &[],
                exclude_keys: &[],
            })
            .await
            .unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].key, "aaa_full");
        assert_eq!(results[0].score, Some(1.0));
        assert!(
            results[1].key.starts_with("latin_"),
            "an equal-coverage Latin hit with a real BM25 rank must survive \
             truncation, got {}",
            results[1].key
        );
    }

    #[tokio::test]
    async fn threshold_scan_keeps_full_coverage_among_many_partial_hits() {
        // The threshold path caps SQL rows at 8x the candidate pool. A common
        // term matching far more rows than that cap must still surface the
        // fully covering memory rather than losing it to the truncation.
        let (_tmp, mem) = temp_sqlite();
        for i in 0..60 {
            mem.store(
                &format!("partial_{i:02}"),
                &format!("sqlite note {i}"),
                MemoryCategory::Core,
                None,
            )
            .await
            .unwrap();
        }
        mem.store("zzz_full", "sqlite database", MemoryCategory::Core, None)
            .await
            .unwrap();
        let results = mem
            .recall_scoped(MemoryQuery {
                query: "sqlite database",
                scope: MemoryScope::default(),
                category: None,
                since: None,
                until: None,
                limit: 2,
                min_relevance_score: Some(0.9),
                search_mode: Some(SearchMode::Bm25),
                exclude_ids: &[],
                exclude_keys: &[],
            })
            .await
            .unwrap();
        assert!(
            results.iter().any(|e| e.key == "zzz_full"),
            "full-coverage memory must survive the bounded scan, got {results:?}"
        );
    }

    #[tokio::test]
    async fn schema_migration_adds_keywords_to_v3_database() {
        let tmp = TempDir::new().unwrap();
        let db_dir = tmp.path().join("memory");
        std::fs::create_dir_all(&db_dir).unwrap();
        {
            let conn = Connection::open(db_dir.join("brain.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE memories (
                    id TEXT PRIMARY KEY,
                    key TEXT NOT NULL,
                    content TEXT NOT NULL,
                    category TEXT NOT NULL DEFAULT 'core',
                    embedding BLOB,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    session_id TEXT,
                    namespace TEXT NOT NULL DEFAULT 'default',
                    importance REAL DEFAULT 0.5,
                    superseded_by TEXT,
                    embedding_content_hash TEXT DEFAULT NULL,
                    user_id TEXT NOT NULL DEFAULT 'owner',
                    source_status TEXT NOT NULL DEFAULT 'unlinked',
                    UNIQUE(user_id, namespace, key)
                 );
                 INSERT INTO memories (id, key, content, category, created_at, updated_at, namespace, user_id)
                 VALUES ('id1', 'legacy', '旧记忆内容', 'core', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z', 'default', 'owner');
                 PRAGMA user_version = 3;",
            )
            .unwrap();
        }

        let mem = SqliteMemory::new(tmp.path()).unwrap();
        let entry = mem.get("legacy").await.unwrap().unwrap();
        assert_eq!(entry.content, "旧记忆内容");
        assert!(entry.keywords.is_empty());

        mem.store_with_keywords(
            "new",
            "fresh content",
            MemoryCategory::Core,
            None,
            None,
            None,
            &["关键词".into()],
        )
        .await
        .unwrap();
        assert_eq!(
            mem.get("new").await.unwrap().unwrap().keywords,
            vec!["关键词"]
        );
        // The rebuilt FTS index still finds the migrated row by key.
        let results = mem
            .recall("legacy", 5, None, None, None, None)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "legacy");

        let version: i64 = mem
            .connection()
            .lock()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(
            version, 3,
            "user_version stays at 3 for 2.4.0 downgrade compatibility"
        );
    }

    #[tokio::test]
    async fn schema_migration_replaces_legacy_fts_and_triggers() {
        // The v3 fixture above only creates `memories`, so it never exercises
        // the DROP TRIGGER / DROP TABLE half of the migration. This one builds
        // the real pre-keywords shape: a two-column external-content FTS table
        // plus the three triggers that fed it.
        let tmp = TempDir::new().unwrap();
        let db_dir = tmp.path().join("memory");
        std::fs::create_dir_all(&db_dir).unwrap();
        {
            let conn = Connection::open(db_dir.join("brain.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE memories (
                    id TEXT PRIMARY KEY,
                    key TEXT NOT NULL,
                    content TEXT NOT NULL,
                    category TEXT NOT NULL DEFAULT 'core',
                    embedding BLOB,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    session_id TEXT,
                    namespace TEXT NOT NULL DEFAULT 'default',
                    importance REAL DEFAULT 0.5,
                    superseded_by TEXT,
                    embedding_content_hash TEXT DEFAULT NULL,
                    user_id TEXT NOT NULL DEFAULT 'owner',
                    source_status TEXT NOT NULL DEFAULT 'unlinked',
                    UNIQUE(user_id, namespace, key)
                 );
                 CREATE VIRTUAL TABLE memories_fts USING fts5(
                     key, content, content=memories, content_rowid=rowid
                 );
                 CREATE TRIGGER memories_ai AFTER INSERT ON memories BEGIN
                     INSERT INTO memories_fts(rowid, key, content)
                     VALUES (new.rowid, new.key, new.content);
                 END;
                 CREATE TRIGGER memories_ad AFTER DELETE ON memories BEGIN
                     INSERT INTO memories_fts(memories_fts, rowid, key, content)
                     VALUES ('delete', old.rowid, old.key, old.content);
                 END;
                 CREATE TRIGGER memories_au AFTER UPDATE ON memories BEGIN
                     INSERT INTO memories_fts(memories_fts, rowid, key, content)
                     VALUES ('delete', old.rowid, old.key, old.content);
                     INSERT INTO memories_fts(rowid, key, content)
                     VALUES (new.rowid, new.key, new.content);
                 END;
                 INSERT INTO memories (id, key, content, category, created_at, updated_at, namespace, user_id)
                 VALUES ('id1', 'legacy', '旧记忆内容', 'core', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z', 'default', 'owner'),
                        ('id2', 'second', 'another legacy row', 'core', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z', 'default', 'owner');
                 PRAGMA user_version = 3;",
            )
            .unwrap();
            // The legacy triggers really did populate the old index.
            let legacy_fts: i64 = conn
                .query_row("SELECT count(*) FROM memories_fts", [], |r| r.get(0))
                .unwrap();
            assert_eq!(legacy_fts, 2);
        }

        let mem = SqliteMemory::new(tmp.path()).unwrap();
        for key in ["legacy", "second"] {
            let entry = mem.get(key).await.unwrap().unwrap();
            assert!(entry.keywords.is_empty(), "{key} should default to []");
        }
        assert_eq!(
            mem.get("legacy").await.unwrap().unwrap().content,
            "旧记忆内容"
        );

        // The rebuilt three-column index still finds migrated rows by content.
        let results = mem
            .recall("another", 5, None, None, None, None)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "second");

        // New writes must reach the keywords column, which the old two-column
        // index and its triggers could not carry.
        mem.store_with_keywords(
            "fresh",
            "brand new content",
            MemoryCategory::Core,
            None,
            None,
            None,
            &["迁移关键词".into()],
        )
        .await
        .unwrap();
        let hits = mem
            .recall("迁移关键词", 5, None, None, None, None)
            .await
            .unwrap();
        assert!(
            hits.iter().any(|e| e.key == "fresh"),
            "keywords must be searchable after migration, got {hits:?}"
        );

        // The triggers themselves must have been replaced, not left behind.
        for trigger in ["memories_ai", "memories_ad", "memories_au"] {
            let sql: String = mem
                .connection()
                .lock()
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
                    [trigger],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(
                sql.contains("keywords"),
                "{trigger} was not rebuilt for the keywords column: {sql}"
            );
        }

        // An UPDATE on a migrated row must re-index through the new au trigger.
        mem.connection()
            .lock()
            .execute(
                "UPDATE memories SET content = 'rewritten legacy text' WHERE key = 'legacy'",
                [],
            )
            .unwrap();
        let after = mem
            .recall("rewritten", 5, None, None, None, None)
            .await
            .unwrap();
        assert!(
            after.iter().any(|e| e.key == "legacy"),
            "update trigger must re-index migrated rows, got {after:?}"
        );

        let version: i64 = mem
            .connection()
            .lock()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(
            version, 3,
            "user_version stays at 3 for 2.4.0 downgrade compatibility"
        );
    }

    #[tokio::test]
    async fn schema_keeps_user_version_3_for_downgrade_compatibility() {
        let tmp = TempDir::new().unwrap();
        let mem = SqliteMemory::new(tmp.path()).unwrap();
        mem.store_with_keywords(
            "compat",
            "downgrade compatible content",
            MemoryCategory::Core,
            None,
            None,
            None,
            &["兼容".into()],
        )
        .await
        .unwrap();

        {
            let conn = mem.connection().lock();
            let version: i64 = conn
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .unwrap();
            assert_eq!(version, 3, "2.4.0 only accepts user_version <= 3");
            let keywords: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('memories') WHERE name = 'keywords')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(keywords);
            let fts_keywords: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('memories_fts') WHERE name = 'keywords')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(fts_keywords);
        }

        // Reopening must neither rebuild nor duplicate the keywords schema.
        drop(mem);
        let reopened = SqliteMemory::new(tmp.path()).unwrap();
        assert_eq!(reopened.count().await.unwrap(), 1);
        let entry = reopened.get("compat").await.unwrap().unwrap();
        assert_eq!(entry.keywords, vec!["兼容"]);
        let version: i64 = reopened
            .connection()
            .lock()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 3);
    }

    #[tokio::test]
    async fn schema_accepts_and_normalizes_legacy_version_4() {
        let tmp = TempDir::new().unwrap();
        let mem = SqliteMemory::new(tmp.path()).unwrap();
        mem.store("v4", "dev schema row", MemoryCategory::Core, None)
            .await
            .unwrap();
        drop(mem);

        // A development build may already have stamped user_version = 4.
        {
            let conn = Connection::open(tmp.path().join("memory").join("brain.db")).unwrap();
            conn.pragma_update(None, "user_version", 4).unwrap();
        }

        let reopened = SqliteMemory::new(tmp.path()).unwrap();
        assert_eq!(
            reopened.get("v4").await.unwrap().unwrap().content,
            "dev schema row"
        );
        let version: i64 = reopened
            .connection()
            .lock()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 3);
    }

    // ── §4.1 Concurrent write contention tests ──────────────

    #[tokio::test]
    async fn sqlite_concurrent_writes_no_data_loss() {
        let (_tmp, mem) = temp_sqlite();
        let mem = std::sync::Arc::new(mem);

        let mut handles = Vec::new();
        for i in 0..10 {
            let mem = std::sync::Arc::clone(&mem);
            handles.push(tokio::spawn(async move {
                mem.store(
                    &format!("concurrent_key_{i}"),
                    &format!("value_{i}"),
                    MemoryCategory::Core,
                    None,
                )
                .await
                .unwrap();
            }));
        }

        for handle in handles {
            handle.await.unwrap();
        }

        let count = mem.count().await.unwrap();
        assert_eq!(
            count, 10,
            "all 10 concurrent writes must succeed without data loss"
        );
    }

    #[tokio::test]
    async fn sqlite_concurrent_read_write_no_panic() {
        let (_tmp, mem) = temp_sqlite();
        let mem = std::sync::Arc::new(mem);

        // Pre-populate
        mem.store("shared_key", "initial", MemoryCategory::Core, None)
            .await
            .unwrap();

        let mut handles = Vec::new();

        // Concurrent reads
        for _ in 0..5 {
            let mem = std::sync::Arc::clone(&mem);
            handles.push(tokio::spawn(async move {
                let _ = mem.get("shared_key").await.unwrap();
            }));
        }

        // Concurrent writes
        for i in 0..5 {
            let mem = std::sync::Arc::clone(&mem);
            handles.push(tokio::spawn(async move {
                mem.store(
                    &format!("key_{i}"),
                    &format!("val_{i}"),
                    MemoryCategory::Core,
                    None,
                )
                .await
                .unwrap();
            }));
        }

        for handle in handles {
            handle.await.unwrap();
        }

        // Should have 6 total entries (1 pre-existing + 5 new)
        assert_eq!(mem.count().await.unwrap(), 6);
    }

    // ── Export (GDPR Art. 20) tests ─────────────────────────

    #[tokio::test]
    async fn export_no_filter_returns_all_entries() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "one", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "two", MemoryCategory::Daily, None)
            .await
            .unwrap();
        mem.store("c", "three", MemoryCategory::Conversation, None)
            .await
            .unwrap();

        let filter = ExportFilter::default();
        let results = mem.export(&filter).await.unwrap();
        assert_eq!(results.len(), 3);
    }

    #[tokio::test]
    async fn export_with_namespace_filter() {
        let (_tmp, mem) = temp_sqlite();
        mem.store_with_metadata(
            "a",
            "ns1 data",
            MemoryCategory::Core,
            None,
            Some("ns1"),
            None,
        )
        .await
        .unwrap();
        mem.store_with_metadata(
            "b",
            "ns2 data",
            MemoryCategory::Core,
            None,
            Some("ns2"),
            None,
        )
        .await
        .unwrap();

        let filter = ExportFilter {
            namespace: Some("ns1".into()),
            ..Default::default()
        };
        let results = mem.export(&filter).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].namespace, "ns1");
    }

    #[tokio::test]
    async fn export_with_session_id_filter() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "sess-a data", MemoryCategory::Core, Some("sess-a"))
            .await
            .unwrap();
        mem.store("b", "sess-b data", MemoryCategory::Core, Some("sess-b"))
            .await
            .unwrap();

        let filter = ExportFilter {
            session_id: Some("sess-a".into()),
            ..Default::default()
        };
        let results = mem.export(&filter).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "a");
    }

    #[tokio::test]
    async fn export_with_category_filter() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "core data", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "daily data", MemoryCategory::Daily, None)
            .await
            .unwrap();

        let filter = ExportFilter {
            category: Some(MemoryCategory::Core),
            ..Default::default()
        };
        let results = mem.export(&filter).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].category, MemoryCategory::Core);
    }

    #[tokio::test]
    async fn export_with_time_range() {
        let (_tmp, mem) = temp_sqlite();
        // Store entries — created_at is set to Local::now() by store()
        mem.store("a", "old data", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "new data", MemoryCategory::Core, None)
            .await
            .unwrap();

        // Export with a time range that covers everything
        let filter = ExportFilter {
            since: Some("2000-01-01T00:00:00Z".into()),
            until: Some("2099-12-31T23:59:59Z".into()),
            ..Default::default()
        };
        let results = mem.export(&filter).await.unwrap();
        assert_eq!(results.len(), 2);

        // Export with a time range in the far future (no results)
        let filter = ExportFilter {
            since: Some("2099-01-01T00:00:00Z".into()),
            ..Default::default()
        };
        let results = mem.export(&filter).await.unwrap();
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn export_with_combined_filters() {
        let (_tmp, mem) = temp_sqlite();
        mem.store_with_metadata(
            "a",
            "match",
            MemoryCategory::Core,
            Some("sess-a"),
            Some("ns1"),
            None,
        )
        .await
        .unwrap();
        mem.store_with_metadata(
            "b",
            "no match ns",
            MemoryCategory::Core,
            Some("sess-a"),
            Some("ns2"),
            None,
        )
        .await
        .unwrap();
        mem.store_with_metadata(
            "c",
            "no match sess",
            MemoryCategory::Core,
            None,
            Some("ns1"),
            None,
        )
        .await
        .unwrap();

        let filter = ExportFilter {
            namespace: Some("ns1".into()),
            session_id: Some("sess-a".into()),
            category: Some(MemoryCategory::Core),
            since: Some("2000-01-01T00:00:00Z".into()),
            until: Some("2099-12-31T23:59:59Z".into()),
        };
        let results = mem.export(&filter).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "a");
    }

    #[tokio::test]
    async fn export_empty_database_returns_empty_vec() {
        let (_tmp, mem) = temp_sqlite();
        let filter = ExportFilter::default();
        let results = mem.export(&filter).await.unwrap();
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn export_ordering_is_chronological() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("first", "data1", MemoryCategory::Core, None)
            .await
            .unwrap();
        // Small delay to ensure different timestamps
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        mem.store("second", "data2", MemoryCategory::Core, None)
            .await
            .unwrap();

        let filter = ExportFilter::default();
        let results = mem.export(&filter).await.unwrap();
        assert_eq!(results.len(), 2);
        assert!(
            results[0].timestamp <= results[1].timestamp,
            "Export must be ordered by created_at ASC"
        );
    }

    #[tokio::test]
    async fn export_preserves_field_integrity() {
        let (_tmp, mem) = temp_sqlite();
        mem.store_with_metadata(
            "roundtrip_key",
            "roundtrip content",
            MemoryCategory::Custom("custom_cat".into()),
            Some("sess-rt"),
            Some("ns-rt"),
            Some(0.9),
        )
        .await
        .unwrap();

        let filter = ExportFilter::default();
        let results = mem.export(&filter).await.unwrap();
        assert_eq!(results.len(), 1);
        let e = &results[0];
        assert_eq!(e.key, "roundtrip_key");
        assert_eq!(e.content, "roundtrip content");
        assert_eq!(e.category, MemoryCategory::Custom("custom_cat".into()));
        assert_eq!(e.session_id.as_deref(), Some("sess-rt"));
        assert_eq!(e.namespace, "ns-rt");
        assert_eq!(e.importance, Some(0.9));
    }

    // ── §4.2 Reindex / corruption recovery tests ────────────

    #[tokio::test]
    async fn sqlite_reindex_preserves_data() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("a", "Rust is fast", MemoryCategory::Core, None)
            .await
            .unwrap();
        mem.store("b", "Python is interpreted", MemoryCategory::Core, None)
            .await
            .unwrap();

        mem.reindex().await.unwrap();

        let count = mem.count().await.unwrap();
        assert_eq!(count, 2, "reindex must preserve all entries");

        let entry = mem.get("a").await.unwrap();
        assert!(entry.is_some());
        assert_eq!(entry.unwrap().content, "Rust is fast");
    }

    #[tokio::test]
    async fn sqlite_reindex_idempotent() {
        let (_tmp, mem) = temp_sqlite();
        mem.store("x", "test data", MemoryCategory::Core, None)
            .await
            .unwrap();

        // Multiple reindex calls should be safe
        mem.reindex().await.unwrap();
        mem.reindex().await.unwrap();
        mem.reindex().await.unwrap();

        assert_eq!(mem.count().await.unwrap(), 1);
    }

    // ── SearchMode tests ─────────────────────────────────────────

    #[tokio::test]
    async fn search_mode_bm25_only() {
        let tmp = TempDir::new().unwrap();
        let mem = SqliteMemory::with_embedder(
            tmp.path(),
            Arc::new(super::super::embeddings::NoopEmbedding),
            0.7,
            0.3,
            1000,
            None,
            SearchMode::Bm25,
            MergeStrategy::default(),
            false,
        )
        .unwrap();
        mem.store(
            "lang",
            "User prefers Rust programming",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        mem.store("food", "User likes pizza", MemoryCategory::Core, None)
            .await
            .unwrap();

        let results = mem
            .recall("Rust", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(!results.is_empty(), "BM25 mode should find keyword matches");
        assert!(
            results.iter().any(|e| e.content.contains("Rust")),
            "BM25 should match on keyword 'Rust'"
        );
    }

    #[tokio::test]
    async fn search_mode_embedding_only() {
        let tmp = TempDir::new().unwrap();
        // NoopEmbedding has no vectors; embedding-only mode must return no matches.
        let mem = SqliteMemory::with_embedder(
            tmp.path(),
            Arc::new(super::super::embeddings::NoopEmbedding),
            0.7,
            0.3,
            1000,
            None,
            SearchMode::Embedding,
            MergeStrategy::default(),
            false,
        )
        .unwrap();
        mem.store(
            "lang",
            "User prefers Rust programming",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();

        // With NoopEmbedding, vector search returns empty, and FTS is skipped.
        // Lexical fallback would violate the requested search mode.
        let results = mem
            .recall("Rust", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(
            results.is_empty(),
            "Embedding mode with noop must not silently return lexical results"
        );
    }

    #[tokio::test]
    async fn search_mode_hybrid_default() {
        let tmp = TempDir::new().unwrap();
        let mem = SqliteMemory::new(tmp.path()).unwrap();
        // Default search mode should be Hybrid
        assert_eq!(mem.search_mode, SearchMode::Hybrid);

        mem.store(
            "lang",
            "User prefers Rust programming",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();

        let results = mem
            .recall("Rust", 10, None, None, None, None)
            .await
            .unwrap();
        assert!(!results.is_empty(), "Hybrid mode should find results");
    }

    struct CountingEmbedding {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl EmbeddingProvider for CountingEmbedding {
        fn name(&self) -> &str {
            "counting"
        }

        fn dimensions(&self) -> usize {
            4
        }

        async fn embed(&self, texts: &[&str]) -> anyhow::Result<Vec<Vec<f32>>> {
            self.calls.fetch_add(texts.len(), Ordering::SeqCst);
            Ok(texts.iter().map(|_| vec![0.25f32; 4]).collect())
        }
    }

    #[tokio::test]
    async fn startup_backfill_waits_for_semantic_recall() {
        let tmp = TempDir::new().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mem = Arc::new(
            SqliteMemory::with_embedder(
                tmp.path(),
                Arc::new(CountingEmbedding {
                    calls: calls.clone(),
                }),
                0.7,
                0.3,
                100,
                None,
                SearchMode::Hybrid,
                MergeStrategy::default(),
                false,
            )
            .unwrap(),
        );
        {
            let conn = mem.conn.lock();
            conn.execute(
                "INSERT INTO memories (id, key, content, category, created_at, updated_at, user_id)
                 VALUES ('legacy-id', 'legacy', 'legacy content', 'core', '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00', 'owner')",
                [],
            )
            .unwrap();
        }

        mem.arm_lazy_backfill();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let has_embedding = |mem: &Arc<SqliteMemory>| -> bool {
            let conn = mem.conn.lock();
            conn.query_row(
                "SELECT embedding IS NOT NULL FROM memories WHERE key = 'legacy'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert!(!has_embedding(&mem));

        // Keyword-only recalls must not wake the lazy model/backfill.
        mem.recall("legacy", 5, None, None, None, Some(SearchMode::Bm25))
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(!has_embedding(&mem));

        // The first semantic recall starts the deferred backfill.
        mem.recall("legacy", 5, None, None, None, None)
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while !has_embedding(&mem) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "backfill did not run after semantic recall"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(calls.load(Ordering::SeqCst) >= 1);
    }
}
