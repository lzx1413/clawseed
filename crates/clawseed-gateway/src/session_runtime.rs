//! Per-session actor runtime: owns the Agent, serializes turns, and keeps
//! execution independent from any single WebSocket connection.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use clawseed_agent::agent::{Agent, SteerInbox, SteerMessage, TurnEvent};
use clawseed_api::provider::{ChatMessage, ImageAttachment, Provider, ResponseMetrics};
use clawseed_api::tool::ToolPresentation;
use clawseed_tools::ask_user::{AskUserRequest, AskUserResponse, AskUserStatus, validate_response};
use parking_lot::Mutex as SyncMutex;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::AppState;
use crate::approval::{
    ApprovalChoice, ApprovalOutcome, ApprovalRequest, PendingApprovalCall, approval_required,
};
use crate::remote_tool::{ConnectionId, RemoteToolHub};
use crate::session_backend::AssistantTurnCommit;

const PARTIAL_SAVE_INTERVAL: Duration = Duration::from_millis(500);
const MAX_ACCEPTED_REQUESTS: usize = 256;

/// How a prompt sent while a turn is running reaches the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendMode {
    /// Idle: start a turn. Running: treated as `steer`.
    Now,
    /// Append to the running turn at its next step.
    Steer,
    /// Run after the current turn ends.
    Queue,
    /// Cancel the running turn, then run this prompt next.
    Interrupt,
}

impl SendMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Now => "now",
            Self::Steer => "steer",
            Self::Queue => "queue",
            Self::Interrupt => "interrupt",
        }
    }
}

/// Acknowledgement returned to the sender of a `message` frame.
#[derive(Debug, Clone)]
pub struct MessageAck {
    pub request_id: String,
    pub item_id: Option<String>,
    pub status: String,
}

impl MessageAck {
    pub fn to_json(&self) -> Value {
        json!({
            "type": "message_ack",
            "request_id": self.request_id,
            "item_id": self.item_id,
            "status": self.status,
        })
    }
}

#[derive(Debug, Clone)]
struct PendingPrompt {
    id: String,
    request_id: String,
    frame: Value,
    display_content: String,
    message: ChatMessage,
    mode: SendMode,
    created_at: DateTime<Utc>,
    connection_id: Option<ConnectionId>,
}

impl PendingPrompt {
    fn slot_str(&self) -> &'static str {
        match self.mode {
            SendMode::Steer => "next-step",
            _ => "next-turn",
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "request_id": self.request_id,
            "content": self.display_content,
            "mode": self.mode.as_str(),
            "slot": self.slot_str(),
            "created_at": self.created_at.to_rfc3339(),
        })
    }
}

struct InboxState {
    next_step: VecDeque<PendingPrompt>,
    next_turn: VecDeque<PendingPrompt>,
    interrupt_prompt: Option<PendingPrompt>,
    next_seq: u64,
    max_depth: usize,
    accepted: HashMap<String, MessageAck>,
    accepted_order: VecDeque<String>,
}

impl InboxState {
    fn new(max_depth: usize) -> Self {
        Self {
            next_step: VecDeque::new(),
            next_turn: VecDeque::new(),
            interrupt_prompt: None,
            next_seq: 0,
            max_depth: max_depth.max(1),
            accepted: HashMap::new(),
            accepted_order: VecDeque::new(),
        }
    }

    fn len(&self) -> usize {
        self.next_step.len() + self.next_turn.len() + usize::from(self.interrupt_prompt.is_some())
    }

    fn next_id(&mut self) -> String {
        self.next_seq += 1;
        format!("q-{}", self.next_seq)
    }

    fn accepted(&self, request_id: &str) -> Option<MessageAck> {
        self.accepted.get(request_id).cloned()
    }

    fn record_accept(&mut self, ack: MessageAck) {
        if self.accepted.contains_key(&ack.request_id) {
            return;
        }
        self.accepted_order.push_back(ack.request_id.clone());
        self.accepted.insert(ack.request_id.clone(), ack);
        while self.accepted_order.len() > MAX_ACCEPTED_REQUESTS {
            if let Some(oldest) = self.accepted_order.pop_front() {
                self.accepted.remove(&oldest);
            }
        }
    }

    fn items_json(&self) -> Vec<Value> {
        let mut items = Vec::with_capacity(self.len());
        for item in &self.next_step {
            items.push(item.to_json());
        }
        if let Some(item) = &self.interrupt_prompt {
            items.push(item.to_json());
        }
        for item in &self.next_turn {
            items.push(item.to_json());
        }
        items
    }

    fn clear(&mut self) {
        self.next_step.clear();
        self.next_turn.clear();
        self.interrupt_prompt = None;
    }
}

fn push_steer_inbox(inbox: &SteerInbox, prompt: &PendingPrompt) {
    let mut queue = inbox.lock().unwrap_or_else(|error| error.into_inner());
    queue.push_back(SteerMessage {
        id: prompt.id.clone(),
        request_id: prompt.request_id.clone(),
        content: prompt.message.content.clone(),
        attachments: prompt.message.attachments.clone(),
        media: prompt.message.media.clone(),
    });
}

fn remove_from_steer_inbox(inbox: &SteerInbox, item_id: &str) -> bool {
    let mut queue = inbox.lock().unwrap_or_else(|error| error.into_inner());
    let before = queue.len();
    queue.retain(|message| message.id != item_id);
    queue.len() != before
}

/// Continuous window of recently published session events for reconnect replay.
struct EventRingBuffer {
    events: VecDeque<(u64, String)>,
    bytes: usize,
    max_events: usize,
    max_bytes: usize,
}

impl EventRingBuffer {
    fn new(max_events: usize, max_bytes: usize) -> Self {
        Self {
            events: VecDeque::new(),
            bytes: 0,
            max_events: max_events.max(1),
            max_bytes: max_bytes.max(1),
        }
    }

    fn push(&mut self, seq: u64, text: String) {
        self.bytes += text.len();
        self.events.push_back((seq, text));
        while (self.events.len() > self.max_events || self.bytes > self.max_bytes)
            && self.events.len() > 1
        {
            if let Some((_, oldest)) = self.events.pop_front() {
                self.bytes = self.bytes.saturating_sub(oldest.len());
            }
        }
    }

