//! Per-session actor runtime: owns the Agent, serializes turns, and keeps
//! execution independent from any single WebSocket connection.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use clawseed_agent::agent::{Agent, TurnEvent};
use clawseed_api::provider::{ChatMessage, ImageAttachment, ResponseMetrics};
use clawseed_api::tool::ToolPresentation;
use clawseed_tools::ask_user::{AskUserRequest, AskUserResponse, AskUserStatus, validate_response};
use parking_lot::Mutex as SyncMutex;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::AppState;
use crate::remote_tool::{ConnectionId, RemoteToolHub};
use crate::session_backend::AssistantTurnCommit;

const PARTIAL_SAVE_INTERVAL: Duration = Duration::from_millis(500);

/// Per-session runtime registry stored in `AppState`.
#[derive(Default)]
pub struct SessionRuntimeRegistry {
    runtimes: SyncMutex<HashMap<String, Arc<SessionRuntime>>>,
    next_connection_id: AtomicU64,
}

impl SessionRuntimeRegistry {
    pub fn new() -> Self {
        Self {
            runtimes: SyncMutex::new(HashMap::new()),
            next_connection_id: AtomicU64::new(1),
        }
    }

    pub fn next_connection_id(&self) -> ConnectionId {
        self.next_connection_id.fetch_add(1, Ordering::Relaxed)
    }

    pub fn get(&self, session_key: &str) -> Option<Arc<SessionRuntime>> {
        self.runtimes.lock().get(session_key).cloned()
    }

    /// Atomically get an existing runtime or insert the one built by [build].
    pub fn get_or_insert(
        &self,
        session_key: &str,
        build: impl FnOnce() -> Arc<SessionRuntime>,
    ) -> Arc<SessionRuntime> {
        let mut runtimes = self.runtimes.lock();
        if let Some(existing) = runtimes.get(session_key) {
            return existing.clone();
        }
        let runtime = build();
        runtimes.insert(session_key.to_string(), runtime.clone());
        runtime
    }

    pub fn remove(&self, session_key: &str) -> Option<Arc<SessionRuntime>> {
        self.runtimes.lock().remove(session_key)
    }

    pub fn all(&self) -> Vec<Arc<SessionRuntime>> {
        self.runtimes.lock().values().cloned().collect()
    }

    pub async fn snapshots(&self) -> HashMap<String, SessionRuntimeSnapshot> {
        let runtimes = self.all();
        let mut snapshots = HashMap::new();
        for runtime in runtimes {
            if let Some(snapshot) = runtime.snapshot().await {
                snapshots.insert(snapshot.session_key.clone(), snapshot);
            }
        }
        snapshots
    }
}

/// Immutable metadata about a session runtime, shared with new subscribers.
#[derive(Clone)]
pub struct SessionRuntimeInfo {
    pub session_id: String,
    pub session_key: String,
    pub persona: Option<String>,
    pub image_support: String,
    pub context_window_tokens: Option<usize>,
}

/// Cloneable snapshot returned by `Snapshot` and REST `/state`.
#[derive(Clone)]
pub struct SessionRuntimeSnapshot {
    pub session_key: String,
    pub session_id: String,
    pub epoch: String,
    pub seq: u64,
    pub state: String,
    pub turn_id: Option<String>,
    pub turn_started_at: Option<DateTime<Utc>>,
    pub history_version: u64,
    pub active_turn: Option<ActiveTurnSnapshot>,
}

#[derive(Clone)]
pub struct ActiveTurnSnapshot {
    pub turn_id: String,
    pub run_id: Option<String>,
    pub text: String,
    pub thinking: String,
    pub timeline: Vec<Value>,
    pub pending_question: Option<AskUserRequest>,
    pub metrics: Option<ResponseMetrics>,
    pub presentations: Vec<ToolPresentation>,
    pub image_context_omitted_ids: Vec<String>,
    pub debug_prompt: Option<Value>,
}

impl ActiveTurnSnapshot {
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "turn_id": self.turn_id,
            "text": self.text,
            "thinking": self.thinking,
            "timeline": self.timeline,
            "pending_question": self.pending_question,
            "metrics": self.metrics,
            "ui_notices": {
                "image_context_omitted_ids": self.image_context_omitted_ids,
                "debug_prompt": self.debug_prompt,
            },
        });
        if let Some(run_id) = &self.run_id {
            value["run_id"] = json!(run_id);
        }
        if !self.presentations.is_empty() {
            value["presentations"] = json!(self.presentations);
        }
        value
    }
}

#[derive(Debug, Clone)]
pub struct CommandError {
    pub code: String,
    pub message: String,
}

impl CommandError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbortOutcome {
    Aborted,
    NoActiveResponse,
}

#[derive(Debug)]
pub enum DeleteOutcome {
    Deleted,
    Failed(String),
    Busy,
}

#[derive(Debug, Clone)]
pub struct AskUserReply {
    pub request_id: Option<String>,
    pub status: String,
    pub error: Option<String>,
    pub broadcast: bool,
}

pub enum SessionCommand {
    Subscribe {
        connection_id: ConnectionId,
        tx: mpsc::UnboundedSender<String>,
        reply: oneshot::Sender<bool>,
    },
    Unsubscribe {
        connection_id: ConnectionId,
    },
    SendMessage {
        connection_id: ConnectionId,
        frame: Value,
        reply: oneshot::Sender<Result<(), CommandError>>,
    },
    Regenerate {
        connection_id: ConnectionId,
        frame: Value,
        reply: oneshot::Sender<Result<(), CommandError>>,
    },
    Abort {
        reply: oneshot::Sender<AbortOutcome>,
    },
    AskUserResponse {
        frame: Value,
        reply: oneshot::Sender<AskUserReply>,
    },
    AskUserRequested {
        request: AskUserRequest,
        response_tx: Option<oneshot::Sender<AskUserResponse>>,
    },
    AskUserTimedOut {
        request_id: String,
    },
    RemoteToolsChanged {
        connection_id: ConnectionId,
    },
    RemoteToolsRemoved {
        connection_id: ConnectionId,
    },
    Snapshot {
        reply: oneshot::Sender<SessionRuntimeSnapshot>,
    },
    Delete {
        reply: oneshot::Sender<DeleteOutcome>,
    },
    TitleGenerated {
        title: String,
    },
    TurnEvent {
        turn_id: String,
        event: TurnEvent,
    },
    TurnFinished {
        turn_id: String,
        agent: Box<Agent>,
        result: Result<String, String>,
    },
}

