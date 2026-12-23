//! Axum-based A2A v1 server exposing a ClawSeed agent.
//!
//! M1/M3 bridge: Agent Card discovery, JSON-RPC over HTTP, SSE streaming, and
//! in-memory task tracking. The executor trait keeps protocol tests fast while
//! `LocalA2aExecutor` runs the real ClawSeed agent loop.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use async_trait::async_trait;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use clawseed_a2a::{
    A2A_PROTOCOL_VERSION, AgentCapabilities, AgentCard, AgentInterface, AgentSkill, Artifact,
    ListTasksRequest, ListTasksResponse, Message, Part, SendMessageRequest, SendMessageResponse,
    StreamResponse, Task, TaskArtifactUpdateEvent, TaskState, TaskStatus, TaskStatusUpdateEvent,
};
use clawseed_agent::agent::{Agent, TurnEvent};
use clawseed_api::knowledge::LOCAL_OWNER_USER_ID;
use clawseed_api::user_profile::UserContext;
use clawseed_config::schema::{A2aServerConfig, A2aServerSkillConfig, Config};
use futures_util::stream;
use parking_lot::{Mutex, RwLock};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Skill id advertised by the built-in ClawSeed A2A server.
pub const CLAWSEED_A2A_SKILL_ID: &str = "assistant";

/// Server startup options for `clawseed a2a-serve`.
#[derive(Debug, Clone)]
pub struct A2aServerOptions {
    pub host: String,
    pub port: u16,
    /// Public interface URL advertised in the Agent Card. If a base URL or
    /// host:port URL is provided, `/a2a` is appended when missing.
    pub public_url: Option<String>,
    /// Optional environment variable holding a bearer token required on `/a2a`.
    pub token_env: Option<String>,
}

impl Default for A2aServerOptions {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 18080,
            public_url: None,
            token_env: None,
        }
    }
}

/// Result produced by an A2A task execution.
#[derive(Debug, Clone, Default)]
pub struct A2aExecutionOutput {
    pub text: String,
    pub artifacts: Vec<Artifact>,
    /// When set to `InputRequired` or `AuthRequired`, the task pauses
    /// without becoming terminal and can be resumed by a continuation
    /// `SendMessage` carrying the same `task_id`.
    pub interrupted: Option<TaskState>,
}

/// Incremental progress emitted by an executor while a task runs.
#[derive(Debug, Clone)]
pub enum A2aTaskProgress {
    Text {
        delta: String,
    },
    Progress {
        kind: String,
        message: String,
        data: Option<Value>,
    },
}

/// Executes one A2A task against a local runtime.
#[async_trait]
pub trait A2aExecutor: Send + Sync {
    async fn execute(
        &self,
        task_id: &str,
        context_id: &str,
        message: &Message,
        cancel: CancellationToken,
    ) -> Result<A2aExecutionOutput, String>;

    /// Optional streaming variant. The default delegates to `execute`.
    async fn execute_streaming(
        &self,
        task_id: &str,
        context_id: &str,
        message: &Message,
        cancel: CancellationToken,
        progress: mpsc::Sender<A2aTaskProgress>,
    ) -> Result<A2aExecutionOutput, String> {
        let _ = progress;
        self.execute(task_id, context_id, message, cancel).await
    }
}

