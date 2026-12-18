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
use parking_lot::Mutex;
use tokio::sync::{mpsc, oneshot, watch};

use crate::session_backend::SessionBackend;

/// Default timeout for remote tool invocations (30 seconds).
const REMOTE_TOOL_TIMEOUT_SECS: u64 = 30;
/// Default wait for a provider to come online before failing a remote tool call.
const DEFAULT_AVAILABILITY_WAIT_SECS: u64 = 5;

/// Opaque per-connection identity used to bind remote tool providers.
pub type ConnectionId = u64;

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

/// Dispatches remote tool calls to the WebSocket connection that provides them.
///
/// A session may have several live connections. Each connection owns its tool
/// specs and request channel; routing prefers the connection that initiated the
/// current turn, then the most recent registration. Once a call is sent to a
/// specific connection it is never re-dispatched to another provider.
pub struct RemoteToolHub {
    inner: Mutex<HubInner>,
    generation: watch::Sender<u64>,
    wait_timeout: Duration,
}

struct HubInner {
    providers: HashMap<ConnectionId, ProviderEntry>,
    next_order: u64,
    asset_store: Option<Arc<dyn SessionBackend>>,
}

struct ProviderEntry {
    order: u64,
    specs: HashMap<String, RemoteToolSpec>,
    tx: mpsc::Sender<RemoteToolRequest>,
}

enum DispatchError {
    NotConnected,
}

