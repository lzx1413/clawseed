//! Local CETP plugin discovery and stdio transport.
//!
//! The first implementation runs Python and Node.js entrypoints as long-lived
//! child processes. Runtime-specific launchers can be added without changing
//! the CETP request/response handling in this module.

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use base64::Engine;
use clawseed_api::media::{MediaAdmitter, MediaKind, MediaRef};
use clawseed_api::tool::{
    ContentBlock, PresentationMediaItem, Tool, ToolPresentation, ToolResult, ToolSpec,
};
use clawseed_api::tool_context::ToolContext;
use clawseed_api::tool_registry::ToolSource;
use clawseed_config::schema::PluginsConfig;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Digest;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;
use tokio::time::timeout;
use uuid::Uuid;

const PROTOCOL_VERSION: u32 = 2;
/// The CETP v2 media schema was replaced in place, so a plugin must opt in
/// explicitly; the protocol version alone cannot distinguish old from new.
const MEDIA_CONTRACT_V2: u32 = 2;
const MAX_MEDIA_DECLARATIONS: usize = 20;
const MAX_INLINE_MEDIA_BYTES: usize = 8 * 1024 * 1024;
const MAX_URL_MEDIA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INPUT_MEDIA: usize = 32;
const MAX_MATERIALIZED_INPUT_BYTES: u64 = 32 * 1024 * 1024;
const INPUT_EXCERPT_CHARS: u64 = 2_000;
/// Per-call ceilings for `workspace = "fetch"`. A single file still obeys
/// MAX_MATERIALIZED_INPUT_BYTES; these bound the whole call.
const DEFAULT_MAX_WORKSPACE_FETCH_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_MAX_WORKSPACE_FETCH_FILES: usize = 20;
const MAX_WORKSPACE_FETCH_BYTES_CAP: u64 = 256 * 1024 * 1024;
const MAX_WORKSPACE_FETCH_FILES_CAP: usize = 64;
/// JSON Schema annotation marking a parameter as a workspace-relative path.
/// Explicit annotation, never fuzzy token scanning: paths are not id-shaped and
/// guessing would turn every string argument into a file request.
const WORKSPACE_PATH_ANNOTATION: &str = "x-clawseed-workspace-path";
const MAX_WORKSPACE_PATH_LEN: usize = 512;
const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_MAX_OUTPUT_BYTES: usize = 1_048_576;
const MAX_MAX_OUTPUT_BYTES: usize = 4 * 1_024 * 1_024;

/// A tool and the source metadata needed by the registry.
pub struct PluginToolRegistration {
    pub tool: Box<dyn Tool>,
    pub source: ToolSource,
    /// Shared control handle for the plugin's resident session. All tools of
    /// one plugin carry clones of the same handle.
    pub session: PluginSessionHandle,
}

/// Opaque control handle for one plugin's resident session.
///
/// The host stops the session before swapping in reloaded code. Stopping
/// waits for any in-flight call: the session lock serializes calls and
/// shutdown, so a reload never kills a process mid-request.
#[derive(Clone)]
pub struct PluginSessionHandle(Arc<PluginClient>);

impl PluginSessionHandle {
    /// Stop the resident process, if running. The next tool call respawns it
    /// from the current on-disk entrypoint.
    pub async fn stop(&self) {
        let mut guard = self.0.session.lock().await;
        self.0.stop_session(&mut guard).await;
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PluginManifest {
    pub schema_version: u32,
    pub plugin_id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub entry: String,
    pub protocol: ProtocolConfig,
    pub runtime: RuntimeConfig,
    /// Opt-in to the media v2 `execute_tool` schema. Only `2` is legal.
    #[serde(default)]
    pub media_contract: Option<u32>,
    #[serde(default)]
    pub permissions: PermissionsConfig,
    #[serde(default)]
    pub limits: LimitsConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProtocolConfig {
    pub versions: Vec<u32>,
    pub transport: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuntimeConfig {
    pub language: String,
    #[serde(default)]
    pub components: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PermissionsConfig {
    #[serde(default = "default_workspace_permission")]
    pub workspace: String,
    /// Glob allowlist for `workspace = "fetch"`. Empty denies every fetch, so the
    /// paths a plugin may read are granted at install time, not at call time.
    #[serde(default)]
    pub workspace_paths: Vec<String>,
    #[serde(default = "default_media_permission")]
    pub media: String,
    #[serde(default = "default_network_permission")]
    pub network: String,
    #[serde(default)]
    pub environment: Vec<String>,
}

fn default_workspace_permission() -> String {
    "none".into()
}

fn default_media_permission() -> String {
    "none".into()
}

fn default_network_permission() -> String {
    "deny".into()
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        Self {
            workspace: default_workspace_permission(),
            workspace_paths: Vec::new(),
            media: default_media_permission(),
            network: default_network_permission(),
            environment: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LimitsConfig {
    #[serde(default = "default_startup_timeout_ms")]
    pub startup_timeout_ms: u64,
    #[serde(default = "default_request_timeout_ms")]
    pub request_timeout_ms: u64,
    #[serde(default = "default_max_concurrent_requests")]
    pub max_concurrent_requests: usize,
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: usize,
    /// Total workspace bytes one call may fetch.
    #[serde(default = "default_max_workspace_fetch_bytes")]
    pub max_workspace_fetch_bytes: u64,
    /// How many workspace files one call may fetch.
    #[serde(default = "default_max_workspace_fetch_files")]
    pub max_workspace_fetch_files: usize,
}

fn default_startup_timeout_ms() -> u64 {
    DEFAULT_STARTUP_TIMEOUT.as_millis() as u64
}

fn default_request_timeout_ms() -> u64 {
    DEFAULT_REQUEST_TIMEOUT.as_millis() as u64
}

fn default_max_output_bytes() -> usize {
    DEFAULT_MAX_OUTPUT_BYTES
}

fn default_max_concurrent_requests() -> usize {
    1
}

fn default_max_workspace_fetch_bytes() -> u64 {
    DEFAULT_MAX_WORKSPACE_FETCH_BYTES
}

fn default_max_workspace_fetch_files() -> usize {
    DEFAULT_MAX_WORKSPACE_FETCH_FILES
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            startup_timeout_ms: default_startup_timeout_ms(),
            request_timeout_ms: default_request_timeout_ms(),
            max_concurrent_requests: default_max_concurrent_requests(),
            max_output_bytes: default_max_output_bytes(),
            max_workspace_fetch_bytes: default_max_workspace_fetch_bytes(),
            max_workspace_fetch_files: default_max_workspace_fetch_files(),
        }
    }
}

impl PluginManifest {
    pub fn validate(&self, root: &Path) -> Result<PathBuf> {
        if self.schema_version != 1 {
            bail!(
                "unsupported plugin manifest schema: {}",
                self.schema_version
            );
        }
        if !valid_plugin_id(&self.plugin_id) {
            bail!("invalid plugin_id: {}", self.plugin_id);
        }
        if self.name.trim().is_empty() || self.version.trim().is_empty() {
            bail!("plugin name and version are required");
        }
        if self.protocol.transport != "stdio" {
            bail!("unsupported plugin transport: {}", self.protocol.transport);
        }
        if !self.protocol.versions.contains(&PROTOCOL_VERSION) {
            bail!("plugin does not support CETP v{PROTOCOL_VERSION}");
        }
        if !matches!(self.runtime.language.as_str(), "python" | "node") {
            bail!("unsupported plugin language: {}", self.runtime.language);
        }
        if !matches!(
            self.permissions.workspace.as_str(),
            "none" | "read" | "write" | "fetch"
        ) {
            bail!(
                "unsupported workspace permission: {}",
                self.permissions.workspace
            );
        }
        if !self.permissions.workspace_paths.is_empty() && self.permissions.workspace != "fetch" {
            bail!("permissions.workspace_paths requires workspace = fetch");
        }
        for pattern in &self.permissions.workspace_paths {
            validate_workspace_glob(pattern)?;
        }
        if !matches!(self.permissions.network.as_str(), "deny" | "allow") {
            bail!(
                "unsupported network permission: {}",
                self.permissions.network
            );
        }
        if !matches!(self.permissions.media.as_str(), "none" | "read" | "write") {
            bail!("unsupported media permission: {}", self.permissions.media);
        }
        if let Some(contract) = self.media_contract
            && contract != MEDIA_CONTRACT_V2
        {
            bail!(
                "PLUGIN_MEDIA_CONTRACT_UNSUPPORTED: media_contract must be {MEDIA_CONTRACT_V2}, got {contract}"
            );
        }
        if self.permissions.media != "none" && self.media_contract != Some(MEDIA_CONTRACT_V2) {
            bail!(
                "PLUGIN_MEDIA_CONTRACT_REQUIRED: permissions.media={} requires media_contract: {MEDIA_CONTRACT_V2}",
                self.permissions.media
            );
        }
        if self
            .permissions
            .environment
            .iter()
            .any(|name| name.is_empty() || name.contains('=') || name.as_bytes().contains(&0))
        {
            bail!("environment contains an invalid variable name");
        }
        if self.limits.max_concurrent_requests == 0 {
            bail!("max_concurrent_requests must be greater than zero");
        }
        if !(1024..=MAX_MAX_OUTPUT_BYTES).contains(&self.limits.max_output_bytes) {
            bail!("max_output_bytes must be between 1024 and {MAX_MAX_OUTPUT_BYTES}");
        }
        if !(1024..=MAX_WORKSPACE_FETCH_BYTES_CAP).contains(&self.limits.max_workspace_fetch_bytes)
        {
            bail!(
                "max_workspace_fetch_bytes must be between 1024 and {MAX_WORKSPACE_FETCH_BYTES_CAP}"
            );
        }
        if !(1..=MAX_WORKSPACE_FETCH_FILES_CAP).contains(&self.limits.max_workspace_fetch_files) {
            bail!(
                "max_workspace_fetch_files must be between 1 and {MAX_WORKSPACE_FETCH_FILES_CAP}"
            );
        }
        let entry = Path::new(&self.entry);
        if entry.is_absolute()
            || entry
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            bail!("plugin entry must stay inside the plugin directory");
        }
        let entry = root.join(entry);
        if !entry.is_file() {
            bail!("plugin entry is missing: {}", entry.display());
        }
        let canonical_root = root
            .canonicalize()
            .with_context(|| format!("could not canonicalize plugin root {}", root.display()))?;
        let canonical_entry = entry
            .canonicalize()
            .with_context(|| format!("could not canonicalize plugin entry {}", entry.display()))?;
        if !canonical_entry.starts_with(&canonical_root) {
            bail!("plugin entry resolves outside the plugin directory");
        }
        Ok(canonical_entry)
    }
}

pub fn valid_plugin_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.-".contains(&byte)
        })
        && value.as_bytes()[0].is_ascii_lowercase()
}

/// Validate a plugin directory and perform its CETP startup handshake.
pub async fn validate_plugin_root(
    root: &Path,
    workspace: &Path,
) -> Result<(PluginManifest, Vec<ToolSpec>)> {
    let manifest_path = root.join("manifest.json");
    let manifest: PluginManifest = serde_json::from_slice(
        &tokio::fs::read(&manifest_path)
            .await
            .with_context(|| format!("could not read {}", manifest_path.display()))?,
    )
    .with_context(|| format!("invalid plugin manifest: {}", manifest_path.display()))?;
    let entry = manifest.validate(root)?;
    let client = PluginClient::start(
        manifest.clone(),
        root.to_path_buf(),
        entry,
        workspace.to_path_buf(),
        Vec::new(),
    )
    .await?;
    let tools = client.list_tools().await?;
    Ok((manifest, tools))
}

struct PluginSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    runtime_guard: Option<crate::platform::plugins::PluginRuntimeGuard>,
}

struct PluginClient {
    manifest: PluginManifest,
    root: PathBuf,
    entry: PathBuf,
    workspace: PathBuf,
    mounts: Vec<clawseed_api::tool_context::BindMount>,
    session: Mutex<Option<PluginSession>>,
    restart_attempts: AtomicU8,
    session_token: Mutex<String>,
}

impl PluginClient {
    async fn start(
        manifest: PluginManifest,
        root: PathBuf,
        entry: PathBuf,
        workspace: PathBuf,
        mounts: Vec<clawseed_api::tool_context::BindMount>,
    ) -> Result<Arc<Self>> {
        let client = Arc::new(Self {
            manifest,
            root,
            entry,
            workspace,
            mounts,
            session: Mutex::new(None),
            restart_attempts: AtomicU8::new(0),
            session_token: Mutex::new("local-session".into()),
        });
        let session = client.start_session().await?;
        *client.session.lock().await = Some(session);
        Ok(client)
    }