/// Effective execution profile derived from an A2A server skill.
#[derive(Debug)]
struct ResolvedSkillProfile {
    config: Config,
    persona_id: Option<String>,
    workspace_dir: Option<PathBuf>,
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn skill_from_message(message: &Message) -> Option<String> {
    message
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("skill"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn validate_skill_workspace_syntax(workspace: &str) -> anyhow::Result<()> {
    let trimmed = workspace.trim();
    if trimmed.is_empty() {
        anyhow::bail!("[a2a.server] skill workspace must not be empty");
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        anyhow::bail!("[a2a.server] skill workspace must be relative: {trimmed}");
    }
    for component in path.components() {
        if !matches!(component, Component::Normal(_)) {
            anyhow::bail!(
                "[a2a.server] skill workspace must stay under workspace_dir (use normal path components only): {trimmed}"
            );
        }
    }
    Ok(())
}

fn resolve_skill_workspace(config: &Config, workspace: &str) -> Result<PathBuf, String> {
    validate_skill_workspace_syntax(workspace).map_err(|error| error.to_string())?;
    let base = clawseed_config::resolve_workspace_dir(config);
    std::fs::create_dir_all(&base)
        .map_err(|error| format!("failed to create workspace dir: {error}"))?;
    let canonical_base =
        std::fs::canonicalize(&base).map_err(|error| format!("invalid workspace dir: {error}"))?;
    let target = canonical_base.join(workspace.trim());
    std::fs::create_dir_all(&target)
        .map_err(|error| format!("failed to create skill workspace: {error}"))?;
    let canonical_target = std::fs::canonicalize(&target)
        .map_err(|error| format!("invalid skill workspace: {error}"))?;
    if !canonical_target.starts_with(&canonical_base) {
        return Err("skill workspace escapes workspace_dir".into());
    }
    Ok(canonical_target)
}

fn resolve_skill_profile(
    base: &Config,
    skill_id: Option<&str>,
) -> Result<ResolvedSkillProfile, String> {
    let skill = skill_id.and_then(|id| {
        base.a2a
            .server
            .skills
            .iter()
            .find(|skill| skill.id.trim() == id.trim())
    });
    let mut effective = base.clone();
    let mut persona_id = None;
    let mut workspace_dir = None;
    let Some(skill) = skill else {
        return Ok(ResolvedSkillProfile {
            config: effective,
            persona_id,
            workspace_dir,
        });
    };
    if let Some(handler) = non_empty(&skill.handler)
        && handler != "local_agent"
    {
        return Err(format!(
            "skill '{}' uses unsupported handler '{}'",
            skill.id, handler
        ));
    }
    if let Some(persona) = non_empty(&skill.persona) {
        if !base.agents.contains_key(persona) {
            return Err(format!(
                "skill '{}' references unknown persona '{}'",
                skill.id, persona
            ));
        }
        if let Some(overrides) = clawseed_agent::persona::resolve_persona(
            base,
            Some(persona),
            Arc::new(clawseed_memory::none::NoneMemory::new())
                as Arc<dyn clawseed_api::memory_traits::Memory>,
        ) {
            effective = overrides.config;
        }
        persona_id = Some(persona.to_string());
    }
    if !skill.allowed_tools.is_empty() {
        if effective.agent.allowed_tools.is_empty() {
            effective.agent.allowed_tools = skill.allowed_tools.clone();
        } else {
            let allowed: std::collections::HashSet<&str> =
                skill.allowed_tools.iter().map(String::as_str).collect();
            effective
                .agent
                .allowed_tools
                .retain(|tool| allowed.contains(tool.as_str()));
        }
    }
    for tool in &skill.denied_tools {
        if !effective.agent.denied_tools.contains(tool) {
            effective.agent.denied_tools.push(tool.clone());
        }
    }
    if let Some(workspace) = non_empty(&skill.workspace) {
        workspace_dir = Some(resolve_skill_workspace(base, workspace)?);
    }
    Ok(ResolvedSkillProfile {
        config: effective,
        persona_id,
        workspace_dir,
    })
}

/// Executor backed by the real ClawSeed agent runtime.
pub struct LocalA2aExecutor {
    config: Config,
}

impl LocalA2aExecutor {
    pub fn new(config: Config) -> Self {
        Self { config }
    }
}

#[async_trait]
impl A2aExecutor for LocalA2aExecutor {
    async fn execute(
        &self,
        task_id: &str,
        context_id: &str,
        message: &Message,
        cancel: CancellationToken,
    ) -> Result<A2aExecutionOutput, String> {
        let (progress, _rx) = mpsc::channel(1);
        self.execute_streaming(task_id, context_id, message, cancel, progress)
            .await
    }

    async fn execute_streaming(
        &self,
        task_id: &str,
        _context_id: &str,
        message: &Message,
        cancel: CancellationToken,
        progress: mpsc::Sender<A2aTaskProgress>,
    ) -> Result<A2aExecutionOutput, String> {
        let text = message_text(message);
        if text.trim().is_empty() {
            return Err("message has no text content".into());
        }
        let skill_id = skill_from_message(message);
        let profile =
            resolve_skill_profile(&self.config, skill_id.as_deref()).map_err(|error| {
                tracing::warn!(task_id, error = %error, "A2A skill profile resolution failed");
                error
            })?;
        let mut agent = Agent::from_config(&profile.config).await.map_err(|error| {
            tracing::error!(%error, task_id, "A2A task agent initialization failed");
            "agent initialization failed".to_string()
        })?;
        if let Some(workspace_dir) = profile.workspace_dir {
            agent.set_tool_workspace_dir(workspace_dir);
        }
        agent.set_user_context(Some(UserContext {
            user_id: LOCAL_OWNER_USER_ID.into(),
            session_id: Some(task_id.to_string()),
            persona_id: profile.persona_id,
        }));
        let (tx, mut rx) = mpsc::channel::<TurnEvent>(256);
        let forward = tokio::spawn(async move {
            let mut collected = String::new();
            while let Some(event) = rx.recv().await {
                match event {
                    TurnEvent::Chunk { delta } => {
                        collected.push_str(&delta);
                        let _ = progress.send(A2aTaskProgress::Text { delta }).await;
                    }
                    TurnEvent::ToolCall { name, args, .. } => {
                        let args_text = truncate_chars(&args.to_string(), 240);
                        let _ = progress
                            .send(A2aTaskProgress::Progress {
                                kind: "tool_call".into(),
                                message: name.clone(),
                                data: Some(json!({"tool": name, "arguments": args_text})),
                            })
                            .await;
                    }
                    TurnEvent::ToolResult {
                        name,
                        output,
                        success,
                        ..
                    } => {
                        let status = match success {
                            Some(false) => "failed",
                            _ => "ok",
                        };
                        let summary = truncate_chars(&output, 240);
                        let _ = progress
                            .send(A2aTaskProgress::Progress {
                                kind: "tool_result".into(),
                                message: format!("{name} ({status})"),
                                data: Some(json!({
                                    "tool": name,
                                    "success": success,
                                    "summary": summary,
                                })),
                            })
                            .await;
                    }
                    _ => {}
                }
            }
            collected
        });
        let result = agent.turn_streamed(&text, tx, Some(cancel), false).await;
        let accumulated = forward.await.unwrap_or_default();
        match result {
            Ok(response) => {
                let text = if response.is_empty() {
                    accumulated
                } else {
                    response
                };
                Ok(A2aExecutionOutput {
                    text,
                    artifacts: Vec::new(),
                    interrupted: None,
                })
            }
            Err(error) => {
                tracing::error!(%error, task_id, "A2A task agent turn failed");
                Err("agent turn failed".into())
            }
        }
    }
}

/// Extract textual content from a message for the local agent prompt.
pub fn message_text(message: &Message) -> String {
    message
        .parts
        .iter()
        .filter_map(|part| {
            part.text
                .clone()
                .or_else(|| part.data.as_ref().map(Value::to_string))
                .or_else(|| part.url.clone())
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct ServerTaskStore {
    conn: Mutex<Connection>,
}

impl ServerTaskStore {
    fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS a2a_server_tasks (
                task_id TEXT PRIMARY KEY,
                request_id TEXT UNIQUE,
                task_json TEXT NOT NULL,
                terminal INTEGER NOT NULL DEFAULT 0,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_a2a_server_tasks_request
                ON a2a_server_tasks(request_id);
            "#,
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn open_in_workspace(workspace: &Path) -> anyhow::Result<Self> {
        Self::open(&workspace.join("gateway").join("a2a_server_tasks.db"))
    }

    fn save(&self, task: &Task, request_id: Option<&str>, terminal: bool) -> anyhow::Result<()> {
        let json = serde_json::to_string(task)?;
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO a2a_server_tasks
                (task_id, request_id, task_json, terminal, updated_at_ms)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(task_id) DO UPDATE SET
                request_id = COALESCE(excluded.request_id, a2a_server_tasks.request_id),
                task_json = excluded.task_json,
                terminal = excluded.terminal,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![
                task.id,
                request_id,
                json,
                if terminal { 1 } else { 0 },
                now_ms() as i64,
            ],
        )?;
        Ok(())
    }

    fn load_with_request_ids(&self) -> anyhow::Result<Vec<(Task, Option<String>)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT task_json, request_id FROM a2a_server_tasks ORDER BY updated_at_ms ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (json, request_id) = row?;
            out.push((serde_json::from_str(&json)?, request_id));
        }
        Ok(out)
    }

    fn find_by_request_id(&self, request_id: &str) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT task_id FROM a2a_server_tasks WHERE request_id = ?1",
            params![request_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    fn prune_terminal_before(&self, cutoff_ms: u64) -> anyhow::Result<usize> {
        let conn = self.conn.lock();
        let deleted = conn.execute(
            "DELETE FROM a2a_server_tasks WHERE terminal = 1 AND updated_at_ms < ?1",
            params![cutoff_ms as i64],
        )?;
        Ok(deleted)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("...[truncated]");
    out
}

struct TaskRecord {
    task_id: String,
    context_id: String,
    request_id: Option<String>,
    store: Option<Arc<ServerTaskStore>>,
    inner: Mutex<TaskRecordInner>,
    cancel: CancellationToken,
    events: broadcast::Sender<StreamResponse>,
    terminal_tx: watch::Sender<bool>,
}

struct TaskRecordInner {
    task: Task,
    terminal: bool,
    permit: Option<OwnedSemaphorePermit>,
}

impl TaskRecord {
    fn new(
        task_id: String,
        context_id: String,
        initial_message: Message,
        metadata: Option<Value>,
        store: Option<Arc<ServerTaskStore>>,
        request_id: Option<String>,
        permit: Option<OwnedSemaphorePermit>,
    ) -> Self {
        let (events, _) = broadcast::channel(64);
        let (terminal_tx, _) = watch::channel(false);
        let task = Task {
            id: task_id.clone(),
            context_id: Some(context_id.clone()),
            status: TaskStatus {
                state: TaskState::Submitted,
                message: None,
                timestamp: Some(timestamp()),
            },
            artifacts: Vec::new(),
            history: vec![initial_message],
            metadata,
        };
        let record = Self {
            task_id,
            context_id,
            request_id,
            store,
            inner: Mutex::new(TaskRecordInner {
                task,
                terminal: false,
                permit,
            }),
            cancel: CancellationToken::new(),
            events,
            terminal_tx,
        };
        record.persist(&record.snapshot());
        record
    }

    fn from_task(
        task: Task,
        terminal: bool,
        store: Option<Arc<ServerTaskStore>>,
        request_id: Option<String>,
    ) -> Self {
        let (events, _) = broadcast::channel(64);
        let (terminal_tx, _) = watch::channel(terminal);
        let task_id = task.id.clone();
        let context_id = task.context_id.clone().unwrap_or_default();
        Self {
            task_id,
            context_id,
            request_id,
            store,
            inner: Mutex::new(TaskRecordInner {
                task,
                terminal,
                permit: None,
            }),
            cancel: CancellationToken::new(),
            events,
            terminal_tx,
        }
    }

    fn persist(&self, task: &Task) {
        if let Some(store) = &self.store
            && let Err(error) = store.save(
                task,
                self.request_id.as_deref(),
                task.status.state.is_terminal(),
            )
        {
            tracing::warn!(%error, task_id = %task.id, "Failed to persist A2A server task");
        }
    }

    fn push_history(&self, message: Message) {
        let task = {
            let mut inner = self.inner.lock();
            if inner.terminal {
                return;
            }
            inner.task.history.push(message);
            inner.task.clone()
        };
        self.persist(&task);
    }

    /// Clear the settled flag before resuming an interrupted task so a
    /// blocking `SendMessage` waits for the new execution to settle.
    fn mark_resuming(&self) {
        self.terminal_tx.send_replace(false);
    }

    fn emit_progress(&self, kind: &str, message: &str, data: Option<Value>) {
        let event = {
            let inner = self.inner.lock();
            if inner.terminal {
                return;
            }
            StreamResponse {
                status_update: Some(TaskStatusUpdateEvent {
                    task_id: self.task_id.clone(),
                    context_id: Some(self.context_id.clone()),
                    status: TaskStatus {
                        state: TaskState::Working,
                        message: None,
                        timestamp: Some(timestamp()),
                    },
                    metadata: Some(json!({
                        "progress": {
                            "kind": kind,
                            "message": message,
                            "data": data,
                        }
                    })),
                }),
                ..StreamResponse::default()
            }
        };
        let _ = self.events.send(event);
    }

    fn snapshot(&self) -> Task {
        self.inner.lock().task.clone()
    }

    fn skill(&self) -> Option<String> {
        let inner = self.inner.lock();
        inner.task.history.iter().find_map(|message| {
            message
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("skill"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|skill| !skill.is_empty())
                .map(str::to_string)
        })
    }

    fn is_terminal(&self) -> bool {
        self.inner.lock().terminal
    }

    fn subscribe(&self) -> broadcast::Receiver<StreamResponse> {
        self.events.subscribe()
    }

    async fn wait_terminal(&self) {
        let mut rx = self.terminal_tx.subscribe();
        if *rx.borrow() {
            return;
        }
        while rx.changed().await.is_ok() {
            if *rx.borrow() {
                break;
            }
        }
    }

    fn update_status(&self, state: TaskState, message: Option<Message>) -> StreamResponse {
        let (event, notify, already_terminal, persisted) = {
            let mut inner = self.inner.lock();
            if inner.terminal {
                let current = StreamResponse {
                    status_update: Some(TaskStatusUpdateEvent {
                        task_id: self.task_id.clone(),
                        context_id: Some(self.context_id.clone()),
                        status: inner.task.status.clone(),
                        metadata: None,
                    }),
                    ..StreamResponse::default()
                };
                (current, false, true, None)
            } else {
                let terminal = state.is_terminal();
                let interrupted = state.is_interrupted();
                inner.task.status = TaskStatus {
                    state,
                    message: message.clone(),
                    timestamp: Some(timestamp()),
                };
                if let Some(message) = message
                    && terminal
                {
                    inner.task.history.push(message);
                }
                if terminal {
                    inner.terminal = true;
                    inner.permit.take();
                }
                let persisted = inner.task.clone();
                let event = StreamResponse {
                    status_update: Some(TaskStatusUpdateEvent {
                        task_id: self.task_id.clone(),
                        context_id: Some(self.context_id.clone()),
                        status: inner.task.status.clone(),
                        metadata: None,
                    }),
                    ..StreamResponse::default()
                };
                (event, terminal || interrupted, false, Some(persisted))
            }
        };
        if let Some(task) = &persisted {
            self.persist(task);
        }
        if !already_terminal {
            let _ = self.events.send(event.clone());
            if notify {
                self.terminal_tx.send_replace(true);
            } else {
                self.terminal_tx.send_replace(false);
            }
        }
        event
    }

    fn add_artifact(&self, artifact: Artifact) -> StreamResponse {
        let (event, task) = {
            let mut inner = self.inner.lock();
            inner.task.artifacts.push(artifact.clone());
            let event = StreamResponse {
                artifact_update: Some(TaskArtifactUpdateEvent {
                    task_id: self.task_id.clone(),
                    context_id: Some(self.context_id.clone()),
                    artifact,
                    append: false,
                    last_chunk: true,
                    metadata: None,
                }),
                ..StreamResponse::default()
            };
            (event, inner.task.clone())
        };
        self.persist(&task);
        let _ = self.events.send(event.clone());
        event
    }
}

fn timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

struct A2aServerState {
    executor: Arc<dyn A2aExecutor>,
    card: AgentCard,
    tasks: RwLock<HashMap<String, Arc<TaskRecord>>>,
    request_ids: RwLock<HashMap<String, String>>,
    store: Option<Arc<ServerTaskStore>>,
    token: Option<String>,
    max_concurrent_tasks: usize,
    max_task_secs: u64,
    max_request_bytes: usize,
    task_slots: Arc<Semaphore>,
    shutdown: CancellationToken,
    requests_total: AtomicU64,
    rpc_errors_total: AtomicU64,
}

/// Build the HTTP router exposing the Agent Card and A2A JSON-RPC endpoint.
pub fn build_router(
    executor: Arc<dyn A2aExecutor>,
    public_url: String,
    token: Option<String>,
) -> Router {
    build_router_with_config(executor, public_url, token, &A2aServerConfig::default())
}

/// Build the router using server-side Agent Card settings from `[a2a.server]`.
pub fn build_router_with_config(
    executor: Arc<dyn A2aExecutor>,
    public_url: String,
    token: Option<String>,
    server: &A2aServerConfig,
) -> Router {
    build_router_with_config_and_store(executor, public_url, token, server, None)
}

/// Build the router with an optional durable server task store.
pub fn build_router_with_config_and_store(
    executor: Arc<dyn A2aExecutor>,
    public_url: String,
    token: Option<String>,
    server: &A2aServerConfig,
    store: Option<Arc<ServerTaskStore>>,
) -> Router {
    build_router_with_shutdown(
        executor,
        public_url,
        token,
        server,
        store,
        CancellationToken::new(),
    )
}

fn build_router_with_shutdown(
    executor: Arc<dyn A2aExecutor>,
    public_url: String,
    token: Option<String>,
    server: &A2aServerConfig,
    store: Option<Arc<ServerTaskStore>>,
    shutdown: CancellationToken,
) -> Router {
    let mut tasks = HashMap::new();
    let mut request_ids = HashMap::new();
    if let Some(store) = &store {
        match store.load_with_request_ids() {
            Ok(items) => {
                for (mut task, request_id) in items {
                    if !task.status.state.is_terminal() {
                        task.status = TaskStatus {
                            state: TaskState::Failed,
                            message: Some(Message::agent(vec![Part::text(
                                "server restarted before task completed",
                            )])),
                            timestamp: Some(timestamp()),
                        };
                        if let Err(error) = store.save(&task, request_id.as_deref(), true) {
                            tracing::warn!(%error, task_id = %task.id, "Failed to persist interrupted restart state");
                        }
                    }
                    if let Some(rid) = &request_id {
                        request_ids.insert(rid.clone(), task.id.clone());
                    }
                    let record = Arc::new(TaskRecord::from_task(
                        task.clone(),
                        true,
                        Some(Arc::clone(store)),
                        request_id,
                    ));
                    tasks.insert(task.id.clone(), record);
                }
            }
            Err(error) => tracing::warn!(%error, "Failed to load persisted A2A server tasks"),
        }
    }
    let max_concurrent_tasks = server.max_concurrent_tasks.max(1);
    let state = Arc::new(A2aServerState {
        executor,
        card: build_card(public_url, server, token.is_some()),
        tasks: RwLock::new(tasks),
        request_ids: RwLock::new(request_ids),
        store,
        token,
        max_concurrent_tasks,
        max_task_secs: server.max_task_secs.max(1),
        max_request_bytes: server.max_request_bytes.max(1),
        task_slots: Arc::new(Semaphore::new(max_concurrent_tasks)),
        shutdown: shutdown.clone(),
        requests_total: AtomicU64::new(0),
        rpc_errors_total: AtomicU64::new(0),
    });
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        let shutdown_state = Arc::clone(&state);
        handle.spawn(async move {
            shutdown.cancelled().await;
            let records: Vec<Arc<TaskRecord>> =
                shutdown_state.tasks.read().values().cloned().collect();
            for record in records {
                record.cancel.cancel();
                if !record.is_terminal() {
                    record.update_status(
                        TaskState::Failed,
                        Some(Message::agent(vec![Part::text("server shutting down")])),
                    );
                }
            }
        });
    }
    Router::new()
        .route("/.well-known/agent-card.json", get(handle_card))
        .route("/health", get(handle_health))
        .route("/metrics", get(handle_metrics))
        .route("/a2a", post(handle_rpc))
        .with_state(state)
}

fn validate_skill_config(skill: &A2aServerSkillConfig) -> anyhow::Result<()> {
    if skill.id.trim().is_empty() {
        anyhow::bail!("[a2a.server] skill id must not be empty");
    }
    if let Some(handler) = non_empty(&skill.handler)
        && handler != "local_agent"
    {
        anyhow::bail!(
            "[a2a.server] skill '{}' uses unsupported handler '{}'",
            skill.id,
            handler
        );
    }
    if let Some(workspace) = skill.workspace.as_deref() {
        validate_skill_workspace_syntax(workspace)?;
    }
    Ok(())
}

fn validate_server_config(server: &A2aServerConfig) -> anyhow::Result<()> {
    if server.max_concurrent_tasks == 0 {
        anyhow::bail!("[a2a.server].max_concurrent_tasks must be greater than 0");
    }
    if server.max_task_secs == 0 {
        anyhow::bail!("[a2a.server].max_task_secs must be greater than 0");
    }
    if server.max_request_bytes == 0 {
        anyhow::bail!("[a2a.server].max_request_bytes must be greater than 0");
    }
    let mut ids = std::collections::HashSet::new();
    for skill in &server.skills {
        validate_skill_config(skill)?;
        if !ids.insert(skill.id.trim()) {
            anyhow::bail!("[a2a.server] duplicate skill id: {}", skill.id);
        }
    }
    Ok(())
}

fn validate_server_config_with_app_config(config: &Config) -> anyhow::Result<()> {
    validate_server_config(&config.a2a.server)?;
    for skill in &config.a2a.server.skills {
        if let Some(persona) = non_empty(&skill.persona)
            && !config.agents.contains_key(persona)
        {
            anyhow::bail!(
                "[a2a.server] skill '{}' references unknown persona '{}'",
                skill.id,
                persona
            );
        }
    }
    Ok(())
}

fn build_card(public_url: String, server: &A2aServerConfig, token_enabled: bool) -> AgentCard {
    let input_modes = vec!["text/plain".to_string(), "application/json".to_string()];
    let output_modes = vec!["text/plain".to_string(), "application/json".to_string()];
    let name = if server.name.trim().is_empty() {
        "ClawSeed Agent".to_string()
    } else {
        server.name.trim().to_string()
    };
    let description = if server.description.trim().is_empty() {
        "Local ClawSeed agent runtime exposed over A2A".to_string()
    } else {
        server.description.trim().to_string()
    };
    let skills = if server.skills.is_empty() {
        vec![AgentSkill {
            id: CLAWSEED_A2A_SKILL_ID.into(),
            name: "ClawSeed Agent".into(),
            description:
                "Run a task with the local ClawSeed agent using its configured tools and workspace."
                    .into(),
            tags: vec!["clawseed".into(), "local".into()],
            examples: Vec::new(),
            input_modes: input_modes.clone(),
            output_modes: output_modes.clone(),
            security_requirements: Vec::new(),
        }]
    } else {
        server
            .skills
            .iter()
            .map(|skill| AgentSkill {
                id: skill.id.trim().to_string(),
                name: if skill.name.trim().is_empty() {
                    skill.id.trim().to_string()
                } else {
                    skill.name.trim().to_string()
                },
                description: if skill.description.trim().is_empty() {
                    skill.name.trim().to_string()
                } else {
                    skill.description.trim().to_string()
                },
                tags: skill.tags.clone(),
                examples: skill.examples.clone(),
                input_modes: if skill.input_modes.is_empty() {
                    input_modes.clone()
                } else {
                    skill.input_modes.clone()
                },
                output_modes: if skill.output_modes.is_empty() {
                    output_modes.clone()
                } else {
                    skill.output_modes.clone()
                },
                security_requirements: Vec::new(),
            })
            .collect()
    };
    let mut security_schemes = HashMap::new();
    let mut security_requirements = Vec::new();
    if token_enabled {
        security_schemes.insert(
            "bearerAuth".to_string(),
            json!({
                "httpAuthSecurityScheme": {
                    "scheme": "Bearer",
                    "description": "Bearer token configured via token environment variable"
                }
            }),
        );
        security_requirements.push(json!({
            "schemes": {
                "bearerAuth": { "list": [] }
            }
        }));
    }
    AgentCard {
        name,
        description,
        supported_interfaces: vec![AgentInterface {
            url: public_url,
            protocol_binding: "JSONRPC".into(),
            tenant: None,
            protocol_version: A2A_PROTOCOL_VERSION.into(),
        }],
        provider: None,
        version: env!("CARGO_PKG_VERSION").into(),
        documentation_url: None,
        capabilities: AgentCapabilities {
            streaming: true,
            push_notifications: false,
            extensions: Vec::new(),
            extended_agent_card: false,
        },
        security_schemes,
        security_requirements,
        default_input_modes: input_modes,
        default_output_modes: output_modes,
        skills,
        signatures: Vec::new(),
        icon_url: None,
    }
}

async fn handle_card(State(state): State<Arc<A2aServerState>>) -> Json<AgentCard> {
    Json(state.card.clone())
}

async fn handle_health(State(state): State<Arc<A2aServerState>>) -> Json<Value> {
    let records: Vec<Arc<TaskRecord>> = state.tasks.read().values().cloned().collect();
    let active = records
        .iter()
        .filter(|record| !record.is_terminal())
        .count();
    Json(json!({
        "status": if state.shutdown.is_cancelled() { "shutting_down" } else { "ok" },
        "active_tasks": active,
        "tasks_total": records.len(),
        "max_concurrent_tasks": state.max_concurrent_tasks,
        "max_task_secs": state.max_task_secs,
        "max_request_bytes": state.max_request_bytes,
        "shutting_down": state.shutdown.is_cancelled(),
    }))
}

async fn handle_metrics(State(state): State<Arc<A2aServerState>>) -> Response {
    let records: Vec<Arc<TaskRecord>> = state.tasks.read().values().cloned().collect();
    let total = records.len();
    let active = records
        .iter()
        .filter(|record| !record.is_terminal())
        .count();
    let terminal = total.saturating_sub(active);
    let body = format!(
        "# HELP clawseed_a2a_server_requests_total Total JSON-RPC HTTP requests.\n         # TYPE clawseed_a2a_server_requests_total counter\n         clawseed_a2a_server_requests_total {}\n         # HELP clawseed_a2a_server_rpc_errors_total JSON-RPC errors returned.\n         # TYPE clawseed_a2a_server_rpc_errors_total counter\n         clawseed_a2a_server_rpc_errors_total {}\n         # HELP clawseed_a2a_server_tasks_total Total known tasks.\n         # TYPE clawseed_a2a_server_tasks_total gauge\n         clawseed_a2a_server_tasks_total {total}\n         # HELP clawseed_a2a_server_active_tasks Non-terminal tasks.\n         # TYPE clawseed_a2a_server_active_tasks gauge\n         clawseed_a2a_server_active_tasks {active}\n         # HELP clawseed_a2a_server_terminal_tasks Terminal tasks.\n         # TYPE clawseed_a2a_server_terminal_tasks gauge\n         clawseed_a2a_server_terminal_tasks {terminal}\n         # HELP clawseed_a2a_server_max_concurrent_tasks Configured task concurrency limit.\n         # TYPE clawseed_a2a_server_max_concurrent_tasks gauge\n         clawseed_a2a_server_max_concurrent_tasks {}\n         # HELP clawseed_a2a_server_shutting_down Whether graceful shutdown started.\n         # TYPE clawseed_a2a_server_shutting_down gauge\n         clawseed_a2a_server_shutting_down {}\n",
        state.requests_total.load(Ordering::Relaxed),
        state.rpc_errors_total.load(Ordering::Relaxed),
        state.max_concurrent_tasks,
        if state.shutdown.is_cancelled() { 1 } else { 0 },
    );
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/plain; version=0.0.4")
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[derive(Debug, Deserialize)]
struct RpcRequest {
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: Option<String>,
    params: Option<Value>,
}

#[derive(Debug)]
struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }

    fn method_not_found() -> Self {
        Self::new(-32601, "Method not found")
    }
}

enum RpcReply {
    Json(Value),
    Stream(Box<StreamResponse>, broadcast::Receiver<StreamResponse>),
}

fn rpc_error(id: Value, code: i64, message: &str) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message}
        })),
    )
        .into_response()
}

