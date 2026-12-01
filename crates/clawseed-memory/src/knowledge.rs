//! Workspace-local knowledge database shared by tool registries.
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use clawseed_api::knowledge::*;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::Duration,
};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

pub struct SqliteKnowledgeStore {
    path: PathBuf,
    conn: Arc<Mutex<Option<Connection>>>,
}

/// A durable outbox item leased by a worker. The lease token must be supplied
/// when acknowledging or retrying the item so an expired worker cannot commit
/// a result after another worker has reclaimed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxLease {
    pub evidence_id: String,
    pub job_kind: String,
    pub extractor_version: String,
    pub attempts: u32,
    pub lease_token: String,
    pub lease_until: String,
}

/// A conversation event retained as Evidence before asynchronous extraction.
#[derive(Debug, Clone)]
pub struct EventCapture {
    pub source_id: String,
    pub source_version: String,
    pub excerpt: String,
    pub author_role: String,
}

/// The durable event payload associated with a leased extraction job.
#[derive(Debug, Clone)]
pub struct OutboxEvidence {
    pub evidence_id: String,
    pub source_id: String,
    pub source_version: String,
    pub excerpt: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutboxStats {
    pub pending: u64,
    pub running: u64,
    pub failed: u64,
    pub completed: u64,
}

impl SqliteKnowledgeStore {
    pub fn new(workspace: &Path) -> Self {
        Self {
            path: workspace.join("memory/knowledge.db"),
            conn: Default::default(),
        }
    }

    /// Persist an event and enqueue exactly one extraction job for it.
    pub async fn capture_event(
        &self,
        scope: &KnowledgeScope,
        event: EventCapture,
    ) -> Result<String> {
        validate_text(&event.source_id, 512)?;
        validate_text(&event.source_version, 128)?;
        validate_text(&event.author_role, 64)?;
        validate_text(&event.excerpt, 16 * 1024)?;
        self.transaction(scope, TransactionBehavior::Immediate, move |tx, s| {
            let EventCapture {
                source_id,
                source_version,
                excerpt,
                author_role,
            } = event;
            let evidence_id = tx
                .query_row(
                    "SELECT id FROM evidence WHERE user_id=?1 AND namespace=?2
                     AND source_type='conversation' AND source_id=?3 AND source_version=?4",
                    params![s.user_id, s.namespace, source_id, source_version],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            let evidence_id = if let Some(id) = evidence_id {
                id
            } else {
                let id = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO evidence(user_id,namespace,id,source_type,source_id,source_version,
                     author_role,observed_at,sensitivity,excerpt,content_hash)
                     VALUES(?1,?2,?3,'conversation',?4,?5,?6,?7,'private',?8,?9)",
                    params![
                        s.user_id,
                        s.namespace,
                        id,
                        source_id,
                        source_version,
                        author_role,
                        now(),
                        excerpt,
                        format!("{:x}", Sha256::digest(excerpt.as_bytes()))
                    ],
                )?;
                id
            };
            tx.execute(
                "INSERT INTO knowledge_outbox(user_id,namespace,evidence_id,job_kind,extractor_version)
                 VALUES(?1,?2,?3,'conversation_extract','1') ON CONFLICT DO NOTHING",
                params![s.user_id, s.namespace, evidence_id],
            )?;
            Ok(evidence_id)
        })
        .await
    }

    /// Read the source payload for a currently leased extraction job.
    pub async fn outbox_evidence(
        &self,
        scope: &KnowledgeScope,
        lease: &OutboxLease,
    ) -> Result<OutboxEvidence> {
        let lease = lease.clone();
        self.transaction(scope, TransactionBehavior::Deferred, move |tx, s| {
            tx.query_row(
                "SELECT e.id,e.source_id,e.source_version,e.excerpt
                 FROM evidence e JOIN knowledge_outbox o
                 ON o.user_id=e.user_id AND o.namespace=e.namespace AND o.evidence_id=e.id
                 WHERE o.user_id=?1 AND o.namespace=?2 AND o.evidence_id=?3
                   AND o.job_kind=?4 AND o.extractor_version=?5 AND o.state='running'
                   AND o.lease_token=?6 AND e.deleted_at IS NULL",
                params![
                    s.user_id,
                    s.namespace,
                    lease.evidence_id,
                    lease.job_kind,
                    lease.extractor_version,
                    lease.lease_token
                ],
                |row| {
                    Ok(OutboxEvidence {
                        evidence_id: row.get(0)?,
                        source_id: row.get(1)?,
                        source_version: row.get(2)?,
                        excerpt: row.get(3)?,
                    })
                },
            )
            .optional()?
            .context("leased outbox evidence is unavailable")
        })
        .await
    }

