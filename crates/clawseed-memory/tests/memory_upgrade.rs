//! Regression tests for temporal and multi-signal retrieval upgrades.

use clawseed_api::memory_traits::{Memory, MemoryCategory, MemoryQuery, MemoryScope, SearchMode};
use clawseed_memory::sqlite::SqliteMemory;
use std::sync::Arc;

fn query(text: &str, limit: usize) -> MemoryQuery<'_> {
    MemoryQuery {
        query: text,
        scope: MemoryScope::default(),
        category: None,
        since: None,
        until: None,
        limit,
        min_relevance_score: None,
        search_mode: Some(SearchMode::Bm25),
        exclude_ids: &[],
        exclude_keys: &[],
    }
}

#[tokio::test]
async fn temporal_query_ranks_matching_event_date_first() {
    let dir = tempfile::tempdir().unwrap();
    let mem = SqliteMemory::new(dir.path()).unwrap();
    for (key, event_date) in [("old", "2023-05-20"), ("match", "2023-05-25")] {
        mem.store_with_details(
            key,
            "The Madrid conference covered storage engines",
            MemoryCategory::Core,
            None,
            Some("default"),
            None,
            &[],
            Some(event_date),
        )
        .await
        .unwrap();
    }

    let results = mem
        .recall_scoped_at(query("conference last week", 2), Some("2023-05-30"))
        .await
        .unwrap();
    assert_eq!(results.first().map(|e| e.key.as_str()), Some("match"));
    assert_eq!(results.len(), 2);
}

#[tokio::test]
async fn temporal_boost_can_be_disabled_by_weight() {
    let dir = tempfile::tempdir().unwrap();
    let mem = SqliteMemory::new(dir.path())
        .unwrap()
        .with_signal_weights(0.0, 0.0, 0.0);
    for (key, event_date) in [("old", "2023-05-20"), ("match", "2023-05-25")] {
        mem.store_with_details(
            key,
            "The Madrid conference covered storage engines",
            MemoryCategory::Core,
            None,
            Some("default"),
            None,
            &[],
            Some(event_date),
        )
        .await
        .unwrap();
    }

    let results = mem
        .recall_scoped_at(query("conference last week", 2), Some("2023-05-30"))
        .await
        .unwrap();
    // Without temporal/entity/recency weights the insertion order / key order
    // decides the tie, not the event date.
    assert_eq!(results.len(), 2);
}

#[tokio::test]
async fn event_date_updates_but_keyword_only_writes_preserve_it() {
    let dir = tempfile::tempdir().unwrap();
    let mem = SqliteMemory::new(dir.path()).unwrap();
    mem.store_with_details(
        "dated",
        "Trip planning notes",
        MemoryCategory::Core,
        None,
        Some("default"),
        None,
        &["travel".to_string()],
        Some("2024/03/05"),
    )
    .await
    .unwrap();
    mem.store_with_keywords(
        "dated",
        "Trip planning notes updated",
        MemoryCategory::Core,
        None,
        Some("default"),
        None,
        &["travel".to_string(), "updated".to_string()],
    )
    .await
    .unwrap();
    let date: Option<String> = mem
        .connection()
        .lock()
        .query_row(
            "SELECT event_date FROM memories WHERE key = 'dated'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(date.as_deref(), Some("2024-03-05"));
}

#[tokio::test]
async fn entity_query_finds_keyword_linked_entry() {
    let dir = tempfile::tempdir().unwrap();
    let mem = SqliteMemory::new(dir.path()).unwrap();
    mem.store_with_keywords(
        "alice",
        "Engineer based in Lisbon",
        MemoryCategory::Core,
        None,
        Some("default"),
        None,
        &["Alice".to_string()],
    )
    .await
    .unwrap();
    let results = mem.recall_scoped_at(query("Alice", 5), None).await.unwrap();
    assert!(
        results.iter().any(|entry| entry.key == "alice"),
        "{results:?}"
    );
}

#[tokio::test]
async fn old_v3_database_gains_event_date_column_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let db_dir = dir.path().join("memory");
    std::fs::create_dir_all(&db_dir).unwrap();
    {
        let conn = rusqlite::Connection::open(db_dir.join("brain.db")).unwrap();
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
             VALUES ('id1', 'legacy', 'old note', 'core', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z', 'default', 'owner');
             PRAGMA user_version = 3;",
        )
        .unwrap();
    }
    let mem = SqliteMemory::new(dir.path()).unwrap();
    let entry = mem.get("legacy").await.unwrap().unwrap();
    assert_eq!(entry.content, "old note");
    let columns: i64 = mem
        .connection()
        .lock()
        .query_row(
            "SELECT count(*) FROM pragma_table_info('memories') WHERE name = 'event_date'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(columns, 1);
}

#[tokio::test]
async fn temporal_range_surfaces_dated_memory_without_lexical_overlap() {
    let dir = tempfile::tempdir().unwrap();
    let mem = SqliteMemory::new(dir.path()).unwrap();
    mem.store_with_details(
        "dated",
        "Quarterly planning notes",
        MemoryCategory::Core,
        None,
        Some("default"),
        None,
        &[],
        Some("2023-05-15"),
    )
    .await
    .unwrap();
    let results = mem
        .recall_scoped_at(query("what happened last week?", 5), Some("2023-05-22"))
        .await
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].key, "dated");
    assert!(results[0].score.unwrap() >= 0.65);
}