/// Handle to a running per-session actor.
pub struct SessionRuntime {
    pub info: SessionRuntimeInfo,
    pub hub: Arc<RemoteToolHub>,
    epoch: String,
    cmd_tx: mpsc::UnboundedSender<SessionCommand>,
    deleting: Arc<AtomicBool>,
}

impl SessionRuntime {
    pub fn spawn(
        state: AppState,
        agent: Agent,
        info: SessionRuntimeInfo,
        hub: Arc<RemoteToolHub>,
    ) -> Arc<Self> {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let epoch = uuid::Uuid::new_v4().to_string();
        let deleting = Arc::new(AtomicBool::new(false));
        let runtime = Arc::new(Self {
            info: info.clone(),
            hub: hub.clone(),
            epoch: epoch.clone(),
            cmd_tx: cmd_tx.clone(),
            deleting: deleting.clone(),
        });
        let actor = SessionActor::new(state, agent, info, hub, epoch, cmd_tx, cmd_rx, deleting);
        tokio::spawn(async move { actor.run().await });
        runtime
    }

    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    pub fn send(&self, command: SessionCommand) -> bool {
        self.cmd_tx.send(command).is_ok()
    }

    pub fn is_deleting(&self) -> bool {
        self.deleting.load(Ordering::Acquire)
    }

    /// Subscribe a connection. Returns false when the runtime is closing/deleting.
    pub async fn subscribe(
        &self,
        connection_id: ConnectionId,
        tx: mpsc::UnboundedSender<String>,
    ) -> bool {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::Subscribe {
            connection_id,
            tx,
            reply: reply_tx,
        }) {
            return false;
        }
        reply_rx.await.unwrap_or(false)
    }

    pub fn unsubscribe(&self, connection_id: ConnectionId) {
        let _ = self.send(SessionCommand::Unsubscribe { connection_id });
    }

    pub async fn send_message(
        &self,
        connection_id: ConnectionId,
        frame: Value,
    ) -> Result<(), CommandError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::SendMessage {
            connection_id,
            frame,
            reply: reply_tx,
        }) {
            return Err(CommandError::new(
                "SESSION_CLOSED",
                "Session runtime is closed",
            ));
        }
        reply_rx.await.unwrap_or_else(|_| {
            Err(CommandError::new(
                "SESSION_CLOSED",
                "Session runtime stopped",
            ))
        })
    }

    pub async fn regenerate(
        &self,
        connection_id: ConnectionId,
        frame: Value,
    ) -> Result<(), CommandError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::Regenerate {
            connection_id,
            frame,
            reply: reply_tx,
        }) {
            return Err(CommandError::new(
                "SESSION_CLOSED",
                "Session runtime is closed",
            ));
        }
        reply_rx.await.unwrap_or_else(|_| {
            Err(CommandError::new(
                "SESSION_CLOSED",
                "Session runtime stopped",
            ))
        })
    }

    pub async fn abort(&self) -> AbortOutcome {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::Abort { reply: reply_tx }) {
            return AbortOutcome::NoActiveResponse;
        }
        reply_rx.await.unwrap_or(AbortOutcome::NoActiveResponse)
    }

    pub async fn ask_user_response(&self, frame: &Value) -> AskUserReply {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::AskUserResponse {
            frame: frame.clone(),
            reply: reply_tx,
        }) {
            return AskUserReply {
                request_id: frame["request_id"].as_str().map(str::to_owned),
                status: "not_pending".into(),
                error: None,
                broadcast: false,
            };
        }
        reply_rx.await.unwrap_or(AskUserReply {
            request_id: frame["request_id"].as_str().map(str::to_owned),
            status: "not_pending".into(),
            error: None,
            broadcast: false,
        })
    }

    pub async fn ask_user_requested(
        &self,
        request: AskUserRequest,
        response_tx: oneshot::Sender<AskUserResponse>,
    ) -> bool {
        self.send(SessionCommand::AskUserRequested {
            request,
            response_tx: Some(response_tx),
        })
    }

    pub async fn ask_user_timed_out(&self, request_id: String) {
        let _ = self.send(SessionCommand::AskUserTimedOut { request_id });
    }

    pub fn remote_tools_changed(&self, connection_id: ConnectionId) {
        let _ = self.send(SessionCommand::RemoteToolsChanged { connection_id });
    }

    pub fn remote_tools_removed(&self, connection_id: ConnectionId) {
        let _ = self.send(SessionCommand::RemoteToolsRemoved { connection_id });
    }

    pub async fn snapshot(&self) -> Option<SessionRuntimeSnapshot> {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::Snapshot { reply: reply_tx }) {
            return None;
        }
        reply_rx.await.ok()
    }

    pub async fn delete(&self) -> DeleteOutcome {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::Delete { reply: reply_tx }) {
            return DeleteOutcome::Deleted;
        }
        reply_rx.await.unwrap_or(DeleteOutcome::Busy)
    }
}

struct PendingQuestion {
    request: AskUserRequest,
    response_tx: Option<oneshot::Sender<AskUserResponse>>,
}

