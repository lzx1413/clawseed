//! Remote tool implementation for Android integration PoC.
//!
//! Wraps a remote tool registered via WebSocket as a clawseed [`Tool`],
//! delegating execution to the WebSocket client (e.g., Android Kotlin UI).
//!
//! Pattern follows `node_tool.rs`: uses oneshot channel for async request/response.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use clawseed_api::tool::{ContentBlock, MediaReference, Tool, ToolPresentation, ToolResult};
use clawseed_api::tool_context::ToolContext;
use tokio::sync::{mpsc, oneshot};

use crate::session_backend::SessionBackend;

/// Default timeout for remote tool invocations (30 seconds).
const REMOTE_TOOL_TIMEOUT_SECS: u64 = 30;

/// Specification for a remote tool registered by WebSocket client.
/// Re-exported from ws.rs for convenience.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RemoteToolSpec {
    /// Tool name (must match agent's tool invocation)
    pub name: String,
    /// Human-readable description for the LLM
    pub description: String,
    /// JSON schema for parameters
    pub parameters: serde_json::Value,
}

/// Request from RemoteTool to ws.rs to invoke a remote tool on the WebSocket client.
pub struct RemoteToolRequest {
    /// Unique call ID for correlation
    pub call_id: String,
    /// Tool name to invoke
    pub tool_name: String,
    /// Arguments for the tool
    pub args: serde_json::Value,
    /// Channel to send the result back to the tool execution
    pub response_tx: oneshot::Sender<RemoteToolResult>,
}

/// Result returned from WebSocket client after executing a remote tool.
#[derive(Debug)]
pub struct RemoteToolResult {
    /// Whether execution succeeded
    pub success: bool,
    /// Output from the tool
    pub output: String,
    /// Optional error message
    pub error: Option<String>,
    /// Structured media or other rich content returned by the remote tool.
    pub presentation: Option<ToolPresentation>,
    /// Media ids uploaded by the client, mapped to presentation-relative paths.
    pub assets: Vec<RemoteToolAsset>,
}

/// A remote tool artifact reference (protocol v2).
///
/// The client uploads bytes to `POST /api/sessions/{id}/media` first and only
/// sends the resulting opaque id here; inline base64 payloads are retired.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RemoteToolAsset {
    /// Presentation-relative path this artifact belongs to.
    pub path: String,
    /// Opaque media id (`med_*`) owned by the current session.
    pub media_id: String,
}

/// Handle shared between ws.rs and RemoteTool instances.
///
/// Contains the channel for sending tool invocation requests to the WebSocket
/// handler, and the registered tool specs for building Tool instances.
#[derive(Clone)]
pub struct RemoteToolRegistryHandle {
    /// Channel to send tool invocation requests to ws.rs
    pub request_tx: mpsc::Sender<RemoteToolRequest>,
    /// Registered tool specs, updated when client sends register_tools
    pub specs: HashMap<String, RemoteToolSpec>,
    /// Session-owned asset storage used to materialize remote tool artifacts.
    pub asset_store: Option<Arc<dyn SessionBackend>>,
}

impl RemoteToolRegistryHandle {
    /// Create a new handle with the given request channel.
    pub fn new(request_tx: mpsc::Sender<RemoteToolRequest>) -> Self {
        Self {
            request_tx,
            specs: HashMap::new(),
            asset_store: None,
        }
    }

    /// Register a tool spec.
    pub fn register(&mut self, spec: RemoteToolSpec) {
        self.specs.insert(spec.name.clone(), spec);
    }

    /// Get the number of registered tools.
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    /// Check if no tools are registered.
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    /// Build RemoteTool instances from registered specs.
    pub fn build_tools(self: &Arc<Self>) -> Vec<Box<dyn Tool>> {
        self.specs
            .values()
            .map(|spec| {
                Box::new(RemoteTool::new(
                    spec.name.clone(),
                    spec.description.clone(),
                    spec.parameters.clone(),
                    Arc::clone(self),
                )) as Box<dyn Tool>
            })
            .collect()
    }
}

/// A clawseed [`Tool`] backed by a WebSocket client.
///
/// When executed, sends a request to the WebSocket handler which forwards
/// `tool_call_request` to the client. Waits for `tool_result` response.
pub struct RemoteTool {
    /// Tool name
    name: String,
    /// Human-readable description
    description: String,
    /// JSON schema for parameters
    parameters: serde_json::Value,
    /// Handle for sending requests to ws.rs
    handle: Arc<RemoteToolRegistryHandle>,
}

