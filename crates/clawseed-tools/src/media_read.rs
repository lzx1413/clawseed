//! media_read — server-side paginated reading of admitted text documents.
//!
//! Replaces the old client-backed `attachment_read`: the bytes live in the
//! gateway media store, so reading no longer requires the originating Android
//! client to be online. Offsets count Unicode code points and ranges are
//! zero-based, end-exclusive.

use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::json;

/// Default page size in characters.
const DEFAULT_COUNT: u64 = 8_000;
/// Hard ceiling regardless of what the caller requests.
const MAX_COUNT: u64 = 200_000;

/// Read a text document page by media id.
pub struct MediaReadTool;

impl MediaReadTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MediaReadTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for MediaReadTool {
    fn name(&self) -> &str {
        "media_read"
    }

    fn description(&self) -> &str {
        "Read a text document (txt/md/csv) admitted to session media by media \
         id. Returns a JSON page with content, start, next, eof and \
         total_chars. Offsets are zero-based Unicode code-point counts; \
         continue with start=next until eof=true. Binary documents (pdf/docx) \
         are not paginated here; use a dedicated extractor such as pdf_read."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "media_id": {
                    "type": "string",
                    "description": "Media id (med_* or wm_*) of an admitted text document."
                },
                "start": {
                    "type": "integer",
                    "description": "Zero-based character offset to start from (default: 0).",
                    "minimum": 0
                },
                "count": {
                    "type": "integer",
                    "description": "Maximum characters to return (default: 8000, max: 200000).",
                    "minimum": 1,
                    "maximum": 200000
                }
            },
            "required": ["media_id"]
        })
    }

    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &dyn ToolContext,
    ) -> anyhow::Result<ToolResult> {
        let media_id = args
            .get("media_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing 'media_id' parameter"))?
            .to_string();
        let start = args.get("start").and_then(|v| v.as_u64()).unwrap_or(0);
        let count = args
            .get("count")
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_COUNT)
            .clamp(1, MAX_COUNT);

        let Some(admitter) = ctx.media_admitter() else {
            return Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: String::new(),
                error: Some("Media admission is unavailable in this runtime".into()),
                presentation: None,
            });
        };
        let paged =
            tokio::task::spawn_blocking(move || admitter.read_page(&media_id, start, count))
                .await?;
        match paged {
            Ok(page) => Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output: serde_json::to_string(&page)?,
                error: None,
                presentation: None,
            }),
            Err(e) => Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: String::new(),
                error: Some(e.to_string()),
                presentation: None,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_and_schema_are_stable() {
        let tool = MediaReadTool::new();
        assert_eq!(tool.name(), "media_read");
        let schema = tool.parameters_schema();
        assert!(schema["properties"]["media_id"].is_object());
        assert_eq!(schema["required"], json!(["media_id"]));
    }

    #[tokio::test]
    async fn missing_admitter_reports_unavailable() {
        struct NoMedia;
        impl ToolContext for NoMedia {
            fn workspace_dir(&self) -> &std::path::Path {
                std::path::Path::new("/tmp")
            }
        }
        let result = MediaReadTool::new()
            .execute(json!({"media_id": "med_x"}), &NoMedia)
            .await
            .unwrap();
        assert!(!result.success);
        assert!(result.error.unwrap().contains("unavailable"));
    }
}
