//! Transactional maintenance of already persisted Core memories.
use super::traits::MaintenanceStats;
use parking_lot::Mutex;
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};

/// Content-addressed key used by idle conversation learning.
pub fn summary_key(fact: &str) -> String {
    format!("summary_{:x}", Sha256::digest(fact.as_bytes()))
}

pub(crate) fn organize(conn: &Mutex<Connection>) -> anyhow::Result<MaintenanceStats> {
    let until = conn.lock().query_row(
        "SELECT coalesce(max(seq), 0) FROM memory_maintenance_pending WHERE user_id = memory_user()",
        [], |row| row.get::<_, i64>(0),
    )?;
    if until == 0 {
        return Ok(MaintenanceStats::default());
    }
    organize_through(conn, until)
}

pub(super) fn organize_through(
    conn: &Mutex<Connection>,
    until: i64,
) -> anyhow::Result<MaintenanceStats> {
    let mut stats = MaintenanceStats::default();
    loop {
        let mut db = conn.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let batch = tx
            .prepare_cached(
                "SELECT p.seq, m.namespace, m.content FROM memory_maintenance_pending p
             JOIN memories m ON m.id = p.memory_id AND m.user_id = p.user_id
             WHERE p.user_id = memory_user() AND p.seq <= ? ORDER BY p.seq LIMIT 128",
            )?
            .query_map([until], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let Some((last, _, _)) = batch.last() else {
            return Ok(stats);
        };
        // A named key can carry meaning beyond its value. Only remove the generated
        // copy, and retain both records if their source or importance differs.
        let mut delete = tx.prepare_cached(
            "DELETE FROM memories AS s
             WHERE s.user_id = memory_user() AND s.namespace = ?1 AND s.key = ?2
               AND s.content = ?3 AND s.category = 'core' AND s.superseded_by IS NULL
               AND s.source_status = 'unlinked'
               AND NOT EXISTS (SELECT 1 FROM memory_maintenance_pending
                               WHERE memory_id = s.id AND seq > ?4)
               AND EXISTS (
                 SELECT 1 FROM memories n
                 WHERE n.user_id = s.user_id AND n.namespace = s.namespace AND n.key NOT GLOB 'summary_*'
                   AND substr(n.content, 1, 64) = substr(s.content, 1, 64) AND n.content = s.content
                   AND n.category = 'core' AND n.superseded_by IS NULL AND n.source_status = 'unlinked'
                   AND n.session_id IS s.session_id AND n.importance IS s.importance
                   AND NOT EXISTS (SELECT 1 FROM memory_maintenance_pending
                                   WHERE memory_id = n.id AND seq > ?4)
               )",
        )?;
        for (_, namespace, content) in &batch {
            stats.removed_duplicates +=
                delete.execute(params![namespace, summary_key(content), content, until])?;
        }
        drop(delete);
        tx.execute(
            "DELETE FROM memory_maintenance_pending WHERE user_id = memory_user() AND seq <= ?",
            [last],
        )?;
        tx.commit()?;
        stats.inspected += batch.len();
    }
}