impl RemoteTool {
    /// Create a new remote tool wrapper.
    pub fn new(
        name: String,
        description: String,
        parameters: serde_json::Value,
        handle: Arc<RemoteToolRegistryHandle>,
    ) -> Self {
        Self {
            name,
            description,
            parameters,
            handle,
        }
    }
}

#[async_trait]
impl Tool for RemoteTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> serde_json::Value {
        self.parameters.clone()
    }

    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &dyn ToolContext,
    ) -> anyhow::Result<ToolResult> {
        let call_id = uuid::Uuid::new_v4().to_string();
        let (response_tx, response_rx) = oneshot::channel();

        let request = RemoteToolRequest {
            call_id,
            tool_name: self.name.clone(),
            args,
            response_tx,
        };

        // Send request to ws.rs handler
        if self.handle.request_tx.send(request).await.is_err() {
            return Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: String::new(),
                error: Some("WebSocket handler not available".into()),
                presentation: None,
            });
        }

        // Wait for response with timeout
        match tokio::time::timeout(Duration::from_secs(REMOTE_TOOL_TIMEOUT_SECS), response_rx).await
        {
            Ok(Ok(result)) => {
                let mut result = result;
                materialize_remote_media(&self.handle, ctx, &mut result).await?;
                Ok(ToolResult {
                    media: Vec::new(),
                    success: result.success,
                    output: result.output,
                    error: result.error,
                    presentation: result.presentation,
                })
            }
            Ok(Err(_)) => Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: String::new(),
                error: Some("Response channel closed".into()),
                presentation: None,
            }),
            Err(_) => Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: String::new(),
                error: Some(format!(
                    "Timeout waiting for remote tool response after {REMOTE_TOOL_TIMEOUT_SECS}s"
                )),
                presentation: None,
            }),
        }
    }
}

async fn materialize_remote_media(
    handle: &RemoteToolRegistryHandle,
    ctx: &dyn ToolContext,
    result: &mut RemoteToolResult,
) -> anyhow::Result<()> {
    let Some(mut presentation) = result.presentation.take() else {
        return Ok(());
    };
    let mut refs = Vec::new();
    for block in &presentation.blocks {
        match block {
            ContentBlock::Image { media, .. } => refs.push(("image", media)),
            ContentBlock::Audio { media, .. } => refs.push(("audio", media)),
            ContentBlock::Video { media, .. } => refs.push(("video", media)),
            ContentBlock::Link {
                thumbnail: Some(media),
                ..
            } => refs.push(("image", media)),
            ContentBlock::SearchResults { items, .. } => refs.extend(
                items
                    .iter()
                    .filter_map(|item| item.thumbnail.as_ref().map(|media| ("image", media))),
            ),
            _ => (),
        }
    }
    let path_refs: Vec<_> = refs
        .iter()
        .filter_map(|(kind, media)| {
            media
                .path
                .as_ref()
                .map(|path| (*kind, path.clone(), media.mime_type.clone()))
        })
        .collect();
    if path_refs.is_empty() {
        presentation.validate()?;
        result.presentation = Some(presentation);
        return Ok(());
    }

    let backend = handle
        .asset_store
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Media storage unavailable for remote tool output"))?
        .clone();
    let user = ctx
        .user_context()
        .ok_or_else(|| anyhow::anyhow!("Missing session identity"))?;
    let session_id = user
        .session_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Missing session ID"))?;
    let session_key = format!("gw_{session_id}");
    let mut replacements = HashMap::new();
    for (kind, path, declared_mime) in path_refs {
        if replacements.contains_key(&path) {
            continue;
        }
        let asset = result
            .assets
            .iter()
            .find(|asset| asset.path == path)
            .ok_or_else(|| anyhow::anyhow!("Remote media id missing for path: {path}"))?;
        let media_id = asset.media_id.clone();
        let backend_for_call = backend.clone();
        let session_key_for_call = session_key.clone();
        let user_id = user.user_id.clone();
        // Resolve through the session-scoped store: this both authorizes the
        // id and yields the authoritative kind/MIME metadata.
        let resolved = tokio::task::spawn_blocking(move || {
            backend_for_call.open_media(&session_key_for_call, &user_id, &media_id)
        })
        .await??;
        let (_, media) = resolved;
        if media.kind.as_str() != kind {
            anyhow::bail!("Remote media kind does not match its presentation for {path}");
        }
        if let Some(declared) = declared_mime.as_deref()
            && !declared.eq_ignore_ascii_case(&media.mime)
        {
            anyhow::bail!("Declared media MIME does not match uploaded media for {path}");
        }
        replacements.insert(path, (media.media_id, media.mime));
    }

    for block in &mut presentation.blocks {
        match block {
            ContentBlock::Image { media, .. }
            | ContentBlock::Audio { media, .. }
            | ContentBlock::Video { media, .. } => replace_media(media, &replacements),
            ContentBlock::Link {
                thumbnail: Some(media),
                ..
            } => replace_media(media, &replacements),
            ContentBlock::SearchResults { items, .. } => {
                for item in items {
                    if let Some(media) = item.thumbnail.as_mut() {
                        replace_media(media, &replacements);
                    }
                }
            }
            _ => (),
        }
    }
    presentation.validate()?;
    result.presentation = Some(presentation);
    Ok(())
}

