//! read_image — admit a workspace image into session media.
//!
//! The tool never returns server-local paths or bytes: the image is snapshotted
//! into the content-addressed store and the result carries an opaque media id
//! plus metadata. Vision-capable models receive the pixels through the media
//! projection; other models receive a metadata placeholder.

use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::json;

/// Load an image file from the workspace as session media.
pub struct ReadImageTool;

impl ReadImageTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for ReadImageTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for ReadImageTool {
    fn name(&self) -> &str {
        "read_image"
    }

    fn description(&self) -> &str {
        "Load an image file (png/jpeg/webp/gif) from the workspace into session \
         media and return its media id. Use this to look at a generated or \
         downloaded image. The image becomes available to the user interface \
         and, on vision-capable models, to the model itself."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Image path. Relative paths resolve from the workspace; absolute paths must stay inside the session workspace."
                },
                "offloaded": {
                    "type": "boolean",
                    "description": "When true the image is shown to the user only and never sent to the model as pixels (default: false)."
                }
            },
            "required": ["path"]
        })
    }

    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &dyn ToolContext,
    ) -> anyhow::Result<ToolResult> {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing 'path' parameter"))?;
        let offloaded = args
            .get("offloaded")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let Some(admitter) = ctx.media_admitter() else {
            return Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: String::new(),
                error: Some("Media admission is unavailable in this runtime".into()),
                presentation: None,
            });
        };
        let path = std::path::PathBuf::from(path);
        let turn_id = ctx.turn_id().map(str::to_string);
        let snapshotted =
            tokio::task::spawn_blocking(move || admitter.snapshot_path(&path, turn_id.as_deref()))
                .await?;
        let mut media = match snapshotted {
            Ok(media) => media,
            Err(e) => {
                return Ok(ToolResult {
                    media: Vec::new(),
                    success: false,
                    output: String::new(),
                    error: Some(e.to_string()),
                    presentation: None,
                });
            }
        };
        media.offloaded = offloaded;
        // Metadata only: no server-local path ever reaches the model or UI.
        let output = format!("{} media_id={}", media.describe(), media.media_id);
        Ok(ToolResult {
            media: vec![media],
            success: true,
            output,
            error: None,
            presentation: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_and_schema_are_stable() {
        let tool = ReadImageTool::new();
        assert_eq!(tool.name(), "read_image");
        let schema = tool.parameters_schema();
        assert!(schema["properties"]["path"].is_object());
        assert!(schema["properties"]["offloaded"].is_object());
        assert_eq!(schema["required"], json!(["path"]));
    }

    #[tokio::test]
    async fn missing_admitter_reports_unavailable() {
        struct NoMedia;
        impl ToolContext for NoMedia {
            fn workspace_dir(&self) -> &std::path::Path {
                std::path::Path::new("/tmp")
            }
        }
        let result = ReadImageTool::new()
            .execute(json!({"path": "a.png"}), &NoMedia)
            .await
            .unwrap();
        assert!(!result.success);
        assert!(result.error.unwrap().contains("unavailable"));
    }
}
