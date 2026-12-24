//! Unified plugin authoring/inspection tool.
//!
//! Collapses `plugin_list`, `plugin_create`, and `plugin_validate` into one
//! `plugin` tool with an `action` selector.

use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use clawseed_config::schema::PluginsConfig;
use serde_json::{Value, json};
use std::path::PathBuf;

use crate::plugin_create::{PluginCreateTool, PluginListTool, PluginValidateTool};

pub struct PluginTool {
    list: PluginListTool,
    create: PluginCreateTool,
    validate: PluginValidateTool,
    validate_available: bool,
}

impl PluginTool {
    pub fn new(workspace_dir: PathBuf, config: PluginsConfig) -> Self {
        Self {
            list: PluginListTool::new(workspace_dir, config),
            create: PluginCreateTool::new(),
            validate: PluginValidateTool::new(),
            validate_available: crate::platform::plugin_runtime_available(),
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
impl Tool for PluginTool {
    fn name(&self) -> &str {
        "plugin"
    }

    fn description(&self) -> &str {
        "Inspect, scaffold, or validate local Python/Node.js CETP plugins. \
         Actions: list (installed plugins), create (scaffold a plugin), \
         validate (check a plugin manifest and entrypoint)."
    }

    fn parameters_schema(&self) -> Value {
        let mut actions = vec!["list", "create"];
        if self.validate_available {
            actions.push("validate");
        }
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": actions,
                    "description": "Operation to perform"
                },
                "plugin_id": { "type": "string", "description": "Lowercase plugin ID" },
                "language": { "type": "string", "enum": ["python", "node"], "description": "Plugin language (create)" },
                "description": { "type": "string", "description": "Plugin description (create)" },
                "tools": {
                    "type": "array",
                    "description": "Declared plugin tools (create)",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "description": { "type": "string" },
                            "parameters": { "type": "object" }
                        },
                        "required": ["name", "description"]
                    }
                },
                "overwrite": { "type": "boolean", "default": false },
                "workspace": { "type": "string", "enum": ["none", "read", "write", "fetch"], "default": "none" },
                "workspace_paths": { "type": "array", "items": { "type": "string" } },
                "media": { "type": "string", "enum": ["none", "read", "write"], "default": "none" }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let Some(action) = args.get("action").and_then(Value::as_str) else {
            return Ok(Self::failure(
                "Missing required parameter: action (list, create, or validate)",
            ));
        };
        match action {
            "list" => self.list.execute(args, ctx).await,
            "create" => self.create.execute(args, ctx).await,
            "validate" if self.validate_available => self.validate.execute(args, ctx).await,
            "validate" => Ok(Self::failure(
                "plugin validate requires a plugin runtime on this platform",
            )),
            other => Ok(Self::failure(format!(
                "Unknown plugin action '{other}'. Expected list, create, or validate."
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    struct DummyCtx;
    impl ToolContext for DummyCtx {
        fn workspace_dir(&self) -> &Path {
            Path::new("/tmp")
        }
    }

    #[test]
    fn schema_lists_actions() {
        let tool = PluginTool::new(PathBuf::from("/tmp"), PluginsConfig::default());
        assert_eq!(tool.name(), "plugin");
        let schema = tool.parameters_schema();
        let actions = schema["properties"]["action"]["enum"].as_array().unwrap();
        assert!(actions.iter().any(|v| v == "list"));
        assert!(actions.iter().any(|v| v == "create"));
    }

    #[tokio::test]
    async fn unknown_action_fails() {
        let tool = PluginTool::new(PathBuf::from("/tmp"), PluginsConfig::default());
        let result = tool
            .execute(json!({"action": "bogus"}), &DummyCtx)
            .await
            .unwrap();
        assert!(!result.success);
    }
}