    async fn start_session(&self) -> Result<PluginSession> {
        let mut session = self.spawn().await?;
        let timeout_duration = self.startup_timeout();
        let negotiation = self
            .request_locked(
                &mut session,
                "negotiate",
                json!({
                    "consumer_versions": [PROTOCOL_VERSION],
                    "consumer_capabilities": []
                }),
                timeout_duration,
            )
            .await
            .with_context(|| {
                format!(
                    "plugin {} negotiate failed or timed out",
                    self.manifest.plugin_id
                )
            })?;
        let token = negotiation
            .get("session_token")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or("local-session")
            .to_owned();
        *self.session_token.lock().await = token;
        let info = self
            .request_locked(
                &mut session,
                "get_provider_info",
                json!({
                    "protocol_version": PROTOCOL_VERSION,
                    "session_token": self.session_token().await
                }),
                timeout_duration,
            )
            .await
            .with_context(|| {
                format!(
                    "plugin {} get_provider_info failed or timed out",
                    self.manifest.plugin_id
                )
            })?;
        let provider_id = info
            .get("provider_id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("plugin provider info is missing provider_id"))?;
        if provider_id != self.manifest.plugin_id {
            bail!(
                "plugin provider_id {provider_id} does not match {}",
                self.manifest.plugin_id
            );
        }
        Ok(session)
    }

    async fn list_tools(&self) -> Result<Vec<ToolSpec>> {
        let mut guard = self.session.lock().await;
        if guard.is_none() {
            *guard = Some(self.start_session().await?);
        }
        let session = guard
            .as_mut()
            .ok_or_else(|| anyhow!("plugin session is not running"))?;
        let data = self
            .request_locked(
                session,
                "list_tools",
                json!({
                    "protocol_version": PROTOCOL_VERSION,
                    "session_token": self.session_token().await
                }),
                self.request_timeout(),
            )
            .await
            .with_context(|| {
                format!(
                    "plugin {} list_tools failed or timed out",
                    self.manifest.plugin_id
                )
            })?;
        self.restart_attempts.store(0, Ordering::Relaxed);
        let tools = data
            .get("tools")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("plugin list_tools response is missing tools"))?;
        tools
            .iter()
            .cloned()
            .map(|value| serde_json::from_value(value).context("invalid plugin tool spec"))
            .collect()
    }

    async fn call(
        &self,
        tool: &PluginTool,
        args: Value,
        ctx: &dyn ToolContext,
    ) -> Result<ToolResult> {
        let mut guard = self.session.lock().await;
        if guard.is_none() {
            if self.restart_attempts.fetch_add(1, Ordering::Relaxed) >= 3 {
                bail!("plugin exceeded the restart limit");
            }
            *guard = Some(self.start_session().await?);
        }
        let session = guard
            .as_mut()
            .ok_or_else(|| anyhow!("plugin session is not running"))?;
        let call_id = Uuid::new_v4().simple().to_string();
        let runtime = session
            .runtime_guard
            .as_ref()
            .ok_or_else(|| anyhow!("plugin runtime guard is unavailable"))?;
        let out_root = runtime
            .out_dir()
            .ok_or_else(|| anyhow!("plugin runtime output directory is unavailable"))?
            .to_path_buf();
        let workspace_mount = runtime.workspace_mount().map(Path::to_path_buf);
        let admitter = ctx.media_admitter();
        // Every scoped directory (outputs, media inputs, fetched workspace
        // files) is removed before the process lock is released: admission must
        // finish first, and the next call must not be able to overwrite a
        // same-named file this call already admitted.
        let out_dir = ScopedDir::create(out_root.join(&call_id))?;
        let inputs = materialize_media(&self.root, &call_id, ctx, admitter.as_deref(), &args)?;
        let workspace_files = materialize_workspace_files(
            &self.root,
            &self.manifest,
            &self.workspace,
            &call_id,
            &tool.spec,
            &args,
        )?;
        let context = json!({
            "output_dir": format!("/out/{call_id}"),
            "media": inputs.items,
            "workspace_files": workspace_files.items,
        });
        let result = self
            .request_locked(
                session,
                "execute_tool",
                json!({
                    "protocol_version": PROTOCOL_VERSION,
                    "session_token": self.session_token().await,
                    "request_id": Uuid::new_v4().to_string(),
                    "tool_name": tool.inner_name,
                    "args": args,
                    "context": context,
                }),
                self.request_timeout(),
            )
            .await;
        if result.is_err() {
            self.stop_session(&mut guard).await;
        } else {
            self.restart_attempts.store(0, Ordering::Relaxed);
        }
        let mut output = plugin_tool_result(result?)?;
        let admitted = admit_plugin_media(
            &self.manifest,
            out_dir.path(),
            workspace_mount.as_deref(),
            admitter.as_deref(),
            &output.declarations,
        )
        .await?;
        let by_key: HashMap<String, MediaRef> = admitted.iter().cloned().collect();
        if let Some(presentation) = output.result.presentation.as_mut() {
            rewrite_presentation(presentation, &by_key, admitter.as_deref())?;
        }
        output.result.media = admitted.into_iter().map(|(_, media)| media).collect();
        Ok(output.result)
    }

    async fn stop_session(&self, session: &mut Option<PluginSession>) {
        if let Some(mut session) = session.take() {
            let _ = session.child.kill().await;
            let _ = session.child.wait().await;
        }
    }

    async fn session_token(&self) -> String {
        self.session_token.lock().await.clone()
    }

    async fn spawn(&self) -> Result<PluginSession> {
        let permissions = crate::platform::plugins::PluginPermissions {
            workspace: &self.manifest.permissions.workspace,
            network: &self.manifest.permissions.network,
            environment: &self.manifest.permissions.environment,
        };
        let (child, runtime_guard) = crate::platform::plugin_runtime()
            .spawn(crate::platform::plugins::PluginSpawnRequest {
                language: &self.manifest.runtime.language,
                entry: &self.entry,
                plugin_root: &self.root,
                workspace: &self.workspace,
                runtime_dir: None,
                plugin_id: &self.manifest.plugin_id,
                permissions: &permissions,
                mounts: &self.mounts,
            })
            .await
            .with_context(|| {
                format!(
                    "plugin runtime is required for plugin {}",
                    self.manifest.plugin_id
                )
            })?;
        self.take_session(child, Some(runtime_guard))
    }

    fn take_session(
        &self,
        mut child: Child,
        runtime_guard: Option<crate::platform::plugins::PluginRuntimeGuard>,
    ) -> Result<PluginSession> {
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("plugin stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("plugin stdout unavailable"))?;
        if let Some(mut stderr) = child.stderr.take() {
            let plugin_id = self.manifest.plugin_id.clone();
            tokio::spawn(async move {
                let mut buffer = [0_u8; 4096];
                loop {
                    match tokio::io::AsyncReadExt::read(&mut stderr, &mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(size) => {
                            let text = String::from_utf8_lossy(&buffer[..size]);
                            tracing::debug!(plugin = %plugin_id, "plugin stderr: {text}");
                        }
                    }
                }
            });
        }
        Ok(PluginSession {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            runtime_guard,
        })
    }

    async fn request_locked(
        &self,
        session: &mut PluginSession,
        method: &str,
        params: Value,
        request_timeout: Duration,
    ) -> Result<Value> {
        let request_id = Uuid::new_v4().to_string();
        let request = StdioRequest {
            id: request_id.clone(),
            method: method.to_owned(),
            params,
        };
        let mut encoded = serde_json::to_vec(&request)?;
        encoded.push(b'\n');
        if encoded.len() > self.manifest.limits.max_output_bytes {
            bail!("plugin request exceeds configured output limit");
        }
        session.stdin.write_all(&encoded).await?;
        session.stdin.flush().await?;
        let line = timeout(
            request_timeout,
            read_bounded_line(&mut session.stdout, self.manifest.limits.max_output_bytes),
        )
        .await??;
        let Some(line) = line else {
            let status = session.child.try_wait()?.map(|status| status.to_string());
            bail!(
                "plugin exited before responding{}",
                status.map(|s| format!(": {s}")).unwrap_or_default()
            );
        };
        let response: StdioResponse = serde_json::from_slice(&line)
            .with_context(|| format!("invalid response from plugin method {method}"))?;
        if response.id != request_id {
            bail!("plugin response id does not match request");
        }
        if response.status != "success" {
            let error = response
                .error
                .map(|value| value.to_string())
                .unwrap_or_else(|| "plugin request failed".into());
            bail!("plugin {method} failed: {error}");
        }
        response
            .data
            .ok_or_else(|| anyhow!("plugin {method} response is missing data"))
    }

    fn startup_timeout(&self) -> Duration {
        Duration::from_millis(self.manifest.limits.startup_timeout_ms.max(1))
    }

    fn request_timeout(&self) -> Duration {
        Duration::from_millis(self.manifest.limits.request_timeout_ms.max(1))
    }
}

#[derive(Debug, Serialize)]
struct StdioRequest {
    id: String,
    method: String,
    params: Value,
}

#[derive(Debug, Deserialize)]
struct StdioResponse {
    id: String,
    status: String,
    data: Option<Value>,
    error: Option<Value>,
}

async fn read_bounded_line<R>(
    reader: &mut BufReader<R>,
    max_bytes: usize,
) -> std::io::Result<Option<Vec<u8>>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut line = Vec::new();
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        let newline = chunk.iter().position(|byte| *byte == b'\n');
        let take = newline.map_or(chunk.len(), |position| position + 1);
        if line.len().saturating_add(take) > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "plugin response exceeds configured output limit",
            ));
        }
        line.extend_from_slice(&chunk[..take]);
        reader.consume(take);
        if newline.is_some() {
            return Ok(Some(line));
        }
    }
}

struct PluginTool {
    client: Arc<PluginClient>,
    inner_name: String,
    spec: ToolSpec,
    qualified_name: String,
}

/// A host directory that is removed when the call ends, even on error.
struct ScopedDir(PathBuf);

impl ScopedDir {
    fn create(path: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&path)
            .with_context(|| format!("could not create {}", path.display()))?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScopedDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Media inputs materialized for one plugin call.
struct MaterializedMedia {
    _directory: Option<ScopedDir>,
    items: Vec<Value>,
}

/// Copy the current turn's media into the plugin's private input directory.
///
/// Only ids the bound session can resolve are passed, so a plugin cannot name
/// an arbitrary id and read another session's bytes. Large or offloaded
/// references travel as metadata with `path = null`, keeping big videos out of
/// the sandbox. The directory is removed when the call ends.
fn materialize_media(
    plugin_root: &Path,
    call_id: &str,
    ctx: &dyn ToolContext,
    admitter: Option<&dyn MediaAdmitter>,
    args: &Value,
) -> Result<MaterializedMedia> {
    let empty = MaterializedMedia {
        _directory: None,
        items: Vec::new(),
    };
    let Some(admitter) = admitter else {
        return Ok(empty);
    };
    let mut ids = Vec::new();
    for attachment in ctx.image_attachments() {
        push_media_id(&mut ids, &attachment.id);
    }
    collect_argument_media_ids(args, &mut ids);
    if ids.is_empty() {
        return Ok(empty);
    }
    let directory = ScopedDir::create(plugin_root.join(".clawseed-input").join(call_id))?;
    let mut items = Vec::new();
    for id in ids {
        // A foreign, deleted or tombstoned id is simply not offered.
        let Ok((file, media)) = admitter.resolve(&id) else {
            continue;
        };
        let mut item = json!({
            "media_id": media.media_id,
            "kind": media.kind.as_str(),
            "name": media.name,
            "mime_type": media.mime,
            "size_bytes": media.bytes,
            "width": media.width,
            "height": media.height,
            "path": Value::Null,
            "excerpt": Value::Null,
        });
        if media.offloaded || media.bytes > MAX_MATERIALIZED_INPUT_BYTES {
            item["unavailable_reason"] = json!("too_large");
            items.push(item);
            continue;
        }
        let target = directory.path().join(&media.media_id);
        let copied = (|| -> Result<u64> {
            let mut sink = std::fs::File::create(&target)
                .with_context(|| format!("could not create {}", target.display()))?;
            let mut limited = file.take(MAX_MATERIALIZED_INPUT_BYTES + 1);
            let copied = std::io::copy(&mut limited, &mut sink)
                .with_context(|| format!("could not materialize media {}", media.media_id))?;
            sink.sync_all().ok();
            Ok(copied)
        })();
        match copied {
            Ok(copied) if copied <= MAX_MATERIALIZED_INPUT_BYTES => {
                item["path"] = json!(format!(
                    "/plugin/.clawseed-input/{call_id}/{}",
                    media.media_id
                ));
            }
            _ => {
                let _ = std::fs::remove_file(&target);
                item["unavailable_reason"] = json!("too_large");
                items.push(item);
                continue;
            }
        }
        // Text documents get a host-generated excerpt so plugins need no parser.
        if media.kind == MediaKind::Document
            && media.mime.starts_with("text/")
            && let Ok(page) = admitter.read_page(&media.media_id, 0, INPUT_EXCERPT_CHARS)
        {
            item["excerpt"] = json!(page.content);
        }
        items.push(item);
    }
    Ok(MaterializedMedia {
        _directory: Some(directory),
        items,
    })
}

/// Accept only well-formed, opaque media ids, deduplicated and capped.
fn push_media_id(ids: &mut Vec<String>, value: &str) {
    if ids.len() >= MAX_INPUT_MEDIA
        || !(value.starts_with("med_") || value.starts_with("wm_"))
        || value.len() <= 4
        || value.len() > 64
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        || ids.iter().any(|id| id == value)
    {
        return;
    }
    ids.push(value.to_string());
}

/// Media ids may also appear inside tool arguments (e.g. "edit med_...").
fn collect_argument_media_ids(value: &Value, ids: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            {
                push_media_id(ids, token);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_argument_media_ids(item, ids);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_argument_media_ids(item, ids);
            }
        }
        _ => {}
    }
}