struct LiveTurn {
    turn_id: String,
    run_id: Option<String>,
    started_at: DateTime<Utc>,
    cancel_token: CancellationToken,
    user_content: String,
    accumulated_text: String,
    thinking: String,
    timeline: Vec<Value>,
    presentations: Vec<ToolPresentation>,
    metrics: Option<ResponseMetrics>,
    pending_question: Option<PendingQuestion>,
    image_context_omitted_ids: Vec<String>,
    debug_prompt: Option<Value>,
    placeholder_saved: bool,
    last_partial_save: Instant,
}

struct SessionActor {
    state: AppState,
    info: SessionRuntimeInfo,
    hub: Arc<RemoteToolHub>,
    epoch: String,
    cmd_tx: mpsc::UnboundedSender<SessionCommand>,
    cmd_rx: mpsc::UnboundedReceiver<SessionCommand>,
    deleting: Arc<AtomicBool>,
    agent: Option<Agent>,
    status: String,
    turn: Option<LiveTurn>,
    seq: u64,
    history_version: u64,
    subscribers: HashMap<ConnectionId, mpsc::UnboundedSender<String>>,
    delete_waiter: Option<oneshot::Sender<DeleteOutcome>>,
    tools_epoch_seen: u64,
    deleting_flag: bool,
    exiting: bool,
}

impl SessionActor {
    #[allow(clippy::too_many_arguments)]
    fn new(
        state: AppState,
        agent: Agent,
        info: SessionRuntimeInfo,
        hub: Arc<RemoteToolHub>,
        epoch: String,
        cmd_tx: mpsc::UnboundedSender<SessionCommand>,
        cmd_rx: mpsc::UnboundedReceiver<SessionCommand>,
        deleting: Arc<AtomicBool>,
    ) -> Self {
        let tools_epoch_seen = state.tools_epoch.load(Ordering::Acquire);
        let history_version = state
            .session_backend
            .as_ref()
            .map(|backend| backend.history_version(&info.session_key))
            .unwrap_or(0);
        Self {
            state,
            info,
            hub,
            epoch,
            cmd_tx,
            cmd_rx,
            deleting,
            agent: Some(agent),
            status: "idle".to_string(),
            turn: None,
            seq: 0,
            history_version,
            subscribers: HashMap::new(),
            delete_waiter: None,
            tools_epoch_seen,
            deleting_flag: false,
            exiting: false,
        }
    }

    async fn run(mut self) {
        while let Some(command) = self.cmd_rx.recv().await {
            self.handle_command(command).await;
            if self.exiting {
                break;
            }
        }
    }

    async fn handle_command(&mut self, command: SessionCommand) {
        match command {
            SessionCommand::Subscribe {
                connection_id,
                tx,
                reply,
            } => {
                if self.deleting_flag {
                    let _ = tx.send(
                        json!({
                            "type": "error",
                            "code": "SESSION_DELETING",
                            "message": "Session is being deleted",
                        })
                        .to_string(),
                    );
                    let _ = reply.send(false);
                    return;
                }
                self.subscribers.insert(connection_id, tx.clone());
                if let Some(turn) = &self.turn
                    && let Some(pending) = &turn.pending_question
                {
                    let mut event = serde_json::to_value(&pending.request).unwrap_or_default();
                    if let Some(object) = event.as_object_mut() {
                        if let Some(kind) = object.get("type").cloned() {
                            object.insert("kind".into(), kind);
                        }
                        object.insert("type".into(), json!("ask_user_request"));
                        object.insert("seq".into(), json!(self.seq));
                        object.insert("turn_id".into(), json!(pending.request.turn_id));
                    }
                    let _ = tx.send(event.to_string());
                }
                let _ = reply.send(true);
            }
            SessionCommand::Unsubscribe { connection_id } => {
                self.subscribers.remove(&connection_id);
            }
            SessionCommand::SendMessage {
                connection_id,
                frame,
                reply,
            } => {
                let result = self.start_message(connection_id, frame).await;
                let _ = reply.send(result);
            }
            SessionCommand::Regenerate {
                connection_id,
                frame,
                reply,
            } => {
                let result = self.start_regenerate(connection_id, frame).await;
                let _ = reply.send(result);
            }
            SessionCommand::Abort { reply } => {
                let outcome = if self.deleting_flag {
                    AbortOutcome::NoActiveResponse
                } else if let Some(turn) = &mut self.turn
                    && self.status == "running"
                {
                    turn.cancel_token.cancel();
                    if let Some(mut pending) = turn.pending_question.take()
                        && let Some(tx) = pending.response_tx.take()
                    {
                        let _ = tx.send(AskUserResponse {
                            status: AskUserStatus::Cancelled,
                            answer: None,
                        });
                    }
                    AbortOutcome::Aborted
                } else {
                    AbortOutcome::NoActiveResponse
                };
                let _ = reply.send(outcome);
            }
            SessionCommand::AskUserResponse { frame, reply } => {
                let result = self.submit_ask_user_response(&frame);
                let _ = reply.send(result);
            }
            SessionCommand::AskUserRequested {
                request,
                response_tx,
            } => {
                let Some(turn) = &mut self.turn else {
                    if let Some(tx) = response_tx {
                        let _ = tx.send(AskUserResponse {
                            status: AskUserStatus::Cancelled,
                            answer: None,
                        });
                    }
                    return;
                };
                let turn_id = turn.turn_id.clone();
                turn.pending_question = Some(PendingQuestion {
                    request: request.clone(),
                    response_tx,
                });
                let mut event = serde_json::to_value(&request).unwrap_or_default();
                if let Some(object) = event.as_object_mut() {
                    if let Some(kind) = object.get("type").cloned() {
                        object.insert("kind".into(), kind);
                    }
                    object.insert("type".into(), json!("ask_user_request"));
                }
                self.publish_event(Some(&turn_id), event);
            }
            SessionCommand::AskUserTimedOut { request_id } => {
                let matching_turn = self
                    .turn
                    .as_ref()
                    .filter(|turn| {
                        turn.pending_question
                            .as_ref()
                            .is_some_and(|pending| pending.request.request_id == request_id)
                    })
                    .map(|turn| turn.turn_id.clone());
                if let Some(turn_id) = matching_turn {
                    if let Some(turn) = &mut self.turn {
                        turn.pending_question = None;
                    }
                    self.publish_event(
                        Some(&turn_id),
                        json!({
                            "type": "ask_user_acknowledged",
                            "request_id": request_id,
                            "turn_id": turn_id,
                            "status": "expired",
                            "error": null,
                        }),
                    );
                }
            }
            SessionCommand::RemoteToolsChanged { connection_id } => {
                debug!(%connection_id, "remote tools changed");
            }
            SessionCommand::RemoteToolsRemoved { connection_id } => {
                debug!(%connection_id, "remote tools removed");
            }
            SessionCommand::Snapshot { reply } => {
                let _ = reply.send(self.build_snapshot());
            }
            SessionCommand::Delete { reply } => {
                if self.deleting_flag {
                    let _ = reply.send(DeleteOutcome::Busy);
                    return;
                }
                self.deleting_flag = true;
                self.deleting.store(true, Ordering::Release);
                self.status = "deleting".to_string();
                if let Some(turn) = &mut self.turn {
                    turn.cancel_token.cancel();
                    if let Some(mut pending) = turn.pending_question.take()
                        && let Some(tx) = pending.response_tx.take()
                    {
                        let _ = tx.send(AskUserResponse {
                            status: AskUserStatus::Cancelled,
                            answer: None,
                        });
                    }
                    self.delete_waiter = Some(reply);
                } else {
                    self.delete_waiter = Some(reply);
                    self.finish_delete().await;
                }
            }
            SessionCommand::TitleGenerated { title } => {
                self.publish_event(None, json!({"type": "title_updated", "title": title}));
            }
            SessionCommand::TurnEvent { turn_id, event } => {
                self.handle_turn_event(turn_id, event);
            }
            SessionCommand::TurnFinished {
                turn_id,
                agent,
                result,
            } => {
                self.handle_turn_finished(turn_id, *agent, result).await;
            }
        }
    }