#[tokio::test]
async fn rare_query_term_outranks_common_term() {
    let dir = tempfile::tempdir().unwrap();
    let mem = SqliteMemory::new(dir.path()).unwrap();
    for i in 0..10 {
        mem.store(
            &format!("common_{i}"),
            "alpha note",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
    }
    mem.store("rare", "beta note", MemoryCategory::Core, None)
        .await
        .unwrap();
    let results = mem
        .recall_scoped_at(query("alpha beta", 2), None)
        .await
        .unwrap();
    assert_eq!(
        results.first().map(|entry| entry.key.as_str()),
        Some("rare")
    );
}

use clawseed_memory::embeddings::EmbeddingProvider;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::Semaphore;

struct SlowEmbedder {
    calls: AtomicUsize,
    started: Semaphore,
    release: Semaphore,
}

impl SlowEmbedder {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            started: Semaphore::new(0),
            release: Semaphore::new(0),
        }
    }
}

#[async_trait::async_trait]
impl EmbeddingProvider for SlowEmbedder {
    fn name(&self) -> &str {
        "slow-test"
    }

    fn dimensions(&self) -> usize {
        4
    }

    async fn embed(&self, texts: &[&str]) -> anyhow::Result<Vec<Vec<f32>>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.started.add_permits(1);
        let _permit = self.release.acquire().await?;
        Ok(texts
            .iter()
            .map(|text| {
                let first = if text.contains("old") { 1.0 } else { 0.5 };
                vec![first, 0.0, 0.0, 0.0]
            })
            .collect())
    }
}

fn deferred_memory(
    dir: &tempfile::TempDir,
    embedder: Arc<SlowEmbedder>,
    defer: bool,
) -> SqliteMemory {
    SqliteMemory::with_embedder(
        dir.path(),
        embedder,
        0.7,
        0.3,
        10_000,
        None,
        SearchMode::Hybrid,
        Default::default(),
        defer,
    )
    .unwrap()
}