    fn covers_after(&self, last_seq: u64, current_seq: u64) -> bool {
        if last_seq > current_seq {
            return false;
        }
        if last_seq == current_seq {
            return true;
        }
        let Some((oldest, _)) = self.events.front() else {
            return false;
        };
        let Some((newest, _)) = self.events.back() else {
            return false;
        };
        *oldest <= last_seq.saturating_add(1) && *newest == current_seq
    }

    fn events_after(&self, last_seq: u64) -> Vec<String> {
        self.events
            .iter()
            .filter(|(seq, _)| *seq > last_seq)
            .map(|(_, text)| text.clone())
            .collect()
    }
}

fn split_utf8_chunks(text: &str, max_bytes: usize) -> Vec<String> {
    let max_bytes = max_bytes.max(1);
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut current = 0;
    for (index, character) in text.char_indices() {
        let length = character.len_utf8();
        if current + length > max_bytes && index > start {
            chunks.push(text[start..index].to_string());
            start = index;
            current = 0;
        }
        current += length;
    }
    if start < text.len() {
        chunks.push(text[start..].to_string());
    } else if chunks.is_empty() {
        chunks.push(String::new());
    }
    chunks
}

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
    pub autonomy: clawseed_config::schema::AutonomyConfig,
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
    pub approval_auto_approve: bool,
    pub active_turn: Option<ActiveTurnSnapshot>,
    pub inbox: Vec<Value>,
}

impl SessionRuntimeSnapshot {
    /// Shared projection used by WS `session_snapshot` and REST `/state`.
    pub fn to_view_json(&self, include_type: bool) -> Value {
        let mut value = json!({
            "session_id": self.session_id,
            "epoch": self.epoch,
            "seq": self.seq,
            "state": self.state,
            "turn_id": self.turn_id,
            "run_id": self.active_turn.as_ref().and_then(|turn| turn.run_id.clone()),
            "turn_started_at": self.turn_started_at.map(|time| time.to_rfc3339()),
            "history_version": self.history_version,
            "approval_auto_approve": self.approval_auto_approve,
            "active_turn": self.active_turn.as_ref().map(|turn| turn.to_json()),
            "inbox": self.inbox,
        });
        if include_type {
            value["type"] = json!("session_snapshot");
        }
        value
    }
}

/// Requested resume cursor carried by connect query params or `sync` frames.
#[derive(Debug, Clone)]
pub struct ResumeRequest {
    pub last_seq: u64,
    pub epoch: Option<String>,
}

#[derive(Clone)]
pub struct ActiveTurnSnapshot {
    pub turn_id: String,
    pub run_id: Option<String>,
    pub text: String,
    pub thinking: String,
    pub timeline: Vec<Value>,
    pub pending_question: Option<AskUserRequest>,
    pub pending_approval: Option<ApprovalRequest>,
    pub metrics: Option<ResponseMetrics>,
    pub presentations: Vec<ToolPresentation>,
    pub image_context_omitted_ids: Vec<String>,
    pub debug_prompt: Option<Value>,
}

impl ActiveTurnSnapshot {
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "text": self.text,
            "thinking": self.thinking,
            "timeline": self.timeline,
            "pending_question": self.pending_question,
            "pending_approval": self.pending_approval,
            "metrics": self.metrics,
            "ui_notices": {
                "image_context_omitted_ids": self.image_context_omitted_ids,
                "debug_prompt": self.debug_prompt,
            },
        });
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

#[derive(Debug, Clone)]
pub struct ApprovalReply {
    pub request_id: Option<String>,
    pub status: String,
    pub error: Option<String>,
}