fn authorized(state: &A2aServerState, headers: &HeaderMap) -> bool {
    match state.token.as_deref() {
        None => true,
        Some(expected) => headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|actual| {
                actual
                    .strip_prefix("Bearer ")
                    .is_some_and(|token| token == expected)
            }),
    }
}

async fn handle_rpc(
    State(state): State<Arc<A2aServerState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    state.requests_total.fetch_add(1, Ordering::Relaxed);
    if !authorized(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"message": "unauthorized"})),
        )
            .into_response();
    }
    if body.len() > state.max_request_bytes {
        state.rpc_errors_total.fetch_add(1, Ordering::Relaxed);
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({
                "error": "request body exceeds limit",
                "limit": state.max_request_bytes,
            })),
        )
            .into_response();
    }
    let request: RpcRequest = match serde_json::from_str(&body) {
        Ok(request) => request,
        Err(_) => {
            state.rpc_errors_total.fetch_add(1, Ordering::Relaxed);
            return rpc_error(Value::Null, -32700, "Invalid JSON payload");
        }
    };
    let id = request.id.unwrap_or(Value::Null);
    if request.jsonrpc.as_deref() != Some("2.0") {
        state.rpc_errors_total.fetch_add(1, Ordering::Relaxed);
        return rpc_error(id, -32600, "Invalid Request");
    }
    let Some(method) = request.method else {
        state.rpc_errors_total.fetch_add(1, Ordering::Relaxed);
        return rpc_error(id, -32600, "Invalid Request");
    };
    let params = request.params.unwrap_or(Value::Null);
    match dispatch(&state, &method, params).await {
        Ok(RpcReply::Json(value)) => (
            StatusCode::OK,
            Json(json!({"jsonrpc": "2.0", "id": id, "result": value})),
        )
            .into_response(),
        Ok(RpcReply::Stream(initial, receiver)) => sse_response(id, *initial, receiver),
        Err(error) => {
            state.rpc_errors_total.fetch_add(1, Ordering::Relaxed);
            rpc_error(id, error.code, &error.message)
        }
    }
}

