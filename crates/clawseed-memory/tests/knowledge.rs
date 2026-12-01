use clawseed_api::knowledge::*;
use clawseed_memory::knowledge::{EventCapture, SqliteKnowledgeStore};
use std::time::Duration;
use tempfile::tempdir;

fn scope(user: &str, ns: &str) -> KnowledgeScope {
    KnowledgeScope {
        user_id: user.into(),
        namespace: ns.into(),
    }
}
fn capture(op: &str, title: &str) -> Capture {
    Capture {
        operation_id: op.into(),
        node_type: "project".into(),
        title: title.into(),
        content: "manual excerpt".into(),
    }
}
fn relate(op: &str, from: &MutationResult, to: &MutationResult) -> Relate {
    Relate {
        operation_id: op.into(),
        from_id: from.id.clone(),
        to_id: to.id.clone(),
        evidence_id: from.evidence_id.clone(),
        relation: "uses".into(),
        valid_from: None,
        valid_to: None,
    }
}

#[tokio::test]
async fn isolate_endpoints_sources_queries_and_replays() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let store = SqliteKnowledgeStore::new(dir.path());
    let other_connection = SqliteKnowledgeStore::new(dir.path());
    let alice = scope("alice", "work");
    let bob = scope("bob", "work");
    // Race identical writes across independent registries, including the initial schema creation.
    let (a, retry) = tokio::join!(
        store.capture(&alice, capture("event", "Ｓtraße")),
        other_connection.capture(&alice, capture("event", "Ｓtraße"))
    );
    let a = a?;
    assert_eq!(a, retry?);
    assert!(
        store
            .capture(&alice, capture("event", "changed"))
            .await
            .is_err()
    );
    let b = store.capture(&bob, capture("event", "Ｓtraße")).await?;
    let private = store
        .capture(&scope("alice", "home"), capture("event", "home"))
        .await?;
    let public = store
        .capture(&scope("alice", "public"), capture("event", "shared"))
        .await?;
    for foreign in [&b, &private, &public] {
        assert!(
            store
                .relate(&alice, relate("denied", &a, foreign))
                .await
                .is_err()
        );
    }
    let second = store.capture(&alice, capture("second", "Storage")).await?;
    let mut forbidden = relate("bad-source", &a, &second);
    forbidden.evidence_id = b.evidence_id.clone();
    assert!(store.relate(&alice, forbidden).await.is_err());
    let edge = store.relate(&alice, relate("edge", &a, &second)).await?;
    let mut same = relate("edge-2", &a, &second);
    same.evidence_id = second.evidence_id.clone();
    assert_eq!(edge.id, store.relate(&alice, same).await?.id);
    let mut expired = relate("past", &a, &second);
    expired.valid_from = Some("2001-01-01T00:00:00Z".into());
    expired.valid_to = Some("2002-01-01T00:00:00Z".into());
    store.relate(&alice, expired).await?;
    assert_eq!(store.stats(&alice).await?.entities, 3);
    assert_eq!(store.stats(&bob).await?.entities, 1);
    assert_eq!(store.stats(&alice).await?.relations, 1);
    assert!(store.expand(&bob, a.id.clone(), None, 0).await?.is_empty());
    assert_eq!(
        store.expand(&alice, a.id.clone(), None, 0).await?[0]
            .evidence_ids
            .len(),
        2
    );
    let hits = store
        .search(
            &alice,
            EntityQuery {
                query: "STRASSE".into(),
                limit: Some(1),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(hits[0].id, a.id);
    assert!(
        store
            .tombstone(&bob, "entity".into(), a.id.clone(), 1)
            .await
            .is_err()
    );
    assert!(
        store
            .tombstone(&alice, "entity".into(), a.id.clone(), 2)
            .await
            .is_err()
    );
    store
        .tombstone(&alice, "entity".into(), a.id.clone(), 1)
        .await?;
    assert_eq!(store.stats(&alice).await?.relations, 0);
    assert!(
        store
            .capture(&alice, capture("event", "Ｓtraße"))
            .await
            .is_err()
    );
    assert!(
        store
            .relate(&alice, relate("edge", &a, &second))
            .await
            .is_err()
    );
    let db = rusqlite::Connection::open(dir.path().join("memory/knowledge.db"))?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM knowledge_outbox", [], |r| r
            .get::<_, i64>(0))?,
        5
    );
    Ok(())
}