/// Validate one `permissions.workspace_paths` glob when the plugin is loaded.
fn validate_workspace_glob(pattern: &str) -> Result<()> {
    if pattern.is_empty() || pattern.len() > MAX_WORKSPACE_PATH_LEN {
        bail!("workspace_paths entries must be 1..={MAX_WORKSPACE_PATH_LEN} bytes");
    }
    if pattern.chars().any(char::is_control) {
        bail!("workspace_paths entries must not contain control characters");
    }
    let relative = Path::new(pattern);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        bail!("workspace_paths entries must be relative without ..: {pattern}");
    }
    glob::Pattern::new(pattern)
        .with_context(|| format!("invalid workspace_paths glob: {pattern}"))?;
    Ok(())
}

/// Match a requested path against one allowlist glob.
///
/// `require_literal_separator` keeps `*` inside a single component, so `*.md`
/// cannot reach `private/secret.md`; only `**` crosses directories.
fn workspace_glob_matches(pattern: &str, relative: &str) -> bool {
    let options = glob::MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    glob::Pattern::new(pattern)
        .map(|compiled| compiled.matches_with(relative, options))
        .unwrap_or(false)
}

fn push_workspace_path(out: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if !value.is_empty() && !out.iter().any(|existing| existing == value) {
        out.push(value.to_string());
    }
}

/// Collect the workspace paths a call requests by walking the tool's JSON Schema
/// and its arguments in parallel. Only parameters explicitly annotated with
/// `x-clawseed-workspace-path` count, so an ordinary string argument can never
/// become a file request.
fn collect_workspace_paths(schema: &Value, args: &Value, out: &mut Vec<String>) {
    let Value::Object(fields) = schema else {
        return;
    };
    let annotated = fields
        .get(WORKSPACE_PATH_ANNOTATION)
        .and_then(Value::as_bool)
        == Some(true);
    match args {
        Value::String(text) if annotated => push_workspace_path(out, text),
        Value::Array(items) => {
            if annotated {
                for item in items {
                    if let Value::String(text) = item {
                        push_workspace_path(out, text);
                    }
                }
            }
            if let Some(item_schema) = fields.get("items") {
                for item in items {
                    collect_workspace_paths(item_schema, item, out);
                }
            }
        }
        Value::Object(map) => {
            let Some(properties) = fields.get("properties").and_then(Value::as_object) else {
                return;
            };
            for (key, field_schema) in properties {
                if let Some(value) = map.get(key) {
                    collect_workspace_paths(field_schema, value, out);
                }
            }
        }
        _ => {}
    }
}

/// Resolve a workspace-relative path, rejecting every symlink component.
///
/// Containment alone is not enough: a link that stays inside the workspace would
/// let a plugin read a file its allowlist never granted.
fn resolve_workspace_file(workspace: &Path, relative: &Path) -> Result<PathBuf> {
    let mut current = workspace.to_path_buf();
    for component in relative.components() {
        current.push(component);
        let metadata = std::fs::symlink_metadata(&current)
            .map_err(|_| anyhow!("WORKSPACE_FETCH_NOT_FOUND: {}", relative.display()))?;
        if metadata.file_type().is_symlink() {
            bail!(
                "WORKSPACE_FETCH_DENIED: symlinks are not fetchable: {}",
                relative.display()
            );
        }
    }
    Ok(current)
}

/// Copy a file while hashing it, so the plugin can verify what it received.
fn copy_and_hash(source: &Path, target: &Path) -> Result<(String, u64)> {
    let mut reader = std::fs::File::open(source)
        .with_context(|| format!("could not open {}", source.display()))?;
    let mut sink = std::fs::File::create(target)
        .with_context(|| format!("could not create {}", target.display()))?;
    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0_u8; 128 * 1024];
    let mut total = 0_u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        sink.write_all(&buffer[..read])?;
        total += read as u64;
    }
    sink.sync_all().ok();
    Ok((hex::encode(hasher.finalize()), total))
}

/// Best-effort UTF-8 prefix of a fetched file, bounded so a large document is
/// never read whole just to offer a preview.
fn read_text_excerpt(path: &Path, max_chars: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut buffer = Vec::new();
    file.take(max_chars * 4 + 4).read_to_end(&mut buffer).ok()?;
    let end = match std::str::from_utf8(&buffer) {
        Ok(_) => buffer.len(),
        Err(error) => error.valid_up_to(),
    };
    if end == 0 {
        return None;
    }
    let text = std::str::from_utf8(&buffer[..end]).ok()?;
    Some(text.chars().take(max_chars as usize).collect())
}

/// Workspace files admitted for one call.
struct MaterializedWorkspaceFiles {
    _directory: Option<ScopedDir>,
    items: Vec<Value>,
}

/// Copy the workspace files this call is allowed to read into its private input
/// directory.
///
/// `fetch` mounts no `/workspace` and takes no snapshot: the plugin only ever sees
/// these copies, so a write cannot reach the user's tree and the 341MiB of models
/// a read snapshot would duplicate are never copied. The directory is the same
/// per-call input directory the media inputs use; both owners drop it and the
/// second removal is a no-op.
fn materialize_workspace_files(
    plugin_root: &Path,
    manifest: &PluginManifest,
    workspace: &Path,
    call_id: &str,
    spec: &ToolSpec,
    args: &Value,
) -> Result<MaterializedWorkspaceFiles> {
    let empty = MaterializedWorkspaceFiles {
        _directory: None,
        items: Vec::new(),
    };
    if manifest.permissions.workspace != "fetch" {
        return Ok(empty);
    }
    let mut requested = Vec::new();
    collect_workspace_paths(&spec.parameters, args, &mut requested);
    if requested.is_empty() {
        return Ok(empty);
    }
    if requested.len() > manifest.limits.max_workspace_fetch_files {
        bail!(
            "WORKSPACE_FETCH_QUOTA: {} files requested, limit is {}",
            requested.len(),
            manifest.limits.max_workspace_fetch_files
        );
    }
    let directory = ScopedDir::create(plugin_root.join(".clawseed-input").join(call_id))?;
    let mut items = Vec::new();
    let mut total = 0_u64;
    for path in requested {
        let relative = Path::new(&path);
        if path.len() > MAX_WORKSPACE_PATH_LEN
            || path.chars().any(char::is_control)
            || relative.is_absolute()
            || relative
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            bail!("WORKSPACE_FETCH_DENIED: path must be relative without ..: {path}");
        }
        if !manifest
            .permissions
            .workspace_paths
            .iter()
            .any(|pattern| workspace_glob_matches(pattern, &path))
        {
            bail!("WORKSPACE_FETCH_DENIED: {path} is not in permissions.workspace_paths");
        }
        let source = resolve_workspace_file(workspace, relative)?;
        let metadata = std::fs::symlink_metadata(&source)
            .map_err(|_| anyhow!("WORKSPACE_FETCH_NOT_FOUND: {path}"))?;
        if !metadata.is_file() {
            bail!("WORKSPACE_FETCH_NOT_FILE: only regular files are fetchable: {path}");
        }
        if metadata.len() > MAX_MATERIALIZED_INPUT_BYTES {
            bail!("WORKSPACE_FETCH_TOO_LARGE: {path} exceeds {MAX_MATERIALIZED_INPUT_BYTES} bytes");
        }
        if total + metadata.len() > manifest.limits.max_workspace_fetch_bytes {
            bail!(
                "WORKSPACE_FETCH_QUOTA: call exceeds {} bytes",
                manifest.limits.max_workspace_fetch_bytes
            );
        }
        let target = directory.path().join("workspace").join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("could not create {}", parent.display()))?;
        }
        let (sha256, copied) = copy_and_hash(&source, &target)?;
        if copied != metadata.len() {
            bail!("WORKSPACE_FETCH_NOT_FOUND: {path} changed while being fetched");
        }
        total += copied;
        let guest_relative = relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let mut item = json!({
            "path": path,
            "guest_path": format!("/plugin/.clawseed-input/{call_id}/workspace/{guest_relative}"),
            "name": relative
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("file"),
            "size_bytes": copied,
            "sha256": sha256,
        });
        if let Some(excerpt) = read_text_excerpt(&target, INPUT_EXCERPT_CHARS) {
            item["excerpt"] = json!(excerpt);
        }
        tracing::debug!(path = %path, bytes = copied, "fetched workspace file for plugin call");
        items.push(item);
    }
    Ok(MaterializedWorkspaceFiles {
        _directory: Some(directory),
        items,
    })
}

#[async_trait]
impl Tool for PluginTool {
    fn name(&self) -> &str {
        &self.qualified_name
    }

    fn description(&self) -> &str {
        &self.spec.description
    }

    fn parameters_schema(&self) -> Value {
        self.spec.parameters.clone()
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> Result<ToolResult> {
        self.client.call(self, args, ctx).await
    }
}

/// One entry of a plugin result's `media[]`: exactly one source is allowed.
#[derive(Debug, Clone, Deserialize)]
pub struct PluginMediaDeclaration {
    pub key: String,
    pub kind: String,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub data_base64: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug)]
struct PluginToolOutput {
    result: ToolResult,
    declarations: Vec<PluginMediaDeclaration>,
}

/// Convert the transport-neutral CETP result into the Agent tool result.
///
/// Plugins may return any JSON value directly, or
/// `{ "output": ..., "media": [...], "presentation": ... }`. Media is declared
/// separately so the host can admit it before anything reaches a client.
fn plugin_tool_result(value: Value) -> Result<PluginToolOutput> {
    let (output_value, presentation, declarations) = match value {
        Value::Object(mut object) => {
            let presentation = object
                .remove("presentation")
                .map(serde_json::from_value::<ToolPresentation>)
                .transpose()
                .context("invalid plugin tool presentation")?;
            let declarations = match object.remove("media") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(items)) => items
                    .into_iter()
                    .map(serde_json::from_value::<PluginMediaDeclaration>)
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .context("invalid plugin media declaration")?,
                Some(_) => bail!("plugin media must be an array of declarations"),
            };
            let output_value = object.remove("output").unwrap_or(Value::Object(object));
            (output_value, presentation, declarations)
        }
        value => (value, None, Vec::new()),
    };
    if let Some(presentation) = &presentation {
        presentation
            .validate()
            .context("invalid plugin tool presentation")?;
        reject_legacy_media_blocks(presentation)?;
    }
    let output = match output_value {
        Value::String(value) => value,
        value => serde_json::to_string(&value)?,
    };
    Ok(PluginToolOutput {
        result: ToolResult {
            media: Vec::new(),
            success: true,
            output,
            error: None,
            presentation,
        },
        declarations,
    })
}