    fn check_can_start(&self) -> Result<(), CommandError> {
        if self.deleting_flag || self.status == "deleting" {
            return Err(CommandError::new(
                "SESSION_DELETING",
                "Session is being deleted",
            ));
        }
        if self.status == "running" || self.turn.is_some() {
            return Err(CommandError::new("SESSION_BUSY", "Session is busy"));
        }
        if self.agent.is_none() {
            return Err(CommandError::new(
                "SESSION_NOT_READY",
                "Session agent is unavailable",
            ));
        }
        Ok(())
    }

    async fn start_message(
        &mut self,
        connection_id: ConnectionId,
        frame: Value,
    ) -> Result<(), CommandError> {
        self.check_can_start()?;
        let agent = self.agent.as_mut().expect("checked above");
        crate::ws::apply_model_selection(&self.state, agent, &frame)
            .map_err(|error| CommandError::new("INVALID_MODEL_ROUTE", error.to_string()))?;
        let user_message =
            crate::ws::resolve_image_message(&self.state, agent, &self.info.session_key, &frame)
                .map_err(|error| CommandError::new("INVALID_IMAGE_MESSAGE", error.to_string()))?;
        if user_message.content.is_empty()
            && user_message.attachments.is_empty()
            && user_message.media.is_empty()
        {
            return Err(CommandError::new(
                "EMPTY_CONTENT",
                "Message content cannot be empty",
            ));
        }
        let persona = self.info.persona.clone();
        crate::ws::refresh_tools_if_stale(
            &self.state,
            agent,
            persona.as_deref(),
            &mut self.tools_epoch_seen,
        );
        let remote_tools = self.hub.build_tools(Some(connection_id));
        agent.sync_remote_tools(remote_tools, self.info.session_id.clone());

        if let Some(backend) = &self.state.session_backend {
            backend
                .append(&self.info.session_key, &user_message)
                .map_err(|error| {
                    let message = error.to_string();
                    let code = if message.contains("SESSION_DELETING") {
                        "SESSION_DELETING"
                    } else {
                        "PERSISTENCE_FAILED"
                    };
                    CommandError::new(code, message)
                })?;
            self.history_version = backend.history_version(&self.info.session_key);
        }

        let debug = frame["debug"].as_bool().unwrap_or(false);
        let run_id = frame["run_id"].as_str().map(str::to_owned);
        self.launch_turn(
            connection_id,
            user_message.content,
            user_message.attachments,
            user_message.media,
            debug,
            run_id,
        )
    }

    async fn start_regenerate(
        &mut self,
        connection_id: ConnectionId,
        frame: Value,
    ) -> Result<(), CommandError> {
        self.check_can_start()?;
        let agent = self.agent.as_mut().expect("checked above");
        crate::ws::apply_model_selection(&self.state, agent, &frame)
            .map_err(|error| CommandError::new("INVALID_MODEL_ROUTE", error.to_string()))?;
        agent
            .validate_image_model(false)
            .map_err(|error| CommandError::new("IMAGE_MODEL_UNSUPPORTED", error.to_string()))?;
        let attachments = agent.last_user_attachments();
        let media = agent.last_user_media();
        let Some(content) = agent.remove_last_assistant_turn() else {
            return Err(CommandError::new(
                "NO_USER_MESSAGE",
                "No user message found to regenerate from",
            ));
        };
        if let Some(backend) = &self.state.session_backend {
            let _ = backend.remove_last_assistant_turn(&self.info.session_key);
            self.history_version = backend.history_version(&self.info.session_key);
        }
        let persona = self.info.persona.clone();
        crate::ws::refresh_tools_if_stale(
            &self.state,
            agent,
            persona.as_deref(),
            &mut self.tools_epoch_seen,
        );
        let remote_tools = self.hub.build_tools(Some(connection_id));
        agent.sync_remote_tools(remote_tools, self.info.session_id.clone());

        let debug = frame["debug"].as_bool().unwrap_or(false);
        self.launch_turn(connection_id, content, attachments, media, debug, None)
    }