    /// Return a visible Evidence record in the selected writable namespace.
    pub async fn get_evidence(&self, scope: &KnowledgeScope, id: String) -> Result<Evidence> {
        self.transaction(scope, TransactionBehavior::Deferred, move |tx, s| {
            tx.query_row(
                "SELECT e.id,e.excerpt,e.observed_at FROM evidence e
                 WHERE e.user_id=?1 AND e.namespace IN (?2,'public') AND e.id=?3
                   AND e.deleted_at IS NULL
                   AND NOT EXISTS (SELECT 1 FROM knowledge_tombstones t WHERE t.user_id=e.user_id
                     AND t.namespace=e.namespace AND t.target_kind='evidence' AND t.target_id=e.id)",
                params![s.user_id, s.namespace, id],
                |row| {
                    Ok(Evidence {
                        id: row.get(0)?,
                        excerpt: row.get(1)?,
                        observed_at: row.get(2)?,
                    })
                },
            )
            .optional()?
            .context("evidence not found")
        })
        .await
    }

    /// Count durable extraction work visible in the selected namespace.
    pub async fn outbox_stats(&self, scope: &KnowledgeScope) -> Result<OutboxStats> {
        self.transaction(scope, TransactionBehavior::Deferred, |tx, s| {
            tx.query_row(
                "SELECT
                    SUM(job_kind!='manual_capture' AND state='pending'),
                    SUM(job_kind!='manual_capture' AND state='running'),
                    SUM(job_kind!='manual_capture' AND state='failed'),
                    SUM(job_kind='manual_capture' OR state='completed')
                 FROM knowledge_outbox
                 WHERE user_id=?1 AND namespace IN (?2,'public')",
                params![s.user_id, s.namespace],
                |row| {
                    Ok(OutboxStats {
                        pending: row.get::<_, Option<u64>>(0)?.unwrap_or(0),
                        running: row.get::<_, Option<u64>>(1)?.unwrap_or(0),
                        failed: row.get::<_, Option<u64>>(2)?.unwrap_or(0),
                        completed: row.get::<_, Option<u64>>(3)?.unwrap_or(0),
                    })
                },
            )
            .map_err(Into::into)
        })
        .await
    }