#[tokio::test]
async fn capture_rolls_back_if_outbox_write_fails() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let store = SqliteKnowledgeStore::new(dir.path());
    let s = scope("owner", "default");
    store.stats(&s).await?;
    let db = rusqlite::Connection::open(dir.path().join("memory/knowledge.db"))?;
    db.execute_batch("CREATE TRIGGER fail_job BEFORE INSERT ON knowledge_outbox BEGIN SELECT RAISE(ABORT,'failure'); END")?;
    assert!(store.capture(&s, capture("a", "name")).await.is_err());
    for table in [
        "evidence",
        "kg_entities",
        "knowledge_evidence",
        "knowledge_operations",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, u32>(0))?,
            0
        );
    }
    db.execute_batch("DROP TRIGGER fail_job")?;
    store.capture(&s, capture("a", "name")).await?;
    Ok(())
}

#[tokio::test]
async fn outbox_leases_are_durable_idempotent_and_retryable() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let store = SqliteKnowledgeStore::new(dir.path());
    let s = scope("owner", "default");
    let captured = store.capture(&s, capture("outbox", "durable")).await?;

    let lease = store
        .claim_outbox(&s, "manual_capture", "1", Duration::from_secs(30))
        .await?
        .expect("capture creates an outbox item");
    assert_eq!(lease.evidence_id, captured.evidence_id);
    assert_eq!(lease.attempts, 1);
    assert!(
        store
            .claim_outbox(&s, "manual_capture", "1", Duration::from_secs(30))
            .await?
            .is_none()
    );

    store
        .fail_outbox(&s, &lease, "temporary extractor failure", Duration::ZERO, 2)
        .await?;
    let retry = store
        .claim_outbox(&s, "manual_capture", "1", Duration::from_secs(30))
        .await?
        .expect("failed item is returned to the queue");
    assert_eq!(retry.attempts, 2);
    store
        .fail_outbox(&s, &retry, "permanent extractor failure", Duration::ZERO, 2)
        .await?;
    assert!(
        store
            .claim_outbox(&s, "manual_capture", "1", Duration::from_secs(30))
            .await?
            .is_none()
    );

    let second = store.capture(&s, capture("outbox-2", "complete")).await?;
    let complete = store
        .claim_outbox(&s, "manual_capture", "1", Duration::from_secs(30))
        .await?
        .expect("second item is available");
    assert_eq!(complete.evidence_id, second.evidence_id);
    store.complete_outbox(&s, &complete).await?;
    assert!(
        store
            .claim_outbox(&s, "manual_capture", "1", Duration::from_secs(30))
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn conversation_evidence_is_idempotent_and_survives_store_restart() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let s = scope("owner", "default");
    let event = EventCapture {
        source_id: "turn-1".into(),
        source_version: "1".into(),
        author_role: "user".into(),
        excerpt: r#"{"user_text":"remember the project uses Rust","assistant_text":"noted","session_id":null,"persona_id":null}"#.into(),
    };
    let first = SqliteKnowledgeStore::new(dir.path())
        .capture_event(&s, event.clone())
        .await?;
    let second = SqliteKnowledgeStore::new(dir.path())
        .capture_event(&s, event)
        .await?;
    assert_eq!(first, second);

    let store = SqliteKnowledgeStore::new(dir.path());
    let lease = store
        .claim_outbox(&s, "conversation_extract", "1", Duration::from_secs(30))
        .await?
        .expect("event should be recoverable after restart");
    let evidence = store.outbox_evidence(&s, &lease).await?;
    assert_eq!(evidence.evidence_id, first);
    assert!(evidence.excerpt.contains("project uses Rust"));
    Ok(())
}
