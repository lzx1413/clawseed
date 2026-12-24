//! Unified memory management tool.
//!
//! Collapses the separate store/update/forget/purge/export tools into a single
//! `memory` tool with an `action` selector so the model sees one compact
//! definition instead of five. `memory_recall` stays separate because it is a
//! read-only tool with its own approval classification.

use async_trait::async_trait;
use clawseed_api::memory_traits::Memory;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::memory_export::MemoryExportTool;
use crate::memory_forget::MemoryForgetTool;
use crate::memory_purge::MemoryPurgeTool;
use crate::memory_store::MemoryStoreTool;
use crate::memory_update::MemoryUpdateTool;

pub struct MemoryTool {
    store: MemoryStoreTool,
    update: MemoryUpdateTool,
    forget: MemoryForgetTool,
    purge: MemoryPurgeTool,
    export: MemoryExportTool,
}

impl MemoryTool {
    pub fn new(memory: Arc<dyn Memory>) -> Self {
        Self {
            store: MemoryStoreTool::new(memory.clone()),
            update: MemoryUpdateTool::new(memory.clone()),
            forget: MemoryForgetTool::new(memory.clone()),
            purge: MemoryPurgeTool::new(memory.clone()),
            export: MemoryExportTool::new(memory),
        }
    }

    fn failure(error: impl Into<String>) -> ToolResult {
        ToolResult {
            media: Vec::new(),
            success: false,
            output: String::new(),
            error: Some(error.into()),
            presentation: None,
        }
    }
}

#[async_trait]
impl Tool for MemoryTool {
    fn name(&self) -> &str {
        "memory"
    }

    fn description(&self) -> &str {
        "Create, update, delete, purge, or export long-term memories. \
         Actions: store (new key), update (existing key), forget (one key), \
         purge (namespace or session), export (JSON). Call memory_recall before \
         writing when a related record may exist. Do not store stable user \
         identity or preferences here; use user_profile tools. Default scope is \
         private; use public only when the user explicitly asks to share."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["store", "update", "forget", "purge", "export"],
                    "description": "store/update: key+content; forget: key; purge: namespace or session_id; export: optional filters"
                },
                "key": { "type": "string", "description": "Memory key (store/update/forget)" },
                "content": { "type": "string", "description": "Complete self-contained memory text" },
                "category": { "type": "string", "description": "core, daily, conversation, or custom" },
                "scope": {
                    "type": "string",
                    "enum": ["private", "public", "visible"],
                    "description": "private (default) or public; purge uses visible/public"
                },
                "keywords": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional 2-8 search keywords"
                },
                "namespace": { "type": "string", "description": "Purge/export namespace filter" },
                "session_id": { "type": "string", "description": "Purge/export session filter" },
                "since": { "type": "string", "description": "Export RFC 3339 lower bound" },
                "until": { "type": "string", "description": "Export RFC 3339 upper bound" }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let Some(action) = args.get("action").and_then(Value::as_str) else {
            return Ok(Self::failure(
                "Missing required parameter: action (store, update, forget, purge, or export)",
            ));
        };
        match action {
            "store" => self.store.execute(args, ctx).await,
            "update" => self.update.execute(args, ctx).await,
            "forget" => self.forget.execute(args, ctx).await,
            "purge" => self.purge.execute(args, ctx).await,
            "export" => self.export.execute(args, ctx).await,
            other => Ok(Self::failure(format!(
                "Unknown memory action '{other}'. Expected store, update, forget, purge, or export."
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_memory::none::NoneMemory;
    use std::path::Path;

    struct DummyCtx;
    impl ToolContext for DummyCtx {
        fn workspace_dir(&self) -> &Path {
            Path::new("/tmp")
        }
    }

    #[test]
    fn schema_declares_actions() {
        let tool = MemoryTool::new(Arc::new(NoneMemory::new()));
        assert_eq!(tool.name(), "memory");
        let schema = tool.parameters_schema();
        let actions = schema["properties"]["action"]["enum"].as_array().unwrap();
        assert_eq!(actions.len(), 5);
    }

    #[tokio::test]
    async fn missing_or_unknown_action_fails() {
        let tool = MemoryTool::new(Arc::new(NoneMemory::new()));
        let ctx = DummyCtx;
        let missing = tool.execute(json!({}), &ctx).await.unwrap();
        assert!(!missing.success);
        let unknown = tool
            .execute(json!({"action": "bogus"}), &ctx)
            .await
            .unwrap();
        assert!(!unknown.success);
    }
}