/// v1 image/audio/video blocks carried a path or URL the host used to resolve
/// implicitly. Media must now be declared in `media[]` and referenced by
/// `media_key`/`media_id` in a v2 block; no compatibility branch is kept.
fn reject_legacy_media_blocks(presentation: &ToolPresentation) -> Result<()> {
    for block in &presentation.blocks {
        if matches!(
            block,
            ContentBlock::Image { .. } | ContentBlock::Audio { .. } | ContentBlock::Video { .. }
        ) {
            bail!(
                "PLUGIN_MEDIA_DECLARATION_REQUIRED: declare media in media[] and reference media_key/media_id in a v2 media block"
            );
        }
    }
    Ok(())
}

fn media_error(error: clawseed_api::media::MediaError) -> anyhow::Error {
    anyhow!("{}: {error}", error.code())
}

/// Per-call admission environment shared by every declared media item.
struct MediaAdmission<'a> {
    manifest: &'a PluginManifest,
    out_dir: &'a Path,
    workspace_mount: Option<&'a Path>,
    admitter: &'a dyn MediaAdmitter,
}

/// Admit every declared media item and return it keyed by declaration key.
///
/// Runs while the plugin process lock is held, before the per-call output
/// directory is removed.
async fn admit_plugin_media(
    manifest: &PluginManifest,
    out_dir: &Path,
    workspace_mount: Option<&Path>,
    admitter: Option<&dyn MediaAdmitter>,
    declarations: &[PluginMediaDeclaration],
) -> Result<Vec<(String, MediaRef)>> {
    if declarations.is_empty() {
        return Ok(Vec::new());
    }
    if manifest.media_contract != Some(MEDIA_CONTRACT_V2) {
        bail!(
            "PLUGIN_MEDIA_CONTRACT_REQUIRED: returning media requires media_contract: {MEDIA_CONTRACT_V2}"
        );
    }
    if manifest.permissions.media == "none" {
        bail!("PLUGIN_MEDIA_PERMISSION_DENIED: permissions.media is none");
    }
    let admitter = admitter
        .ok_or_else(|| anyhow!("MEDIA_STORAGE_UNAVAILABLE: no session media admission is bound"))?;
    let env = MediaAdmission {
        manifest,
        out_dir,
        workspace_mount,
        admitter,
    };
    if declarations.len() > MAX_MEDIA_DECLARATIONS {
        bail!("plugin declared more than {MAX_MEDIA_DECLARATIONS} media items");
    }
    let mut admitted = Vec::new();
    let mut seen = HashSet::new();
    for declaration in declarations {
        let key = declaration.key.trim();
        if key.is_empty() || key.len() > 128 || key.chars().any(char::is_control) {
            bail!("invalid plugin media key");
        }
        if !seen.insert(key.to_string()) {
            bail!("duplicate plugin media key: {key}");
        }
        let kind = MediaKind::parse(&declaration.kind)
            .ok_or_else(|| anyhow!("unsupported plugin media kind: {}", declaration.kind))?;
        let name = declaration.name.as_deref().or_else(|| {
            declaration
                .path
                .as_deref()
                .and_then(|path| Path::new(path).file_name())
                .and_then(|name| name.to_str())
        });
        let mime = declaration.mime_type.as_deref();
        let media = match (
            &declaration.path,
            &declaration.data_base64,
            &declaration.url,
        ) {
            (Some(path), None, None) => {
                admit_declared_path(&env, declaration.root.as_deref(), path, name, mime)?
            }
            (None, Some(data), None) => {
                let bytes = decode_inline_media(data)?;
                admitter
                    .admit_bytes(name, mime, &bytes)
                    .map_err(media_error)?
            }
            (None, None, Some(url)) => {
                let bytes = download_plugin_media(manifest, url).await?;
                admitter
                    .admit_bytes(name, mime, &bytes)
                    .map_err(media_error)?
            }
            _ => bail!("plugin media {key} must carry exactly one of path, data_base64 or url"),
        };
        if media.kind != kind {
            bail!(
                "PLUGIN_MEDIA_KIND_MISMATCH: {key} declared {} but content is {}",
                declaration.kind,
                media.kind.as_str()
            );
        }
        admitted.push((key.to_string(), media));
    }
    Ok(admitted)
}

/// Resolve a declared root-relative path and admit the file.
///
/// `out` is this call's temporary directory; `workspace` is the plugin's actual
/// mount (never the agent cwd) and additionally requires write permissions.
/// The read-only plugin directory can never be an output root.
fn admit_declared_path(
    env: &MediaAdmission<'_>,
    root: Option<&str>,
    path: &str,
    name: Option<&str>,
    declared_mime: Option<&str>,
) -> Result<MediaRef> {
    let relative = Path::new(path);
    if path.is_empty()
        || relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        bail!("PLUGIN_MEDIA_PATH_INVALID: media path must be relative without ..: {path}");
    }
    match root.unwrap_or("out") {
        "out" => {
            let canonical_root = env
                .out_dir
                .canonicalize()
                .map_err(|_| anyhow!("PLUGIN_MEDIA_PATH_INVALID: call output directory is gone"))?;
            let canonical = env.out_dir.join(relative).canonicalize().map_err(|_| {
                anyhow!("PLUGIN_MEDIA_PATH_INVALID: output file is missing: {path}")
            })?;
            // canonicalize resolves symlinks, so any difference means the path
            // left the call directory or traversed a link.
            if canonical != canonical_root.join(relative) {
                bail!("PLUGIN_MEDIA_PATH_INVALID: output path resolves outside the call directory");
            }
            env.admitter
                .admit_file(&canonical, name, declared_mime)
                .map_err(media_error)
        }
        "workspace" => {
            if env.manifest.permissions.media != "write"
                || env.manifest.permissions.workspace != "write"
            {
                bail!(
                    "PLUGIN_MEDIA_PERMISSION_DENIED: root=workspace requires media=write and workspace=write"
                );
            }
            let mount = env.workspace_mount.ok_or_else(|| {
                anyhow!("PLUGIN_MEDIA_PERMISSION_DENIED: plugin has no workspace mount")
            })?;
            env.admitter
                .admit_workspace_file(mount, relative, None)
                .map_err(media_error)
        }
        "plugin" => bail!(
            "PLUGIN_MEDIA_PERMISSION_DENIED: the plugin directory is read-only and cannot be a media output root"
        ),
        other => bail!("PLUGIN_MEDIA_PATH_INVALID: unsupported media root: {other}"),
    }
}