    async fn transaction<T: Send + 'static>(
        &self,
        scope: &KnowledgeScope,
        behavior: TransactionBehavior,
        run: impl FnOnce(&Transaction, &KnowledgeScope) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        ensure!(
            !scope.user_id.trim().is_empty() && !scope.namespace.trim().is_empty(),
            "missing knowledge scope"
        );
        let scope = scope.clone();
        let conn = self.conn.clone();
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock();
            if guard.is_none() {
                std::fs::create_dir_all(path.parent().context("invalid knowledge database path")?)?;
                let mut db = Connection::open(path)?;
                super::sqlite::enable_wal(&db)?;
                db.pragma_update(None, "foreign_keys", true)?;
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let version: u32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
                match version {
                    0 => {
                        tx.execute_batch(include_str!("knowledge_schema.sql"))?;
                        tx.pragma_update(None, "user_version", 2)?;
                    }
                    1 => {
                        tx.execute_batch(
                            "ALTER TABLE knowledge_outbox ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
                             ALTER TABLE knowledge_outbox ADD COLUMN available_at TEXT NOT NULL DEFAULT '1970-01-01T00:00:00.000Z';
                             ALTER TABLE knowledge_outbox ADD COLUMN lease_token TEXT;
                             ALTER TABLE knowledge_outbox ADD COLUMN lease_until TEXT;
                             ALTER TABLE knowledge_outbox ADD COLUMN last_error TEXT;
                             ALTER TABLE knowledge_outbox ADD COLUMN completed_at TEXT;
                             CREATE INDEX IF NOT EXISTS knowledge_outbox_ready ON knowledge_outbox(user_id, namespace, state, available_at, lease_until);",
                        )?;
                        tx.pragma_update(None, "user_version", 2)?;
                    }
                    2 => (),
                    _ => anyhow::bail!("unsupported knowledge schema {version}"),
                }
                tx.commit()?;
                *guard = Some(db);
            }
            let tx = guard
                .as_mut()
                .unwrap()
                .transaction_with_behavior(behavior)?;
            let result = run(&tx, &scope)?;
            tx.commit()?;
            Ok(result)
        })
        .await?
    }

    /// Record a confirmed graph deletion and all of its source IDs atomically.
    /// The confirmation workflow owns authorization and supplies the version it previewed.
    pub async fn tombstone(
        &self,
        scope: &KnowledgeScope,
        kind: String,
        id: String,
        version: u64,
    ) -> Result<()> {
        self.transaction(scope, TransactionBehavior::Immediate, move |tx, s| {
            let table = match kind.as_str() {
                "entity" => "kg_entities",
                "relation" => "kg_relations",
                _ => anyhow::bail!("unsupported deletion target"),
            };
            let changed = tx.execute(
                &format!("UPDATE {table} SET status='deleted',version=version+1,updated_at=?5
                 WHERE user_id=?1 AND namespace=?2 AND id=?3 AND version=?4 AND status!='deleted'"),
                params![s.user_id, s.namespace, id, version, now()],
            )?;
            ensure!(changed == 1, "target unavailable or version changed");
            let count = tx.execute("INSERT INTO knowledge_tombstones
             SELECT DISTINCT user_id,namespace,target_kind,target_id,evidence_id,?5 FROM knowledge_evidence
             WHERE user_id=?1 AND namespace=?2 AND target_kind=?3 AND target_id=?4", params![s.user_id, s.namespace, kind, id, now()])?;
            ensure!(count > 0, "missing target evidence");
            Ok(())
        })
        .await
    }

    /// Claim one pending or expired outbox item for a worker.
    pub async fn claim_outbox(
        &self,
        scope: &KnowledgeScope,
        job_kind: &str,
        extractor_version: &str,
        lease_for: Duration,
    ) -> Result<Option<OutboxLease>> {
        ensure!(lease_for > Duration::ZERO, "outbox lease must be positive");
        let job_kind = job_kind.to_owned();
        let extractor_version = extractor_version.to_owned();
        self.transaction(scope, TransactionBehavior::Immediate, move |tx, s| {
            let now = now();
            let candidate = tx
                .query_row(
                    "SELECT evidence_id,attempts FROM knowledge_outbox
                     WHERE user_id=?1 AND namespace=?2 AND job_kind=?3 AND extractor_version=?4
                     AND state IN ('pending','running')
                     AND available_at<=?5
                     AND (state='pending' OR lease_until IS NULL OR lease_until<=?5)
                     AND EXISTS (SELECT 1 FROM evidence e WHERE e.user_id=knowledge_outbox.user_id
                        AND e.namespace=knowledge_outbox.namespace AND e.id=knowledge_outbox.evidence_id
                        AND e.deleted_at IS NULL)
                     AND NOT EXISTS (SELECT 1 FROM knowledge_tombstones t WHERE t.user_id=knowledge_outbox.user_id
                        AND t.namespace=knowledge_outbox.namespace AND t.target_kind='evidence'
                        AND t.target_id=knowledge_outbox.evidence_id)
                     ORDER BY available_at,evidence_id LIMIT 1",
                    params![s.user_id, s.namespace, job_kind, extractor_version, now],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?)),
                )
                .optional()?;
            let Some((evidence_id, attempts)) = candidate else {
                return Ok(None);
            };
            let token = Uuid::new_v4().to_string();
            let lease_until = (Utc::now()
                + chrono::Duration::from_std(lease_for).context("invalid outbox lease")?)
            .to_rfc3339_opts(SecondsFormat::Millis, true);
            let changed = tx.execute(
                "UPDATE knowledge_outbox SET state='running',attempts=attempts+1,
                 lease_token=?6,lease_until=?7,last_error=NULL
                 WHERE user_id=?1 AND namespace=?2 AND evidence_id=?3 AND job_kind=?4
                 AND extractor_version=?5 AND state IN ('pending','running')
                 AND (state='pending' OR lease_until IS NULL OR lease_until<=?8)",
                params![
                    s.user_id,
                    s.namespace,
                    evidence_id,
                    job_kind,
                    extractor_version,
                    token,
                    lease_until,
                    now
                ],
            )?;
            ensure!(changed == 1, "outbox item was claimed by another worker");
            Ok(Some(OutboxLease {
                evidence_id,
                job_kind,
                extractor_version,
                attempts: attempts + 1,
                lease_token: token,
                lease_until,
            }))
        })
        .await
    }

    /// Mark a leased item complete. A stale lease cannot acknowledge work.
    pub async fn complete_outbox(&self, scope: &KnowledgeScope, lease: &OutboxLease) -> Result<()> {
        let lease = lease.clone();
        self.transaction(scope, TransactionBehavior::Immediate, move |tx, s| {
            let changed = tx.execute(
                "UPDATE knowledge_outbox SET state='completed',completed_at=?7,
                 lease_token=NULL,lease_until=NULL,last_error=NULL
                 WHERE user_id=?1 AND namespace=?2 AND evidence_id=?3 AND job_kind=?4
                 AND extractor_version=?5 AND state='running' AND lease_token=?6
                 AND EXISTS (SELECT 1 FROM evidence e WHERE e.user_id=?1 AND e.namespace=?2
                    AND e.id=?3 AND e.deleted_at IS NULL)
                 AND NOT EXISTS (SELECT 1 FROM knowledge_tombstones t WHERE t.user_id=?1
                    AND t.namespace=?2 AND t.target_kind='evidence' AND t.target_id=?3)",
                params![
                    s.user_id,
                    s.namespace,
                    lease.evidence_id,
                    lease.job_kind,
                    lease.extractor_version,
                    lease.lease_token,
                    now()
                ],
            )?;
            ensure!(changed == 1, "outbox lease is stale or already completed");
            Ok(())
        })
        .await
    }

    /// Return a leased item to the queue, or make it a visible failed item
    /// after the retry budget is exhausted.
    pub async fn fail_outbox(
        &self,
        scope: &KnowledgeScope,
        lease: &OutboxLease,
        error: &str,
        retry_after: Duration,
        max_attempts: u32,
    ) -> Result<()> {
        ensure!(max_attempts > 0, "outbox retry budget must be positive");
        validate_text(error, 2_048)?;
        let error = error.to_owned();
        let lease = lease.clone();
        self.transaction(scope, TransactionBehavior::Immediate, move |tx, s| {
            let attempts: u32 = tx
                .query_row(
                    "SELECT attempts FROM knowledge_outbox WHERE user_id=?1 AND namespace=?2
                     AND evidence_id=?3 AND job_kind=?4 AND extractor_version=?5
                     AND state='running' AND lease_token=?6",
                    params![
                        s.user_id,
                        s.namespace,
                        lease.evidence_id,
                        lease.job_kind,
                        lease.extractor_version,
                        lease.lease_token
                    ],
                    |row| row.get(0),
                )
                .optional()?
                .context("outbox lease is stale or already completed")?;
            let terminal = attempts >= max_attempts;
            let available_at = if terminal {
                now()
            } else {
                (Utc::now()
                    + chrono::Duration::from_std(retry_after)
                        .context("invalid outbox retry delay")?)
                .to_rfc3339_opts(SecondsFormat::Millis, true)
            };
            tx.execute(
                "UPDATE knowledge_outbox SET state=?7,available_at=?8,lease_token=NULL,
                 lease_until=NULL,last_error=?9
                 WHERE user_id=?1 AND namespace=?2 AND evidence_id=?3 AND job_kind=?4
                 AND extractor_version=?5 AND state='running' AND lease_token=?6",
                params![
                    s.user_id,
                    s.namespace,
                    lease.evidence_id,
                    lease.job_kind,
                    lease.extractor_version,
                    lease.lease_token,
                    if terminal { "failed" } else { "pending" },
                    available_at,
                    error
                ],
            )?;
            Ok(())
        })
        .await
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn name_key(value: &str) -> String {
    let normalized = value.nfkc().collect::<String>();
    unicase::UniCase::unicode(normalized)
        .to_folded_case()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn timestamp(value: Option<String>) -> Result<Option<String>> {
    value
        .map(|v| {
            Ok(DateTime::parse_from_rfc3339(&v)?
                .with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Millis, true))
        })
        .transpose()
}

fn validate_text(value: &str, max_bytes: usize) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && value.len() <= max_bytes && !value.contains('\0'),
        "empty or oversized knowledge field"
    );
    static SECRET: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"(?i)(-----BEGIN [A-Z ]*PRIVATE KEY|\bbearer\s+\S+|\b(?:api[_ -]?key|password|secret|access[_ -]?token)\s*[:=]\s*\S+|\b(?:sk-|ghp_|github_pat_|AKIA)[a-z0-9_-]{12,})"
    ).unwrap()
    });
    ensure!(
        !SECRET.is_match(value),
        "capture contains credential material"
    );
    Ok(())
}