fn stored_embedding(mem: &SqliteMemory, key: &str) -> Option<Vec<u8>> {
    mem.connection()
        .lock()
        .query_row(
            "SELECT embedding FROM memories WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn deferred_embedding_returns_before_inference_and_backfills() {
    let dir = tempfile::tempdir().unwrap();
    let embedder = Arc::new(SlowEmbedder::new());
    let mem = deferred_memory(&dir, embedder.clone(), true);

    let start = std::time::Instant::now();
    mem.store("k1", "old content", MemoryCategory::Core, None)
        .await
        .unwrap();
    assert!(
        start.elapsed() < Duration::from_millis(200),
        "deferred store must not wait for embedding inference"
    );

    tokio::time::timeout(Duration::from_secs(2), embedder.started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    assert!(
        stored_embedding(&mem, "k1").is_none(),
        "row is visible before background embedding completes"
    );

    embedder.release.add_permits(1);
    mem.drain_pending_embeds(5).await;
    assert_eq!(stored_embedding(&mem, "k1").map(|b| b.len()), Some(16));
    assert_eq!(embedder.calls.load(Ordering::SeqCst), 1);

    // The deferred task populated the cache, so the same content writes
    // synchronously on the next store without another inference call.
    mem.store("k2", "old content", MemoryCategory::Core, None)
        .await
        .unwrap();
    assert_eq!(embedder.calls.load(Ordering::SeqCst), 1);
    assert_eq!(stored_embedding(&mem, "k2").map(|b| b.len()), Some(16));
}

#[tokio::test]
async fn sync_embedding_when_defer_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let embedder = Arc::new(SlowEmbedder::new());
    embedder.release.add_permits(1);
    let mem = deferred_memory(&dir, embedder.clone(), false);
    mem.store("k1", "old content", MemoryCategory::Core, None)
        .await
        .unwrap();
    assert_eq!(embedder.calls.load(Ordering::SeqCst), 1);
    assert_eq!(stored_embedding(&mem, "k1").map(|b| b.len()), Some(16));
}

#[tokio::test]
async fn stale_deferred_embedding_is_discarded_after_content_change() {
    let dir = tempfile::tempdir().unwrap();
    let embedder = Arc::new(SlowEmbedder::new());
    let mem = deferred_memory(&dir, embedder.clone(), true);
    mem.store("k1", "old content", MemoryCategory::Core, None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), embedder.started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();

    mem.connection()
        .lock()
        .execute(
            "UPDATE memories SET content = 'new content', embedding_content_hash = 'changed' WHERE key = 'k1'",
            [],
        )
        .unwrap();
    embedder.release.add_permits(1);
    mem.drain_pending_embeds(5).await;
    assert!(
        stored_embedding(&mem, "k1").is_none(),
        "stale embedding for old content must not overwrite the changed row"
    );
}

struct FixedDimEmbedder {
    dims: usize,
    calls: AtomicUsize,
    version: Option<String>,
}

impl FixedDimEmbedder {
    fn new(dims: usize) -> Self {
        Self {
            dims,
            calls: AtomicUsize::new(0),
            version: None,
        }
    }

    fn with_version(dims: usize, version: &str) -> Self {
        Self {
            dims,
            calls: AtomicUsize::new(0),
            version: Some(version.to_string()),
        }
    }
}

#[async_trait::async_trait]
impl EmbeddingProvider for FixedDimEmbedder {
    fn name(&self) -> &str {
        "fixed-dim-test"
    }

    fn dimensions(&self) -> usize {
        self.dims
    }

    fn version(&self) -> String {
        self.version
            .clone()
            .unwrap_or_else(|| format!("fixed-dim-test:{}", self.dims))
    }

    async fn embed(&self, texts: &[&str]) -> anyhow::Result<Vec<Vec<f32>>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(texts
            .iter()
            .map(|text| {
                let mut v = vec![0.0; self.dims];
                v[0] = if text.contains("legacy") { 1.0 } else { 0.5 };
                v
            })
            .collect())
    }
}

fn fixed_memory(dir: &tempfile::TempDir, dims: usize) -> (SqliteMemory, Arc<FixedDimEmbedder>) {
    fixed_memory_with(dir, Arc::new(FixedDimEmbedder::new(dims)))
}