pub enum SessionCommand {
    Subscribe {
        connection_id: ConnectionId,
        event_tx: mpsc::Sender<String>,
        control_tx: mpsc::Sender<String>,
        resume: Option<ResumeRequest>,
        reply: oneshot::Sender<bool>,
    },
    Unsubscribe {
        connection_id: ConnectionId,
    },
    Sync {
        connection_id: ConnectionId,
        resume: ResumeRequest,
    },
    Shutdown,
    SendMessage {
        connection_id: ConnectionId,
        frame: Value,
        reply: oneshot::Sender<Result<MessageAck, CommandError>>,
    },
    QueueUpdate {
        frame: Value,
        reply: oneshot::Sender<Result<(), CommandError>>,
    },
    Regenerate {
        connection_id: ConnectionId,
        frame: Value,
        reply: oneshot::Sender<Result<(), CommandError>>,
    },
    Abort {
        /// When set, only this turn may be cancelled; a late/duplicate abort
        /// must not stop a queued prompt that already became the next turn.
        turn_id: Option<String>,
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
    ApprovalRequested {
        request: PendingApprovalCall,
        response_tx: Option<oneshot::Sender<ApprovalOutcome>>,
    },
    ApprovalResponse {
        frame: Value,
        reply: oneshot::Sender<ApprovalReply>,
    },
    ApprovalTimedOut {
        request_id: String,
    },
    SetApprovalAutoApprove {
        enabled: bool,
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

    /// Subscribe a connection and atomically reconcile its cursor with the
    /// runtime state (resume missing events or send a snapshot). Returns false
    /// when the runtime is closing/deleting.
    pub async fn subscribe(
        &self,
        connection_id: ConnectionId,
        event_tx: mpsc::Sender<String>,
        control_tx: mpsc::Sender<String>,
        resume: Option<ResumeRequest>,
    ) -> bool {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::Subscribe {
            connection_id,
            event_tx,
            control_tx,
            resume,
            reply: reply_tx,
        }) {
            return false;
        }
        reply_rx.await.unwrap_or(false)
    }

    pub fn unsubscribe(&self, connection_id: ConnectionId) {
        let _ = self.send(SessionCommand::Unsubscribe { connection_id });
    }

    /// Explicit in-place resync on a healthy (non-overflowed) connection.
    pub fn sync(&self, connection_id: ConnectionId, resume: ResumeRequest) {
        let _ = self.send(SessionCommand::Sync {
            connection_id,
            resume,
        });
    }

    /// Stop the actor and remove it from the registry (used for idle eviction/tests).
    pub fn shutdown(&self) {
        let _ = self.send(SessionCommand::Shutdown);
    }

    pub async fn send_message(
        &self,
        connection_id: ConnectionId,
        frame: Value,
    ) -> Result<MessageAck, CommandError> {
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

    pub async fn queue_update(&self, frame: Value) -> Result<(), CommandError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::QueueUpdate {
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

    pub async fn abort(&self, turn_id: Option<String>) -> AbortOutcome {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::Abort {
            turn_id,
            reply: reply_tx,
        }) {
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

    pub async fn approval_requested(
        &self,
        request: PendingApprovalCall,
        response_tx: Option<oneshot::Sender<ApprovalOutcome>>,
    ) -> bool {
        self.send(SessionCommand::ApprovalRequested {
            request,
            response_tx,
        })
    }

    pub async fn approval_response(&self, frame: &Value) -> ApprovalReply {
        let (reply_tx, reply_rx) = oneshot::channel();
        if !self.send(SessionCommand::ApprovalResponse {
            frame: frame.clone(),
            reply: reply_tx,
        }) {
            return ApprovalReply {
                request_id: frame["request_id"].as_str().map(str::to_owned),
                status: "not_pending".into(),
                error: Some("session runtime is closed".into()),
            };
        }
        reply_rx.await.unwrap_or(ApprovalReply {
            request_id: frame["request_id"].as_str().map(str::to_owned),
            status: "not_pending".into(),
            error: Some("session runtime stopped".into()),
        })
    }

    pub async fn approval_timed_out(&self, request_id: String) {
        let _ = self.send(SessionCommand::ApprovalTimedOut { request_id });
    }

    pub fn set_approval_auto_approve(&self, enabled: bool) {
        let _ = self.send(SessionCommand::SetApprovalAutoApprove { enabled });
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

struct PendingApproval {
    request: ApprovalRequest,
    response_tx: Option<oneshot::Sender<ApprovalOutcome>>,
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
    pending_approval: Option<PendingApproval>,
    image_context_omitted_ids: Vec<String>,
    debug_prompt: Option<Value>,
    placeholder_saved: bool,
    last_partial_save: Instant,
    supports_image_input: bool,
    steer_inbox: SteerInbox,
}

struct SubscriberHandle {
    event_tx: mpsc::Sender<String>,
    control_tx: mpsc::Sender<String>,
    overflowed: bool,
    last_queued_seq: u64,
}

enum SyncPlan {
    Resume {
        from_seq: u64,
        to_seq: u64,
        events: Vec<String>,
    },
    Snapshot {
        seq: u64,
        frames: Vec<String>,
    },
}

impl SyncPlan {
    fn end_seq(&self) -> u64 {
        match self {
            Self::Resume { to_seq, .. } => *to_seq,
            Self::Snapshot { seq, .. } => *seq,
        }
    }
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
    approval_auto_approve: bool,
    recent_events: EventRingBuffer,
    inbox: InboxState,
    subscribers: HashMap<ConnectionId, SubscriberHandle>,
    subscriber_capacity: usize,
    snapshot_chunk_bytes: usize,
    delete_waiter: Option<oneshot::Sender<DeleteOutcome>>,
    tools_epoch_seen: u64,
    deleting_flag: bool,
    exiting: bool,
    title_requested: bool,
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
        let (
            ring_max_events,
            ring_max_bytes,
            subscriber_capacity,
            snapshot_chunk_bytes,
            inbox_max_depth,
        ) = {
            let config = state.config.lock();
            let gateway = &config.gateway;
            (
                gateway.event_ring_max_events,
                gateway.event_ring_max_bytes,
                gateway.subscriber_queue_capacity.max(1),
                gateway.snapshot_chunk_bytes.max(1),
                gateway.inbox_max_depth.max(1),
            )
        };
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
            approval_auto_approve: false,
            recent_events: EventRingBuffer::new(ring_max_events, ring_max_bytes),
            inbox: InboxState::new(inbox_max_depth),
            subscribers: HashMap::new(),
            subscriber_capacity,
            snapshot_chunk_bytes,
            delete_waiter: None,
            tools_epoch_seen,
            deleting_flag: false,
            exiting: false,
            title_requested: false,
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
                event_tx,
                control_tx,
                resume,
                reply,
            } => {
                if self.deleting_flag {
                    let _ = event_tx.try_send(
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
                let plan = self.build_sync_plan(resume.as_ref());
                self.subscribers.insert(
                    connection_id,
                    SubscriberHandle {
                        event_tx,
                        control_tx,
                        overflowed: false,
                        last_queued_seq: 0,
                    },
                );
                self.deliver_plan(connection_id, plan);
                let _ = reply.send(true);
            }
            SessionCommand::Unsubscribe { connection_id } => {
                self.subscribers.remove(&connection_id);
            }
            SessionCommand::Sync {
                connection_id,
                resume,
            } => {
                let lagging = match self.subscribers.get(&connection_id) {
                    Some(subscriber) if !subscriber.overflowed => {
                        subscriber.last_queued_seq != resume.last_seq
                    }
                    _ => return,
                };
                let plan = if lagging {
                    self.build_snapshot_plan()
                } else {
                    self.build_sync_plan(Some(&resume))
                };
                self.deliver_plan(connection_id, plan);
            }
            SessionCommand::Shutdown => {
                self.cancel_active_turn();
                self.inbox.clear();
                self.subscribers.clear();
                self.state.session_runtimes.remove(&self.info.session_key);
                self.exiting = true;
            }
            SessionCommand::SendMessage {
                connection_id,
                frame,
                reply,
            } => {
                let result = self.start_message(connection_id, frame).await;
                let _ = reply.send(result);
            }
            SessionCommand::QueueUpdate { frame, reply } => {
                let result = self.apply_queue_update(&frame);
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
            SessionCommand::Abort { turn_id, reply } => {
                let matches_turn = match (&turn_id, &self.turn) {
                    (Some(wanted), Some(turn)) => turn.turn_id == *wanted,
                    (None, _) => true,
                    (Some(_), None) => false,
                };
                let outcome = if self.deleting_flag {
                    AbortOutcome::NoActiveResponse
                } else if self.status == "running" && self.turn.is_some() && matches_turn {
                    self.cancel_active_turn();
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
            SessionCommand::ApprovalRequested {
                request,
                response_tx,
            } => {
                self.handle_approval_requested(request, response_tx);
            }
            SessionCommand::ApprovalResponse { frame, reply } => {
                let result = self.submit_approval_response(&frame);
                let _ = reply.send(result);
            }
            SessionCommand::ApprovalTimedOut { request_id } => {
                self.handle_approval_timeout(&request_id);
            }
            SessionCommand::SetApprovalAutoApprove { enabled } => {
                self.approval_auto_approve = enabled;
                self.publish_event(
                    None,
                    json!({
                        "type": "approval_policy",
                        "auto_approve": enabled,
                    }),
                );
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
                self.inbox.clear();
                if self.turn.is_some() {
                    self.cancel_active_turn();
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

    fn cancel_active_turn(&mut self) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        turn.cancel_token.cancel();
        if let Some(mut pending) = turn.pending_question.take()
            && let Some(tx) = pending.response_tx.take()
        {
            let _ = tx.send(AskUserResponse {
                status: AskUserStatus::Cancelled,
                answer: None,
            });
        }
        let turn_id = turn.turn_id.clone();
        self.cancel_pending_approval(&turn_id, "cancelled");
    }

    fn publish_queue_updated(&mut self) {
        let inbox = self.inbox.items_json();
        self.publish_event(None, json!({ "type": "queue_updated", "inbox": inbox }));
    }

    async fn start_message(
        &mut self,
        connection_id: ConnectionId,
        frame: Value,
    ) -> Result<MessageAck, CommandError> {
        let request_id = frame["request_id"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mode = match frame.get("mode").and_then(Value::as_str) {
            None => None,
            Some("now") => Some(SendMode::Now),
            Some("steer") => Some(SendMode::Steer),
            Some("queue") => Some(SendMode::Queue),
            Some("interrupt") => Some(SendMode::Interrupt),
            Some(other) => {
                return Err(CommandError::new(
                    "INVALID_MODE",
                    format!("Unsupported send mode: {other}"),
                ));
            }
        };
        if let Some(existing) = self.inbox.accepted(&request_id) {
            return Ok(existing);
        }
        let running = self.status == "running" || self.turn.is_some();
        if !running {
            let ack = self.start_now(connection_id, frame, request_id).await?;
            self.inbox.record_accept(ack.clone());
            return Ok(ack);
        }
        // Legacy clients (no `mode`) keep the old busy error while running.
        if mode.is_none() {
            self.check_can_start()?;
        }
        if self.deleting_flag || self.status == "deleting" {
            return Err(CommandError::new(
                "SESSION_DELETING",
                "Session is being deleted",
            ));
        }
        let requested = mode.unwrap_or(SendMode::Now);
        let effective = match requested {
            SendMode::Now => SendMode::Steer,
            other => other,
        };
        if self.inbox.len() >= self.inbox.max_depth {
            return Err(CommandError::new(
                "QUEUE_FULL",
                format!(
                    "Session inbox is full ({} waiting prompts)",
                    self.inbox.max_depth
                ),
            ));
        }
        let supports_images = self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.supports_image_input);
        let message = crate::ws::resolve_image_message_with(
            &self.state,
            &self.info.session_key,
            &frame,
            supports_images,
        )
        .map_err(|error| CommandError::new("INVALID_IMAGE_MESSAGE", error.to_string()))?;
        if message.content.is_empty() && message.attachments.is_empty() && message.media.is_empty()
        {
            return Err(CommandError::new(
                "EMPTY_CONTENT",
                "Message content cannot be empty",
            ));
        }
        let display_content = if message.content.trim().is_empty() {
            "[media]".to_string()
        } else {
            message.content.clone()
        };
        let item_id = self.inbox.next_id();
        let prompt = PendingPrompt {
            id: item_id.clone(),
            request_id: request_id.clone(),
            frame,
            display_content,
            message,
            mode: effective,
            created_at: Utc::now(),
            connection_id: Some(connection_id),
        };
        let status = match effective {
            SendMode::Steer => {
                let Some(turn) = self.turn.as_ref() else {
                    return Err(CommandError::new(
                        "SESSION_NOT_READY",
                        "Session turn is unavailable",
                    ));
                };
                push_steer_inbox(&turn.steer_inbox, &prompt);
                self.inbox.next_step.push_back(prompt);
                "steered"
            }
            SendMode::Queue => {
                self.inbox.next_turn.push_back(prompt);
                "queued"
            }
            SendMode::Interrupt => {
                if let Some(previous) = self.inbox.interrupt_prompt.replace(prompt) {
                    self.inbox.next_turn.push_front(previous);
                }
                self.cancel_active_turn();
                "stopping"
            }
            SendMode::Now => unreachable!("running Now is mapped to Steer"),
        };
        self.publish_queue_updated();
        let ack = MessageAck {
            request_id,
            item_id: Some(item_id),
            status: status.to_string(),
        };
        self.inbox.record_accept(ack.clone());
        Ok(ack)
    }

    async fn start_now(
        &mut self,
        connection_id: ConnectionId,
        frame: Value,
        request_id: String,
    ) -> Result<MessageAck, CommandError> {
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
        )?;
        Ok(MessageAck {
            request_id,
            item_id: None,
            status: "started".to_string(),
        })
    }

    fn launch_prepared_prompt(&mut self, prompt: &PendingPrompt) -> Result<(), CommandError> {
        self.check_can_start()?;
        let connection_id = prompt.connection_id.unwrap_or(0);
        let agent = self.agent.as_mut().expect("checked above");
        crate::ws::apply_model_selection(&self.state, agent, &prompt.frame)
            .map_err(|error| CommandError::new("INVALID_MODEL_ROUTE", error.to_string()))?;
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
                .append(&self.info.session_key, &prompt.message)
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

        let debug = prompt.frame["debug"].as_bool().unwrap_or(false);
        let run_id = prompt.frame["run_id"].as_str().map(str::to_owned);
        self.launch_turn(
            connection_id,
            prompt.message.content.clone(),
            prompt.message.attachments.clone(),
            prompt.message.media.clone(),
            debug,
            run_id,
        )
    }

    async fn dispatch_next_prompt(&mut self) {
        if self.deleting_flag || self.exiting || self.status == "running" || self.turn.is_some() {
            return;
        }
        let next = self
            .inbox
            .interrupt_prompt
            .take()
            .or_else(|| self.inbox.next_turn.pop_front());
        let Some(prompt) = next else {
            return;
        };
        self.publish_queue_updated();
        let request_id = prompt.request_id.clone();
        let item_id = prompt.id.clone();
        let display = prompt.display_content.clone();
        match self.launch_prepared_prompt(&prompt) {
            Ok(()) => {
                self.publish_event(
                    None,
                    json!({
                        "type": "user_message_injected",
                        "request_id": request_id,
                        "item_id": item_id,
                        "content": display,
                    }),
                );
            }
            Err(error) => {
                self.inbox.next_turn.push_front(prompt);
                self.publish_queue_updated();
                self.publish_event(
                    None,
                    json!({
                        "type": "error",
                        "code": error.code,
                        "message": error.message,
                    }),
                );
            }
        }
    }

    fn apply_queue_update(&mut self, frame: &Value) -> Result<(), CommandError> {
        let item_id = frame["item_id"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| CommandError::new("INVALID_REQUEST", "item_id is required"))?;
        let action = frame["action"]["kind"]
            .as_str()
            .ok_or_else(|| CommandError::new("INVALID_REQUEST", "action.kind is required"))?;
        match action {
            "remove" => {
                if let Some(index) = self.inbox.next_step.iter().position(|p| p.id == item_id) {
                    // If the running turn already claimed the prompt from the
                    // steering channel, it is too late to withdraw it.
                    if let Some(turn) = &self.turn
                        && !remove_from_steer_inbox(&turn.steer_inbox, item_id)
                    {
                        return Err(CommandError::new(
                            "QUEUE_ITEM_CLAIMED",
                            "Prompt was already picked up by the running turn",
                        ));
                    }
                    self.inbox.next_step.remove(index);
                    self.publish_queue_updated();
                    return Ok(());
                }
                if let Some(index) = self.inbox.next_turn.iter().position(|p| p.id == item_id) {
                    self.inbox.next_turn.remove(index);
                    self.publish_queue_updated();
                    return Ok(());
                }
                if self
                    .inbox
                    .interrupt_prompt
                    .as_ref()
                    .is_some_and(|p| p.id == item_id)
                {
                    self.inbox.interrupt_prompt = None;
                    self.publish_queue_updated();
                    return Ok(());
                }
                Err(CommandError::new(
                    "QUEUE_ITEM_NOT_FOUND",
                    "Prompt is no longer waiting in the inbox",
                ))
            }
            "steer" => {
                if self.inbox.next_step.iter().any(|p| p.id == item_id) {
                    return Ok(());
                }
                let Some(index) = self.inbox.next_turn.iter().position(|p| p.id == item_id) else {
                    return Err(CommandError::new(
                        "QUEUE_ITEM_NOT_FOUND",
                        "Prompt is no longer waiting in the inbox",
                    ));
                };
                let Some(steer_inbox) = self.turn.as_ref().map(|turn| turn.steer_inbox.clone())
                else {
                    return Err(CommandError::new(
                        "QUEUE_ITEM_CLAIMED",
                        "No running turn can take this steer",
                    ));
                };
                let Some(mut prompt) = self.inbox.next_turn.remove(index) else {
                    return Ok(());
                };
                prompt.mode = SendMode::Steer;
                push_steer_inbox(&steer_inbox, &prompt);
                self.inbox.next_step.push_back(prompt);
                self.publish_queue_updated();
                Ok(())
            }
            other => Err(CommandError::new(
                "QUEUE_ACTION_UNSUPPORTED",
                format!("Unsupported queue action: {other}"),
            )),
        }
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
        let supports_image_input = agent.supports_image_input();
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
        let steer_inbox: SteerInbox = Arc::new(StdMutex::new(VecDeque::new()));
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
            pending_approval: None,
            image_context_omitted_ids: omitted_ids.clone(),
            debug_prompt: None,
            placeholder_saved: false,
            last_partial_save: Instant::now(),
            supports_image_input,
            steer_inbox: steer_inbox.clone(),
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
                .turn_streamed_with_media_and_steer_outcome(
                    &content,
                    attachments,
                    media,
                    event_tx,
                    Some(cancel_token),
                    debug,
                    steer_inbox,
                )
                .await
                .map(|outcome| outcome.text);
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
            TurnEvent::ChunkReset => {
                let reset_placeholder = if let Some(turn) = &mut self.turn {
                    turn.accumulated_text.clear();
                    turn.last_partial_save = Instant::now();
                    turn.placeholder_saved
                } else {
                    false
                };
                if reset_placeholder
                    && let Some(backend) = self.state.session_backend.clone()
                    && let Err(error) =
                        backend.update_streaming_placeholder(&self.info.session_key, &turn_id, "")
                {
                    warn!(%error, "failed to clear streaming placeholder");
                }
                self.publish_event(Some(&turn_id), json!({"type": "chunk_reset"}));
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
            TurnEvent::ToolProgress { .. } => {
                // Live cumulative tool output is currently surfaced by the ACP
                // adapter; gateway clients receive the final ToolResult.
            }
            TurnEvent::ToolResult {
                id,
                name,
                output,
                success,
                presentation,
                media,
            } => {
                let media_value = (!media.is_empty()).then(|| json!(media));
                if let Some(turn) = &mut self.turn {
                    let mut timeline_entry = json!({
                        "kind": "tool_result",
                        "id": id,
                        "name": name,
                        "output": output,
                        "success": success,
                    });
                    if let Some(media) = &media_value {
                        timeline_entry["media"] = media.clone();
                    }
                    turn.timeline.push(timeline_entry);
                    if let Some(presentation) = &presentation {
                        turn.presentations.push(presentation.clone());
                    }
                }
                let mut event = json!({
                    "type": "tool_result",
                    "id": id,
                    "name": name,
                    "output": output,
                    "success": success,
                    "presentation": presentation,
                });
                if let Some(media) = media_value {
                    event["media"] = media;
                }
                self.publish_event(Some(&turn_id), event);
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
            TurnEvent::UserMessagePrepared { content } => {
                if let Some(backend) = &self.state.session_backend {
                    let _ = backend.update_last_user_content(&self.info.session_key, &content);
                }
            }
            TurnEvent::SteerInjected { id, message } => {
                let mut removed = None;
                if let Some(index) = self.inbox.next_step.iter().position(|p| p.id == id) {
                    removed = self.inbox.next_step.remove(index);
                }
                if let Some(backend) = &self.state.session_backend {
                    let _ = backend.append(&self.info.session_key, &message);
                    self.history_version = backend.history_version(&self.info.session_key);
                }
                if removed.is_some() {
                    self.publish_queue_updated();
                }
                if let Some(prompt) = removed {
                    self.publish_event(
                        Some(&turn_id),
                        json!({
                            "type": "user_message_injected",
                            "request_id": prompt.request_id,
                            "item_id": prompt.id,
                            "content": prompt.display_content,
                        }),
                    );
                }
            }
        }
    }

    fn handle_approval_requested(
        &mut self,
        call: PendingApprovalCall,
        response_tx: Option<oneshot::Sender<ApprovalOutcome>>,
    ) {
        if self.deleting_flag {
            if let Some(tx) = response_tx {
                let _ = tx.send(ApprovalOutcome::Cancelled);
            }
            return;
        }
        if !approval_required(
            &self.info.autonomy,
            &call.tool_name,
            &call.arguments,
            self.approval_auto_approve,
        ) {
            if let Some(tx) = response_tx {
                let _ = tx.send(ApprovalOutcome::AllowOnce);
            }
            return;
        }
        let Some(turn) = self.turn.as_mut() else {
            if let Some(tx) = response_tx {
                let _ = tx.send(ApprovalOutcome::Reject("no active turn".into()));
            }
            return;
        };
        if turn.pending_approval.is_some() {
            if let Some(tx) = response_tx {
                let _ = tx.send(ApprovalOutcome::Reject(
                    "another approval is pending".into(),
                ));
            }
            return;
        }
        let request = ApprovalRequest {
            request_id: call.request_id,
            session_id: self.info.session_id.clone(),
            turn_id: turn.turn_id.clone(),
            tool_call_id: call.tool_call_id,
            tool_name: call.tool_name,
            arguments: call.arguments,
            reason: None,
        };
        let turn_id = turn.turn_id.clone();
        turn.pending_approval = Some(PendingApproval {
            request: request.clone(),
            response_tx,
        });
        let mut event = serde_json::to_value(&request).unwrap_or_default();
        if let Some(object) = event.as_object_mut() {
            object.insert("type".into(), json!("approval_request"));
        }
        self.publish_event(Some(&turn_id), event);
    }

    fn submit_approval_response(&mut self, frame: &Value) -> ApprovalReply {
        let request_id = frame["request_id"].as_str().map(str::to_owned);
        let Some(request_id) = request_id else {
            return ApprovalReply {
                request_id: None,
                status: "rejected".into(),
                error: Some("missing request_id".into()),
            };
        };
        let choice = match serde_json::from_value::<ApprovalChoice>(frame["decision"].clone()) {
            Ok(choice) => choice,
            Err(_) => {
                return ApprovalReply {
                    request_id: Some(request_id),
                    status: "rejected".into(),
                    error: Some("invalid approval decision".into()),
                };
            }
        };
        let turn_id_field = frame["turn_id"].as_str().map(str::to_owned);
        let tool_call_id_field = frame["tool_call_id"].as_str().map(str::to_owned);
        let current_turn_id = self.turn.as_ref().map(|turn| turn.turn_id.clone());

        let mut accepted: Option<(
            ApprovalRequest,
            Option<oneshot::Sender<ApprovalOutcome>>,
            ApprovalOutcome,
        )> = None;
        let status: String;
        let mut error = None;
        if let Some(turn) = self.turn.as_mut() {
            match turn.pending_approval.as_ref() {
                Some(pending) if pending.request.request_id != request_id => {
                    status = "not_pending".into();
                }
                Some(pending)
                    if turn_id_field
                        .as_deref()
                        .is_some_and(|turn_id| turn_id != turn.turn_id)
                        || tool_call_id_field
                            .as_deref()
                            .is_some_and(|id| id != pending.request.tool_call_id) =>
                {
                    status = "rejected".into();
                    error = Some("request identity mismatch".into());
                }
                Some(_) => {
                    let pending = turn.pending_approval.take().expect("checked above");
                    let outcome = match choice {
                        ApprovalChoice::AllowOnce => ApprovalOutcome::AllowOnce,
                        ApprovalChoice::AllowSession => ApprovalOutcome::AllowSession,
                        ApprovalChoice::Reject => {
                            ApprovalOutcome::Reject("rejected by user".into())
                        }
                    };
                    accepted = Some((pending.request, pending.response_tx, outcome));
                    status = "accepted".into();
                }
                None => {
                    status = "not_pending".into();
                }
            }
        } else {
            status = "not_pending".into();
        }

        if let Some((request, response_tx, outcome)) = accepted {
            let allow_session = matches!(&outcome, ApprovalOutcome::AllowSession);
            if allow_session {
                self.approval_auto_approve = true;
            }
            let decision = choice.as_str();
            let ack_turn_id = current_turn_id.unwrap_or_else(|| request.turn_id.clone());
            // Publish before waking the gate so subscribers observe the decision
            // before any tool invocation it unblocks.
            self.publish_event(
                Some(&ack_turn_id),
                json!({
                    "type": "approval_decided",
                    "request_id": request.request_id,
                    "turn_id": ack_turn_id,
                    "tool_call_id": request.tool_call_id,
                    "decision": decision,
                }),
            );
            if allow_session {
                self.publish_event(
                    None,
                    json!({
                        "type": "approval_policy",
                        "auto_approve": true,
                    }),
                );
            }
            if let Some(tx) = response_tx {
                let _ = tx.send(outcome);
            }
        }

        ApprovalReply {
            request_id: Some(request_id),
            status,
            error,
        }
    }

    fn handle_approval_timeout(&mut self, request_id: &str) {
        let matched = self
            .turn
            .as_mut()
            .and_then(|turn| match turn.pending_approval.as_ref() {
                Some(pending) if pending.request.request_id == request_id => {
                    let pending = turn.pending_approval.take().expect("checked above");
                    Some((turn.turn_id.clone(), pending))
                }
                _ => None,
            });
        let Some((turn_id, mut pending)) = matched else {
            return;
        };
        if let Some(tx) = pending.response_tx.take() {
            let _ = tx.send(ApprovalOutcome::Expired);
        }
        self.publish_event(
            Some(&turn_id),
            json!({
                "type": "approval_decided",
                "request_id": request_id,
                "turn_id": turn_id,
                "tool_call_id": pending.request.tool_call_id,
                "decision": "expired",
            }),
        );
    }

    fn cancel_pending_approval(&mut self, turn_id: &str, decision: &str) {
        let pending = self
            .turn
            .as_mut()
            .and_then(|turn| turn.pending_approval.take());
        let Some(mut pending) = pending else {
            return;
        };
        if let Some(tx) = pending.response_tx.take() {
            let _ = tx.send(ApprovalOutcome::Cancelled);
        }
        self.publish_event(
            Some(turn_id),
            json!({
                "type": "approval_decided",
                "request_id": pending.request.request_id,
                "turn_id": turn_id,
                "tool_call_id": pending.request.tool_call_id,
                "decision": decision,
            }),
        );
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
        let seq = self.seq;
        self.recent_events.push(seq, text.clone());
        let connection_ids: Vec<ConnectionId> = self.subscribers.keys().copied().collect();
        for connection_id in connection_ids {
            let mut overflow = false;
            let mut closed = false;
            if let Some(subscriber) = self.subscribers.get_mut(&connection_id) {
                if subscriber.overflowed {
                    continue;
                }
                match subscriber.event_tx.try_send(text.clone()) {
                    Ok(()) => subscriber.last_queued_seq = seq,
                    Err(mpsc::error::TrySendError::Full(_)) => overflow = true,
                    Err(mpsc::error::TrySendError::Closed(_)) => closed = true,
                }
            }
            if closed {
                self.subscribers.remove(&connection_id);
            } else if overflow {
                self.mark_overflow(connection_id, "buffer_overflow");
            }
        }
    }

    fn build_sync_plan(&self, resume: Option<&ResumeRequest>) -> SyncPlan {
        if let Some(request) = resume
            && request.epoch.as_deref() == Some(self.epoch.as_str())
            && request.last_seq <= self.seq
            && self.recent_events.covers_after(request.last_seq, self.seq)
        {
            let events = self.recent_events.events_after(request.last_seq);
            if events.len() < self.subscriber_capacity {
                return SyncPlan::Resume {
                    from_seq: request.last_seq,
                    to_seq: self.seq,
                    events,
                };
            }
        }
        self.build_snapshot_plan()
    }

    fn build_snapshot_plan(&self) -> SyncPlan {
        let snapshot = self.build_snapshot();
        let text = snapshot.to_view_json(true).to_string();
        let frames = if text.len() <= self.snapshot_chunk_bytes {
            vec![text]
        } else {
            let chunks = split_utf8_chunks(&text, self.snapshot_chunk_bytes);
            let chunk_count = chunks.len();
            let snapshot_id = uuid::Uuid::new_v4().to_string();
            chunks
                .into_iter()
                .enumerate()
                .map(|(chunk_index, chunk)| {
                    json!({
                        "type": "session_snapshot_chunk",
                        "session_id": snapshot.session_id,
                        "epoch": snapshot.epoch,
                        "seq": snapshot.seq,
                        "snapshot_id": snapshot_id,
                        "chunk_index": chunk_index,
                        "chunk_count": chunk_count,
                        "chunk": chunk,
                    })
                    .to_string()
                })
                .collect()
        };
        SyncPlan::Snapshot {
            seq: snapshot.seq,
            frames,
        }
    }

    fn deliver_plan(&mut self, connection_id: ConnectionId, plan: SyncPlan) {
        let Some(subscriber) = self.subscribers.get(&connection_id) else {
            return;
        };
        if subscriber.overflowed {
            return;
        }
        let end_seq = plan.end_seq();
        let frames: Vec<String> = match plan {
            SyncPlan::Resume {
                from_seq,
                to_seq,
                events,
            } => {
                let resumed = json!({
                    "type": "session_resumed",
                    "session_id": self.info.session_id,
                    "epoch": self.epoch,
                    "from_seq": from_seq,
                    "to_seq": to_seq,
                })
                .to_string();
                let mut frames = Vec::with_capacity(events.len() + 1);
                frames.push(resumed);
                frames.extend(events);
                frames
            }
            SyncPlan::Snapshot { frames, .. } => frames,
        };
        let event_tx = subscriber.event_tx.clone();
        let mut failed = false;
        for frame in frames {
            if event_tx.try_send(frame).is_err() {
                failed = true;
                break;
            }
        }
        if failed {
            self.mark_overflow(connection_id, "buffer_overflow");
        } else if let Some(subscriber) = self.subscribers.get_mut(&connection_id) {
            subscriber.last_queued_seq = end_seq;
        }
    }

    fn mark_overflow(&mut self, connection_id: ConnectionId, reason: &str) {
        let control_tx = match self.subscribers.get_mut(&connection_id) {
            Some(subscriber) if !subscriber.overflowed => {
                subscriber.overflowed = true;
                subscriber.control_tx.clone()
            }
            _ => return,
        };
        let frame = json!({
            "type": "resync_required",
            "session_id": self.info.session_id,
            "epoch": self.epoch,
            "reason": reason,
        })
        .to_string();
        if control_tx.try_send(frame).is_err() {
            self.subscribers.remove(&connection_id);
        }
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
            approval_auto_approve: self.approval_auto_approve,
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
                pending_approval: turn
                    .pending_approval
                    .as_ref()
                    .map(|pending| pending.request.clone()),
                metrics: turn.metrics.clone(),
                presentations: turn.presentations.clone(),
                image_context_omitted_ids: turn.image_context_omitted_ids.clone(),
                debug_prompt: turn.debug_prompt.clone(),
            }),
            inbox: self.inbox.items_json(),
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
        if let Some(mut pending) = turn.pending_approval.take() {
            if let Some(tx) = pending.response_tx.take() {
                let _ = tx.send(ApprovalOutcome::Cancelled);
            }
            self.publish_event(
                Some(&turn.turn_id),
                json!({
                    "type": "approval_decided",
                    "request_id": pending.request.request_id,
                    "turn_id": turn.turn_id,
                    "tool_call_id": pending.request.tool_call_id,
                    "decision": "cancelled",
                }),
            );
        }

        if self.deleting_flag {
            self.agent = Some(agent);
            self.finish_delete().await;
            return;
        }

        // Steering prompts that arrived too late for any step boundary run as
        // the next queued turn instead of being dropped.
        let leftover_ids: Vec<String> = {
            let mut queue = turn
                .steer_inbox
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            queue.drain(..).map(|message| message.id).collect()
        };
        if !leftover_ids.is_empty() {
            let mut moved = VecDeque::new();
            for id in leftover_ids {
                if let Some(index) = self.inbox.next_step.iter().position(|p| p.id == id)
                    && let Some(item) = self.inbox.next_step.remove(index)
                {
                    moved.push_back(item);
                }
            }
            while let Some(item) = moved.pop_back() {
                self.inbox.next_turn.push_front(item);
            }
            self.publish_queue_updated();
        }

        let key = self.info.session_key.clone();
        let backend = self.state.session_backend.clone();
        // A completed turn (Ok) stays complete even if a late cancellation
        // arrives concurrently; cancellation is only an outcome of failed turns.
        let cancelled = result.is_err()
            && (turn.cancel_token.is_cancelled()
                || matches!(&result, Err(error) if error.contains("ToolLoopCancelled")));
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
            self.dispatch_next_prompt().await;
            return;
        }

        let mut dispatch_next = false;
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
                let title_provider = agent.chat_provider();
                let title_model = agent.chat_model().to_string();
                self.maybe_spawn_title(
                    &turn.user_content,
                    &final_response,
                    &key,
                    title_provider,
                    &title_model,
                );
                dispatch_next = true;
            }
            Err(error) => {
                // Persist the interrupted turn whenever any progress was made
                // (streamed text or UI-only thinking/tool timeline) so failed
                // turns do not drop thinking history on reconnect.
                if turn.placeholder_saved || timeline.is_some() {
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
                            placeholder_saved: turn.placeholder_saved,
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
                let title_provider = agent.chat_provider();
                let title_model = agent.chat_model().to_string();
                self.maybe_spawn_title(
                    &turn.user_content,
                    &turn.accumulated_text,
                    &key,
                    title_provider,
                    &title_model,
                );
            }
        }
        self.agent = Some(agent);
        if dispatch_next {
            self.dispatch_next_prompt().await;
        }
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

    fn maybe_spawn_title(
        &mut self,
        user_content: &str,
        final_response: &str,
        session_key: &str,
        provider: Arc<dyn Provider>,
        model: &str,
    ) {
        let Some(backend) = self.state.session_backend.clone() else {
            return;
        };
        if self.title_requested {
            return;
        }
        let current_name = backend.get_session_name(session_key).ok().flatten();
        if !should_generate_title(current_name.as_deref()) {
            return;
        }
        self.title_requested = true;

        let user_msg = user_content.to_string();
        let assistant_resp = final_response.to_string();
        let user_excerpt =
            truncate_chars(&collapse_whitespace(&user_msg), TITLE_PROMPT_PART_MAX_CHARS);
        let assistant_excerpt = truncate_chars(
            &collapse_whitespace(&assistant_resp),
            TITLE_PROMPT_PART_MAX_CHARS,
        );
        let model = model.to_string();
        let key_owned = session_key.to_string();
        let cmd_tx = self.cmd_tx.clone();
        tokio::spawn(async move {
            let prompt = format!(
                "用户：{user_excerpt}\n助手：{assistant_excerpt}\n\n根据以上对话内容，生成一个简短的会话标题（20字以内）。只回复标题本身，不要加引号或其他内容。",
            );
            let title = match provider
                .chat_with_system(Some("你是一个会话标题生成器。"), &prompt, &model, Some(0.3))
                .await
            {
                Ok(raw) => match sanitize_generated_title(&raw) {
                    Some(title) => {
                        info!(title = %title, model = %model, "Auto-generated session title");
                        title
                    }
                    None => {
                        warn!(raw = %raw, "LLM returned unusable title, using fallback");
                        fallback_title(&user_msg)
                    }
                },
                Err(error) => {
                    warn!(%error, model = %model, "LLM title generation failed, using fallback");
                    fallback_title(&user_msg)
                }
            };
            if let Err(error) = backend.set_session_name(&key_owned, &title) {
                warn!(%error, session = %key_owned, "Failed to persist generated session title");
            }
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

const DEFAULT_SESSION_TITLE: &str = "新会话";
const TITLE_PROMPT_PART_MAX_CHARS: usize = 1500;
const TITLE_MAX_CHARS: usize = 20;

fn should_generate_title(current_name: Option<&str>) -> bool {
    matches!(
        current_name.map(str::trim),
        None | Some("") | Some(DEFAULT_SESSION_TITLE)
    )
}

fn collapse_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    input.chars().take(max_chars).collect()
}

fn sanitize_generated_title(raw: &str) -> Option<String> {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```"))?;
    let mut text = line;
    for prefix in ["标题:", "标题：", "Title:", "title:"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim();
            break;
        }
    }
    let text = text.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '“' | '”' | '‘' | '’' | '#' | '*')
    });
    let title: String = text.chars().take(TITLE_MAX_CHARS).collect();
    let title = title.trim().to_string();
    (!title.is_empty()).then_some(title)
}

fn fallback_title(user_msg: &str) -> String {
    let normalized = collapse_whitespace(user_msg);
    let end = normalized
        .char_indices()
        .nth(15)
        .map_or(normalized.len(), |(index, _)| index);
    let title = normalized[..end].trim();
    if title.is_empty() {
        DEFAULT_SESSION_TITLE.to_string()
    } else {
        title.to_string()
    }
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn title_eligibility_covers_default_and_missing_names() {
        assert!(should_generate_title(None));
        assert!(should_generate_title(Some("")));
        assert!(should_generate_title(Some("  ")));
        assert!(should_generate_title(Some("新会话")));
        assert!(!should_generate_title(Some("用户手动命名的标题")));
    }

    #[test]
    fn sanitize_title_strips_formatting_and_caps_length() {
        assert_eq!(
            sanitize_generated_title("\n  \"修复标题生成\"\n"),
            Some("修复标题生成".to_string())
        );
        assert_eq!(
            sanitize_generated_title("标题: **排查流式超时问题**"),
            Some("排查流式超时问题".to_string())
        );
        assert_eq!(
            sanitize_generated_title(&"一二三四五六七八九十".repeat(3))
                .unwrap()
                .chars()
                .count(),
            TITLE_MAX_CHARS
        );
        assert_eq!(sanitize_generated_title("   \n```text\n```"), None);
    }

    #[test]
    fn fallback_title_collapses_whitespace_and_handles_empty_input() {
        assert_eq!(
            fallback_title("第一行\n\n第二行   第三行"),
            "第一行 第二行 第三行"
        );
        assert_eq!(fallback_title("   \n\t "), "新会话");
        assert_eq!(
            fallback_title("这是一段超过十五个字符的长用户问题内容"),
            "这是一段超过十五个字符的长用户"
        );
    }

    #[test]
    fn truncate_chars_is_unicode_safe() {
        assert_eq!(truncate_chars("你好世界", 2), "你好");
        assert_eq!(truncate_chars("ab", 5), "ab");
    }
}
