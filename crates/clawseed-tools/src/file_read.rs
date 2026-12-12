use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::Value;

const MAX_FILE_SIZE_BYTES: u64 = 10 * 1024 * 1024;

pub struct FileReadTool;

impl FileReadTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for FileReadTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for FileReadTool {
    fn name(&self) -> &str {
        "file_read"
    }
    fn description(&self) -> &str {
        "Read the contents of a file"
    }
    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Path to the file" },
                "offset": { "type": "integer", "description": "Line offset to start from" },
                "limit": { "type": "integer", "description": "Maximum number of lines to read" }
            },
            "required": ["path"]
        })
    }
    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        // Path policy: relative paths stay in the workspace; absolute paths
        // must resolve inside the workspace or an allowed external root.
        let canonical = match crate::util_helpers::resolve_tool_path(
            ctx.workspace_dir(),
            ctx.allowed_roots(),
            ctx.writable_roots(),
            path,
            crate::util_helpers::PathAccess::Read,
        ) {
            Ok(c) => c,
            Err(e) => {
                return Ok(ToolResult {
                    media: Vec::new(),
                    success: false,
                    output: String::new(),
                    error: Some(e),
                    presentation: None,
                });
            }
        };

        let metadata = std::fs::metadata(&canonical)?;
        if metadata.len() > MAX_FILE_SIZE_BYTES {
            return Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: String::new(),
                error: Some(format!(
                    "File too large: {} bytes (max {})",
                    metadata.len(),
                    MAX_FILE_SIZE_BYTES
                )),
                presentation: None,
            });
        }

        let content = std::fs::read_to_string(&canonical)?;
        Ok(ToolResult {
            media: Vec::new(),
            success: true,
            output: content,
            error: None,
            presentation: None,
        })
    }
}