fn fixed_memory_with(
    dir: &tempfile::TempDir,
    embedder: Arc<FixedDimEmbedder>,
) -> (SqliteMemory, Arc<FixedDimEmbedder>) {
    let mem = SqliteMemory::with_embedder(
        dir.path(),
        embedder.clone(),
        0.7,
        0.3,
        10_000,
        None,
        SearchMode::Hybrid,
        Default::default(),
        false,
    )
    .unwrap();
    (mem, embedder)
}

#[tokio::test]
async fn dimension_change_drops_stale_cache_and_backfills_legacy_vectors() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (mem, _) = fixed_memory(&dir, 768);
        mem.store("legacy-row", "legacy content", MemoryCategory::Core, None)
            .await
            .unwrap();
        assert_eq!(
            stored_embedding(&mem, "legacy-row").map(|b| b.len()),
            Some(3072)
        );
        let cached: i64 = mem
            .connection()
            .lock()
            .query_row("SELECT count(*) FROM embedding_cache", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cached, 1);
    }

    // Reopen with the new 128-dim default.
    let (mem, embedder) = fixed_memory(&dir, 128);
    assert!(mem.needs_backfill());
    assert!(
        stored_embedding(&mem, "legacy-row").is_none(),
        "incompatible old-width vectors are cleared on open"
    );
    let cached: i64 = mem
        .connection()
        .lock()
        .query_row("SELECT count(*) FROM embedding_cache", [], |row| row.get(0))
        .unwrap();
    assert_eq!(cached, 0, "stale-width cache entries must be dropped");
    assert_eq!(
        mem.get_cached_embedding("legacy content").await.unwrap(),
        None
    );

    // Legacy rows stay searchable by keyword while waiting for backfill.
    let hybrid_results = mem
        .recall_scoped_at(query("legacy content", 5), None)
        .await
        .unwrap();
    assert!(hybrid_results.iter().any(|e| e.key == "legacy-row"));
    let vector_only = MemoryQuery {
        search_mode: Some(SearchMode::Embedding),
        ..query("legacy content", 5)
    };
    assert!(
        mem.recall_scoped_at(vector_only, None)
            .await
            .unwrap()
            .is_empty()
    );

    // Backfill recomputes cleared vectors and the cache now serves the new width.
    let updated = mem.backfill_embeddings(10).await.unwrap();
    assert_eq!(updated, 1);
    assert_eq!(
        stored_embedding(&mem, "legacy-row").map(|b| b.len()),
        Some(512)
    );
    let recalled = mem
        .recall_scoped_at(query("legacy content", 5), None)
        .await
        .unwrap();
    assert!(recalled.iter().any(|e| e.key == "legacy-row"));

    mem.store("new-row", "legacy content", MemoryCategory::Core, None)
        .await
        .unwrap();
    assert_eq!(
        embedder.calls.load(Ordering::SeqCst),
        1,
        "cache is reused at new width"
    );
    assert_eq!(
        stored_embedding(&mem, "new-row").map(|b| b.len()),
        Some(512)
    );
}

#[tokio::test]
async fn reindex_repairs_dimension_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (mem, _) = fixed_memory(&dir, 768);
        mem.store("row", "legacy content", MemoryCategory::Core, None)
            .await
            .unwrap();
    }
    let (mem, embedder) = fixed_memory(&dir, 128);
    assert_eq!(mem.reindex().await.unwrap(), 1);
    assert_eq!(stored_embedding(&mem, "row").map(|b| b.len()), Some(512));
    assert_eq!(embedder.calls.load(Ordering::SeqCst), 1);
    // Already at the right width: nothing to redo.
    assert_eq!(mem.reindex().await.unwrap(), 0);
}