async fn dispatch(
    state: &Arc<A2aServerState>,
    method: &str,
    params: Value,
) -> Result<RpcReply, RpcError> {
    match method {
        "SendMessage" => handle_send_message(state, params).await,
        "SendStreamingMessage" => handle_streaming_message(state, params).await,
        "GetTask" => handle_get_task(state, params).await,
        "ListTasks" => handle_list_tasks(state, params).await,
        "CancelTask" => handle_cancel_task(state, params).await,
        "SubscribeToTask" => handle_subscribe_task(state, params).await,
        "GetExtendedAgentCard" => Err(RpcError::new(
            -32004,
            "Extended agent card is not supported",
        )),
        _ => Err(RpcError::method_not_found()),
    }
}

fn parse_send_request(params: Value) -> Result<SendMessageRequest, RpcError> {
    let request: SendMessageRequest = serde_json::from_value(params).map_err(|error| {
        RpcError::invalid_params(format!("Invalid SendMessage params: {error}"))
    })?;
    if request.message.parts.is_empty() {
        return Err(RpcError::invalid_params(
            "message.parts must contain at least one part",
        ));
    }
    Ok(request)
}

fn validate_requested_skill(
    state: &A2aServerState,
    request: &mut SendMessageRequest,
) -> Result<(), RpcError> {
    let skill = request
        .message
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("skill"))
        .and_then(Value::as_str)
        .or_else(|| {
            request
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("skill"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|skill| !skill.is_empty())
        .map(str::to_string);
    let Some(skill) = skill else {
        return Ok(());
    };
    if !state
        .card
        .skills
        .iter()
        .any(|declared| declared.id == skill)
    {
        return Err(RpcError::invalid_params(format!("unknown skill: {skill}")));
    }
    // Normalize the selected skill onto message.metadata so executors and
    // resumed continuation turns see the same skill id.
    let metadata = request.message.metadata.get_or_insert_with(|| json!({}));
    if let Some(object) = metadata.as_object_mut() {
        object.insert("skill".into(), Value::String(skill));
    }
    Ok(())
}

fn request_id_from(request: &SendMessageRequest) -> Option<String> {
    request
        .message
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("request_id"))
        .and_then(Value::as_str)
        .or_else(|| {
            request
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("request_id"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn create_task(
    state: &A2aServerState,
    request: &SendMessageRequest,
) -> Result<Arc<TaskRecord>, RpcError> {
    let permit = state.task_slots.clone().try_acquire_owned().map_err(|_| {
        RpcError::new(
            -32000,
            format!(
                "server busy: max concurrent tasks ({}) reached",
                state.max_concurrent_tasks
            ),
        )
    })?;
    let task_id = Uuid::new_v4().to_string();
    let message = request.message.clone();
    let context_id = message
        .context_id
        .clone()
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let request_id = request_id_from(request);
    let record = Arc::new(TaskRecord::new(
        task_id.clone(),
        context_id,
        message,
        request.metadata.clone(),
        state.store.clone(),
        request_id.clone(),
        Some(permit),
    ));
    state
        .tasks
        .write()
        .insert(task_id.clone(), Arc::clone(&record));
    if let Some(request_id) = request_id {
        state.request_ids.write().insert(request_id, task_id);
    }
    Ok(record)
}

fn prepare_task(
    state: &A2aServerState,
    request: &SendMessageRequest,
) -> Result<(Arc<TaskRecord>, Option<Message>), RpcError> {
    let mut incoming = request.message.clone();
    if let Some(task_id) = incoming
        .task_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let record = get_record(state, task_id)?;
        if record.is_terminal() {
            return Err(RpcError::new(-32002, "Task is not accepting messages"));
        }
        let current = record.snapshot().status.state;
        if !current.is_interrupted() {
            return Err(RpcError::new(
                -32002,
                format!("Task is not waiting for input ({})", current.as_str()),
            ));
        }
        if skill_from_message(&incoming).is_none()
            && let Some(skill) = record.skill()
        {
            let metadata = incoming.metadata.get_or_insert_with(|| json!({}));
            if let Some(object) = metadata.as_object_mut() {
                object.insert("skill".into(), Value::String(skill));
            }
        }
        record.push_history(incoming.clone());
        record.mark_resuming();
        return Ok((record, Some(incoming)));
    }
    if let Some(request_id) = request_id_from(request) {
        let existing_id = state
            .request_ids
            .read()
            .get(&request_id)
            .cloned()
            .or_else(|| {
                state
                    .store
                    .as_ref()
                    .and_then(|store| store.find_by_request_id(&request_id).ok().flatten())
            });
        if let Some(existing_id) = existing_id
            && let Some(record) = state.tasks.read().get(&existing_id).cloned()
        {
            return Ok((record, None));
        }
    }
    let record = create_task(state, request)?;
    Ok((record, Some(incoming)))
}

fn spawn_task(state: Arc<A2aServerState>, record: Arc<TaskRecord>, message: Message) {
    tokio::spawn(async move {
        record.update_status(TaskState::Working, None);
        if record.is_terminal() {
            return;
        }
        let (progress_tx, mut progress_rx) = mpsc::channel::<A2aTaskProgress>(256);
        let record_progress = Arc::clone(&record);
        let progress_handle = tokio::spawn(async move {
            let mut text = String::new();
            let mut last_emit = std::time::Instant::now() - Duration::from_secs(1);
            while let Some(progress) = progress_rx.recv().await {
                match progress {
                    A2aTaskProgress::Text { delta } => {
                        text.push_str(&delta);
                        if last_emit.elapsed() >= Duration::from_millis(150) {
                            let message = truncate_chars(&text, 240);
                            record_progress.emit_progress("text", &message, None);
                            text.clear();
                            last_emit = std::time::Instant::now();
                        }
                    }
                    A2aTaskProgress::Progress {
                        kind,
                        message,
                        data,
                    } => {
                        if !text.is_empty() {
                            let text_message = truncate_chars(&text, 240);
                            record_progress.emit_progress("text", &text_message, None);
                            text.clear();
                        }
                        let message = truncate_chars(&message, 240);
                        record_progress.emit_progress(&kind, &message, data);
                        last_emit = std::time::Instant::now();
                    }
                }
            }
            if !text.is_empty() {
                let message = truncate_chars(&text, 240);
                record_progress.emit_progress("text", &message, None);
            }
        });
        let shutdown = state.shutdown.clone();
        let timeout = Duration::from_secs(state.max_task_secs.max(1));
        let mut exec_fut = Box::pin(state.executor.execute_streaming(
            &record.task_id,
            &record.context_id,
            &message,
            record.cancel.clone(),
            progress_tx,
        ));
        let result = tokio::select! {
            result = &mut exec_fut => result,
            _ = tokio::time::sleep(timeout) => {
                record.cancel.cancel();
                drop(exec_fut);
                Err(format!("task timed out after {}s", timeout.as_secs()))
            }
            _ = shutdown.cancelled() => {
                record.cancel.cancel();
                drop(exec_fut);
                Err("server shutting down".into())
            }
        };
        let _ = progress_handle.await;
        if record.is_terminal() {
            return;
        }
        match result {
            Ok(output) => {
                let mut artifacts = output.artifacts;
                if artifacts.is_empty()
                    && !output.text.trim().is_empty()
                    && output.interrupted.is_none()
                {
                    artifacts.push(Artifact {
                        artifact_id: Uuid::new_v4().to_string(),
                        name: Some("result".into()),
                        description: None,
                        parts: vec![Part::text(output.text.clone())],
                        metadata: None,
                        extensions: Vec::new(),
                    });
                }
                for artifact in artifacts {
                    record.add_artifact(artifact);
                }
                let message = if output.text.is_empty() {
                    None
                } else {
                    Some(Message::agent(vec![Part::text(output.text)]))
                };
                if let Some(interrupted) = output.interrupted.filter(TaskState::is_interrupted) {
                    record.update_status(interrupted, message);
                } else {
                    record.update_status(TaskState::Completed, message);
                }
            }
            Err(error) => {
                let message = Message::agent(vec![Part::text(error)]);
                record.update_status(TaskState::Failed, Some(message));
            }
        }
    });
}

async fn handle_send_message(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let mut request = parse_send_request(params)?;
    validate_requested_skill(state, &mut request)?;
    let return_immediately = request
        .configuration
        .as_ref()
        .is_some_and(|configuration| configuration.return_immediately);
    let (record, spawn_message) = prepare_task(state, &request)?;
    if let Some(message) = spawn_message {
        spawn_task(Arc::clone(state), Arc::clone(&record), message);
    }
    if !return_immediately {
        record.wait_terminal().await;
    }
    let task = record.snapshot();
    let response = SendMessageResponse {
        task: Some(task),
        message: None,
    };
    let value = serde_json::to_value(response)
        .map_err(|error| RpcError::new(-32603, format!("Internal error: {error}")))?;
    Ok(RpcReply::Json(value))
}

async fn handle_streaming_message(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let mut request = parse_send_request(params)?;
    validate_requested_skill(state, &mut request)?;
    let (record, spawn_message) = prepare_task(state, &request)?;
    let receiver = record.subscribe();
    let initial = StreamResponse {
        task: Some(record.snapshot()),
        ..StreamResponse::default()
    };
    if let Some(message) = spawn_message {
        spawn_task(Arc::clone(state), record, message);
    }
    Ok(RpcReply::Stream(Box::new(initial), receiver))
}

#[derive(Debug, Deserialize)]
struct TaskIdParams {
    id: String,
    #[serde(default)]
    history_length: Option<i32>,
    #[serde(default)]
    #[allow(dead_code)]
    tenant: Option<String>,
}

fn parse_task_id(params: Value) -> Result<TaskIdParams, RpcError> {
    let parsed: TaskIdParams = serde_json::from_value(params)
        .map_err(|error| RpcError::invalid_params(format!("Invalid task params: {error}")))?;
    if parsed.id.trim().is_empty() {
        return Err(RpcError::invalid_params("id must not be empty"));
    }
    Ok(parsed)
}

fn get_record(state: &A2aServerState, task_id: &str) -> Result<Arc<TaskRecord>, RpcError> {
    state
        .tasks
        .read()
        .get(task_id)
        .cloned()
        .ok_or_else(|| RpcError::new(-32001, "Task not found"))
}

fn task_with_history(mut task: Task, history_length: Option<i32>) -> Task {
    if let Some(length) = history_length {
        if length <= 0 {
            task.history.clear();
        } else {
            let length = length as usize;
            let total = task.history.len();
            if total > length {
                task.history.drain(0..total - length);
            }
        }
    }
    task
}

async fn handle_get_task(state: &Arc<A2aServerState>, params: Value) -> Result<RpcReply, RpcError> {
    let parsed = parse_task_id(params)?;
    let record = get_record(state, &parsed.id)?;
    let task = task_with_history(record.snapshot(), parsed.history_length);
    let value = serde_json::to_value(task)
        .map_err(|error| RpcError::new(-32603, format!("Internal error: {error}")))?;
    Ok(RpcReply::Json(value))
}

async fn handle_list_tasks(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let request: ListTasksRequest = if params.is_null() {
        ListTasksRequest::default()
    } else {
        serde_json::from_value(params).map_err(|error| {
            RpcError::invalid_params(format!("Invalid ListTasks params: {error}"))
        })?
    };
    let page_size = request.page_size.unwrap_or(50).clamp(1, 100) as usize;
    let mut tasks: Vec<Task> = {
        let registry = state.tasks.read();
        registry
            .values()
            .map(|record| task_with_history(record.snapshot(), request.history_length))
            .filter(|task| {
                request
                    .context_id
                    .as_deref()
                    .filter(|id| !id.is_empty())
                    .is_none_or(|id| task.context_id.as_deref() == Some(id))
            })
            .filter(|task| {
                request
                    .status
                    .is_none_or(|status| task.status.state == status)
            })
            .collect()
    };
    tasks.sort_by(|a, b| a.id.cmp(&b.id));
    let total_size = tasks.len();
    let offset = match request
        .page_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        None => 0usize,
        Some(token) => token
            .parse::<usize>()
            .map_err(|_| RpcError::invalid_params("Invalid ListTasks page_token"))?,
    };
    if offset > total_size {
        return Err(RpcError::invalid_params(
            "Invalid ListTasks page_token (offset out of range)",
        ));
    }
    let end = offset.saturating_add(page_size).min(total_size);
    let page: Vec<Task> = tasks[offset..end].to_vec();
    let next_page_token = if end < total_size {
        end.to_string()
    } else {
        String::new()
    };
    let response = ListTasksResponse {
        tasks: page,
        next_page_token,
        page_size: page_size as i32,
        total_size: total_size as i32,
    };
    let value = serde_json::to_value(response)
        .map_err(|error| RpcError::new(-32603, format!("Internal error: {error}")))?;
    Ok(RpcReply::Json(value))
}

async fn handle_cancel_task(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let parsed = parse_task_id(params)?;
    let record = get_record(state, &parsed.id)?;
    if record.is_terminal() {
        return Err(RpcError::new(-32002, "Task is not cancelable"));
    }
    record.cancel.cancel();
    record.update_status(TaskState::Canceled, None);
    let value = serde_json::to_value(record.snapshot())
        .map_err(|error| RpcError::new(-32603, format!("Internal error: {error}")))?;
    Ok(RpcReply::Json(value))
}

async fn handle_subscribe_task(
    state: &Arc<A2aServerState>,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let parsed = parse_task_id(params)?;
    let record = get_record(state, &parsed.id)?;
    let receiver = record.subscribe();
    if record.is_terminal() {
        return Err(RpcError::new(-32004, "Task is already terminal"));
    }
    let initial = StreamResponse {
        task: Some(record.snapshot()),
        ..StreamResponse::default()
    };
    Ok(RpcReply::Stream(Box::new(initial), receiver))
}

fn sse_response(
    id: Value,
    initial: StreamResponse,
    receiver: broadcast::Receiver<StreamResponse>,
) -> Response {
    struct SseState {
        initial: Option<StreamResponse>,
        receiver: Option<broadcast::Receiver<StreamResponse>>,
        id: Value,
    }

    let initial_terminal = is_terminal_event(&initial);
    let state = SseState {
        initial: Some(initial),
        receiver: if initial_terminal {
            None
        } else {
            Some(receiver)
        },
        id,
    };

    let stream = stream::unfold(state, |mut state| async move {
        if let Some(initial) = state.initial.take() {
            let line = sse_line(&state.id, &initial);
            return Some((Ok::<String, Infallible>(line), state));
        }
        loop {
            let receiver = state.receiver.as_mut()?;
            match receiver.recv().await {
                Ok(event) => {
                    let line = sse_line(&state.id, &event);
                    if is_terminal_event(&event) {
                        state.receiver = None;
                    }
                    return Some((Ok::<String, Infallible>(line), state));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn sse_line(id: &Value, event: &StreamResponse) -> String {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": event,
    });
    format!(
        "data: {}\n\n",
        serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into())
    )
}

fn is_terminal_event(event: &StreamResponse) -> bool {
    event
        .status_update
        .as_ref()
        .is_some_and(|update| update.status.state.is_terminal())
        || event
            .task
            .as_ref()
            .is_some_and(|task| task.status.state.is_terminal())
}

fn resolve_public_url(public_url: Option<&str>, host: &str, port: u16) -> String {
    let base = match public_url.map(str::trim).filter(|value| !value.is_empty()) {
        Some(url) => url.to_string(),
        None => format!("http://{host}:{port}"),
    };
    if base.trim_end_matches('/').ends_with("/a2a") {
        base
    } else {
        format!("{}/a2a", base.trim_end_matches('/'))
    }
}

/// Run the A2A HTTP server until the process is stopped.
pub async fn run_server(config: Config, options: A2aServerOptions) -> anyhow::Result<()> {
    let server_config = config.a2a.server.clone();
    validate_server_config_with_app_config(&config)?;
    let token_env = options
        .token_env
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| {
            server_config
                .token_env
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
        });
    let token =
        match token_env.as_deref() {
            Some(name) => Some(std::env::var(name).with_context(|| {
                format!("A2A bearer token environment variable {name} is not set")
            })?),
            None => None,
        };
    let addr: SocketAddr = format!("{}:{}", options.host, options.port)
        .parse()
        .with_context(|| {
            format!(
                "invalid A2A listen address {}:{}",
                options.host, options.port
            )
        })?;
    if !addr.ip().is_loopback() && token.is_none() {
        tracing::warn!(
            address = %addr,
            "A2A server is binding a non-loopback address without bearer authentication; \
             restrict access with firewall/VPN ACLs or configure --token-env"
        );
    }
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind A2A server on {addr}"))?;
    let actual_port = listener.local_addr()?.port();
    let public_url = resolve_public_url(
        options
            .public_url
            .as_deref()
            .or(server_config.public_url.as_deref()),
        &options.host,
        actual_port,
    );
    let server_store = ServerTaskStore::open_in_workspace(&config.workspace_dir)
        .context("failed to open A2A server task store")?;
    let retention_ms = server_config
        .task_retention_days
        .max(1)
        .saturating_mul(24 * 60 * 60 * 1000);
    if let Ok(pruned) = server_store.prune_terminal_before(now_ms().saturating_sub(retention_ms))
        && pruned > 0
    {
        tracing::info!(pruned, "Pruned stale A2A server tasks");
    }
    let server_store = Arc::new(server_store);
    let executor = Arc::new(LocalA2aExecutor::new(config));
    let shutdown = CancellationToken::new();
    let router = build_router_with_shutdown(
        executor,
        public_url.clone(),
        token,
        &server_config,
        Some(server_store),
        shutdown.clone(),
    );
    tracing::info!(
        address = %listener.local_addr()?,
        interface = %public_url,
        max_concurrent_tasks = server_config.max_concurrent_tasks,
        max_task_secs = server_config.max_task_secs,
        "ClawSeed A2A server listening"
    );
    let signal_shutdown = shutdown.clone();
    tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        tracing::info!("ClawSeed A2A server shutdown signal received");
        signal_shutdown.cancel();
    });
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown.cancelled_owned())
        .await?;
    tracing::info!("ClawSeed A2A server stopped");
    Ok(())
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        let mut terminate =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(signal) => signal,
                Err(_) => {
                    let _ = tokio::signal::ctrl_c().await;
                    return;
                }
            };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_a2a::{A2aClient, SendMessageConfiguration};
    use clawseed_config::schema::{A2aAgentConfig, A2aConfig};
    use futures_util::StreamExt;

    struct EchoExecutor;

    #[async_trait]
    impl A2aExecutor for EchoExecutor {
        async fn execute(
            &self,
            _task_id: &str,
            _context_id: &str,
            message: &Message,
            _cancel: CancellationToken,
        ) -> Result<A2aExecutionOutput, String> {
            Ok(A2aExecutionOutput {
                text: format!("echo: {}", message_text(message)),
                artifacts: Vec::new(),
                interrupted: None,
            })
        }
    }

    fn test_server_state(executor: Arc<dyn A2aExecutor>, card: AgentCard) -> A2aServerState {
        A2aServerState {
            executor,
            card,
            tasks: RwLock::new(HashMap::new()),
            request_ids: RwLock::new(HashMap::new()),
            store: None,
            token: None,
            max_concurrent_tasks: 2,
            max_task_secs: 900,
            max_request_bytes: 2_000_000,
            task_slots: Arc::new(Semaphore::new(2)),
            shutdown: CancellationToken::new(),
            requests_total: AtomicU64::new(0),
            rpc_errors_total: AtomicU64::new(0),
        }
    }

    fn client_for(addr: SocketAddr) -> A2aClient {
        A2aClient::new(A2aConfig {
            enabled: true,
            allow_private_hosts: vec!["127.0.0.1".into()],
            agents: vec![A2aAgentConfig {
                id: "local".into(),
                name: "Local".into(),
                agent_card_url: format!("http://{addr}"),
                allowed_skills: vec![CLAWSEED_A2A_SKILL_ID.into()],
                max_task_secs: 5,
                ..A2aAgentConfig::default()
            }],
            ..A2aConfig::default()
        })
        .unwrap()
    }

    #[tokio::test]
    async fn card_and_send_message_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(Arc::new(EchoExecutor), format!("http://{addr}/a2a"), None);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();
        let card = client.discover(&agent).await.unwrap();
        assert_eq!(card.skills[0].id, CLAWSEED_A2A_SKILL_ID);
        assert!(card.capabilities.streaming);

        let response = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "hello", "req-1"),
            )
            .await
            .unwrap();
        let task = response.task.unwrap();
        assert_eq!(task.status.state, TaskState::Completed);
        assert_eq!(task.artifacts.len(), 1);
        assert!(task.artifacts[0].summary().contains("echo: hello"));
    }

    #[tokio::test]
    async fn streaming_and_task_management_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(Arc::new(EchoExecutor), format!("http://{addr}/a2a"), None);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();
        let mut events = client
            .send_streaming_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "stream", "req-2"),
            )
            .await
            .unwrap();
        let mut kinds = Vec::new();
        let mut final_state = None;
        while let Some(event) = events.next().await {
            let event = event.unwrap();
            kinds.push(event.kind().to_string());
            if let Some(update) = event.status_update {
                final_state = Some(update.status.state);
            }
        }
        assert!(kinds.contains(&"task".to_string()));
        assert!(kinds.contains(&"status_update".to_string()));
        assert!(kinds.contains(&"artifact_update".to_string()));
        assert_eq!(final_state, Some(TaskState::Completed));

        let response = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "list", "req-3"),
            )
            .await
            .unwrap();
        let task_id = response.task.unwrap().id;
        let fetched = client.get_task(&agent, &task_id, None).await.unwrap();
        assert_eq!(fetched.id, task_id);
        let listed = client
            .list_tasks(&agent, ListTasksRequest::default())
            .await
            .unwrap();
        assert!(listed.tasks.iter().any(|task| task.id == task_id));
    }

    #[test]
    fn server_config_builds_custom_card_and_bearer_scheme() {
        use clawseed_config::schema::A2aServerSkillConfig;

        let config = A2aServerConfig {
            name: "Windows Agent".into(),
            description: "Windows host".into(),
            public_url: None,
            token_env: None,
            skills: vec![A2aServerSkillConfig {
                id: "shell".into(),
                name: "Shell".into(),
                description: "Run commands".into(),
                tags: vec!["windows".into()],
                examples: Vec::new(),
                input_modes: Vec::new(),
                output_modes: Vec::new(),
                ..Default::default()
            }],
            ..Default::default()
        };
        validate_server_config(&config).unwrap();
        let card = build_card("http://127.0.0.1:18080/a2a".into(), &config, true);
        assert_eq!(card.name, "Windows Agent");
        assert_eq!(card.description, "Windows host");
        assert_eq!(card.skills[0].id, "shell");
        assert_eq!(card.skills[0].name, "Shell");
        assert!(card.security_schemes.contains_key("bearerAuth"));
        assert_eq!(card.security_requirements.len(), 1);
        assert_eq!(
            card.supported_interfaces[0].url,
            "http://127.0.0.1:18080/a2a"
        );
    }

    #[test]
    fn server_config_rejects_empty_or_duplicate_skills() {
        use clawseed_config::schema::A2aServerSkillConfig;

        let skill = |id: &str| A2aServerSkillConfig {
            id: id.into(),
            name: String::new(),
            description: String::new(),
            tags: Vec::new(),
            examples: Vec::new(),
            input_modes: Vec::new(),
            output_modes: Vec::new(),
            ..Default::default()
        };
        let mut config = A2aServerConfig::default();
        config.skills.push(skill(" "));
        assert!(validate_server_config(&config).is_err());

        config.skills = vec![skill("dup"), skill("dup")];
        assert!(validate_server_config(&config).is_err());
    }

    #[test]
    fn requested_skill_must_be_declared_in_card() {
        let card = build_card(
            "http://127.0.0.1:18080/a2a".into(),
            &A2aServerConfig::default(),
            false,
        );
        let state = test_server_state(Arc::new(EchoExecutor), card);
        let mut valid = SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "hi", "req");
        validate_requested_skill(&state, &mut valid).unwrap();
        let mut invalid = SendMessageRequest::for_skill("missing", "hi", "req");
        let error = validate_requested_skill(&state, &mut invalid).unwrap_err();
        assert_eq!(error.code, -32602);
    }

    #[test]
    fn server_config_rejects_bad_handler_and_workspace() {
        use clawseed_config::schema::A2aServerSkillConfig;

        let bad_handler = A2aServerConfig {
            skills: vec![A2aServerSkillConfig {
                id: "bad-handler".into(),
                handler: Some("plugin_x".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(validate_server_config(&bad_handler).is_err());

        let escape = A2aServerConfig {
            skills: vec![A2aServerSkillConfig {
                id: "escape".into(),
                workspace: Some("../outside".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(validate_server_config(&escape).is_err());

        let absolute = A2aServerConfig {
            skills: vec![A2aServerSkillConfig {
                id: "absolute".into(),
                workspace: Some("/tmp/outside".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(validate_server_config(&absolute).is_err());
    }

    #[test]
    fn skill_profile_applies_persona_tool_overrides_and_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let mut config: Config = toml::from_str(
            r#"
[agents.coder]
system_prompt = "You are the coder persona"
allowed_tools = ["file_read", "file_edit", "shell"]
denied_tools = ["shell"]

[[a2a.server.skills]]
id = "code_edit"
persona = "coder"
workspace = "projects/demo"
allowed_tools = ["file_read", "file_edit"]
denied_tools = ["web_search"]
"#,
        )
        .unwrap();
        config.workspace_dir = tmp.path().to_path_buf();

        let profile = resolve_skill_profile(&config, Some("code_edit")).unwrap();
        assert_eq!(profile.persona_id.as_deref(), Some("coder"));
        assert_eq!(
            profile.config.agent.system_prompt.as_deref(),
            Some("You are the coder persona")
        );
        assert_eq!(
            profile.config.agent.allowed_tools,
            vec!["file_read", "file_edit"]
        );
        assert!(
            profile
                .config
                .agent
                .denied_tools
                .contains(&"shell".to_string())
        );
        assert!(
            profile
                .config
                .agent
                .denied_tools
                .contains(&"web_search".to_string())
        );
        let expected_ws = std::fs::canonicalize(tmp.path())
            .unwrap()
            .join("projects/demo");
        assert_eq!(profile.workspace_dir.unwrap(), expected_ws);

        // Unknown skill id falls back to the base config.
        let base = resolve_skill_profile(&config, Some("unknown")).unwrap();
        assert!(base.persona_id.is_none());
        assert!(base.workspace_dir.is_none());
        assert!(base.config.agent.allowed_tools.is_empty());

        // Missing persona is rejected at runtime as well.
        config.a2a.server.skills[0].persona = Some("ghost".into());
        let error = resolve_skill_profile(&config, Some("code_edit")).unwrap_err();
        assert!(error.contains("unknown persona"));
    }

    #[test]
    fn server_config_validates_persona_references_at_startup() {
        let mut config = Config::default();
        config.a2a.server.skills.push(A2aServerSkillConfig {
            id: "code".into(),
            persona: Some("missing".into()),
            ..Default::default()
        });
        assert!(validate_server_config_with_app_config(&config).is_err());
        config.agents.insert(
            "coder".into(),
            clawseed_config::schema::AgentEntryConfig::default(),
        );
        config.a2a.server.skills[0].persona = Some("coder".into());
        validate_server_config_with_app_config(&config).unwrap();
    }

    #[test]
    fn continuation_inherits_original_skill_metadata() {
        let state = test_server_state(
            Arc::new(EchoExecutor),
            build_card(
                "http://127.0.0.1:18080/a2a".into(),
                &A2aServerConfig::default(),
                false,
            ),
        );
        let first = SendMessageRequest::for_skill("coder", "first", "req-skill-1");
        let record = create_task(&state, &first).unwrap();
        record.update_status(TaskState::InputRequired, None);
        let mut continuation = SendMessageRequest::for_skill("assistant", "answer", "req-skill-2")
            .for_task(&record.task_id, record.snapshot().context_id.as_deref());
        continuation.message.metadata = None;
        let (_, message) = prepare_task(&state, &continuation).unwrap();
        let message = message.expect("continuation spawns a new execution");
        assert_eq!(
            message
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("skill"))
                .and_then(Value::as_str),
            Some("coder")
        );
    }

    struct CountingExecutor {
        count: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl A2aExecutor for CountingExecutor {
        async fn execute(
            &self,
            _task_id: &str,
            _context_id: &str,
            message: &Message,
            _cancel: CancellationToken,
        ) -> Result<A2aExecutionOutput, String> {
            let n = self.count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            Ok(A2aExecutionOutput {
                text: format!("count={n} {}", message_text(message)),
                artifacts: Vec::new(),
                interrupted: None,
            })
        }
    }

    struct InterruptExecutor {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl A2aExecutor for InterruptExecutor {
        async fn execute(
            &self,
            _task_id: &str,
            _context_id: &str,
            message: &Message,
            _cancel: CancellationToken,
        ) -> Result<A2aExecutionOutput, String> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let text = message_text(message);
            if text.contains("need input") && !text.contains("answer") {
                Ok(A2aExecutionOutput {
                    text: "please provide more input".into(),
                    artifacts: Vec::new(),
                    interrupted: Some(TaskState::InputRequired),
                })
            } else {
                Ok(A2aExecutionOutput {
                    text: format!("done: {text}"),
                    artifacts: Vec::new(),
                    interrupted: None,
                })
            }
        }
    }

    struct ProgressExecutor;

    #[async_trait]
    impl A2aExecutor for ProgressExecutor {
        async fn execute(
            &self,
            task_id: &str,
            context_id: &str,
            message: &Message,
            cancel: CancellationToken,
        ) -> Result<A2aExecutionOutput, String> {
            let (tx, mut rx) = mpsc::channel(8);
            let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
            let result = self
                .execute_streaming(task_id, context_id, message, cancel, tx)
                .await;
            let _ = drain.await;
            result
        }

        async fn execute_streaming(
            &self,
            _task_id: &str,
            _context_id: &str,
            _message: &Message,
            _cancel: CancellationToken,
            progress: mpsc::Sender<A2aTaskProgress>,
        ) -> Result<A2aExecutionOutput, String> {
            let _ = progress
                .send(A2aTaskProgress::Text {
                    delta: "halfway".into(),
                })
                .await;
            let _ = progress
                .send(A2aTaskProgress::Progress {
                    kind: "tool_call".into(),
                    message: "shell".into(),
                    data: Some(json!({"tool": "shell"})),
                })
                .await;
            Ok(A2aExecutionOutput {
                text: "progress done".into(),
                artifacts: Vec::new(),
                interrupted: None,
            })
        }
    }

    struct SlowExecutor;

    #[async_trait]
    impl A2aExecutor for SlowExecutor {
        async fn execute(
            &self,
            _task_id: &str,
            _context_id: &str,
            _message: &Message,
            cancel: CancellationToken,
        ) -> Result<A2aExecutionOutput, String> {
            tokio::select! {
                _ = cancel.cancelled() => Ok(A2aExecutionOutput { text: "canceled".into(), artifacts: Vec::new(), interrupted: None }),
                _ = tokio::time::sleep(Duration::from_secs(30)) => Ok(A2aExecutionOutput { text: "too late".into(), artifacts: Vec::new(), interrupted: None }),
            }
        }
    }

    async fn spawn_router_with_store(
        executor: Arc<dyn A2aExecutor>,
        store: Arc<ServerTaskStore>,
    ) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router_with_config_and_store(
            executor,
            format!("http://{addr}/a2a"),
            None,
            &A2aServerConfig::default(),
            Some(store),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        addr
    }

    #[tokio::test]
    async fn server_task_store_survives_restart_and_request_id_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("gateway").join("a2a_server_tasks.db");
        let executor = Arc::new(CountingExecutor {
            count: std::sync::atomic::AtomicUsize::new(0),
        });
        let store = Arc::new(ServerTaskStore::open(&db_path).unwrap());
        let addr = spawn_router_with_store(executor.clone(), Arc::clone(&store)).await;
        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();

        let first = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "idempotent", "idem-1"),
            )
            .await
            .unwrap()
            .task
            .unwrap();
        assert_eq!(first.status.state, TaskState::Completed);
        assert!(first.artifacts[0].summary().contains("count=1"));

        let second = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "idempotent", "idem-1"),
            )
            .await
            .unwrap()
            .task
            .unwrap();
        assert_eq!(second.id, first.id);
        assert_eq!(executor.count.load(std::sync::atomic::Ordering::SeqCst), 1);

        // A fresh router opening the same SQLite store can still query the task.
        let restarted_store = Arc::new(ServerTaskStore::open(&db_path).unwrap());
        let restarted_addr =
            spawn_router_with_store(Arc::new(EchoExecutor), Arc::clone(&restarted_store)).await;
        let restarted_client = client_for(restarted_addr);
        let restarted_agent = restarted_client.agent_config("local").unwrap().clone();
        let fetched = restarted_client
            .get_task(&restarted_agent, &first.id, None)
            .await
            .unwrap();
        assert_eq!(fetched.id, first.id);
        assert_eq!(fetched.status.state, TaskState::Completed);
        let listed = restarted_client
            .list_tasks(&restarted_agent, ListTasksRequest::default())
            .await
            .unwrap();
        assert!(listed.tasks.iter().any(|task| task.id == first.id));
    }

    #[tokio::test]
    async fn interrupted_task_continues_with_same_task_id() {
        let executor = Arc::new(InterruptExecutor {
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let addr = spawn_router_with_store(executor.clone(), {
            let dir = tempfile::tempdir().unwrap();
            Arc::new(ServerTaskStore::open_in_workspace(dir.path()).unwrap())
        })
        .await;
        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();

        let paused = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(
                    CLAWSEED_A2A_SKILL_ID,
                    "need input please",
                    "continue-1",
                ),
            )
            .await
            .unwrap()
            .task
            .unwrap();
        assert_eq!(paused.status.state, TaskState::InputRequired);
        assert!(paused.status.message.is_some());
        let remote_id = paused.id.clone();
        let context_id = paused.context_id.clone();

        let continued = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "answer yes", "continue-2")
                    .for_task(&remote_id, context_id.as_deref()),
            )
            .await
            .unwrap()
            .task
            .unwrap();
        assert_eq!(continued.id, remote_id);
        assert_eq!(continued.status.state, TaskState::Completed);
        assert!(
            continued.artifacts[0]
                .summary()
                .contains("done: answer yes")
        );
        assert_eq!(executor.calls.load(std::sync::atomic::Ordering::SeqCst), 2);

        let terminal = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "again", "continue-3")
                    .for_task(&remote_id, context_id.as_deref()),
            )
            .await;
        assert!(terminal.is_err());
    }

    #[tokio::test]
    async fn streaming_emits_progress_metadata_events() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ServerTaskStore::open_in_workspace(dir.path()).unwrap());
        let addr = spawn_router_with_store(Arc::new(ProgressExecutor), store).await;
        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();

        let mut events = client
            .send_streaming_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "progress", "progress-1"),
            )
            .await
            .unwrap();
        let mut progress_kinds = Vec::new();
        let mut final_state = None;
        while let Some(event) = events.next().await {
            let event = event.unwrap();
            if let Some(update) = event.status_update {
                if update.status.state == TaskState::Completed {
                    final_state = Some(TaskState::Completed);
                }
                if let Some(progress) = update
                    .metadata
                    .as_ref()
                    .and_then(|metadata| metadata.get("progress"))
                {
                    progress_kinds.push(
                        progress
                            .get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    );
                }
            }
        }
        assert_eq!(final_state, Some(TaskState::Completed));
        assert!(progress_kinds.iter().any(|kind| kind == "tool_call"));
        assert!(progress_kinds.iter().any(|kind| kind == "text"));
    }

    #[tokio::test]
    async fn restart_marks_unfinished_tasks_failed() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("gateway").join("a2a_server_tasks.db");
        let store = Arc::new(ServerTaskStore::open(&db_path).unwrap());
        let addr = spawn_router_with_store(Arc::new(SlowExecutor), Arc::clone(&store)).await;
        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();
        let started = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "slow", "slow-1")
                    .with_configuration(SendMessageConfiguration {
                        return_immediately: true,
                        ..SendMessageConfiguration::default()
                    }),
            )
            .await
            .unwrap()
            .task
            .unwrap();
        assert!(!started.status.state.is_terminal());

        let restarted_store = Arc::new(ServerTaskStore::open(&db_path).unwrap());
        let restarted_addr = spawn_router_with_store(Arc::new(EchoExecutor), restarted_store).await;
        let restarted_client = client_for(restarted_addr);
        let restarted_agent = restarted_client.agent_config("local").unwrap().clone();
        let fetched = restarted_client
            .get_task(&restarted_agent, &started.id, None)
            .await
            .unwrap();
        assert_eq!(fetched.status.state, TaskState::Failed);
        assert!(
            fetched
                .status
                .message
                .as_ref()
                .map(message_text)
                .unwrap_or_default()
                .contains("server restarted")
        );
    }

    #[tokio::test]
    async fn server_enforces_request_size_pagination_health_and_metrics() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ServerTaskStore::open_in_workspace(dir.path()).unwrap());
        let server_config = A2aServerConfig {
            max_request_bytes: 1024,
            ..Default::default()
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router_with_config_and_store(
            Arc::new(EchoExecutor),
            format!("http://{addr}/a2a"),
            None,
            &server_config,
            Some(store),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let http = reqwest::Client::new();
        let rpc = format!("http://{addr}/a2a");

        let large = json!({
            "jsonrpc": "2.0",
            "id": "1",
            "method": "ListTasks",
            "params": {"padding": "x".repeat(1500)}
        })
        .to_string();
        let response = http.post(&rpc).body(large).send().await.unwrap();
        assert_eq!(response.status(), 413);

        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();
        for index in 0..3 {
            client
                .send_message(
                    &agent,
                    SendMessageRequest::for_skill(
                        CLAWSEED_A2A_SKILL_ID,
                        &format!("item-{index}"),
                        &format!("req-page-{index}"),
                    ),
                )
                .await
                .unwrap();
        }
        let first = client
            .list_tasks(
                &agent,
                ListTasksRequest {
                    page_size: Some(2),
                    ..ListTasksRequest::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(first.tasks.len(), 2);
        assert_eq!(first.total_size, 3);
        assert_eq!(first.next_page_token, "2");
        let second = client
            .list_tasks(
                &agent,
                ListTasksRequest {
                    page_size: Some(2),
                    page_token: Some(first.next_page_token),
                    ..ListTasksRequest::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(second.tasks.len(), 1);
        assert_eq!(second.total_size, 3);
        assert!(second.next_page_token.is_empty());
        let bad = client
            .list_tasks(
                &agent,
                ListTasksRequest {
                    page_token: Some("not-a-token".into()),
                    ..ListTasksRequest::default()
                },
            )
            .await;
        assert!(bad.is_err());

        let health: Value = http
            .get(format!("http://{addr}/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["status"], "ok");
        assert_eq!(health["max_concurrent_tasks"], 2);
        assert_eq!(health["max_request_bytes"], 1024);
        assert_eq!(health["tasks_total"], 3);
        assert_eq!(health["active_tasks"], 0);
        let metrics = http
            .get(format!("http://{addr}/metrics"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(metrics.contains("clawseed_a2a_server_requests_total"));
        assert!(metrics.contains("clawseed_a2a_server_tasks_total 3"));
        assert!(metrics.contains("clawseed_a2a_server_max_concurrent_tasks 2"));
    }

    #[tokio::test]
    async fn server_enforces_concurrency_and_task_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ServerTaskStore::open_in_workspace(dir.path()).unwrap());
        let server_config = A2aServerConfig {
            max_concurrent_tasks: 1,
            max_task_secs: 5,
            ..Default::default()
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router_with_config_and_store(
            Arc::new(SlowExecutor),
            format!("http://{addr}/a2a"),
            None,
            &server_config,
            Some(store),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();
        let first = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "slow-1", "req-conc-1")
                    .with_configuration(SendMessageConfiguration {
                        return_immediately: true,
                        ..SendMessageConfiguration::default()
                    }),
            )
            .await
            .unwrap()
            .task
            .unwrap();
        let busy = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "slow-2", "req-conc-2"),
            )
            .await;
        let busy_error = busy.unwrap_err().to_string();
        assert!(
            busy_error.contains("server busy"),
            "unexpected error: {busy_error}"
        );
        let canceled = client.cancel_task(&agent, &first.id).await.unwrap();
        assert_eq!(canceled.status.state, TaskState::Canceled);
        let next = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "slow-3", "req-conc-3")
                    .with_configuration(SendMessageConfiguration {
                        return_immediately: true,
                        ..SendMessageConfiguration::default()
                    }),
            )
            .await
            .unwrap()
            .task
            .unwrap();
        client.cancel_task(&agent, &next.id).await.unwrap();

        // Timeout is 1s on a separate server.
        let dir2 = tempfile::tempdir().unwrap();
        let store2 = Arc::new(ServerTaskStore::open_in_workspace(dir2.path()).unwrap());
        let timeout_config = A2aServerConfig {
            max_concurrent_tasks: 1,
            max_task_secs: 1,
            ..Default::default()
        };
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let app2 = build_router_with_config_and_store(
            Arc::new(SlowExecutor),
            format!("http://{addr2}/a2a"),
            None,
            &timeout_config,
            Some(store2),
        );
        tokio::spawn(async move {
            axum::serve(listener2, app2).await.unwrap();
        });
        let client2 = client_for(addr2);
        let agent2 = client2.agent_config("local").unwrap().clone();
        let timed_out = client2
            .send_message(
                &agent2,
                SendMessageRequest::for_skill(CLAWSEED_A2A_SKILL_ID, "slow timeout", "req-timeout"),
            )
            .await
            .unwrap()
            .task
            .unwrap();
        assert_eq!(timed_out.status.state, TaskState::Failed);
        let message = timed_out
            .status
            .message
            .as_ref()
            .map(message_text)
            .unwrap_or_default();
        assert!(
            message.contains("timed out"),
            "unexpected message: {message}"
        );
    }

    #[tokio::test]
    async fn graceful_shutdown_fails_active_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ServerTaskStore::open_in_workspace(dir.path()).unwrap());
        let shutdown = CancellationToken::new();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router_with_shutdown(
            Arc::new(SlowExecutor),
            format!("http://{addr}/a2a"),
            None,
            &A2aServerConfig {
                max_task_secs: 30,
                ..Default::default()
            },
            Some(store),
            shutdown.clone(),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = client_for(addr);
        let agent = client.agent_config("local").unwrap().clone();
        let task = client
            .send_message(
                &agent,
                SendMessageRequest::for_skill(
                    CLAWSEED_A2A_SKILL_ID,
                    "slow shutdown",
                    "req-shutdown",
                )
                .with_configuration(SendMessageConfiguration {
                    return_immediately: true,
                    ..SendMessageConfiguration::default()
                }),
            )
            .await
            .unwrap()
            .task
            .unwrap();
        assert!(!task.status.state.is_terminal());
        shutdown.cancel();
        for _ in 0..50 {
            let fetched = client.get_task(&agent, &task.id, None).await.unwrap();
            if fetched.status.state.is_terminal() {
                assert_eq!(fetched.status.state, TaskState::Failed);
                let message = fetched
                    .status
                    .message
                    .as_ref()
                    .map(message_text)
                    .unwrap_or_default();
                assert!(message.contains("server shutting down"));
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("task did not become terminal after shutdown");
    }
}