fn page_size(limit: Option<u32>) -> Result<u32> {
    let limit = limit.unwrap_or(20);
    ensure!(
        (1..=100).contains(&limit),
        "limit must be between 1 and 100"
    );
    Ok(limit)
}

fn mutate(
    tx: &Transaction,
    s: &KnowledgeScope,
    operation: &str,
    kind: &str,
    hash: &[u8],
    write: impl FnOnce() -> Result<MutationResult>,
) -> Result<MutationResult> {
    validate_text(operation, 256)?;
    let receipt = tx
        .query_row(
            "SELECT request_hash,target_kind,target_id,evidence_id FROM knowledge_operations
         WHERE user_id=?1 AND namespace=?2 AND operation_id=?3",
            params![s.user_id, s.namespace, operation],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, String>(1)?,
                    MutationResult {
                        id: r.get(2)?,
                        evidence_id: r.get(3)?,
                    },
                ))
            },
        )
        .optional()?;
    if let Some((prior_hash, prior_kind, result)) = receipt {
        ensure!(
            prior_hash == hash && prior_kind == kind,
            "operation ID already used for a different request"
        );
        let live: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM live_sources WHERE
             user_id=?1 AND namespace=?2 AND target_kind=?3 AND target_id=?4 AND evidence_id=?5)",
            params![s.user_id, s.namespace, kind, result.id, result.evidence_id],
            |r| r.get(0),
        )?;
        ensure!(live, "source or target deleted");
        return Ok(result);
    }
    let result = write()?;
    tx.execute(
        "INSERT INTO knowledge_operations (user_id,namespace,operation_id,request_hash,target_kind,target_id,evidence_id)
         VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![
            s.user_id,
            s.namespace,
            operation,
            hash,
            kind,
            result.id,
            result.evidence_id
        ],
    )?;
    Ok(result)
}