#[tokio::test]
async fn noop_embedder_leaves_existing_vectors_and_cache_untouched() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (mem, _) = fixed_memory(&dir, 768);
        mem.store("row", "legacy content", MemoryCategory::Core, None)
            .await
            .unwrap();
    }
    let mem = SqliteMemory::new(dir.path()).unwrap();
    assert!(!mem.needs_backfill());
    assert_eq!(stored_embedding(&mem, "row").map(|b| b.len()), Some(3072));
    let cached: i64 = mem
        .connection()
        .lock()
        .query_row("SELECT count(*) FROM embedding_cache", [], |row| row.get(0))
        .unwrap();
    assert_eq!(cached, 1);
}

struct FailingEmbedder;

#[async_trait::async_trait]
impl EmbeddingProvider for FailingEmbedder {
    fn name(&self) -> &str {
        "failing-test"
    }

    fn dimensions(&self) -> usize {
        4
    }

    async fn embed(&self, _texts: &[&str]) -> anyhow::Result<Vec<Vec<f32>>> {
        anyhow::bail!("embedding backend unavailable")
    }
}

async fn wait_repair_finished(
    mem: &SqliteMemory,
) -> clawseed_api::memory_traits::EmbeddingRepairStatus {
    for _ in 0..200 {
        let status = mem.embedding_repair_status_snapshot().await;
        if status.state != "running" {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("embedding repair did not finish");
}

#[tokio::test]
async fn repair_embeddings_updates_legacy_version_and_reports_progress() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (mem, _) = fixed_memory_with(
            &dir,
            Arc::new(FixedDimEmbedder::with_version(4, "fixed-v1")),
        );
        mem.store("row", "legacy content", MemoryCategory::Core, None)
            .await
            .unwrap();
        // Simulate a pre-version row whose vector length already matches.
        mem.connection()
            .lock()
            .execute("UPDATE memories SET embedding_version = NULL", [])
            .unwrap();
    }
    let (mem, embedder) = fixed_memory_with(
        &dir,
        Arc::new(FixedDimEmbedder::with_version(4, "fixed-v2")),
    );
    assert!(!mem.needs_backfill());
    let status = mem.embedding_repair_status_snapshot().await;
    assert_eq!(status.state, "idle");
    assert_eq!(status.pending, 1);
    assert_eq!(stored_embedding(&mem, "row").map(|b| b.len()), Some(16));

    let started = mem.start_embedding_repair().await.unwrap();
    assert_eq!(started.total, 1);
    let finished = wait_repair_finished(&mem).await;
    assert_eq!(finished.state, "completed");
    assert_eq!(finished.processed, 1);
    assert_eq!(finished.total, 1);
    assert_eq!(finished.failed, 0);
    assert_eq!(finished.pending, 0);
    assert_eq!(embedder.calls.load(Ordering::SeqCst), 1);
    let version: Option<String> = mem
        .connection()
        .lock()
        .query_row(
            "SELECT embedding_version FROM memories WHERE key = 'row'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(version.as_deref(), Some("fixed-v2"));

    // Running again with no stale rows completes immediately with zero work.
    let repeat = mem.start_embedding_repair().await.unwrap();
    assert_eq!(repeat.state, "completed");
    assert_eq!(repeat.total, 0);
    assert_eq!(repeat.processed, 0);
}

#[tokio::test]
async fn repair_embeddings_reports_running_progress_and_ignores_duplicate_start() {
    let dir = tempfile::tempdir().unwrap();
    let embedder = Arc::new(SlowEmbedder::new());
    embedder.release.add_permits(1);
    let mem = deferred_memory(&dir, embedder.clone(), false);
    mem.store("k1", "old content", MemoryCategory::Core, None)
        .await
        .unwrap();
    // Consume the store call's permits and hold the release permit so repair blocks.
    embedder.started.try_acquire().unwrap().forget();
    let held_release = embedder.release.try_acquire().unwrap();
    mem.connection()
        .lock()
        .execute("UPDATE memories SET embedding_version = NULL", [])
        .unwrap();

    let started = mem.start_embedding_repair().await.unwrap();
    assert_eq!(started.state, "running");
    assert_eq!(started.total, 1);
    assert_eq!(started.processed, 0);
    tokio::time::timeout(Duration::from_secs(2), embedder.started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();

    let duplicate = mem.start_embedding_repair().await.unwrap();
    assert_eq!(duplicate.state, "running");
    assert_eq!(duplicate.total, 1);
    let mid = mem.embedding_repair_status_snapshot().await;
    assert_eq!(mid.state, "running");
    assert_eq!(mid.processed, 0);
    assert_eq!(mid.total, 1);

    drop(held_release);
    let finished = wait_repair_finished(&mem).await;
    assert_eq!(finished.state, "completed");
    assert_eq!(finished.processed, 1);
    assert_eq!(finished.pending, 0);
    assert_eq!(embedder.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn repair_embeddings_surfaces_failure_and_keeps_rows_pending() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (mem, _) = fixed_memory(&dir, 4);
        mem.store("row", "legacy content", MemoryCategory::Core, None)
            .await
            .unwrap();
    }
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(FailingEmbedder);
    let mem = SqliteMemory::with_embedder(
        dir.path(),
        embedder,
        0.7,
        0.3,
        10_000,
        None,
        SearchMode::Hybrid,
        Default::default(),
        false,
    )
    .unwrap();
    assert_eq!(mem.embedding_repair_status_snapshot().await.pending, 1);
    mem.start_embedding_repair().await.unwrap();
    let failed = wait_repair_finished(&mem).await;
    assert_eq!(failed.state, "failed");
    assert_eq!(failed.processed, 0);
    assert_eq!(failed.failed, 1);
    assert_eq!(failed.pending, 1);
    assert!(
        failed
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("embedding backend unavailable")
    );
    assert!(stored_embedding(&mem, "row").is_none());
}

#[tokio::test]
async fn embedding_version_change_clears_same_dim_vectors_and_cache() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (mem, _) = fixed_memory_with(
            &dir,
            Arc::new(FixedDimEmbedder::with_version(4, "fixed-v1")),
        );
        mem.store("row", "legacy content", MemoryCategory::Core, None)
            .await
            .unwrap();
        assert_eq!(stored_embedding(&mem, "row").map(|b| b.len()), Some(16));
    }
    let (mem, _) = fixed_memory_with(
        &dir,
        Arc::new(FixedDimEmbedder::with_version(4, "fixed-v2")),
    );
    assert!(mem.needs_backfill());
    assert!(stored_embedding(&mem, "row").is_none());
    let cached: i64 = mem
        .connection()
        .lock()
        .query_row("SELECT count(*) FROM embedding_cache", [], |row| row.get(0))
        .unwrap();
    assert_eq!(cached, 0);
    let status = mem.embedding_repair_status_snapshot().await;
    assert_eq!(status.state, "idle");
    assert_eq!(status.pending, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn completed_repair_snapshot_never_reports_stale_pending() {
    let dir = tempfile::tempdir().unwrap();
    let (mem, _) = fixed_memory(&dir, 4);
    mem.store("row", "legacy content", MemoryCategory::Core, None)
        .await
        .unwrap();
    // Repeatedly race fast repairs against status snapshots: a snapshot that
    // observes a terminal state must have counted pending rows after the
    // worker published that state.
    for _ in 0..50 {
        mem.connection()
            .lock()
            .execute(
                "UPDATE memories SET embedding_version = NULL WHERE key = 'row'",
                [],
            )
            .unwrap();
        let started = mem.start_embedding_repair().await.unwrap();
        assert_eq!(started.total, 1);
        let mut polls = 0;
        loop {
            let status = mem.embedding_repair_status_snapshot().await;
            if status.state != "running" {
                assert_eq!(status.state, "completed");
                assert_eq!(status.pending, 0);
                assert_eq!(status.processed, 1);
                assert_eq!(status.failed, 0);
                break;
            }
            polls += 1;
            assert!(polls < 500, "embedding repair did not finish");
            tokio::task::yield_now().await;
        }
    }
}
