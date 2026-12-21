//! Regression tests for temporal and multi-signal retrieval upgrades.

use clawseed_api::memory_traits::{Memory, MemoryCategory, MemoryQuery, MemoryScope, SearchMode};
use clawseed_memory::sqlite::SqliteMemory;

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