fn bind(tx: &Transaction, s: &KnowledgeScope, kind: &str, result: &MutationResult) -> Result<()> {
    tx.execute(
        "INSERT INTO knowledge_evidence (user_id,namespace,evidence_id,target_kind,target_id,target_version)
         VALUES(?1,?2,?3,?4,?5,1) ON CONFLICT DO NOTHING",
        params![s.user_id, s.namespace, result.evidence_id, kind, result.id],
    )?;
    Ok(())
}

#[async_trait]
impl KnowledgeStore for SqliteKnowledgeStore {
    async fn capture(&self, scope: &KnowledgeScope, cmd: Capture) -> Result<MutationResult> {
        validate_text(&cmd.title, 512)?;
        validate_text(&cmd.content, 16 * 1024)?;
        ensure!(
            ENTITY_TYPES.contains(&cmd.node_type.as_str()),
            "unknown entity type"
        );
        let hash = Sha256::digest(serde_json::to_vec(&cmd)?);
        self.transaction(scope, TransactionBehavior::Immediate, move |tx, s| {
            mutate(tx, s, &cmd.operation_id, "entity", &hash, || {
                let result = MutationResult {
                    id: Uuid::new_v4().to_string(),
                    evidence_id: Uuid::new_v4().to_string(),
                };
                let observed = now();
                tx.execute(
                    "INSERT INTO evidence(user_id,namespace,id,source_type,source_id,source_version,author_role,observed_at,sensitivity,excerpt,content_hash)
                     VALUES(?1,?2,?3,'manual_capture',?4,'1','tool',?5,'private',?6,?7)",
                    params![
                        s.user_id,
                        s.namespace,
                        result.evidence_id,
                        cmd.operation_id,
                        observed,
                        cmd.content,
                        format!("{:x}", Sha256::digest(cmd.content.as_bytes()))
                    ],
                )?;
                tx.execute(
                    "INSERT INTO kg_entities(user_id,namespace,id,entity_type,canonical_name,name_key,status,confidence,created_at,updated_at)
                     VALUES(?1,?2,?3,?4,?5,?6,'active',1,?7,?7)",
                    params![
                        s.user_id,
                        s.namespace,
                        result.id,
                        cmd.node_type,
                        cmd.title,
                        name_key(&cmd.title),
                        observed
                    ],
                )?;
                bind(tx, s, "entity", &result)?;
                tx.execute("INSERT INTO knowledge_outbox(user_id,namespace,evidence_id,job_kind,extractor_version)
                 VALUES(?1,?2,?3,'manual_capture','1')", params![s.user_id, s.namespace, result.evidence_id])?;
                Ok(result)
            })
        })
        .await
    }

    async fn relate(&self, scope: &KnowledgeScope, mut cmd: Relate) -> Result<MutationResult> {
        if cmd.relation == "replaces" {
            std::mem::swap(&mut cmd.from_id, &mut cmd.to_id);
            cmd.relation = "replaced_by".into();
        }
        ensure!(
            PREDICATES.contains(&cmd.relation.as_str()),
            "unknown relation"
        );
        cmd.valid_from = timestamp(cmd.valid_from)?;
        cmd.valid_to = timestamp(cmd.valid_to)?;
        if let (Some(start), Some(end)) = (&cmd.valid_from, &cmd.valid_to) {
            ensure!(start < end, "empty relation interval")
        }
        let hash = Sha256::digest(serde_json::to_vec(&cmd)?);
        self.transaction(scope, TransactionBehavior::Immediate, move |tx, s| {
            let available: bool = tx.query_row(
                "SELECT
                 EXISTS(SELECT 1 FROM live_entities WHERE user_id=?1 AND namespace=?2 AND id=?3)
                 AND EXISTS(SELECT 1 FROM live_entities WHERE user_id=?1 AND namespace=?2 AND id=?4)
                 AND EXISTS(SELECT 1 FROM evidence WHERE user_id=?1 AND namespace=?2 AND id=?5 AND deleted_at IS NULL)
                 AND NOT EXISTS(SELECT 1 FROM knowledge_tombstones WHERE user_id=?1 AND namespace=?2 AND target_kind='evidence' AND target_id=?5)",
                params![
                    s.user_id,
                    s.namespace,
                    cmd.from_id,
                    cmd.to_id,
                    cmd.evidence_id
                ],
                |r| r.get(0),
            )?;
            ensure!(
                available,
                "endpoint or evidence unavailable in writable namespace"
            );
            mutate(tx, s, &cmd.operation_id, "relation", &hash, || {
                let existing = tx
                    .query_row(
                        "SELECT id,status,valid_to FROM kg_relations WHERE
                         user_id=?1 AND namespace=?2 AND subject_id=?3 AND predicate=?4 AND object_id=?5 AND COALESCE(valid_from,'')=COALESCE(?6,'')",
                        params![
                            s.user_id,
                            s.namespace,
                            cmd.from_id,
                            cmd.relation,
                            cmd.to_id,
                            cmd.valid_from
                        ],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, Option<String>>(2)?,
                            ))
                        },
                    )
                    .optional()?;
                let id = if let Some((id, status, end)) = existing {
                    ensure!(
                        status == "active" && end == cmd.valid_to,
                        "conflicting or deleted relation"
                    );
                    id
                } else {
                    let id = Uuid::new_v4().to_string();
                    tx.execute(
                        "INSERT INTO kg_relations (user_id,namespace,id,subject_id,predicate,object_id,confidence,status,valid_from,valid_to,observed_at,created_at,updated_at)
                         VALUES(?1,?2,?3,?4,?5,?6,1,'active',?7,?8,?9,?9,?9)",
                        params![
                            s.user_id,
                            s.namespace,
                            id,
                            cmd.from_id,
                            cmd.relation,
                            cmd.to_id,
                            cmd.valid_from,
                            cmd.valid_to,
                            now()
                        ],
                    )?;
                    id
                };
                let result = MutationResult {
                    id,
                    evidence_id: cmd.evidence_id.clone(),
                };
                bind(tx, s, "relation", &result)?;
                Ok(result)
            })
        })
        .await
    }

    async fn search(&self, scope: &KnowledgeScope, query: EntityQuery) -> Result<Vec<Entity>> {
        let limit = page_size(query.limit)?;
        ensure!(query.query.len() <= 512, "search query too long");
        self.transaction(scope, TransactionBehavior::Deferred, move |tx, s| {
            let mut stmt = tx.prepare("SELECT e.id,e.namespace,e.entity_type,e.canonical_name,k.evidence_id,k.excerpt,k.observed_at
             FROM live_entities e JOIN live_sources k ON (k.user_id,k.namespace,k.target_id,k.target_version)=(e.user_id,e.namespace,e.id,e.version) AND k.target_kind='entity'
             WHERE e.user_id=?1 AND e.namespace IN (?2,'public') AND (?3 IS NULL OR e.id=?3)
             AND (instr(e.name_key,?4)>0 OR instr(lower(k.excerpt),lower(?5))>0)
             ORDER BY e.name_key,e.id LIMIT ?6 OFFSET ?7")?;
            let rows = stmt.query_map(
                params![
                    s.user_id,
                    s.namespace,
                    query.entity_id,
                    name_key(&query.query),
                    query.query,
                    limit,
                    query.offset
                ],
                |r| {
                    Ok(Entity {
                        id: r.get(0)?,
                        namespace: r.get(1)?,
                        node_type: r.get(2)?,
                        title: r.get(3)?,
                        evidence: Evidence {
                            id: r.get(4)?,
                            excerpt: r.get(5)?,
                            observed_at: r.get(6)?,
                        },
                    })
                },
            )?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    async fn expand(
        &self,
        scope: &KnowledgeScope,
        entity_id: String,
        limit: Option<u32>,
        offset: u32,
    ) -> Result<Vec<Relation>> {
        let limit = page_size(limit)?;
        self.transaction(scope, TransactionBehavior::Deferred, move |tx, s| {
            let mut stmt = tx.prepare("SELECT r.id,r.subject_id,r.predicate,r.object_id,r.valid_from,r.valid_to,
             (SELECT json_group_array(k.evidence_id ORDER BY k.evidence_id) FROM live_sources k
             WHERE k.target_kind='relation' AND (k.user_id,k.namespace,k.target_id,k.target_version)=(r.user_id,r.namespace,r.id,r.version))
             FROM live_relations r WHERE r.user_id=?1 AND r.namespace IN (?2,'public') AND (r.subject_id=?3 OR r.object_id=?3)
             ORDER BY r.id LIMIT ?4 OFFSET ?5")?;
            let mut rows = stmt.query(params![s.user_id, s.namespace, entity_id, limit, offset])?;
            let mut result = Vec::new();
            while let Some(r) = rows.next()? {
                result.push(Relation {
                    id: r.get(0)?,
                    from_id: r.get(1)?,
                    relation: r.get(2)?,
                    to_id: r.get(3)?,
                    valid_from: r.get(4)?,
                    valid_to: r.get(5)?,
                    evidence_ids: serde_json::from_str(&r.get::<_, String>(6)?)?,
                });
            }
            Ok(result)
        })
        .await
    }

    async fn stats(&self, scope: &KnowledgeScope) -> Result<GraphStats> {
        self.transaction(scope, TransactionBehavior::Deferred, |tx, s| {
            Ok(tx.query_row("SELECT (SELECT count(*) FROM live_entities WHERE user_id=?1 AND namespace IN (?2,'public')),
             (SELECT count(*) FROM live_relations WHERE user_id=?1 AND namespace IN (?2,'public'))", params![s.user_id, s.namespace], |r| {
                Ok(GraphStats {
                    entities: r.get(0)?,
                    relations: r.get(1)?,
                })
            })?)
        })
        .await
    }
}
