//! Manual knowledge capture and one-hop graph lookup.
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use clawseed_api::knowledge::{ENTITY_TYPES, KnowledgeScope, KnowledgeStore, PREDICATES};
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub struct KnowledgeTool {
    store: Arc<dyn KnowledgeStore>,
}

impl KnowledgeTool {
    pub fn new(store: Arc<dyn KnowledgeStore>) -> Self {
        Self { store }
    }

    async fn run(&self, mut args: Value, ctx: &dyn ToolContext) -> Result<Value> {
        let user = ctx
            .user_context()
            .context("knowledge requires a user identity")?;
        let scope = KnowledgeScope {
            user_id: user.user_id.clone(),
            namespace: ctx.knowledge_namespace().to_owned(),
        };
        let fields = args
            .as_object_mut()
            .context("expected knowledge arguments")?;
        let action = fields.remove("action").context("missing action")?;
        match action.as_str() {
            Some("capture") => Ok(json!(
                self.store
                    .capture(&scope, serde_json::from_value(args)?)
                    .await?
            )),
            Some("relate") => Ok(json!(
                self.store
                    .relate(&scope, serde_json::from_value(args)?)
                    .await?
            )),
            Some("search") if fields.contains_key("neighbors_of") => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Expansion {
                    neighbors_of: String,
                    limit: Option<u32>,
                    #[serde(default)]
                    offset: u32,
                }
                let q: Expansion = serde_json::from_value(args)?;
                Ok(
                    json!({"relations":self.store.expand(&scope,q.neighbors_of,q.limit,q.offset).await?}),
                )
            }
            Some("search") => Ok(
                json!({"entities":self.store.search(&scope,serde_json::from_value(args)?).await?}),
            ),
            Some("graph_stats") => {
                ensure!(
                    fields.is_empty(),
                    "graph_stats takes no additional arguments"
                );
                Ok(json!(self.store.stats(&scope).await?))
            }
            _ => anyhow::bail!("unknown knowledge action"),
        }
    }
}

#[async_trait]
impl Tool for KnowledgeTool {
    fn name(&self) -> &str {
        "knowledge"
    }

    fn description(&self) -> &str {
        "Capture knowledge with evidence, find entities, link two entities using evidence, or count the visible graph. Reuse operation_id when retrying a write."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object","additionalProperties":false,"required":["action"],
            "properties":{
                "action":{"type":"string","enum":["capture","search","relate","graph_stats"]},
                "operation_id":{"type":"string","description":"Unique retry ID (capture/relate)"},
                "node_type":{"type":"string","enum":ENTITY_TYPES,"description":"Entity type (capture)"},
                "title":{"type":"string","description":"Entity title (capture)"},
                "content":{"type":"string","description":"Retained excerpt (capture)"},
                "query":{"type":"string","description":"Search names/excerpts"},
                "entity_id":{"type":"string","description":"Entity lookup"},
                "neighbors_of":{"type":"string","description":"Find an entity's relations"},
                "limit":{"type":"integer","minimum":1,"maximum":100},
                "offset":{"type":"integer","minimum":0},
                "from_id":{"type":"string","description":"Subject entity ID (relate)"},
                "to_id":{"type":"string","description":"Object entity ID (relate)"},
                "relation":{"type":"string","enum":PREDICATES},
                "evidence_id":{"type":"string","description":"Evidence source ID (relate)"},
                "valid_from":{"type":"string","format":"date-time"},
                "valid_to":{"type":"string","format":"date-time"}
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> Result<ToolResult> {
        Ok(match self.run(args, ctx).await {
            Ok(value) => ToolResult {
                media: Vec::new(),
                success: true,
                output: serde_json::to_string(&value)?,
                error: None,
                presentation: None,
            },
            Err(error) => ToolResult {
                media: Vec::new(),
                success: false,
                output: String::new(),
                error: Some(error.to_string()),
                presentation: None,
            },
        })
    }
}
