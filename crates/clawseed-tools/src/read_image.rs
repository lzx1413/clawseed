//! read_image — admit a workspace image into session media or load an existing
//! session image by media id.
//!
//! The tool never returns server-local paths or bytes: the image is snapped
//! into the content-addressed store (or referenced by its opaque id) and the
//! result carries a media id plus metadata. Vision-capable models receive the
//! pixels on the next request because `read_image` opts into model-visible
//! media; other models receive a metadata placeholder.

use async_trait::async_trait;
use clawseed_api::media::MediaKind;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::json;

/// Load an image file from the workspace or session media by id.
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

fn failed(message: String, media: Vec<clawseed_api::media::MediaRef>) -> ToolResult {
    ToolResult {
        media,
        success: false,
        output: String::new(),
        error: Some(message),
        presentation: None,
    }
}

#[async_trait]
impl Tool for ReadImageTool {
    fn name(&self) -> &str {
        "read_image"
    }

    fn description(&self) -> &str {
        "Load an image (png/jpeg/webp/gif) into session media and return its \
         media id. Pass either a workspace 'path' or an existing session \
         'media_id' produced by a plugin or earlier tool. Use this to inspect \
         a generated or processed image and confirm the result is reasonable: \
         the image is shown to the user and, on vision-capable models, its \
         pixels are attached to the next model request. Other models receive \
         metadata only."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Image path. Relative paths resolve from the workspace; absolute paths must stay inside the session workspace. Provide either path or media_id."
                },
                "media_id": {
                    "type": "string",
                    "description": "Existing session image id (med_* or wm_*) returned by a plugin or tool result. Provide either path or media_id."
                },
                "offloaded": {
                    "type": "boolean",
                    "description": "Path mode only: when true the image is shown to the user only and never sent to the model as pixels (default: false)."
                }
            }
        })
    }

    fn model_visible_media(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &dyn ToolContext,
    ) -> anyhow::Result<ToolResult> {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .filter(|value| !value.trim().is_empty());
        let media_id = args
            .get("media_id")
            .and_then(|v| v.as_str())
            .filter(|value| !value.trim().is_empty());
        let offloaded = args
            .get("offloaded")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        match (path, media_id) {
            (Some(_), Some(_)) => {
                return Ok(failed(
                    "Provide either 'path' or 'media_id', not both".into(),
                    Vec::new(),
                ));
            }
            (None, None) => {
                return Ok(failed(
                    "Missing 'path' or 'media_id' parameter".into(),
                    Vec::new(),
                ));
            }
            _ => {}
        }

        let Some(admitter) = ctx.media_admitter() else {
            return Ok(failed(
                "Media admission is unavailable in this runtime".into(),
                Vec::new(),
            ));
        };

        if let Some(media_id) = media_id {
            if offloaded {
                return Ok(failed(
                    "'offloaded' is only supported with 'path'".into(),
                    Vec::new(),
                ));
            }
            let id = media_id.to_string();
            let resolved = tokio::task::spawn_blocking(move || admitter.resolve(&id)).await?;
            let media = match resolved {
                Ok((_file, media)) => media,
                Err(error) => return Ok(failed(error.to_string(), Vec::new())),
            };
            if media.kind != MediaKind::Image {
                return Ok(failed(
                    "media_id does not reference an image".into(),
                    Vec::new(),
                ));
            }
            if media.offloaded {
                return Ok(failed(
                    "offloaded image has no retained bytes to inspect".into(),
                    Vec::new(),
                ));
            }
            // Metadata only: no server-local path ever reaches the model or UI.
            let output = format!("{} media_id={}", media.describe(), media.media_id);
            return Ok(ToolResult {
                media: vec![media],
                success: true,
                output,
                error: None,
                presentation: None,
            });
        }

        let path = std::path::PathBuf::from(path.expect("checked path present"));
        let turn_id = ctx.turn_id().map(str::to_string);
        let snapshotted =
            tokio::task::spawn_blocking(move || admitter.snapshot_path(&path, turn_id.as_deref()))
                .await?;
        let mut media = match snapshotted {
            Ok(media) => media,
            Err(e) => return Ok(failed(e.to_string(), Vec::new())),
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
    use clawseed_api::media::{MediaAdmitter, MediaError, MediaPage, MediaRef};
    use std::sync::Arc;

    struct StubMedia {
        media: MediaRef,
    }

    impl MediaAdmitter for StubMedia {
        fn admit_bytes(
            &self,
            _name: Option<&str>,
            _declared_mime: Option<&str>,
            _bytes: &[u8],
        ) -> Result<MediaRef, MediaError> {
            Err(MediaError::Invalid("unused".into()))
        }

        fn snapshot_path(
            &self,
            _path: &std::path::Path,
            _turn_id: Option<&str>,
        ) -> Result<MediaRef, MediaError> {
            Err(MediaError::Invalid("unused".into()))
        }

        fn read_page(
            &self,
            _media_id: &str,
            _start: u64,
            _count: u64,
        ) -> Result<MediaPage, MediaError> {
            Err(MediaError::Invalid("unused".into()))
        }

        fn admit_file(
            &self,
            _path: &std::path::Path,
            _name: Option<&str>,
            _declared_mime: Option<&str>,
        ) -> Result<MediaRef, MediaError> {
            Err(MediaError::Invalid("unused".into()))
        }

        fn admit_workspace_file(
            &self,
            _root: &std::path::Path,
            _path: &std::path::Path,
            _turn_id: Option<&str>,
        ) -> Result<MediaRef, MediaError> {
            Err(MediaError::Invalid("unused".into()))
        }

        fn resolve(&self, media_id: &str) -> Result<(std::fs::File, MediaRef), MediaError> {
            if self.media.media_id == media_id {
                // Use a real file handle so the stub behaves like a store.
                let path = std::env::temp_dir().join(format!("clawseed-stub-{media_id}"));
                std::fs::write(&path, b"png")
                    .map_err(|error| MediaError::StorageFailed(error.to_string()))?;
                let file = std::fs::File::open(path)
                    .map_err(|error| MediaError::StorageFailed(error.to_string()))?;
                Ok((file, self.media.clone()))
            } else {
                Err(MediaError::NotFound)
            }
        }
    }

    struct Ctx(Option<Arc<dyn MediaAdmitter>>);

    impl ToolContext for Ctx {
        fn workspace_dir(&self) -> &std::path::Path {
            std::path::Path::new("/tmp")
        }

        fn media_admitter(&self) -> Option<Arc<dyn MediaAdmitter>> {
            self.0.clone()
        }
    }

    fn sample_media(kind: MediaKind) -> MediaRef {
        MediaRef {
            media_id: "med_edges".into(),
            kind,
            mime: "image/png".into(),
            bytes: 3,
            width: Some(640),
            height: Some(480),
            duration_ms: None,
            name: "edges.png".into(),
            sha256: "abc".into(),
            offloaded: false,
        }
    }

    #[test]
    fn name_and_schema_are_stable() {
        let tool = ReadImageTool::new();
        assert_eq!(tool.name(), "read_image");
        assert!(tool.model_visible_media());
        let schema = tool.parameters_schema();
        assert!(schema["properties"]["path"].is_object());
        assert!(schema["properties"]["media_id"].is_object());
        assert!(schema["properties"]["offloaded"].is_object());
        assert!(schema.get("required").is_none());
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

    #[tokio::test]
    async fn media_id_loads_existing_session_image_without_snapshotting() {
        let admitter: Arc<dyn MediaAdmitter> = Arc::new(StubMedia {
            media: sample_media(MediaKind::Image),
        });
        let result = ReadImageTool::new()
            .execute(json!({"media_id": "med_edges"}), &Ctx(Some(admitter)))
            .await
            .unwrap();
        assert!(result.success, "{:?}", result.error);
        assert_eq!(result.media.len(), 1);
        assert_eq!(result.media[0].media_id, "med_edges");
        assert_eq!(
            result.output,
            "[image: edges.png, 640x480] media_id=med_edges"
        );
    }

    #[tokio::test]
    async fn media_id_rejects_foreign_and_non_image_media() {
        let image: Arc<dyn MediaAdmitter> = Arc::new(StubMedia {
            media: sample_media(MediaKind::Image),
        });
        let foreign = ReadImageTool::new()
            .execute(json!({"media_id": "med_other"}), &Ctx(Some(image)))
            .await
            .unwrap();
        assert!(!foreign.success);

        let doc: Arc<dyn MediaAdmitter> = Arc::new(StubMedia {
            media: sample_media(MediaKind::Document),
        });
        let non_image = ReadImageTool::new()
            .execute(json!({"media_id": "med_edges"}), &Ctx(Some(doc)))
            .await
            .unwrap();
        assert!(!non_image.success);
        assert!(non_image.error.unwrap().contains("image"));
    }

    #[tokio::test]
    async fn path_and_media_id_are_mutually_exclusive() {
        let admitter: Arc<dyn MediaAdmitter> = Arc::new(StubMedia {
            media: sample_media(MediaKind::Image),
        });
        let result = ReadImageTool::new()
            .execute(
                json!({"path": "a.png", "media_id": "med_edges"}),
                &Ctx(Some(admitter)),
            )
            .await
            .unwrap();
        assert!(!result.success);
        assert!(result.error.unwrap().contains("not both"));
    }
}