fn replace_media(media: &mut MediaReference, replacements: &HashMap<String, (String, String)>) {
    let Some(path) = media.path.as_ref() else {
        return;
    };
    let Some((asset_id, mime)) = replacements.get(path) else {
        return;
    };
    media.path = None;
    media.asset_id = Some(asset_id.clone());
    media.url = None;
    media.mime_type = Some(mime.clone());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_backend::SessionBackend;
    use crate::session_sqlite::SqliteSessionBackend;
    use clawseed_agent::context::AgentToolContext;
    use clawseed_api::tool_context::ToolContext;
    use clawseed_api::user_profile::UserContext;

    /// Minimal ToolContext stub for tests.
    struct StubToolContext;

    impl ToolContext for StubToolContext {
        fn workspace_dir(&self) -> &std::path::Path {
            static EMPTY: std::path::PathBuf = std::path::PathBuf::new();
            &EMPTY
        }
    }

    #[test]
    fn remote_tool_spec_deserialization() {
        let json = serde_json::json!({
            "name": "local_contacts",
            "description": "Query phone contacts",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Search keyword"}
                }
            }
        });
        let spec: RemoteToolSpec = serde_json::from_value(json).unwrap();
        assert_eq!(spec.name, "local_contacts");
        assert_eq!(spec.description, "Query phone contacts");
    }

    #[test]
    fn remote_tool_registry_handle_register() {
        let (tx, _rx) = mpsc::channel(32);
        let mut handle = RemoteToolRegistryHandle::new(tx);
        assert!(handle.is_empty());

        handle.register(RemoteToolSpec {
            name: "test_tool".into(),
            description: "Test".into(),
            parameters: serde_json::json!({"type": "object"}),
        });
        assert_eq!(handle.len(), 1);
    }

    #[tokio::test]
    async fn remote_tool_execute_timeout() {
        let (tx, mut rx) = mpsc::channel(32);
        let handle = Arc::new(RemoteToolRegistryHandle::new(tx));

        let tool = RemoteTool::new(
            "test".into(),
            "Test".into(),
            serde_json::json!({"type": "object"}),
            Arc::clone(&handle),
        );

        // Spawn task that receives the request but drops the response channel
        // (simulating client disconnect without responding)
        tokio::spawn(async move {
            // Receive the request but intentionally drop response_tx without sending
            let _ = rx.recv().await; // Receives request, response_tx gets dropped here
        });

        // The tool.execute() sends request, then waits on response_rx.
        // When the spawned task drops response_tx (by exiting the closure),
        // the oneshot channel closes and execute() receives an Err.
        let result = tool
            .execute(serde_json::json!({}), &StubToolContext)
            .await
            .unwrap();

        // When the spawned task drops response_tx, execute() gets Err from recv
        // and returns a ToolResult with error "Response channel closed"
        assert!(!result.success);
        assert!(result.error.unwrap().contains("Response channel closed"));
    }

    #[tokio::test]
    async fn remote_tool_execute_success() {
        let (tx, mut rx) = mpsc::channel(32);
        let handle = Arc::new(RemoteToolRegistryHandle::new(tx));

        let tool = RemoteTool::new(
            "test".into(),
            "Test".into(),
            serde_json::json!({"type": "object"}),
            Arc::clone(&handle),
        );

        // Spawn task that receives request and sends response
        tokio::spawn(async move {
            if let Some(req) = rx.recv().await {
                let _ = req.response_tx.send(RemoteToolResult {
                    success: true,
                    output: "success output".into(),
                    error: None,
                    presentation: None,
                    assets: Vec::new(),
                });
            }
        });

        let result = tool
            .execute(serde_json::json!({"arg": "value"}), &StubToolContext)
            .await
            .unwrap();
        assert!(result.success);
        assert_eq!(result.output, "success output");
        assert!(result.error.is_none());
    }

    #[tokio::test]
    async fn remote_tool_resolves_uploaded_media_before_returning_presentation() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = Arc::new(SqliteSessionBackend::new(tmp.path()).unwrap());
        backend
            .bind_session_user("gw_remote", crate::LOCAL_OWNER_USER_ID)
            .unwrap();
        let mut image_bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(2, 3))
            .write_to(
                &mut std::io::Cursor::new(&mut image_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        // Protocol v2: the client uploads first and only sends the opaque id.
        let uploaded = backend
            .admit_media_bytes(
                "gw_remote",
                crate::LOCAL_OWNER_USER_ID,
                Some("result.png"),
                Some("image/png"),
                &image_bytes,
            )
            .unwrap();
        let uploaded_id = uploaded.media_id.clone();

        let (tx, mut rx) = mpsc::channel(32);
        let mut raw_handle = RemoteToolRegistryHandle::new(tx);
        raw_handle.asset_store = Some(backend.clone());
        let handle = Arc::new(raw_handle);
        let tool = RemoteTool::new(
            "image_tool".into(),
            "Image tool".into(),
            serde_json::json!({"type": "object"}),
            handle,
        );
        tokio::spawn(async move {
            if let Some(req) = rx.recv().await {
                let presentation = ToolPresentation::new(vec![ContentBlock::Image {
                    media: MediaReference {
                        path: Some("outputs/result.png".into()),
                        asset_id: None,
                        url: None,
                        mime_type: Some("image/png".into()),
                        thumbnail_url: None,
                        width: None,
                        height: None,
                        duration_ms: None,
                    },
                    alt: Some("result".into()),
                }]);
                let _ = req.response_tx.send(RemoteToolResult {
                    success: true,
                    output: "ready".into(),
                    error: None,
                    presentation: Some(presentation),
                    assets: vec![RemoteToolAsset {
                        path: "outputs/result.png".into(),
                        media_id: uploaded_id,
                    }],
                });
            }
        });

        let ctx = AgentToolContext::new(
            tmp.path().into(),
            Some(UserContext {
                user_id: crate::LOCAL_OWNER_USER_ID.into(),
                session_id: Some("remote".into()),
                persona_id: None,
            }),
            None,
            None,
            vec![],
        );
        let result = tool.execute(serde_json::json!({}), &ctx).await.unwrap();
        let presentation = result.presentation.unwrap();
        let value = serde_json::to_value(&presentation).unwrap();
        let asset_id = value["blocks"][0]["media"]["asset_id"].as_str().unwrap();
        assert_eq!(asset_id, uploaded.media_id);
        assert!(value["blocks"][0]["media"].get("path").is_none());
        let (mut file, media) = backend
            .open_media("gw_remote", crate::LOCAL_OWNER_USER_ID, asset_id)
            .unwrap();
        let mut saved = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut saved).unwrap();
        assert_eq!(media.mime, "image/png");
        assert_eq!(saved, image_bytes);
    }

    #[tokio::test]
    async fn remote_tool_rejects_media_from_another_session() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = Arc::new(SqliteSessionBackend::new(tmp.path()).unwrap());
        backend
            .bind_session_user("gw_remote", crate::LOCAL_OWNER_USER_ID)
            .unwrap();
        backend
            .bind_session_user("gw_other", crate::LOCAL_OWNER_USER_ID)
            .unwrap();
        let png = {
            let mut bytes = Vec::new();
            image::DynamicImage::ImageRgb8(image::RgbImage::new(2, 2))
                .write_to(
                    &mut std::io::Cursor::new(&mut bytes),
                    image::ImageFormat::Png,
                )
                .unwrap();
            bytes
        };
        let foreign = backend
            .admit_media_bytes("gw_other", crate::LOCAL_OWNER_USER_ID, None, None, &png)
            .unwrap();

        let (tx, mut rx) = mpsc::channel(32);
        let mut raw_handle = RemoteToolRegistryHandle::new(tx);
        raw_handle.asset_store = Some(backend.clone());
        let handle = Arc::new(raw_handle);
        let tool = RemoteTool::new(
            "image_tool".into(),
            "Image tool".into(),
            serde_json::json!({"type": "object"}),
            handle,
        );
        let foreign_id = foreign.media_id.clone();
        tokio::spawn(async move {
            if let Some(req) = rx.recv().await {
                let presentation = ToolPresentation::new(vec![ContentBlock::Image {
                    media: MediaReference {
                        path: Some("outputs/result.png".into()),
                        asset_id: None,
                        url: None,
                        mime_type: None,
                        thumbnail_url: None,
                        width: None,
                        height: None,
                        duration_ms: None,
                    },
                    alt: None,
                }]);
                let _ = req.response_tx.send(RemoteToolResult {
                    success: true,
                    output: "ready".into(),
                    error: None,
                    presentation: Some(presentation),
                    assets: vec![RemoteToolAsset {
                        path: "outputs/result.png".into(),
                        media_id: foreign_id,
                    }],
                });
            }
        });
        let ctx = AgentToolContext::new(
            tmp.path().into(),
            Some(UserContext {
                user_id: crate::LOCAL_OWNER_USER_ID.into(),
                session_id: Some("remote".into()),
                persona_id: None,
            }),
            None,
            None,
            vec![],
        );
        let error = tool.execute(serde_json::json!({}), &ctx).await.unwrap_err();
        assert!(error.to_string().contains("unavailable"));
    }

    #[tokio::test]
    async fn remote_tool_execute_error_response() {
        let (tx, mut rx) = mpsc::channel(32);
        let handle = Arc::new(RemoteToolRegistryHandle::new(tx));

        let tool = RemoteTool::new(
            "test".into(),
            "Test".into(),
            serde_json::json!({"type": "object"}),
            Arc::clone(&handle),
        );

        // Spawn task that receives request and sends error
        tokio::spawn(async move {
            if let Some(req) = rx.recv().await {
                let _ = req.response_tx.send(RemoteToolResult {
                    success: false,
                    output: String::new(),
                    error: Some("Permission denied".into()),
                    presentation: None,
                    assets: Vec::new(),
                });
            }
        });

        let result = tool
            .execute(serde_json::json!({}), &StubToolContext)
            .await
            .unwrap();
        assert!(!result.success);
        assert_eq!(result.error.unwrap(), "Permission denied");
    }

    #[tokio::test]
    async fn remote_tool_execute_channel_closed() {
        let (tx, rx) = mpsc::channel(32);
        let handle = Arc::new(RemoteToolRegistryHandle::new(tx));

        let tool = RemoteTool::new(
            "test".into(),
            "Test".into(),
            serde_json::json!({"type": "object"}),
            Arc::clone(&handle),
        );

        // Drop receiver to close the channel
        drop(rx);

        let result = tool
            .execute(serde_json::json!({}), &StubToolContext)
            .await
            .unwrap();
        assert!(!result.success);
        assert!(result.error.unwrap().contains("not available"));
    }

    #[test]
    fn build_tools_from_handle() {
        let (tx, _rx) = mpsc::channel(32);
        let mut handle = RemoteToolRegistryHandle::new(tx);
        handle.register(RemoteToolSpec {
            name: "tool1".into(),
            description: "First tool".into(),
            parameters: serde_json::json!({"type": "object"}),
        });
        handle.register(RemoteToolSpec {
            name: "tool2".into(),
            description: "Second tool".into(),
            parameters: serde_json::json!({"type": "object"}),
        });

        let arc_handle = Arc::new(handle);
        let tools = arc_handle.build_tools();
        assert_eq!(tools.len(), 2);

        let names: Vec<&str> = tools.iter().map(|t| t.name()).collect();
        assert!(names.contains(&"tool1"));
        assert!(names.contains(&"tool2"));
    }
}