impl RemoteToolHub {
    pub fn new(asset_store: Option<Arc<dyn SessionBackend>>) -> Self {
        let wait_secs = std::env::var("CLAWSEED_REMOTE_TOOL_WAIT_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|&secs| secs > 0)
            .unwrap_or(DEFAULT_AVAILABILITY_WAIT_SECS);
        Self::with_wait_timeout(asset_store, Duration::from_secs(wait_secs))
    }

    pub fn with_wait_timeout(
        asset_store: Option<Arc<dyn SessionBackend>>,
        wait_timeout: Duration,
    ) -> Self {
        let (generation, _) = watch::channel(0u64);
        Self {
            inner: Mutex::new(HubInner {
                providers: HashMap::new(),
                next_order: 1,
                asset_store,
            }),
            generation,
            wait_timeout,
        }
    }

    fn bump_generation(&self) {
        self.generation.send_modify(|generation| *generation += 1);
    }

    /// Replace the tool specs registered by [connection_id].
    pub fn register_tools(
        &self,
        connection_id: ConnectionId,
        specs: Vec<RemoteToolSpec>,
        tx: mpsc::Sender<RemoteToolRequest>,
    ) {
        let mut inner = self.inner.lock();
        let order = inner.next_order;
        inner.next_order += 1;
        let mut merged = inner
            .providers
            .remove(&connection_id)
            .map(|provider| provider.specs)
            .unwrap_or_default();
        for spec in specs {
            merged.insert(spec.name.clone(), spec);
        }
        inner.providers.insert(
            connection_id,
            ProviderEntry {
                order,
                specs: merged,
                tx,
            },
        );
        drop(inner);
        self.bump_generation();
    }

    /// Remove [connection_id]'s providers and return tool names that no other
    /// connection in this session still provides.
    pub fn unregister_connection(&self, connection_id: ConnectionId) -> Vec<String> {
        let mut inner = self.inner.lock();
        let Some(entry) = inner.providers.remove(&connection_id) else {
            return Vec::new();
        };
        let mut orphaned = Vec::new();
        for name in entry.specs.keys() {
            if !inner
                .providers
                .values()
                .any(|provider| provider.specs.contains_key(name))
            {
                orphaned.push(name.clone());
            }
        }
        drop(inner);
        self.bump_generation();
        orphaned
    }

    /// Tool specs registered by one connection (used by `get_registered_tools`).
    pub fn connection_tools(&self, connection_id: ConnectionId) -> Vec<RemoteToolSpec> {
        let inner = self.inner.lock();
        inner
            .providers
            .get(&connection_id)
            .map(|provider| provider.specs.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Union of every online provider's specs; the latest registration wins on
    /// name conflicts.
    pub fn current_specs(&self) -> Vec<RemoteToolSpec> {
        let inner = self.inner.lock();
        let mut ordered: Vec<(&ProviderEntry, &RemoteToolSpec)> = inner
            .providers
            .values()
            .flat_map(|provider| provider.specs.values().map(move |spec| (provider, spec)))
            .collect();
        ordered.sort_by_key(|(provider, spec)| (spec.name.clone(), provider.order));
        let mut specs: HashMap<String, RemoteToolSpec> = HashMap::new();
        for (_, spec) in ordered {
            specs.insert(spec.name.clone(), spec.clone());
        }
        let mut specs: Vec<RemoteToolSpec> = specs.into_values().collect();
        specs.sort_by(|left, right| left.name.cmp(&right.name));
        specs
    }

    pub fn is_empty(&self) -> bool {
        self.inner
            .lock()
            .providers
            .values()
            .all(|p| p.specs.is_empty())
    }

    pub fn build_tools(self: &Arc<Self>, preferred: Option<ConnectionId>) -> Vec<Box<dyn Tool>> {
        self.current_specs()
            .into_iter()
            .map(|spec| {
                Box::new(RemoteTool::from_hub(
                    spec.name,
                    spec.description,
                    spec.parameters,
                    Arc::clone(self),
                    preferred,
                )) as Box<dyn Tool>
            })
            .collect()
    }

    fn asset_store(&self) -> Option<Arc<dyn SessionBackend>> {
        self.inner.lock().asset_store.clone()
    }

    fn choose_provider(
        &self,
        tool_name: &str,
        preferred: Option<ConnectionId>,
    ) -> Option<(ConnectionId, mpsc::Sender<RemoteToolRequest>)> {
        let inner = self.inner.lock();
        let candidates: Vec<(ConnectionId, u64, &mpsc::Sender<RemoteToolRequest>)> = inner
            .providers
            .iter()
            .filter(|(_, provider)| provider.specs.contains_key(tool_name))
            .map(|(id, provider)| (*id, provider.order, &provider.tx))
            .collect();
        if let Some(preferred) = preferred
            && let Some((id, _, tx)) = candidates.iter().find(|(id, _, _)| *id == preferred)
        {
            return Some((*id, (*tx).clone()));
        }
        candidates
            .into_iter()
            .max_by_key(|(_, order, _)| *order)
            .map(|(id, _, tx)| (id, (*tx).clone()))
    }

    /// Pick a provider (waiting up to the configured window for one to appear)
    /// and send the request exactly once.
    async fn dispatch(
        &self,
        call_id: String,
        tool_name: &str,
        args: serde_json::Value,
        preferred: Option<ConnectionId>,
    ) -> Result<oneshot::Receiver<RemoteToolResult>, DispatchError> {
        let deadline = tokio::time::Instant::now() + self.wait_timeout;
        let mut generation = self.generation.subscribe();
        loop {
            if let Some((_connection_id, tx)) = self.choose_provider(tool_name, preferred) {
                let (response_tx, response_rx) = oneshot::channel();
                let request = RemoteToolRequest {
                    call_id: call_id.clone(),
                    tool_name: tool_name.to_string(),
                    args: args.clone(),
                    response_tx,
                };
                match tx.send(request).await {
                    Ok(()) => return Ok(response_rx),
                    Err(_) => {
                        // The provider went away before receiving the call;
                        // nothing was dispatched to it, so retry selection.
                        self.bump_generation();
                        continue;
                    }
                }
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(DispatchError::NotConnected);
            }
            if tokio::time::timeout(remaining, generation.changed())
                .await
                .is_err()
            {
                return Err(DispatchError::NotConnected);
            }
        }
    }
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
enum RemoteToolBackend {
    Legacy(Arc<RemoteToolRegistryHandle>),
    Hub {
        hub: Arc<RemoteToolHub>,
        preferred: Option<ConnectionId>,
    },
}

pub struct RemoteTool {
    /// Tool name
    name: String,
    /// Human-readable description
    description: String,
    /// JSON schema for parameters
    parameters: serde_json::Value,
    backend: RemoteToolBackend,
}

impl RemoteTool {
    /// Create a new remote tool wrapper backed by a single connection handle.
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
            backend: RemoteToolBackend::Legacy(handle),
        }
    }

    /// Create a remote tool routed through a session-wide provider hub.
    pub fn from_hub(
        name: String,
        description: String,
        parameters: serde_json::Value,
        hub: Arc<RemoteToolHub>,
        preferred: Option<ConnectionId>,
    ) -> Self {
        Self {
            name,
            description,
            parameters,
            backend: RemoteToolBackend::Hub { hub, preferred },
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
        let (response_rx, store, disconnected_error) = match &self.backend {
            RemoteToolBackend::Legacy(handle) => {
                let (response_tx, response_rx) = oneshot::channel();
                let request = RemoteToolRequest {
                    call_id,
                    tool_name: self.name.clone(),
                    args,
                    response_tx,
                };
                // Send request to ws.rs handler
                if handle.request_tx.send(request).await.is_err() {
                    return Ok(ToolResult {
                        media: Vec::new(),
                        success: false,
                        output: String::new(),
                        error: Some("WebSocket handler not available".into()),
                        presentation: None,
                    });
                }
                (
                    response_rx,
                    handle.asset_store.clone(),
                    "Response channel closed",
                )
            }
            RemoteToolBackend::Hub { hub, preferred } => {
                let response_rx = match hub.dispatch(call_id, &self.name, args, *preferred).await {
                    Ok(rx) => rx,
                    Err(DispatchError::NotConnected) => {
                        return Ok(ToolResult {
                            media: Vec::new(),
                            success: false,
                            output: String::new(),
                            error: Some(format!(
                                "client_not_connected: no online client provides tool {}",
                                self.name
                            )),
                            presentation: None,
                        });
                    }
                };
                (response_rx, hub.asset_store(), "client_disconnected")
            }
        };

        // Wait for response with timeout. Once dispatched, a call is never
        // re-sent to another provider even if this connection drops.
        match tokio::time::timeout(Duration::from_secs(REMOTE_TOOL_TIMEOUT_SECS), response_rx).await
        {
            Ok(Ok(mut result)) => {
                materialize_remote_media_with_store(store.as_ref(), ctx, &mut result).await?;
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
                error: Some(disconnected_error.into()),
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

async fn materialize_remote_media_with_store(
    store: Option<&Arc<dyn SessionBackend>>,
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

    let backend = store
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("Media storage unavailable for remote tool output"))?;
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
    fn hub_spec(name: &str) -> RemoteToolSpec {
        RemoteToolSpec {
            name: name.into(),
            description: format!("{name} tool"),
            parameters: serde_json::json!({"type": "object"}),
        }
    }

    #[tokio::test]
    async fn hub_routes_to_preferred_provider_and_isolates_unregister() {
        let hub = Arc::new(RemoteToolHub::with_wait_timeout(
            None,
            Duration::from_millis(50),
        ));
        let (tx_a, mut rx_a) = mpsc::channel(8);
        let (tx_b, mut rx_b) = mpsc::channel(8);
        hub.register_tools(1, vec![hub_spec("shared")], tx_a);
        hub.register_tools(2, vec![hub_spec("shared")], tx_b);

        let tool = hub
            .build_tools(Some(1))
            .into_iter()
            .find(|tool| tool.name() == "shared")
            .expect("shared tool");
        let task = tokio::spawn(async move {
            tool.execute(serde_json::json!({}), &StubToolContext)
                .await
                .unwrap()
        });
        let req = rx_a
            .recv()
            .await
            .expect("preferred connection gets request");
        req.response_tx
            .send(RemoteToolResult {
                success: true,
                output: "from-a".into(),
                error: None,
                presentation: None,
                assets: Vec::new(),
            })
            .unwrap();
        let result = task.await.unwrap();
        assert!(result.success);
        assert_eq!(result.output, "from-a");
        assert!(rx_b.try_recv().is_err());

        // Disconnecting connection 1 keeps connection 2's provider alive.
        assert!(hub.unregister_connection(1).is_empty());
        assert_eq!(hub.connection_tools(2).len(), 1);
        let orphaned = hub.unregister_connection(2);
        assert_eq!(orphaned, vec!["shared".to_string()]);
        assert!(hub.current_specs().is_empty());
    }

    #[tokio::test]
    async fn hub_dispatched_provider_disconnect_fails_without_replay() {
        let hub = Arc::new(RemoteToolHub::with_wait_timeout(
            None,
            Duration::from_millis(50),
        ));
        let (tx_a, mut rx_a) = mpsc::channel(8);
        let (tx_b, mut rx_b) = mpsc::channel(8);
        hub.register_tools(1, vec![hub_spec("device_info")], tx_a);
        hub.register_tools(2, vec![hub_spec("device_info")], tx_b);

        let tool = hub
            .build_tools(Some(1))
            .into_iter()
            .find(|tool| tool.name() == "device_info")
            .expect("device tool");
        let task = tokio::spawn(async move {
            tool.execute(serde_json::json!({}), &StubToolContext)
                .await
                .unwrap()
        });
        let req = rx_a
            .recv()
            .await
            .expect("request reached preferred connection");
        // Connection drops without responding (simulating disconnect).
        drop(req);
        let result = task.await.unwrap();
        assert!(!result.success);
        assert!(result.error.unwrap().contains("client_disconnected"));
        assert!(
            rx_b.try_recv().is_err(),
            "dispatched call must not be replayed to another provider"
        );
    }

    #[tokio::test]
    async fn hub_waits_for_late_provider_then_dispatches() {
        let hub = Arc::new(RemoteToolHub::with_wait_timeout(
            None,
            Duration::from_millis(500),
        ));
        let tool = RemoteTool::from_hub(
            "late_tool".into(),
            "Late".into(),
            serde_json::json!({"type": "object"}),
            hub.clone(),
            None,
        );
        let task = tokio::spawn(async move {
            tool.execute(serde_json::json!({}), &StubToolContext)
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        let (tx, mut rx) = mpsc::channel(8);
        hub.register_tools(7, vec![hub_spec("late_tool")], tx);
        let req = rx.recv().await.expect("late provider receives request");
        req.response_tx
            .send(RemoteToolResult {
                success: true,
                output: "late".into(),
                error: None,
                presentation: None,
                assets: Vec::new(),
            })
            .unwrap();
        let result = task.await.unwrap();
        assert!(result.success);
        assert_eq!(result.output, "late");
    }

    #[tokio::test]
    async fn hub_without_provider_times_out_with_client_not_connected() {
        let hub = Arc::new(RemoteToolHub::with_wait_timeout(
            None,
            Duration::from_millis(30),
        ));
        let tool = RemoteTool::from_hub(
            "missing_tool".into(),
            "Missing".into(),
            serde_json::json!({"type": "object"}),
            hub,
            None,
        );
        let result = tool
            .execute(serde_json::json!({}), &StubToolContext)
            .await
            .unwrap();
        assert!(!result.success);
        assert!(result.error.unwrap().contains("client_not_connected"));
    }
}