fn decode_inline_media(data: &str) -> Result<Vec<u8>> {
    // Bound the encoded form before allocating the decoded buffer.
    if data.len() > MAX_INLINE_MEDIA_BYTES * 2 {
        bail!("PLUGIN_MEDIA_TOO_LARGE: inline media exceeds {MAX_INLINE_MEDIA_BYTES} bytes");
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .context("invalid base64 media payload")?;
    if bytes.len() > MAX_INLINE_MEDIA_BYTES {
        bail!("PLUGIN_MEDIA_TOO_LARGE: inline media exceeds {MAX_INLINE_MEDIA_BYTES} bytes");
    }
    Ok(bytes)
}

/// Download a declared HTTPS URL with the same SSRF posture as `http_request`:
/// no redirects, no userinfo, no private/local hosts, and a hard byte ceiling.
async fn download_plugin_media(manifest: &PluginManifest, url: &str) -> Result<Vec<u8>> {
    if manifest.permissions.network != "allow" {
        bail!("PLUGIN_MEDIA_PERMISSION_DENIED: downloading media requires network=allow");
    }
    if !url.starts_with("https://") {
        bail!("PLUGIN_MEDIA_URL_INVALID: media URL must use HTTPS");
    }
    let host = crate::http_request::extract_host(url)?;
    if crate::http_request::is_private_or_local_host(&host) {
        bail!("PLUGIN_MEDIA_URL_INVALID: media URL host is not allowed");
    }
    // A public name can still resolve to a private address.
    let addresses = tokio::net::lookup_host((host.as_str(), 443))
        .await
        .context("could not resolve media URL host")?;
    let mut resolved = false;
    for address in addresses {
        resolved = true;
        if crate::http_request::is_private_or_local_host(&address.ip().to_string()) {
            bail!("PLUGIN_MEDIA_URL_INVALID: media URL resolves to a private address");
        }
    }
    if !resolved {
        bail!("PLUGIN_MEDIA_URL_INVALID: media URL host did not resolve");
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut response = client
        .get(url)
        .send()
        .await
        .context("media download failed")?;
    if !response.status().is_success() {
        bail!(
            "PLUGIN_MEDIA_URL_INVALID: media download returned {}",
            response.status()
        );
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_URL_MEDIA_BYTES)
    {
        bail!("PLUGIN_MEDIA_TOO_LARGE: media download exceeds {MAX_URL_MEDIA_BYTES} bytes");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.context("media download failed")? {
        if bytes.len().saturating_add(chunk.len()) > MAX_URL_MEDIA_BYTES as usize {
            bail!("PLUGIN_MEDIA_TOO_LARGE: media download exceeds {MAX_URL_MEDIA_BYTES} bytes");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Replace plugin-declared keys with admitted ids and authoritative metadata.
///
/// An existing `media_id` must resolve inside the bound session, so a plugin
/// cannot reference another session's media.
fn rewrite_presentation(
    presentation: &mut ToolPresentation,
    admitted: &HashMap<String, MediaRef>,
    admitter: Option<&dyn MediaAdmitter>,
) -> Result<()> {
    for block in &mut presentation.blocks {
        let items = match block {
            ContentBlock::Media { items, .. } | ContentBlock::File { items } => items,
            _ => continue,
        };
        for item in items {
            let media = if let Some(key) = item.media_key.take() {
                admitted.get(&key).cloned().ok_or_else(|| {
                    anyhow!("PLUGIN_MEDIA_UNKNOWN_KEY: presentation references undeclared media key {key}")
                })?
            } else if let Some(id) = item.media_id.as_deref() {
                let admitter = admitter.ok_or_else(|| {
                    anyhow!("MEDIA_STORAGE_UNAVAILABLE: cannot resolve media id {id}")
                })?;
                let (_file, media) = admitter.resolve(id).map_err(media_error)?;
                media
            } else {
                bail!("media item requires media_id or media_key");
            };
            fill_media_item(item, &media);
            if let Some(poster) = item.poster_media_id.as_deref() {
                let admitter = admitter.ok_or_else(|| {
                    anyhow!("MEDIA_STORAGE_UNAVAILABLE: cannot resolve poster media id")
                })?;
                admitter.resolve(poster).map_err(media_error)?;
            }
        }
    }
    presentation
        .validate()
        .context("invalid plugin tool presentation")?;
    Ok(())
}

fn fill_media_item(item: &mut PresentationMediaItem, media: &MediaRef) {
    item.media_id = Some(media.media_id.clone());
    item.media_key = None;
    item.mime = Some(media.mime.clone());
    item.bytes = Some(media.bytes);
    item.width = media.width;
    item.height = media.height;
    item.duration_ms = media.duration_ms;
    item.name = Some(media.name.clone());
}

/// Discover and initialize local plugins.
pub async fn load_plugin_tools(
    workspace_dir: &Path,
    config: &PluginsConfig,
) -> Vec<PluginToolRegistration> {
    load_plugin_tools_with_mounts(workspace_dir, config, &[]).await
}

pub async fn load_plugin_tools_with_mounts(
    workspace_dir: &Path,
    config: &PluginsConfig,
    mounts: &[clawseed_api::tool_context::BindMount],
) -> Vec<PluginToolRegistration> {
    if !crate::plugin_runtime_available() {
        tracing::debug!("plugin runtime is unavailable on this platform; skipping plugin loading");
        return Vec::new();
    }
    // Sessions that died with the process (app update, force stop, crash) leave
    // their task directory behind, including a full workspace snapshot. Reclaim
    // them once per process, even when no plugin is installed any more.
    crate::platform::linux::sweep_stale_task_dirs_once(None);
    // Installed plugins always load. Which persona may use them is decided
    // by per-persona tool admission, not by a global master switch.
    if config.max_loaded == 0 {
        return Vec::new();
    }
    let mut roots = vec![workspace_dir.join(".clawseed/plugins")];
    roots.extend(config.extra_roots.iter().map(PathBuf::from));
    let mut seen = HashSet::new();
    let mut registrations = Vec::new();
    let mut loaded_plugins = 0usize;
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut plugin_dirs: Vec<_> = entries
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        plugin_dirs.sort();
        for plugin_dir in plugin_dirs {
            if loaded_plugins >= config.max_loaded {
                return registrations;
            }
            let manifest_path = plugin_dir.join("manifest.json");
            let manifest = match std::fs::read(&manifest_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<PluginManifest>(&bytes).ok())
            {
                Some(manifest) => manifest,
                None => {
                    tracing::warn!(path = %manifest_path.display(), "skipping invalid plugin manifest");
                    continue;
                }
            };
            if !config.allowed.is_empty()
                && !config.allowed.iter().any(|id| id == &manifest.plugin_id)
            {
                continue;
            }
            if config.denied.iter().any(|id| id == &manifest.plugin_id)
                || !seen.insert(manifest.plugin_id.clone())
            {
                continue;
            }
            let plugin_id = manifest.plugin_id.clone();
            let entry = match manifest.validate(&plugin_dir) {
                Ok(entry) => entry,
                Err(error) => {
                    tracing::warn!(plugin = %plugin_id, "skipping invalid plugin: {error:#}");
                    continue;
                }
            };
            let client = match PluginClient::start(
                manifest,
                plugin_dir,
                entry,
                workspace_dir.to_path_buf(),
                mounts.to_vec(),
            )
            .await
            {
                Ok(client) => client,
                Err(error) => {
                    tracing::warn!(plugin = %plugin_id, "failed to start plugin: {error:#}");
                    continue;
                }
            };
            let specs = match client.list_tools().await {
                Ok(specs) => specs,
                Err(error) => {
                    tracing::warn!(plugin = %plugin_id, "failed to list plugin tools: {error:#}");
                    continue;
                }
            };
            loaded_plugins += 1;
            for spec in specs {
                if !valid_tool_name(&spec.name) {
                    tracing::warn!(plugin = %plugin_id, tool = %spec.name, "skipping invalid plugin tool name");
                    continue;
                }
                let inner_name = spec.name.clone();
                let qualified_name = format!("{plugin_id}__{inner_name}");
                registrations.push(PluginToolRegistration {
                    tool: Box::new(PluginTool {
                        client: Arc::clone(&client),
                        inner_name,
                        spec,
                        qualified_name,
                    }),
                    source: ToolSource::Plugin {
                        plugin_id: plugin_id.clone(),
                    },
                    session: PluginSessionHandle(Arc::clone(&client)),
                });
            }
        }
    }
    registrations
}

fn valid_tool_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_api::media::{MediaError, MediaPage};
    use clawseed_config::schema::PluginsConfig;
    use std::fs;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::tempdir;

    struct TestContext {
        workspace: PathBuf,
    }

    impl ToolContext for TestContext {
        fn workspace_dir(&self) -> &Path {
            &self.workspace
        }
    }

    struct MediaContext {
        workspace: PathBuf,
        images: Vec<clawseed_api::provider::ImageAttachment>,
        admitter: Option<Arc<dyn MediaAdmitter>>,
    }

    impl ToolContext for MediaContext {
        fn workspace_dir(&self) -> &Path {
            &self.workspace
        }

        fn image_attachments(&self) -> &[clawseed_api::provider::ImageAttachment] {
            &self.images
        }

        fn media_admitter(&self) -> Option<Arc<dyn MediaAdmitter>> {
            self.admitter.clone()
        }
    }

    fn runtime_configured() -> bool {
        std::env::var_os("CLAWSEED_PROOT_RUNTIME_DIR").is_some()
    }

    /// The host stores handles in shared state and stops sessions from async
    /// tasks; the handle must be cheap to clone and safe to share.
    #[test]
    fn plugin_session_handle_is_clone_send_sync() {
        fn assert_clone_send_sync<T: Clone + Send + Sync>() {}
        assert_clone_send_sync::<PluginSessionHandle>();
    }

    const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    fn png_bytes() -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(PNG_1X1)
            .unwrap()
    }

    /// In-memory stand-in for the gateway's session-bound admitter.
    struct MockAdmitter {
        dir: PathBuf,
        next: AtomicUsize,
        items: Mutex<HashMap<String, (PathBuf, MediaRef)>>,
    }

    impl MockAdmitter {
        fn new(dir: &Path) -> Self {
            Self {
                dir: dir.to_path_buf(),
                next: AtomicUsize::new(1),
                items: Mutex::new(HashMap::new()),
            }
        }

        fn classify(bytes: &[u8], name: &str) -> (MediaKind, &'static str) {
            if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                (MediaKind::Image, "image/png")
            } else if bytes.starts_with(b"%PDF") {
                (MediaKind::Document, "application/pdf")
            } else if name.ends_with(".mp4") {
                (MediaKind::Video, "video/mp4")
            } else {
                (MediaKind::Document, "text/plain")
            }
        }

        fn record(&self, id: String, bytes: &[u8], name: &str, offloaded: bool) -> MediaRef {
            let path = self.dir.join(&id);
            fs::write(&path, bytes).unwrap();
            let (kind, mime) = Self::classify(bytes, name);
            let media = MediaRef {
                media_id: id.clone(),
                kind,
                mime: mime.into(),
                bytes: bytes.len() as u64,
                width: (kind == MediaKind::Image).then_some(1),
                height: (kind == MediaKind::Image).then_some(1),
                duration_ms: None,
                name: name.into(),
                sha256: "0".repeat(64),
                offloaded,
            };
            self.items.lock().unwrap().insert(id, (path, media.clone()));
            media
        }

        fn store(&self, prefix: &str, bytes: &[u8], name: &str) -> MediaRef {
            let n = self.next.fetch_add(1, Ordering::SeqCst);
            self.record(format!("{prefix}_{n}"), bytes, name, false)
        }

        fn seed(&self, id: &str, bytes: &[u8], name: &str) -> MediaRef {
            self.record(id.into(), bytes, name, false)
        }

        fn mark_offloaded(&self, id: &str) {
            self.items.lock().unwrap().get_mut(id).unwrap().1.offloaded = true;
        }
    }

    impl MediaAdmitter for MockAdmitter {
        fn admit_bytes(
            &self,
            name: Option<&str>,
            _declared_mime: Option<&str>,
            bytes: &[u8],
        ) -> Result<MediaRef, MediaError> {
            Ok(self.store("med", bytes, name.unwrap_or("file")))
        }

        fn snapshot_path(
            &self,
            path: &Path,
            _turn_id: Option<&str>,
        ) -> Result<MediaRef, MediaError> {
            let bytes = fs::read(path).map_err(|_| MediaError::PathUnavailable)?;
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_string();
            Ok(self.store("wm", &bytes, &name))
        }

        fn read_page(
            &self,
            media_id: &str,
            start: u64,
            count: u64,
        ) -> Result<MediaPage, MediaError> {
            let items = self.items.lock().unwrap();
            let (path, _) = items.get(media_id).ok_or(MediaError::NotFound)?;
            let text = fs::read_to_string(path).map_err(|_| MediaError::PathUnavailable)?;
            let chars: Vec<char> = text.chars().collect();
            let start = (start as usize).min(chars.len());
            let end = start.saturating_add(count as usize).min(chars.len());
            Ok(MediaPage {
                media_id: media_id.into(),
                content: chars[start..end].iter().collect(),
                start: start as u64,
                next: (end < chars.len()).then_some(end as u64),
                eof: end >= chars.len(),
                total_chars: chars.len() as u64,
            })
        }

        fn admit_file(
            &self,
            path: &Path,
            name: Option<&str>,
            _declared_mime: Option<&str>,
        ) -> Result<MediaRef, MediaError> {
            let bytes = fs::read(path).map_err(|_| MediaError::PathUnavailable)?;
            let fallback = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_string();
            Ok(self.store("med", &bytes, name.unwrap_or(&fallback)))
        }

        fn admit_workspace_file(
            &self,
            root: &Path,
            path: &Path,
            _turn_id: Option<&str>,
        ) -> Result<MediaRef, MediaError> {
            let bytes = fs::read(root.join(path)).map_err(|_| MediaError::PathUnavailable)?;
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_string();
            Ok(self.store("wm", &bytes, &name))
        }

        fn resolve(&self, media_id: &str) -> Result<(std::fs::File, MediaRef), MediaError> {
            let items = self.items.lock().unwrap();
            let (path, media) = items.get(media_id).ok_or(MediaError::NotFound)?;
            Ok((
                fs::File::open(path).map_err(|_| MediaError::PathUnavailable)?,
                media.clone(),
            ))
        }
    }

    fn manifest_with(media: &str, contract: Option<u32>, workspace: &str) -> PluginManifest {
        PluginManifest {
            schema_version: 1,
            plugin_id: "example.media".into(),
            name: "Media".into(),
            version: "0.1.0".into(),
            description: None,
            entry: "entry.py".into(),
            protocol: ProtocolConfig {
                versions: vec![2],
                transport: "stdio".into(),
            },
            runtime: RuntimeConfig {
                language: "python".into(),
                components: vec!["python".into()],
            },
            media_contract: contract,
            permissions: PermissionsConfig {
                workspace: workspace.into(),
                workspace_paths: Vec::new(),
                media: media.into(),
                network: "deny".into(),
                environment: Vec::new(),
            },
            limits: LimitsConfig::default(),
        }
    }

    fn plugin_root() -> tempfile::TempDir {
        let root = tempdir().unwrap();
        fs::write(root.path().join("entry.py"), "print('ok')").unwrap();
        root
    }

    fn declaration(key: &str, kind: &str, root: &str, path: &str) -> PluginMediaDeclaration {
        PluginMediaDeclaration {
            key: key.into(),
            kind: kind.into(),
            root: Some(root.into()),
            path: Some(path.into()),
            mime_type: None,
            name: None,
            data_base64: None,
            url: None,
        }
    }

    #[test]
    fn validates_python_and_node_manifests() {
        let root = plugin_root();
        let manifest = manifest_with("none", None, "none");
        assert!(manifest.validate(root.path()).is_ok());
        let mut node_manifest = manifest.clone();
        node_manifest.runtime.language = "node".into();
        assert!(node_manifest.validate(root.path()).is_ok());
    }

    #[test]
    fn media_contract_is_required_for_media_permissions_and_must_be_two() {
        let root = plugin_root();
        let error = manifest_with("read", None, "none")
            .validate(root.path())
            .unwrap_err()
            .to_string();
        assert!(error.contains("PLUGIN_MEDIA_CONTRACT_REQUIRED"), "{error}");
        for bad in [1u32, 3] {
            let error = manifest_with("none", Some(bad), "none")
                .validate(root.path())
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("PLUGIN_MEDIA_CONTRACT_UNSUPPORTED"),
                "{error}"
            );
        }
        assert!(
            manifest_with("write", Some(2), "write")
                .validate(root.path())
                .is_ok()
        );
        // A plain-text plugin may omit both fields.
        assert!(
            manifest_with("none", None, "read")
                .validate(root.path())
                .is_ok()
        );
        let mut invalid = manifest_with("none", None, "none");
        invalid.permissions.media = "readwrite".into();
        assert!(
            invalid
                .validate(root.path())
                .unwrap_err()
                .to_string()
                .contains("unsupported media permission")
        );
    }

    #[test]
    fn plugin_result_preserves_legacy_json_values() {
        let output = plugin_tool_result(json!({"temperature": 21})).unwrap();
        assert_eq!(output.result.output, r#"{"temperature":21}"#);
        assert!(output.result.presentation.is_none());
        assert!(output.declarations.is_empty());
    }

    #[test]
    fn plugin_result_parses_media_declarations_and_v2_presentation() {
        let output = plugin_tool_result(json!({
            "output": "generated cat.png",
            "media": [{
                "key": "cat",
                "kind": "image",
                "root": "out",
                "path": "cat.png",
                "mime_type": "image/png"
            }],
            "presentation": {
                "version": 2,
                "blocks": [{
                    "type": "media",
                    "kind": "image",
                    "items": [{"media_key": "cat"}]
                }]
            }
        }))
        .unwrap();
        assert_eq!(output.result.output, "generated cat.png");
        assert_eq!(output.declarations.len(), 1);
        assert_eq!(output.declarations[0].key, "cat");
        assert_eq!(output.declarations[0].root.as_deref(), Some("out"));
        assert!(output.result.media.is_empty(), "host admits media later");
    }

    #[test]
    fn plugin_result_rejects_implicit_v1_media_blocks() {
        for media in [
            json!({"path": "result.png", "mime_type": "image/png"}),
            json!({"url": "https://cdn.example.com/result.png"}),
        ] {
            let error = plugin_tool_result(json!({
                "output": "x",
                "presentation": {
                    "version": 1,
                    "blocks": [{"type": "image", "media": media}]
                }
            }))
            .unwrap_err();
            assert!(
                format!("{error:#}").contains("PLUGIN_MEDIA_DECLARATION_REQUIRED"),
                "{error:#}"
            );
        }
    }

    #[test]
    fn plugin_result_rejects_non_array_media() {
        assert!(
            plugin_tool_result(json!({"output": "x", "media": {"key": "cat"}}))
                .unwrap_err()
                .to_string()
                .contains("array of declarations")
        );
    }

    #[tokio::test]
    async fn admits_out_root_media_for_read_only_workspace_plugins() {
        let root = plugin_root();
        let store = tempdir().unwrap();
        let admitter = MockAdmitter::new(store.path());
        let out_dir = root.path().join("out-call");
        fs::create_dir_all(&out_dir).unwrap();
        fs::write(out_dir.join("cat.png"), png_bytes()).unwrap();
        let manifest = manifest_with("read", Some(2), "read");
        let admitted = admit_plugin_media(
            &manifest,
            &out_dir,
            None,
            Some(&admitter),
            &[declaration("cat", "image", "out", "cat.png")],
        )
        .await
        .unwrap();
        assert_eq!(admitted.len(), 1);
        assert_eq!(admitted[0].0, "cat");
        assert!(admitted[0].1.media_id.starts_with("med_"));
        assert_eq!(admitted[0].1.kind, MediaKind::Image);
    }

    #[tokio::test]
    async fn workspace_root_requires_write_permissions_and_uses_the_plugin_mount() {
        let root = plugin_root();
        let store = tempdir().unwrap();
        let admitter = MockAdmitter::new(store.path());
        let out_dir = root.path().join("out-call");
        fs::create_dir_all(&out_dir).unwrap();
        let mount = root.path().join("anchor");
        fs::create_dir_all(&mount).unwrap();
        fs::write(mount.join("report.png"), png_bytes()).unwrap();

        let denied = manifest_with("read", Some(2), "write");
        let error = admit_plugin_media(
            &denied,
            &out_dir,
            Some(&mount),
            Some(&admitter),
            &[declaration("r", "image", "workspace", "report.png")],
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("PLUGIN_MEDIA_PERMISSION_DENIED"),
            "{error}"
        );

        let allowed = manifest_with("write", Some(2), "write");
        let admitted = admit_plugin_media(
            &allowed,
            &out_dir,
            Some(&mount),
            Some(&admitter),
            &[declaration("r", "image", "workspace", "report.png")],
        )
        .await
        .unwrap();
        assert!(admitted[0].1.media_id.starts_with("wm_"));

        // Without a workspace mount the same declaration cannot be resolved.
        let error = admit_plugin_media(
            &allowed,
            &out_dir,
            None,
            Some(&admitter),
            &[declaration("r", "image", "workspace", "report.png")],
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("no workspace mount"));
    }

    #[tokio::test]
    async fn rejects_unsafe_output_roots_and_paths() {
        let root = plugin_root();
        let store = tempdir().unwrap();
        let admitter = MockAdmitter::new(store.path());
        let out_dir = root.path().join("out-call");
        fs::create_dir_all(&out_dir).unwrap();
        fs::write(out_dir.join("cat.png"), png_bytes()).unwrap();
        let outside = root.path().join("outside.png");
        fs::write(&outside, png_bytes()).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, out_dir.join("link.png")).unwrap();
        let manifest = manifest_with("write", Some(2), "write");

        for (declaration_item, expected) in [
            (declaration("a", "image", "plugin", "cat.png"), "read-only"),
            (
                declaration("b", "image", "out", "../outside.png"),
                "PATH_INVALID",
            ),
            (
                declaration("c", "image", "out", "/etc/passwd"),
                "PATH_INVALID",
            ),
            (
                declaration("d", "image", "out", "missing.png"),
                "PATH_INVALID",
            ),
            (
                declaration("e", "image", "bogus", "cat.png"),
                "PATH_INVALID",
            ),
        ] {
            let error = admit_plugin_media(
                &manifest,
                &out_dir,
                Some(root.path()),
                Some(&admitter),
                &[declaration_item],
            )
            .await
            .unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }

        #[cfg(unix)]
        {
            let error = admit_plugin_media(
                &manifest,
                &out_dir,
                Some(root.path()),
                Some(&admitter),
                &[declaration("f", "image", "out", "link.png")],
            )
            .await
            .unwrap_err();
            assert!(
                error.to_string().contains("outside the call directory"),
                "{error}"
            );
        }
    }

    #[tokio::test]
    async fn admission_enforces_contract_permission_kind_and_keys() {
        let root = plugin_root();
        let store = tempdir().unwrap();
        let admitter = MockAdmitter::new(store.path());
        let out_dir = root.path().join("out-call");
        fs::create_dir_all(&out_dir).unwrap();
        fs::write(out_dir.join("cat.png"), png_bytes()).unwrap();
        let items = [declaration("cat", "image", "out", "cat.png")];

        let error = admit_plugin_media(
            &manifest_with("read", None, "none"),
            &out_dir,
            None,
            Some(&admitter),
            &items,
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("PLUGIN_MEDIA_CONTRACT_REQUIRED"),
            "{error}"
        );

        let error = admit_plugin_media(
            &manifest_with("none", Some(2), "none"),
            &out_dir,
            None,
            Some(&admitter),
            &items,
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("PLUGIN_MEDIA_PERMISSION_DENIED"),
            "{error}"
        );

        let error = admit_plugin_media(
            &manifest_with("read", Some(2), "none"),
            &out_dir,
            None,
            None,
            &items,
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("MEDIA_STORAGE_UNAVAILABLE"),
            "{error}"
        );

        let error = admit_plugin_media(
            &manifest_with("read", Some(2), "none"),
            &out_dir,
            None,
            Some(&admitter),
            &[declaration("cat", "video", "out", "cat.png")],
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("PLUGIN_MEDIA_KIND_MISMATCH"),
            "{error}"
        );

        let error = admit_plugin_media(
            &manifest_with("read", Some(2), "none"),
            &out_dir,
            None,
            Some(&admitter),
            &[
                declaration("cat", "image", "out", "cat.png"),
                declaration("cat", "image", "out", "cat.png"),
            ],
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("duplicate"), "{error}");

        // No declarations is always fine, even for a plain-text plugin.
        assert!(
            admit_plugin_media(
                &manifest_with("none", None, "none"),
                &out_dir,
                None,
                None,
                &[]
            )
            .await
            .unwrap()
            .is_empty()
        );
    }

    #[tokio::test]
    async fn inline_and_url_media_sources_are_bounded_and_permission_checked() {
        let root = plugin_root();
        let store = tempdir().unwrap();
        let admitter = MockAdmitter::new(store.path());
        let out_dir = root.path().join("out-call");
        fs::create_dir_all(&out_dir).unwrap();
        let manifest = manifest_with("read", Some(2), "none");

        let inline = PluginMediaDeclaration {
            data_base64: Some(PNG_1X1.into()),
            ..declaration("cat", "image", "out", "cat.png")
        };
        // path must not coexist with another source
        let mut both = inline.clone();
        both.path = Some("cat.png".into());
        assert!(
            admit_plugin_media(&manifest, &out_dir, None, Some(&admitter), &[both])
                .await
                .unwrap_err()
                .to_string()
                .contains("exactly one of")
        );
        let mut only_inline = inline.clone();
        only_inline.path = None;
        only_inline.root = None;
        let admitted =
            admit_plugin_media(&manifest, &out_dir, None, Some(&admitter), &[only_inline])
                .await
                .unwrap();
        assert_eq!(admitted[0].1.kind, MediaKind::Image);

        let oversized = PluginMediaDeclaration {
            path: None,
            root: None,
            data_base64: Some("A".repeat(MAX_INLINE_MEDIA_BYTES * 2 + 4)),
            ..declaration("big", "image", "out", "big.png")
        };
        assert!(
            admit_plugin_media(&manifest, &out_dir, None, Some(&admitter), &[oversized])
                .await
                .unwrap_err()
                .to_string()
                .contains("PLUGIN_MEDIA_TOO_LARGE")
        );

        let url = PluginMediaDeclaration {
            path: None,
            root: None,
            url: Some("https://example.com/cat.png".into()),
            ..declaration("remote", "image", "out", "cat.png")
        };
        assert!(
            admit_plugin_media(
                &manifest,
                &out_dir,
                None,
                Some(&admitter),
                std::slice::from_ref(&url),
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("network=allow")
        );
        let mut online = manifest.clone();
        online.permissions.network = "allow".into();
        let mut insecure = url.clone();
        insecure.url = Some("http://example.com/cat.png".into());
        assert!(
            admit_plugin_media(&online, &out_dir, None, Some(&admitter), &[insecure])
                .await
                .unwrap_err()
                .to_string()
                .contains("HTTPS")
        );
        let mut local = url.clone();
        local.url = Some("https://127.0.0.1/cat.png".into());
        assert!(
            admit_plugin_media(&online, &out_dir, None, Some(&admitter), &[local])
                .await
                .unwrap_err()
                .to_string()
                .contains("not allowed")
        );
    }

    #[test]
    fn presentation_keys_are_rewritten_to_admitted_ids() {
        let store = tempdir().unwrap();
        let admitter = MockAdmitter::new(store.path());
        let media = admitter.seed("med_7", &png_bytes(), "cat.png");
        let mut admitted = HashMap::new();
        admitted.insert("cat".to_string(), media.clone());
        let mut presentation = ToolPresentation::new_v2(vec![ContentBlock::Media {
            kind: MediaKind::Image,
            status: Some("done".into()),
            job_id: None,
            items: vec![PresentationMediaItem {
                media_key: Some("cat".into()),
                ..Default::default()
            }],
            prompt: None,
            revised_prompt: None,
            error: None,
        }]);
        rewrite_presentation(&mut presentation, &admitted, Some(&admitter)).unwrap();
        let ContentBlock::Media { items, .. } = &presentation.blocks[0] else {
            panic!("expected a media block");
        };
        assert_eq!(items[0].media_id.as_deref(), Some("med_7"));
        assert!(items[0].media_key.is_none());
        assert_eq!(items[0].mime.as_deref(), Some("image/png"));
        assert_eq!(items[0].bytes, Some(media.bytes));
        assert_eq!(items[0].name.as_deref(), Some("cat.png"));
        let json = serde_json::to_string(&presentation).unwrap();
        assert!(!json.contains("media_key"));
    }

    #[test]
    fn presentation_rejects_unknown_keys_and_foreign_ids() {
        let store = tempdir().unwrap();
        let admitter = MockAdmitter::new(store.path());
        admitter.seed("med_7", &png_bytes(), "cat.png");
        let admitted = HashMap::new();
        let block = |item: PresentationMediaItem| {
            ToolPresentation::new_v2(vec![ContentBlock::File { items: vec![item] }])
        };
        let mut unknown = block(PresentationMediaItem {
            media_key: Some("nope".into()),
            ..Default::default()
        });
        assert!(
            rewrite_presentation(&mut unknown, &admitted, Some(&admitter))
                .unwrap_err()
                .to_string()
                .contains("PLUGIN_MEDIA_UNKNOWN_KEY")
        );
        let mut foreign = block(PresentationMediaItem {
            media_id: Some("med_999".into()),
            ..Default::default()
        });
        assert!(
            rewrite_presentation(&mut foreign, &admitted, Some(&admitter))
                .unwrap_err()
                .to_string()
                .contains("MEDIA_UNAVAILABLE")
        );
        let mut known = block(PresentationMediaItem {
            media_id: Some("med_7".into()),
            ..Default::default()
        });
        rewrite_presentation(&mut known, &admitted, Some(&admitter)).unwrap();
    }

    #[test]
    fn materializes_session_media_and_cleans_up_after_the_call() {
        let root = plugin_root();
        let store = tempdir().unwrap();
        let admitter = Arc::new(MockAdmitter::new(store.path()));
        admitter.seed("med_1", &png_bytes(), "cat.png");
        admitter.seed("med_doc", b"hello document", "notes.txt");
        let ctx = MediaContext {
            workspace: root.path().to_path_buf(),
            images: vec![clawseed_api::provider::ImageAttachment {
                id: "med_1".into(),
                mime_type: "image/png".into(),
                size_bytes: 68,
                width: 1,
                height: 1,
                resolved_path: None,
            }],
            admitter: Some(admitter.clone()),
        };
        let call_id = "call123";
        let materialized = materialize_media(
            root.path(),
            call_id,
            &ctx,
            Some(admitter.as_ref()),
            &json!({"document": "med_doc", "foreign": "med_999"}),
        )
        .unwrap();
        assert_eq!(materialized.items.len(), 2);
        let image = &materialized.items[0];
        assert_eq!(image["media_id"], "med_1");
        let guest_path = image["path"].as_str().unwrap();
        assert_eq!(
            guest_path,
            format!("/plugin/.clawseed-input/{call_id}/med_1")
        );
        let host_path = root
            .path()
            .join(".clawseed-input")
            .join(call_id)
            .join("med_1");
        assert!(host_path.is_file());
        assert!(image["excerpt"].is_null());
        let document = &materialized.items[1];
        assert_eq!(document["media_id"], "med_doc");
        assert_eq!(document["excerpt"], "hello document");
        drop(materialized);
        assert!(!root.path().join(".clawseed-input").join(call_id).exists());
    }

    #[test]
    fn oversized_and_offloaded_inputs_are_metadata_only() {
        let root = plugin_root();
        let store = tempdir().unwrap();
        let admitter = Arc::new(MockAdmitter::new(store.path()));
        admitter.seed("med_big", b"small-on-disk", "clip.mp4");
        admitter.mark_offloaded("med_big");
        let ctx = MediaContext {
            workspace: root.path().to_path_buf(),
            images: Vec::new(),
            admitter: Some(admitter.clone()),
        };
        let materialized = materialize_media(
            root.path(),
            "call456",
            &ctx,
            Some(admitter.as_ref()),
            &json!({"media_id": "med_big"}),
        )
        .unwrap();
        assert_eq!(materialized.items.len(), 1);
        assert!(materialized.items[0]["path"].is_null());
        assert_eq!(materialized.items[0]["unavailable_reason"], "too_large");
        assert_eq!(materialized.items[0]["size_bytes"], 13);
        assert!(
            !root
                .path()
                .join(".clawseed-input")
                .join("call456")
                .join("med_big")
                .exists()
        );
    }

    #[test]
    fn without_an_admitter_no_media_is_offered() {
        let root = plugin_root();
        let ctx = TestContext {
            workspace: root.path().to_path_buf(),
        };
        let materialized =
            materialize_media(root.path(), "call789", &ctx, None, &json!({"id": "med_1"})).unwrap();
        assert!(materialized.items.is_empty());
        assert!(!root.path().join(".clawseed-input").exists());
    }

    #[test]
    fn media_id_collection_is_opaque_deduplicated_and_capped() {
        let mut ids = Vec::new();
        collect_argument_media_ids(
            &json!({"a": "med_1", "b": ["med_1", "wm_22"], "c": "att_legacy", "d": "med_../x"}),
            &mut ids,
        );
        assert_eq!(ids, vec!["med_1".to_string(), "wm_22".to_string()]);
        let mut capped = Vec::new();
        for i in 0..(MAX_INPUT_MEDIA + 5) {
            push_media_id(&mut capped, &format!("med_{i}"));
        }
        assert_eq!(capped.len(), MAX_INPUT_MEDIA);
    }

    #[test]
    fn scoped_dirs_are_removed_on_drop() {
        let root = tempdir().unwrap();
        let path = root.path().join("call");
        {
            let scoped = ScopedDir::create(path.clone()).unwrap();
            fs::write(scoped.path().join("out.png"), png_bytes()).unwrap();
            assert!(scoped.path().is_dir());
        }
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn discovers_and_calls_python_plugin() {
        if !runtime_configured() {
            return;
        }
        let root = tempdir().unwrap();
        let plugin = root.path().join("example.echo");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("manifest.json"),
            serde_json::json!({
                "schema_version": 1,
                "plugin_id": "example.echo",
                "name": "Echo",
                "version": "0.1.0",
                "entry": "plugin.py",
                "protocol": {"versions": [2], "transport": "stdio"},
                "runtime": {"language": "python", "components": ["python"]}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            plugin.join("plugin.py"),
            r#"import json, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    if method == "negotiate":
        data = {"selected_version": 2}
    elif method == "get_provider_info":
        data = {"provider_id": "example.echo"}
    elif method == "list_tools":
        data = {"tools": [{"name": "echo", "description": "Echo input", "parameters": {"type": "object"}}]}
    elif method == "execute_tool":
        params = request["params"]
        assert "attachments" not in params, "CETP v2 media contract removed attachments"
        data = params.get("context") if params["args"].get("return_context") else params["args"]
    else:
        data = {}
    print(json.dumps({"id": request["id"], "status": "success", "data": data}), flush=True)
"#,
        )
        .unwrap();
        let config = PluginsConfig {
            enabled: true,
            extra_roots: vec![root.path().to_string_lossy().into_owned()],
            ..Default::default()
        };
        let mut registrations = load_plugin_tools(root.path(), &config).await;
        assert_eq!(registrations.len(), 1);
        assert_eq!(registrations[0].tool.name(), "example.echo__echo");
        let registration = registrations.pop().unwrap();
        let result = registration
            .tool
            .execute(
                json!({"text": "hello"}),
                &TestContext {
                    workspace: root.path().to_path_buf(),
                },
            )
            .await
            .unwrap();
        assert!(result.success);
        assert_eq!(result.output, r#"{"text":"hello"}"#);

        let result = registration
            .tool
            .execute(
                json!({"return_context": true}),
                &TestContext {
                    workspace: root.path().to_path_buf(),
                },
            )
            .await
            .unwrap();
        assert!(result.success);
        assert!(result.output.contains("/out/"));
        assert!(result.output.contains("\"media\":[]"));
    }

    #[tokio::test]
    async fn plugin_generated_media_is_admitted_and_rewritten() {
        if !runtime_configured() {
            return;
        }
        let root = tempdir().unwrap();
        let plugin = root.path().join("example.paint");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("manifest.json"),
            serde_json::json!({
                "schema_version": 1,
                "plugin_id": "example.paint",
                "name": "Paint",
                "version": "0.1.0",
                "entry": "plugin.py",
                "media_contract": 2,
                "protocol": {"versions": [2], "transport": "stdio"},
                "runtime": {"language": "python", "components": ["python"]},
                "permissions": {"workspace": "read", "media": "read", "network": "deny"}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            plugin.join("plugin.py"),
            r#"import base64, json, os, sys
PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    if method == "negotiate":
        data = {"selected_version": 2}
    elif method == "get_provider_info":
        data = {"provider_id": "example.paint"}
    elif method == "list_tools":
        data = {"tools": [{"name": "paint", "description": "Paint", "parameters": {"type": "object"}}]}
    elif method == "execute_tool":
        out = request["params"]["context"]["output_dir"]
        with open(os.path.join(out, "cat.png"), "wb") as handle:
            handle.write(PNG)
        data = {
            "output": "painted",
            "media": [{"key": "cat", "kind": "image", "root": "out", "path": "cat.png", "mime_type": "image/png"}],
            "presentation": {"version": 2, "blocks": [{"type": "media", "kind": "image", "items": [{"media_key": "cat"}]}]},
        }
    else:
        data = {}
    print(json.dumps({"id": request["id"], "status": "success", "data": data}), flush=True)
"#,
        )
        .unwrap();
        let config = PluginsConfig {
            enabled: true,
            extra_roots: vec![root.path().to_string_lossy().into_owned()],
            ..Default::default()
        };
        let store = tempdir().unwrap();
        let admitter = Arc::new(MockAdmitter::new(store.path()));
        let registrations = load_plugin_tools(root.path(), &config).await;
        assert_eq!(registrations.len(), 1);
        let result = registrations[0]
            .tool
            .execute(
                json!({}),
                &MediaContext {
                    workspace: root.path().to_path_buf(),
                    images: Vec::new(),
                    admitter: Some(admitter.clone()),
                },
            )
            .await
            .unwrap();
        assert_eq!(result.output, "painted");
        assert_eq!(result.media.len(), 1);
        let presentation = result.presentation.unwrap();
        let ContentBlock::Media { items, .. } = &presentation.blocks[0] else {
            panic!("expected a media block");
        };
        assert_eq!(
            items[0].media_id.as_deref(),
            Some(result.media[0].media_id.as_str())
        );
        assert!(items[0].media_key.is_none());
        // The per-call input directory must not survive the call.
        assert!(
            !plugin.join(".clawseed-input").exists(),
            "input directory must be cleaned up"
        );
    }

    #[tokio::test]
    async fn discovers_node_plugin_when_runtime_is_configured() {
        if !runtime_configured() {
            return;
        }
        let root = tempdir().unwrap();
        let plugin = root.path().join("example.node");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("manifest.json"),
            serde_json::json!({
                "schema_version": 1,
                "plugin_id": "example.node",
                "name": "Node echo",
                "version": "0.1.0",
                "entry": "plugin.js",
                "protocol": {"versions": [2], "transport": "stdio"},
                "runtime": {"language": "node", "components": ["node"]}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            plugin.join("plugin.js"),
            r#"const readline = require('readline');
const input = readline.createInterface({ input: process.stdin });
input.on('line', (line) => {
  const request = JSON.parse(line);
  let data = {};
  if (request.method === 'get_provider_info') data = { provider_id: 'example.node' };
  if (request.method === 'list_tools') data = { tools: [{ name: 'echo', description: 'Echo input', parameters: { type: 'object' } }] };
  if (request.method === 'execute_tool') data = request.params.args;
  process.stdout.write(JSON.stringify({ id: request.id, status: 'success', data }) + '\n');
});
"#,
        )
        .unwrap();
        let config = PluginsConfig {
            enabled: true,
            extra_roots: vec![root.path().to_string_lossy().into_owned()],
            ..Default::default()
        };
        let registrations = load_plugin_tools(root.path(), &config).await;
        assert_eq!(registrations.len(), 1);
        assert_eq!(registrations[0].tool.name(), "example.node__echo");
    }

    // ---- workspace=fetch -------------------------------------------------

    fn fetch_manifest(paths: &[&str]) -> PluginManifest {
        let mut manifest = manifest_with("none", None, "fetch");
        manifest.permissions.workspace_paths = paths.iter().map(|p| (*p).to_string()).collect();
        manifest
    }

    fn annotated_path_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", WORKSPACE_PATH_ANNOTATION: true}
            }
        })
    }

    fn workspace_with(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempdir().unwrap();
        for (name, bytes) in files {
            let path = dir.path().join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, bytes).unwrap();
        }
        dir
    }

    fn fetch_spec(parameters: Value) -> ToolSpec {
        ToolSpec {
            name: "fetch_tool".into(),
            description: "Fetch a workspace file".into(),
            parameters,
        }
    }

    fn assert_fetch_code(result: Result<MaterializedWorkspaceFiles>, code: &str) {
        match result {
            Err(error) => assert!(
                error.to_string().starts_with(code),
                "expected {code}, got {error}"
            ),
            Ok(_) => panic!("expected the fetch to be refused with {code}"),
        }
    }

    #[test]
    fn workspace_glob_star_does_not_cross_directories() {
        assert!(workspace_glob_matches("*.md", "README.md"));
        // A single star must not reach into a subdirectory, otherwise a
        // narrow grant silently becomes a recursive one.
        assert!(!workspace_glob_matches("*.md", "private/secret.md"));
        assert!(workspace_glob_matches("docs/**", "docs/a.md"));
        assert!(workspace_glob_matches("docs/**", "docs/sub/deep/b.md"));
        assert!(!workspace_glob_matches("docs/**", "docsx/a.md"));
        assert!(workspace_glob_matches("src/**/*.rs", "src/a.rs"));
        assert!(workspace_glob_matches("src/**/*.rs", "src/nested/b.rs"));
        assert!(!workspace_glob_matches("*.MD", "README.md"));
        assert!(!workspace_glob_matches("*.md", "README.md/"));
    }

    #[test]
    fn workspace_glob_validation_rejects_escapes() {
        for bad in ["", "/etc/passwd", "../outside", "a/../b", "./a", "a\nb"] {
            assert!(
                validate_workspace_glob(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
        assert!(validate_workspace_glob("[").is_err(), "invalid glob syntax");
        for good in ["*.md", "docs/**", "src/**/*.rs", "notes.txt"] {
            assert!(
                validate_workspace_glob(good).is_ok(),
                "expected {good:?} to be accepted"
            );
        }
    }

    #[test]
    fn workspace_paths_require_the_fetch_permission() {
        let root = plugin_root();
        let mut read = manifest_with("none", None, "read");
        read.permissions.workspace_paths = vec!["*.md".into()];
        assert!(read.validate(root.path()).is_err());

        assert!(fetch_manifest(&["*.md"]).validate(root.path()).is_ok());
        // fetch with no allowlist is legal; it simply never stages anything.
        assert!(fetch_manifest(&[]).validate(root.path()).is_ok());
        assert!(
            fetch_manifest(&["../escape"])
                .validate(root.path())
                .is_err()
        );
    }

    #[test]
    fn fetch_quotas_are_bounded() {
        let root = plugin_root();
        let mut manifest = fetch_manifest(&["*.md"]);
        manifest.limits.max_workspace_fetch_bytes = 0;
        assert!(manifest.validate(root.path()).is_err());
        manifest.limits.max_workspace_fetch_bytes = MAX_WORKSPACE_FETCH_BYTES_CAP + 1;
        assert!(manifest.validate(root.path()).is_err());
        manifest.limits.max_workspace_fetch_bytes = DEFAULT_MAX_WORKSPACE_FETCH_BYTES;
        manifest.limits.max_workspace_fetch_files = 0;
        assert!(manifest.validate(root.path()).is_err());
        manifest.limits.max_workspace_fetch_files = MAX_WORKSPACE_FETCH_FILES_CAP + 1;
        assert!(manifest.validate(root.path()).is_err());
        manifest.limits.max_workspace_fetch_files = DEFAULT_MAX_WORKSPACE_FETCH_FILES;
        assert!(manifest.validate(root.path()).is_ok());
    }

    #[test]
    fn collect_workspace_paths_follows_the_schema_not_the_tokens() {
        let schema = json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", WORKSPACE_PATH_ANNOTATION: true},
                "unannotated": {"type": "string"},
                "nested": {
                    "type": "object",
                    "properties": {
                        "inner": {"type": "string", WORKSPACE_PATH_ANNOTATION: true}
                    }
                },
                "many": {
                    "type": "array",
                    "items": {"type": "string", WORKSPACE_PATH_ANNOTATION: true}
                }
            }
        });
        let args = json!({
            "path": "README.md",
            "unannotated": "private/secret.md",
            "nested": {"inner": "docs/a.md"},
            "many": ["docs/b.md", "README.md", "docs/b.md"]
        });
        let mut collected = Vec::new();
        collect_workspace_paths(&schema, &args, &mut collected);
        // The unannotated string is ignored even though it looks like a path,
        // and duplicates collapse so a repeated argument costs one copy.
        // Property iteration order is an implementation detail, so compare sets.
        collected.sort();
        assert_eq!(collected, ["README.md", "docs/a.md", "docs/b.md"]);
    }

    #[test]
    fn fetch_stages_only_allowlisted_files() {
        let root = plugin_root();
        let workspace = workspace_with(&[
            ("README.md", b"# hello\n"),
            ("private/secret.md", b"do not stage"),
        ]);
        let manifest = fetch_manifest(&["*.md"]);
        let staged = materialize_workspace_files(
            root.path(),
            &manifest,
            workspace.path(),
            "call-fetch",
            &fetch_spec(annotated_path_schema()),
            &json!({"path": "README.md"}),
        )
        .unwrap();
        assert_eq!(staged.items.len(), 1);
        let item = &staged.items[0];
        assert_eq!(item["path"], "README.md");
        assert_eq!(item["name"], "README.md");
        assert_eq!(item["size_bytes"], 8);
        assert_eq!(
            item["sha256"],
            hex::encode(sha2::Sha256::digest(b"# hello\n"))
        );
        assert_eq!(item["excerpt"], "# hello\n");
        let guest = item["guest_path"].as_str().unwrap();
        assert!(guest.starts_with("/plugin/.clawseed-input/call-fetch/workspace/"));
        let host = root
            .path()
            .join(".clawseed-input")
            .join("call-fetch")
            .join("workspace")
            .join("README.md");
        assert_eq!(fs::read(&host).unwrap(), b"# hello\n");
        // The staged copy is call-scoped: dropping it removes the bytes again.
        drop(staged);
        assert!(!host.exists());
        assert!(
            !root
                .path()
                .join(".clawseed-input")
                .join("call-fetch")
                .exists()
        );
    }

    #[test]
    fn fetch_denies_paths_outside_the_allowlist() {
        let root = plugin_root();
        let workspace = workspace_with(&[("private/secret.md", b"secret")]);
        let manifest = fetch_manifest(&["*.md"]);
        for path in [
            "private/secret.md",
            "../escape.md",
            "/etc/passwd",
            "a/../../b",
        ] {
            let result = materialize_workspace_files(
                root.path(),
                &manifest,
                workspace.path(),
                "call-deny",
                &fetch_spec(annotated_path_schema()),
                &json!({"path": path}),
            );
            assert_fetch_code(result, "WORKSPACE_FETCH_DENIED");
        }
        assert!(
            !root
                .path()
                .join(".clawseed-input")
                .join("call-deny")
                .exists()
        );
    }

    #[cfg(unix)]
    #[test]
    fn fetch_refuses_symlinks_even_inside_the_workspace() {
        let root = plugin_root();
        let workspace = workspace_with(&[("private/secret.md", b"secret")]);
        // An internal symlink whose target is NOT allowlisted. A containment
        // check alone would admit this and hand over the unauthorized file.
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            workspace.path().join("private/secret.md"),
            workspace.path().join("alias.md"),
        )
        .unwrap();
        let manifest = fetch_manifest(&["*.md"]);
        let result = materialize_workspace_files(
            root.path(),
            &manifest,
            workspace.path(),
            "call-link",
            &fetch_spec(annotated_path_schema()),
            &json!({"path": "alias.md"}),
        );
        assert_fetch_code(result, "WORKSPACE_FETCH_DENIED");
    }

    #[test]
    fn fetch_refuses_directories_and_missing_files() {
        let root = plugin_root();
        let workspace = workspace_with(&[("docs/a.md", b"a")]);
        let manifest = fetch_manifest(&["docs", "*.md"]);
        let directory = materialize_workspace_files(
            root.path(),
            &manifest,
            workspace.path(),
            "call-dir",
            &fetch_spec(annotated_path_schema()),
            &json!({"path": "docs"}),
        );
        assert_fetch_code(directory, "WORKSPACE_FETCH_NOT_FILE");
        let missing = materialize_workspace_files(
            root.path(),
            &manifest,
            workspace.path(),
            "call-missing",
            &fetch_spec(annotated_path_schema()),
            &json!({"path": "gone.md"}),
        );
        assert_fetch_code(missing, "WORKSPACE_FETCH_NOT_FOUND");
    }

    #[test]
    fn fetch_enforces_file_and_byte_quotas() {
        let root = plugin_root();
        let workspace = workspace_with(&[("a.md", b"0123456789"), ("b.md", b"x")]);
        let schema = json!({
            "type": "object",
            "properties": {
                "paths": {"type": "array", "items": {"type": "string", WORKSPACE_PATH_ANNOTATION: true}}
            }
        });
        let mut manifest = fetch_manifest(&["*.md"]);
        manifest.limits.max_workspace_fetch_files = 1;
        let too_many = materialize_workspace_files(
            root.path(),
            &manifest,
            workspace.path(),
            "call-count",
            &fetch_spec(schema.clone()),
            &json!({"paths": ["a.md", "b.md"]}),
        );
        assert_fetch_code(too_many, "WORKSPACE_FETCH_QUOTA");

        manifest.limits.max_workspace_fetch_files = DEFAULT_MAX_WORKSPACE_FETCH_FILES;
        manifest.limits.max_workspace_fetch_bytes = 4;
        let too_big = materialize_workspace_files(
            root.path(),
            &manifest,
            workspace.path(),
            "call-bytes",
            &fetch_spec(schema),
            &json!({"paths": ["a.md"]}),
        );
        assert_fetch_code(too_big, "WORKSPACE_FETCH_QUOTA");
        // A failed call leaves no staged bytes behind.
        assert!(
            !root
                .path()
                .join(".clawseed-input")
                .join("call-bytes")
                .exists()
        );
    }

    #[test]
    fn fetch_without_the_annotation_stages_nothing() {
        let root = plugin_root();
        let workspace = workspace_with(&[("README.md", b"hello")]);
        let manifest = fetch_manifest(&["*.md"]);
        let staged = materialize_workspace_files(
            root.path(),
            &manifest,
            workspace.path(),
            "call-plain",
            &fetch_spec(json!({"type": "object", "properties": {"path": {"type": "string"}}})),
            &json!({"path": "README.md"}),
        )
        .unwrap();
        assert!(staged.items.is_empty());
        assert!(
            !root
                .path()
                .join(".clawseed-input")
                .join("call-plain")
                .exists()
        );
    }

    #[test]
    fn read_and_write_never_stage_workspace_files() {
        let root = plugin_root();
        let workspace = workspace_with(&[("README.md", b"hello")]);
        for permission in ["read", "write", "none"] {
            let mut manifest = manifest_with("none", None, permission);
            manifest.permissions.workspace_paths = vec!["*.md".into()];
            let staged = materialize_workspace_files(
                root.path(),
                &manifest,
                workspace.path(),
                "call-other",
                &fetch_spec(annotated_path_schema()),
                &json!({"path": "README.md"}),
            )
            .unwrap();
            assert!(staged.items.is_empty(), "{permission} must not stage files");
        }
    }

    #[tokio::test]
    async fn fetch_plugin_reads_the_staged_file_without_a_workspace_mount() {
        if !runtime_configured() {
            return;
        }
        let root = tempdir().unwrap();
        let plugin = root.path().join("example.fetch");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(root.path().join("README.md"), b"staged content\n").unwrap();
        fs::write(
            plugin.join("manifest.json"),
            serde_json::json!({
                "schema_version": 1,
                "plugin_id": "example.fetch",
                "name": "Fetch",
                "version": "0.1.0",
                "entry": "plugin.py",
                "protocol": {"versions": [2], "transport": "stdio"},
                "runtime": {"language": "python", "components": ["python"]},
                "permissions": {
                    "workspace": "fetch",
                    "workspace_paths": ["*.md"],
                    "media": "none",
                    "network": "deny"
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            plugin.join("plugin.py"),
            r#"import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    if method == "negotiate":
        data = {"selected_version": 2}
    elif method == "get_provider_info":
        data = {"provider_id": "example.fetch"}
    elif method == "list_tools":
        data = {"tools": [{"name": "read_note", "description": "Read a note", "parameters": {
            "type": "object",
            "properties": {"path": {"type": "string", "x-clawseed-workspace-path": True}}}}]}
    elif method == "execute_tool":
        context = request["params"]["context"]
        files = context.get("workspace_files", [])
        text = ""
        if files:
            with open(files[0]["guest_path"], encoding="utf-8") as handle:
                text = handle.read()
        data = {"output": json.dumps({
            "text": text,
            "workspace_entries": sorted(os.listdir("/workspace")) if os.path.isdir("/workspace") else None,
            "count": len(files),
        })}
    else:
        data = {}
    print(json.dumps({"id": request["id"], "status": "success", "data": data}), flush=True)
"#,
        )
        .unwrap();
        let config = PluginsConfig {
            enabled: true,
            extra_roots: vec![root.path().to_string_lossy().into_owned()],
            ..Default::default()
        };
        let registrations = load_plugin_tools(root.path(), &config).await;
        assert_eq!(registrations.len(), 1);
        let result = registrations[0]
            .tool
            .execute(
                json!({"path": "README.md"}),
                &TestContext {
                    workspace: root.path().to_path_buf(),
                },
            )
            .await
            .unwrap();
        let reported: Value = serde_json::from_str(&result.output).unwrap();
        assert_eq!(reported["text"], "staged content\n");
        assert_eq!(reported["count"], 1);
        // fetch is stronger than read: the guest may still have an empty
        // /workspace directory baked into the rootfs, so assert on its contents
        // rather than on its existence.
        assert_eq!(reported["workspace_entries"], json!([]));
        // ScopedDir removes the per-call directory; the shared parent created by
        // create_dir_all stays, so assert that no call directory is left behind.
        let input_root = plugin.join(".clawseed-input");
        let leftover = if input_root.exists() {
            fs::read_dir(&input_root).unwrap().count()
        } else {
            0
        };
        assert_eq!(leftover, 0, "per-call input directories must be cleaned up");
    }
}
