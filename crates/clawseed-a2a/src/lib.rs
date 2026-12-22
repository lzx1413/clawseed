//! A2A (Agent2Agent) v1 client and ClawSeed tool adapter.
//!
//! M1 scope: Agent Card discovery/validation, JSON-RPC over HTTP + SSE client
//! (`SendMessage`, `SendStreamingMessage`, `GetTask`, `ListTasks`, `CancelTask`,
//! `SubscribeToTask`), auth profile references, local task state machine, and a
//! fixed tool set (`a2a_call`, `a2a_task_status`, `a2a_task_cancel`).

pub mod auth;
pub mod card;
pub mod client;
pub mod error;
pub mod skill;
pub mod store;
pub mod task;
pub mod tools;
pub mod types;
pub mod watcher;

pub use card::{AgentCapabilities, AgentCard, AgentInterface, AgentSkill, resolve_card_url};
pub use client::{A2aClient, A2aEventStream, validate_target_url};
pub use error::A2aError;
pub use store::{TaskEvent, TaskStore, apply_stream_event};
pub use task::{
    ApprovalInfo, DelegatedTask, LocalTaskState, local_state_for_remote, message_parts_text,
    task_result_text,
};
pub use tools::{
    A2A_CALL_TOOL, A2A_LIST_AGENTS_TOOL, A2A_TASK_CANCEL_TOOL, A2A_TASK_STATUS_TOOL, a2a_tools,
};
pub use types::*;
pub use watcher::{TaskEventCallback, ensure_task_watcher, register_event_callback};