    fn launch_turn(
        &mut self,
        connection_id: ConnectionId,
        content: String,
        attachments: Vec<ImageAttachment>,
        media: Vec<clawseed_api::media::MediaRef>,
        debug: bool,
        run_id: Option<String>,
    ) -> Result<(), CommandError> {
        let agent = self.agent.as_mut().expect("checked above");
        let mut image_history: Vec<ChatMessage> = agent
            .history()
            .iter()
            .filter_map(|message| match message {
                clawseed_api::provider::ConversationMessage::Chat(chat) => Some(chat.clone()),
                _ => None,
            })
            .collect();
        let mut new_message = ChatMessage::user(&content);
        new_message.attachments = attachments.clone();
        new_message.media = media.clone();
        image_history.push(new_message);
        let (_, omitted_ids) =
            clawseed_providers::multimodal::budget_image_attachments(&image_history);

        let turn_id = uuid::Uuid::new_v4().to_string();
        agent.set_turn_id(Some(turn_id.clone()));
        let cancel_token = CancellationToken::new();
        let started_at = Utc::now();
        if let Some(backend) = &self.state.session_backend {
            let _ = backend.set_session_state(&self.info.session_key, "running", Some(&turn_id));
        }
        self.status = "running".to_string();
        self.turn = Some(LiveTurn {
            turn_id: turn_id.clone(),
            run_id: run_id.clone(),
            started_at,
            cancel_token: cancel_token.clone(),
            user_content: content.clone(),
            accumulated_text: String::new(),
            thinking: String::new(),
            timeline: Vec::new(),
            presentations: Vec::new(),
            metrics: None,
            pending_question: None,
            image_context_omitted_ids: omitted_ids.clone(),
            debug_prompt: None,
            placeholder_saved: false,
            last_partial_save: Instant::now(),
        });

        self.publish_event(
            Some(&turn_id),
            json!({"type": "image_context", "omitted_ids": omitted_ids}),
        );
        let provider_label = self
            .state
            .config
            .lock()
            .providers
            .fallback
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        self.publish_event(
            Some(&turn_id),
            json!({
                "type": "agent_start",
                "provider": provider_label,
                "model": self.state.model,
                "run_id": run_id,
            }),
        );

        let mut agent = self.agent.take().expect("checked above");
        let cmd_tx = self.cmd_tx.clone();
        let turn_id_task = turn_id.clone();
        let turn_id_forward = turn_id.clone();
        let event_task = cmd_tx.clone();
        tokio::spawn(async move {
            let (event_tx, mut event_rx) = mpsc::channel::<TurnEvent>(64);
            let forward = tokio::spawn(async move {
                while let Some(event) = event_rx.recv().await {
                    if event_task
                        .send(SessionCommand::TurnEvent {
                            turn_id: turn_id_forward.clone(),
                            event,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            let result = agent
                .turn_streamed_with_media(
                    &content,
                    attachments,
                    media,
                    event_tx,
                    Some(cancel_token),
                    debug,
                )
                .await;
            let _ = forward.await;
            let _ = cmd_tx.send(SessionCommand::TurnFinished {
                turn_id: turn_id_task,
                agent: Box::new(agent),
                result: result.map_err(|error| error.to_string()),
            });
        });
        let _ = connection_id;
        Ok(())
    }

    fn handle_turn_event(&mut self, turn_id: String, event: TurnEvent) {
        if self.turn.as_ref().map(|turn| turn.turn_id.as_str()) != Some(turn_id.as_str()) {
            return;
        }
        match event {
            TurnEvent::Metrics(metrics) => {
                if let Some(turn) = &mut self.turn {
                    turn.metrics = Some(metrics);
                }
            }
            TurnEvent::Chunk { delta } => {
                let now = Instant::now();
                let mut persist: Option<(bool, String)> = None;
                if let Some(turn) = &mut self.turn {
                    turn.accumulated_text.push_str(&delta);
                    if !turn.placeholder_saved {
                        persist = Some((true, turn.accumulated_text.clone()));
                        turn.placeholder_saved = true;
                        turn.last_partial_save = now;
                    } else if now.duration_since(turn.last_partial_save) >= PARTIAL_SAVE_INTERVAL {
                        persist = Some((false, turn.accumulated_text.clone()));
                        turn.last_partial_save = now;
                    }
                }
                if let Some((first, text)) = persist
                    && let Some(backend) = self.state.session_backend.clone()
                {
                    let result = if first {
                        backend.append_streaming_placeholder(
                            &self.info.session_key,
                            &turn_id,
                            &text,
                        )
                    } else {
                        backend.update_streaming_placeholder(
                            &self.info.session_key,
                            &turn_id,
                            &text,
                        )
                    };
                    if let Err(error) = result {
                        warn!(%error, "failed to persist streaming placeholder");
                    }
                }
                self.publish_event(Some(&turn_id), json!({"type": "chunk", "content": delta}));
            }
            TurnEvent::Thinking { delta } => {
                if let Some(turn) = &mut self.turn {
                    turn.thinking.push_str(&delta);
                    if let Some(last) = turn.timeline.last_mut()
                        && last.get("kind").and_then(Value::as_str) == Some("thinking")
                    {
                        if let Some(content) = last["content"].as_str() {
                            last["content"] = json!(format!("{content}{delta}"));
                        }
                    } else {
                        turn.timeline.push(json!({
                            "kind": "thinking",
                            "content": delta,
                        }));
                    }
                }
                self.publish_event(
                    Some(&turn_id),
                    json!({"type": "thinking", "content": delta}),
                );
            }
            TurnEvent::ToolCall { id, name, args } => {
                if let Some(turn) = &mut self.turn {
                    turn.timeline.push(json!({
                        "kind": "tool_call",
                        "id": id,
                        "name": name,
                        "args": args,
                    }));
                }
                self.publish_event(
                    Some(&turn_id),
                    json!({"type": "tool_call", "id": id, "name": name, "args": args}),
                );
            }
            TurnEvent::ToolResult {
                id,
                name,
                output,
                success,
                presentation,
            } => {
                if let Some(turn) = &mut self.turn {
                    turn.timeline.push(json!({
                        "kind": "tool_result",
                        "id": id,
                        "name": name,
                        "output": output,
                        "success": success,
                    }));
                    if let Some(presentation) = &presentation {
                        turn.presentations.push(presentation.clone());
                    }
                }
                self.publish_event(
                    Some(&turn_id),
                    json!({
                        "type": "tool_result",
                        "id": id,
                        "name": name,
                        "output": output,
                        "success": success,
                        "presentation": presentation,
                    }),
                );
            }
            TurnEvent::DebugPrompt {
                messages_json,
                estimated_tokens,
                tools_json,
                estimated_tool_tokens,
            } => {
                let event = json!({
                    "type": "debug_prompt",
                    "messages": messages_json,
                    "estimated_tokens": estimated_tokens,
                    "tools": tools_json,
                    "estimated_tool_tokens": estimated_tool_tokens,
                });
                if let Some(turn) = &mut self.turn {
                    turn.debug_prompt = Some(event.clone());
                }
                self.publish_event(Some(&turn_id), event);
            }
            TurnEvent::ContextCompactionStarted {
                before_tokens,
                source_tokens,
                total_chunks,
            } => self.publish_event(
                Some(&turn_id),
                json!({
                    "type": "context_compaction_started",
                    "before_tokens": before_tokens,
                    "source_tokens": source_tokens,
                    "total_chunks": total_chunks,
                }),
            ),
            TurnEvent::ContextCompactionProgress {
                completed_chunks,
                total_chunks,
                stage,
            } => self.publish_event(
                Some(&turn_id),
                json!({
                    "type": "context_compaction_progress",
                    "completed_chunks": completed_chunks,
                    "total_chunks": total_chunks,
                    "stage": stage,
                }),
            ),
            TurnEvent::ContextCompactionCompleted {
                before_tokens,
                after_tokens,
                summary_tokens,
            } => self.publish_event(
                Some(&turn_id),
                json!({
                    "type": "context_compaction_completed",
                    "before_tokens": before_tokens,
                    "after_tokens": after_tokens,
                    "summary_tokens": summary_tokens,
                }),
            ),
            TurnEvent::ContextCompactionFailed {
                before_tokens,
                message,
            } => self.publish_event(
                Some(&turn_id),
                json!({
                    "type": "context_compaction_failed",
                    "before_tokens": before_tokens,
                    "message": message,
                }),
            ),
        }
    }

    fn submit_ask_user_response(&mut self, frame: &Value) -> AskUserReply {
        let parsed_response = serde_json::from_value::<AskUserResponse>(json!({
            "status": frame["status"],
            "answer": frame.get("answer"),
        }));
        let request_id = frame["request_id"].as_str().map(str::to_owned);
        let turn_id_field = frame["turn_id"].as_str().map(str::to_owned);
        let Some(request_id) = request_id else {
            return AskUserReply {
                request_id: None,
                status: "rejected".into(),
                error: Some("missing or invalid response fields".into()),
                broadcast: false,
            };
        };
        let current_turn = self.turn.as_ref().map(|turn| turn.turn_id.clone());
        let reply = match (
            self.turn.as_mut(),
            frame["turn_id"].as_str(),
            frame["tool_call_id"].as_str(),
            parsed_response,
        ) {
            (Some(turn), Some(turn_id), Some(tool_call_id), Ok(response)) => {
                match turn.pending_question.as_ref() {
                    None => AskUserReply {
                        request_id: Some(request_id),
                        status: "not_pending".into(),
                        error: None,
                        broadcast: false,
                    },
                    Some(pending) if pending.request.request_id != request_id => AskUserReply {
                        request_id: Some(request_id),
                        status: "not_pending".into(),
                        error: None,
                        broadcast: false,
                    },
                    Some(pending)
                        if pending.request.session_id != self.info.session_id
                            || pending.request.turn_id != turn_id
                            || pending.request.tool_call_id != tool_call_id =>
                    {
                        AskUserReply {
                            request_id: Some(request_id),
                            status: "rejected".into(),
                            error: Some("request identity mismatch".into()),
                            broadcast: false,
                        }
                    }
                    Some(pending) => match validate_response(&pending.request.input, &response) {
                        Err(error) => AskUserReply {
                            request_id: Some(request_id),
                            status: "rejected".into(),
                            error: Some(error),
                            broadcast: false,
                        },
                        Ok(()) => {
                            let pending = turn.pending_question.take().expect("present");
                            if let Some(tx) = pending.response_tx {
                                let _ = tx.send(response);
                            }
                            AskUserReply {
                                request_id: Some(request_id),
                                status: "accepted".into(),
                                error: None,
                                broadcast: true,
                            }
                        }
                    },
                }
            }
            _ => AskUserReply {
                request_id: Some(request_id),
                status: "rejected".into(),
                error: Some("missing or invalid response fields".into()),
                broadcast: false,
            },
        };

        let ack_turn_id = current_turn.or(turn_id_field).unwrap_or_default();
        if reply.broadcast {
            self.publish_event(
                Some(&ack_turn_id),
                json!({
                    "type": "ask_user_acknowledged",
                    "request_id": reply.request_id,
                    "turn_id": ack_turn_id,
                    "status": reply.status,
                    "error": reply.error,
                }),
            );
        }
        reply
    }

    fn publish_event(&mut self, turn_id: Option<&str>, mut event: Value) {
        self.seq += 1;
        if let Some(object) = event.as_object_mut() {
            object.insert("seq".into(), json!(self.seq));
            if let Some(turn_id) = turn_id {
                object.insert("turn_id".into(), json!(turn_id));
            }
        }
        let text = event.to_string();
        self.subscribers
            .retain(|_, tx| tx.send(text.clone()).is_ok());
    }

    fn build_snapshot(&self) -> SessionRuntimeSnapshot {
        SessionRuntimeSnapshot {
            session_key: self.info.session_key.clone(),
            session_id: self.info.session_id.clone(),
            epoch: self.epoch.clone(),
            seq: self.seq,
            state: self.status.clone(),
            turn_id: self.turn.as_ref().map(|turn| turn.turn_id.clone()),
            turn_started_at: self.turn.as_ref().map(|turn| turn.started_at),
            history_version: self.history_version,
            active_turn: self.turn.as_ref().map(|turn| ActiveTurnSnapshot {
                turn_id: turn.turn_id.clone(),
                run_id: turn.run_id.clone(),
                text: turn.accumulated_text.clone(),
                thinking: turn.thinking.clone(),
                timeline: turn.timeline.clone(),
                pending_question: turn
                    .pending_question
                    .as_ref()
                    .map(|pending| pending.request.clone()),
                metrics: turn.metrics.clone(),
                presentations: turn.presentations.clone(),
                image_context_omitted_ids: turn.image_context_omitted_ids.clone(),
                debug_prompt: turn.debug_prompt.clone(),
            }),
        }
    }

    async fn handle_turn_finished(
        &mut self,
        turn_id: String,
        mut agent: Agent,
        result: Result<String, String>,
    ) {
        agent.set_turn_id(None);
        let Some(mut turn) = self.turn.take() else {
            self.agent = Some(agent);
            return;
        };
        if turn.turn_id != turn_id {
            self.turn = Some(turn);
            self.agent = Some(agent);
            return;
        }
        if let Some(mut pending) = turn.pending_question.take()
            && let Some(tx) = pending.response_tx.take()
        {
            let _ = tx.send(AskUserResponse {
                status: AskUserStatus::Cancelled,
                answer: None,
            });
        }

        if self.deleting_flag {
            self.agent = Some(agent);
            self.finish_delete().await;
            return;
        }

        let key = self.info.session_key.clone();
        let backend = self.state.session_backend.clone();
        let cancelled = turn.cancel_token.is_cancelled()
            || matches!(&result, Err(error) if error.contains("ToolLoopCancelled"));
        let timeline = if turn.timeline.is_empty() {
            None
        } else {
            Some(json!({"version": 1, "events": turn.timeline}))
        };
        let presentation = if turn.presentations.is_empty() {
            None
        } else {
            Some(crate::ws::merge_turn_presentations(&turn.presentations))
        };

        let mut persistence_failed: Option<String> = None;

        if cancelled {
            let truncated = if turn.accumulated_text.is_empty() {
                "[interrupted by user]".to_string()
            } else {
                format!("{}\n\n[interrupted by user]", turn.accumulated_text)
            };
            agent.record_interrupted_assistant(&truncated);
            let enriched = agent.current_turn_user_content();
            let compaction = agent.context_compaction();
            if let Some(backend) = &backend {
                let commit = AssistantTurnCommit {
                    turn_id: &turn.turn_id,
                    content: &truncated,
                    status: "interrupted",
                    placeholder_saved: turn.placeholder_saved,
                    metrics: turn.metrics.as_ref(),
                    presentation: presentation.as_ref(),
                    timeline: timeline.as_ref(),
                    enriched_user_content: enriched.as_deref(),
                    compaction,
                };
                match backend.commit_assistant_turn(&key, &commit) {
                    Ok(version) => self.history_version = version,
                    Err(error) => persistence_failed = Some(error.to_string()),
                }
            }
            if let Some(error) = persistence_failed {
                self.enter_persistence_error(&turn.turn_id, error, &mut agent, backend.as_ref());
                self.agent = Some(agent);
                return;
            }
            if let Some(backend) = &backend {
                let _ = backend.set_session_state(&key, "idle", None);
            }
            self.status = "idle".to_string();
            self.publish_event(Some(&turn.turn_id), json!({"type": "aborted"}));
            self.publish_event(None, json!({"type": "agent_end"}));
            self.agent = Some(agent);
            return;
        }

        match result {
            Ok(response) => {
                let final_response = if turn.accumulated_text.is_empty() {
                    response
                } else {
                    turn.accumulated_text.clone()
                };
                let enriched = agent.current_turn_user_content();
                let compaction = agent.context_compaction();
                if let Some(backend) = &backend {
                    let commit = AssistantTurnCommit {
                        turn_id: &turn.turn_id,
                        content: &final_response,
                        status: "complete",
                        placeholder_saved: turn.placeholder_saved,
                        metrics: turn.metrics.as_ref(),
                        presentation: presentation.as_ref(),
                        timeline: timeline.as_ref(),
                        enriched_user_content: enriched.as_deref(),
                        compaction,
                    };
                    match backend.commit_assistant_turn(&key, &commit) {
                        Ok(version) => self.history_version = version,
                        Err(error) => persistence_failed = Some(error.to_string()),
                    }
                }
                if let Some(error) = persistence_failed {
                    self.enter_persistence_error(
                        &turn.turn_id,
                        error,
                        &mut agent,
                        backend.as_ref(),
                    );
                    self.agent = Some(agent);
                    return;
                }
                if let Some(backend) = &backend {
                    let _ = backend.set_session_state(&key, "idle", None);
                }
                self.status = "idle".to_string();
                self.publish_event(Some(&turn.turn_id), json!({"type": "chunk_reset"}));
                self.publish_event(
                    Some(&turn.turn_id),
                    json!({
                        "type": "done",
                        "full_response": final_response,
                        "metrics": turn.metrics,
                        "run_id": turn.run_id,
                    }),
                );
                self.publish_event(None, json!({"type": "agent_end"}));
                self.maybe_spawn_title(&turn.user_content, &final_response, &key);
            }
            Err(error) => {
                if turn.placeholder_saved {
                    let interrupted = if turn.accumulated_text.is_empty() {
                        "[interrupted by error]".to_string()
                    } else {
                        format!("{}\n\n[interrupted by error]", turn.accumulated_text)
                    };
                    agent.record_interrupted_assistant(&interrupted);
                    let enriched = agent.current_turn_user_content();
                    let compaction = agent.context_compaction();
                    if let Some(backend) = &backend {
                        let commit = AssistantTurnCommit {
                            turn_id: &turn.turn_id,
                            content: &interrupted,
                            status: "interrupted",
                            placeholder_saved: true,
                            metrics: turn.metrics.as_ref(),
                            presentation: presentation.as_ref(),
                            timeline: timeline.as_ref(),
                            enriched_user_content: enriched.as_deref(),
                            compaction,
                        };
                        match backend.commit_assistant_turn(&key, &commit) {
                            Ok(version) => self.history_version = version,
                            Err(commit_error) => {
                                persistence_failed = Some(commit_error.to_string())
                            }
                        }
                    }
                } else if let Some(backend) = &backend {
                    if let Some(enriched) = agent.current_turn_user_content() {
                        let _ = backend.update_last_user(&key, &ChatMessage::user(&enriched));
                    }
                    if let Some(compaction) = agent.context_compaction() {
                        let _ = backend.save_compaction(&key, compaction);
                    }
                }

                if let Some(commit_error) = persistence_failed {
                    self.enter_persistence_error(
                        &turn.turn_id,
                        commit_error,
                        &mut agent,
                        backend.as_ref(),
                    );
                    self.agent = Some(agent);
                    return;
                }

                if let Some(backend) = &backend {
                    let _ = backend.set_session_state(&key, "error", Some(&turn.turn_id));
                }
                self.status = "error".to_string();
                let sanitized = clawseed_providers::sanitize_api_error(&error);
                let lower = sanitized.to_lowercase();
                let error_code = if lower.contains("api key")
                    || lower.contains("authentication")
                    || lower.contains("unauthorized")
                {
                    "AUTH_ERROR"
                } else if lower.contains("provider") || lower.contains("model") {
                    "PROVIDER_ERROR"
                } else {
                    "AGENT_ERROR"
                };
                self.publish_event(
                    Some(&turn.turn_id),
                    json!({
                        "type": "error",
                        "message": sanitized,
                        "code": error_code,
                    }),
                );
                self.publish_event(None, json!({"type": "agent_end"}));
            }
        }
        self.agent = Some(agent);
    }

    fn enter_persistence_error(
        &mut self,
        turn_id: &str,
        message: String,
        _agent: &mut Agent,
        backend: Option<&Arc<dyn crate::session_backend::SessionBackend>>,
    ) {
        if let Some(backend) = backend {
            let _ = backend.set_session_state(&self.info.session_key, "error", Some(turn_id));
        }
        self.status = "error".to_string();
        self.publish_event(
            Some(turn_id),
            json!({
                "type": "error",
                "code": "PERSISTENCE_FAILED",
                "message": message,
            }),
        );
    }

    fn maybe_spawn_title(&self, user_content: &str, final_response: &str, session_key: &str) {
        let Some(backend) = self.state.session_backend.clone() else {
            return;
        };
        let current_name = backend.get_session_name(session_key).ok().flatten();
        if current_name.as_deref() != Some("新会话") {
            return;
        }
        let provider = self.state.provider.clone();
        let model = self.state.model.clone();
        let user_msg = user_content.to_string();
        let assistant_resp = final_response.to_string();
        let key_owned = session_key.to_string();
        let cmd_tx = self.cmd_tx.clone();
        tokio::spawn(async move {
            let prompt = format!(
                "用户：{}\n助手：{}\n\n根据以上对话内容，生成一个简短的会话标题（20字以内）。\
                 只回复标题本身，不要加引号或其他内容。",
                user_msg, assistant_resp,
            );
            let title = match provider
                .chat_with_system(Some("你是一个会话标题生成器。"), &prompt, &model, Some(0.3))
                .await
            {
                Ok(title) if !title.trim().is_empty() => {
                    info!(title = %title.trim(), "Auto-generated session title");
                    title.trim().to_string()
                }
                Ok(raw) => {
                    warn!(raw = %raw, "LLM returned empty title, using fallback");
                    fallback_title(&user_msg)
                }
                Err(error) => {
                    warn!(%error, "LLM title generation failed, using fallback");
                    fallback_title(&user_msg)
                }
            };
            let _ = backend.set_session_name(&key_owned, &title);
            let _ = cmd_tx.send(SessionCommand::TitleGenerated { title });
        });
    }

    async fn finish_delete(&mut self) {
        let key = self.info.session_key.clone();
        let outcome = match &self.state.session_backend {
            Some(backend) => match backend.purge_session_data(&key) {
                Ok(()) => DeleteOutcome::Deleted,
                Err(error) => DeleteOutcome::Failed(error.to_string()),
            },
            None => DeleteOutcome::Deleted,
        };
        self.state.session_runtimes.remove(&key);
        if let Some(reply) = self.delete_waiter.take() {
            let _ = reply.send(outcome);
        }
        self.subscribers.clear();
        self.exiting = true;
    }
}

fn fallback_title(user_msg: &str) -> String {
    let end = user_msg
        .char_indices()
        .nth(15)
        .map_or(user_msg.len(), |(index, _)| index);
    user_msg[..end].to_string()
}
