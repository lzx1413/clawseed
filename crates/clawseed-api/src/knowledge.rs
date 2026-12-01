//! Manual knowledge capture and graph queries. Scope is supplied by the runtime.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub const LOCAL_OWNER_USER_ID: &str = "owner";
pub const PREDICATES: &[&str] = &[
    "participates_in",
    "uses",
    "depends_on",
    "owns",
    "located_at",
    "related_to",
    "influences",
    "completed_by",
    "blocked_by",
    "replaced_by",
];
pub const ENTITY_TYPES: &[&str] = &[
    "pattern",
    "decision",
    "lesson",
    "expert",
    "technology",
    "project",
    "task",
    "person",
    "device",
    "location",
    "tool",
];

#[derive(Clone)]
pub struct KnowledgeScope {
    pub user_id: String,
    /// Writable namespace assigned to this persona. Reads also include this user's public namespace.
    pub namespace: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub operation_id: String,
    pub node_type: String,
    pub title: String,
    pub content: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relate {
    pub operation_id: String,
    pub from_id: String,
    pub relation: String,
    pub to_id: String,
    pub evidence_id: String,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MutationResult {
    pub id: String,
    pub evidence_id: String,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct EntityQuery {
    pub query: String,
    pub entity_id: Option<String>,
    pub limit: Option<u32>,
    pub offset: u32,
}

#[derive(Serialize)]
pub struct Evidence {
    pub id: String,
    pub excerpt: String,
    pub observed_at: String,
}

#[derive(Serialize)]
pub struct Entity {
    pub id: String,
    pub namespace: String,
    pub node_type: String,
    pub title: String,
    pub evidence: Evidence,
}

#[derive(Serialize)]
pub struct Relation {
    pub id: String,
    pub from_id: String,
    pub relation: String,
    pub to_id: String,
    pub evidence_ids: Vec<String>,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
}

#[derive(Serialize)]
pub struct GraphStats {
    pub entities: u64,
    pub relations: u64,
}

#[async_trait]
pub trait KnowledgeStore: Send + Sync {
    async fn capture(&self, scope: &KnowledgeScope, cmd: Capture)
    -> anyhow::Result<MutationResult>;
    async fn relate(&self, scope: &KnowledgeScope, cmd: Relate) -> anyhow::Result<MutationResult>;
    async fn search(
        &self,
        scope: &KnowledgeScope,
        query: EntityQuery,
    ) -> anyhow::Result<Vec<Entity>>;
    async fn expand(
        &self,
        scope: &KnowledgeScope,
        entity_id: String,
        limit: Option<u32>,
        offset: u32,
    ) -> anyhow::Result<Vec<Relation>>;
    async fn stats(&self, scope: &KnowledgeScope) -> anyhow::Result<GraphStats>;
}
