CREATE TABLE evidence (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, id TEXT NOT NULL,
    source_type TEXT NOT NULL, source_id TEXT NOT NULL, source_version TEXT NOT NULL,
    author_role TEXT NOT NULL, observed_at TEXT NOT NULL, sensitivity TEXT NOT NULL,
    excerpt TEXT, object_ref TEXT, content_hash TEXT, deleted_at TEXT,
    PRIMARY KEY (user_id, namespace, id),
    UNIQUE (user_id, namespace, source_type, source_id, source_version),
    CHECK (deleted_at IS NOT NULL OR excerpt IS NOT NULL OR object_ref IS NOT NULL)
);

CREATE TABLE kg_entities (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, id TEXT NOT NULL,
    entity_type TEXT NOT NULL, canonical_name TEXT NOT NULL, name_key TEXT NOT NULL,
    aliases_json TEXT NOT NULL DEFAULT '[]', status TEXT NOT NULL DEFAULT 'candidate',
    confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    version INTEGER NOT NULL DEFAULT 1, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, namespace, id)
);
CREATE INDEX kg_entity_lookup ON kg_entities(user_id, namespace, entity_type, name_key);

CREATE TABLE kg_relations (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, id TEXT NOT NULL,
    subject_id TEXT NOT NULL, predicate TEXT NOT NULL, object_id TEXT NOT NULL,
    confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    status TEXT NOT NULL DEFAULT 'candidate', valid_from TEXT, valid_to TEXT,
    observed_at TEXT NOT NULL, superseded_by TEXT, version INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, namespace, id),
    FOREIGN KEY (user_id, namespace, subject_id) REFERENCES kg_entities,
    FOREIGN KEY (user_id, namespace, object_id) REFERENCES kg_entities,
    FOREIGN KEY (user_id, namespace, superseded_by) REFERENCES kg_relations,
    CHECK (valid_from IS NULL OR valid_from <> ''),
    CHECK (valid_to IS NULL OR valid_from IS NULL OR valid_from < valid_to)
);
CREATE UNIQUE INDEX kg_relation_identity ON kg_relations
    (user_id, namespace, subject_id, predicate, object_id, COALESCE(valid_from, ''));
CREATE INDEX kg_incoming ON kg_relations(user_id, namespace, object_id, predicate);

CREATE TABLE knowledge_evidence (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, evidence_id TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('profile','memory','entity','relation')),
    target_id TEXT NOT NULL, target_version INTEGER NOT NULL,
    PRIMARY KEY (user_id, namespace, target_kind, target_id, target_version, evidence_id),
    FOREIGN KEY (user_id, namespace, evidence_id) REFERENCES evidence
);
CREATE INDEX knowledge_by_source ON knowledge_evidence(user_id, namespace, evidence_id);

CREATE TABLE knowledge_operations (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, operation_id TEXT NOT NULL,
    request_hash BLOB NOT NULL, target_kind TEXT NOT NULL, target_id TEXT NOT NULL,
    evidence_id TEXT NOT NULL,
    PRIMARY KEY (user_id, namespace, operation_id)
);
CREATE TABLE knowledge_outbox (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, evidence_id TEXT NOT NULL,
    job_kind TEXT NOT NULL, extractor_version TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    available_at TEXT NOT NULL DEFAULT '1970-01-01T00:00:00.000Z',
    lease_token TEXT,
    lease_until TEXT,
    last_error TEXT,
    completed_at TEXT,
    PRIMARY KEY (user_id, namespace, evidence_id, job_kind, extractor_version),
    FOREIGN KEY (user_id, namespace, evidence_id) REFERENCES evidence
);
CREATE INDEX knowledge_outbox_ready ON knowledge_outbox(
    user_id, namespace, state, available_at, lease_until
);
CREATE TABLE knowledge_tombstones (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL, evidence_id TEXT NOT NULL, deleted_at TEXT NOT NULL,
    PRIMARY KEY (user_id, namespace, target_kind, target_id, evidence_id)
);

CREATE VIEW live_sources AS
SELECT k.*, e.excerpt, e.observed_at FROM knowledge_evidence k
JOIN evidence e ON (e.user_id,e.namespace,e.id)=(k.user_id,k.namespace,k.evidence_id)
WHERE e.deleted_at IS NULL AND NOT EXISTS (
    SELECT 1 FROM knowledge_tombstones t WHERE (t.user_id,t.namespace)=(k.user_id,k.namespace)
    AND ((t.target_kind,t.target_id)=(k.target_kind,k.target_id)
      OR (t.target_kind='evidence' AND t.target_id=k.evidence_id))
);

CREATE VIEW live_entities AS
SELECT e.* FROM kg_entities e WHERE e.status='active' AND EXISTS (
    SELECT 1 FROM live_sources s WHERE s.target_kind='entity'
    AND (s.user_id,s.namespace,s.target_id,s.target_version)=(e.user_id,e.namespace,e.id,e.version)
);

CREATE VIEW live_relations AS
SELECT r.* FROM kg_relations r
JOIN live_entities a ON (a.user_id,a.namespace,a.id)=(r.user_id,r.namespace,r.subject_id)
JOIN live_entities b ON (b.user_id,b.namespace,b.id)=(r.user_id,r.namespace,r.object_id)
WHERE r.status='active'
AND (r.valid_from IS NULL OR r.valid_from<=strftime('%Y-%m-%dT%H:%M:%fZ','now'))
AND (r.valid_to IS NULL OR r.valid_to>strftime('%Y-%m-%dT%H:%M:%fZ','now'))
AND EXISTS (SELECT 1 FROM live_sources s WHERE s.target_kind='relation'
    AND (s.user_id,s.namespace,s.target_id,s.target_version)=(r.user_id,r.namespace,r.id,r.version));
