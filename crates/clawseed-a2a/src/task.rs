//! Local delegated-task state machine.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::error::A2aError;
use crate::types::{Task, TaskState};

/// Local orchestration state for an A2A delegated task. This is distinct
/// from the remote `TaskState` reported by the agent.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LocalTaskState {
    Draft,
    NeedsApproval,
    Sending,
    Running,
    WaitingInput,
    NeedsAuth,
    Interrupted,
    Completed,
    Failed,
    Canceled,
    Rejected,
    Expired,
}

impl LocalTaskState {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Canceled | Self::Rejected | Self::Expired
        )
    }

    pub fn can_transition_to(&self, next: LocalTaskState) -> bool {
        if *self == next {
            return true;
        }
        use LocalTaskState::*;
        match self {
            Draft => matches!(next, NeedsApproval | Sending),
            NeedsApproval => matches!(next, Sending | Rejected | Expired),
            Sending => matches!(
                next,
                Running
                    | WaitingInput
                    | NeedsAuth
                    | Completed
                    | Failed
                    | Canceled
                    | Rejected
                    | Interrupted
            ),
            Running => matches!(
                next,
                WaitingInput | NeedsAuth | Completed | Failed | Canceled | Interrupted
            ),
            WaitingInput => matches!(next, Running | Canceled | Failed | Expired),
            NeedsAuth => matches!(next, Running | Canceled | Failed | Interrupted),
            Interrupted => matches!(next, Running | Failed | Expired | Canceled),
            Completed | Failed | Canceled | Rejected | Expired => false,
        }
    }
}

impl std::fmt::Display for LocalTaskState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = serde_json::to_value(self).map_err(|_| std::fmt::Error)?;
        match value.as_str() {
            Some(text) => f.write_str(text),
            None => write!(f, "{self:?}"),
        }
    }
}

/// Maps a remote A2A Task state to the local orchestration state.
pub fn local_state_for_remote(state: TaskState) -> LocalTaskState {
    match state {
        TaskState::Submitted | TaskState::Working => LocalTaskState::Running,
        TaskState::InputRequired => LocalTaskState::WaitingInput,
        TaskState::AuthRequired => LocalTaskState::NeedsAuth,
        TaskState::Completed => LocalTaskState::Completed,
        TaskState::Failed => LocalTaskState::Failed,
        TaskState::Canceled => LocalTaskState::Canceled,
        TaskState::Rejected => LocalTaskState::Rejected,
        TaskState::Unspecified | TaskState::Unknown => LocalTaskState::Interrupted,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Local approval record bound to a paused delegated task.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApprovalInfo {
    /// One-time nonce required when approving or rejecting the task.
    pub nonce: String,
    /// Human-readable action summary shown on the approval card.
    pub action_summary: String,
    pub agent_id: String,
    pub skill: String,
    /// Unix epoch milliseconds when this approval request expires.
    pub expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A locally tracked delegation to a remote A2A agent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DelegatedTask {
    pub task_id: String,
    /// Stable idempotency key carried in A2A message metadata.
    pub request_id: String,
    /// Reserved for future multi-terminal deployments.
    pub device_id: Option<String>,
    pub remote_task_id: Option<String>,
    pub context_id: Option<String>,
    pub agent_id: String,
    pub skill: String,
    pub state: LocalTaskState,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub metadata: Option<Value>,
    /// Last remote task snapshot observed for this delegation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_task: Option<Task>,
    /// Latest extracted result/error text for card and status rendering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Latest streamed progress summary (bounded, display-only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    /// Approval binding/audit record when local approval is required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalInfo>,
}

impl DelegatedTask {
    pub fn new(agent_id: impl Into<String>, skill: impl Into<String>) -> Self {
        let now = now_ms();
        Self {
            task_id: Uuid::new_v4().to_string(),
            request_id: Uuid::new_v4().to_string(),
            device_id: None,
            remote_task_id: None,
            context_id: None,
            agent_id: agent_id.into(),
            skill: skill.into(),
            state: LocalTaskState::Draft,
            created_at_ms: now,
            updated_at_ms: now,
            metadata: None,
            remote_task: None,
            result_text: None,
            last_error: None,
            progress: None,
            approval: None,
        }
    }

    pub fn transition(&mut self, next: LocalTaskState) -> Result<(), A2aError> {
        if !self.state.can_transition_to(next) {
            return Err(A2aError::InvalidTransition {
                from: self.state.to_string(),
                to: next.to_string(),
            });
        }
        self.state = next;
        self.updated_at_ms = now_ms();
        Ok(())
    }

    /// Bind the remote task/context identifiers from a Task response.
    pub fn bind_remote(&mut self, task: &Task) {
        self.remote_task_id = Some(task.id.clone());
        self.context_id.clone_from(&task.context_id);
        self.updated_at_ms = now_ms();
    }

    /// Apply a remote task state using the transition table.
    pub fn apply_remote_state(&mut self, state: TaskState) -> Result<(), A2aError> {
        let next = local_state_for_remote(state);
        self.transition(next)
    }

    /// Sync from an authoritative remote Task snapshot. The remote server is
    /// the source of truth, so this tolerates jumps such as
    /// `input_required -> completed` after a continuation request.
    pub fn sync_remote_task(&mut self, task: &Task) {
        self.bind_remote(task);
        self.remote_task = Some(task.clone());
        self.state = local_state_for_remote(task.status.state);
        let terminal = matches!(
            task.status.state,
            TaskState::Completed | TaskState::Failed | TaskState::Canceled | TaskState::Rejected
        );
        if terminal || !task.artifacts.is_empty() {
            let mut result = task_result_text(task);
            if result.is_empty()
                && let Some(message) = &task.status.message
            {
                result = message_parts_text(message);
            }
            if !result.is_empty() {
                self.result_text = Some(result);
            }
        } else if task.status.state.is_interrupted() {
            self.result_text = None;
        }
        if matches!(task.status.state, TaskState::Completed) {
            self.progress = None;
        }
        self.updated_at_ms = now_ms();
    }

    pub fn record_failure(&mut self, message: impl Into<String>) {
        self.last_error = Some(message.into());
        if !self.state.is_terminal() {
            self.state = LocalTaskState::Failed;
        }
        self.updated_at_ms = now_ms();
    }
}

/// Extract display/result text from a remote task's artifacts or status.
pub fn task_result_text(task: &Task) -> String {
    let artifact_text = task
        .artifacts
        .iter()
        .filter_map(|artifact| {
            let text = artifact.summary();
            if text.trim().is_empty() {
                return None;
            }
            Some(match artifact.name.as_deref() {
                Some(name) if !name.is_empty() => format!("{name}:\n{text}"),
                _ => text,
            })
        })
        .collect::<Vec<_>>()
        .join("\n");
    if !artifact_text.is_empty() {
        return artifact_text;
    }
    task.status
        .message
        .as_ref()
        .map(message_parts_text)
        .unwrap_or_default()
}

/// Flatten message parts into a newline-joined string.
pub fn message_parts_text(message: &crate::types::Message) -> String {
    message
        .parts
        .iter()
        .map(crate::types::Part::summary)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Message, TaskStatus};

    #[test]
    fn allows_documented_transitions_and_rejects_terminal_moves() {
        assert!(LocalTaskState::Draft.can_transition_to(LocalTaskState::Sending));
        assert!(LocalTaskState::Draft.can_transition_to(LocalTaskState::NeedsApproval));
        assert!(LocalTaskState::Sending.can_transition_to(LocalTaskState::Running));
        assert!(LocalTaskState::Running.can_transition_to(LocalTaskState::WaitingInput));
        assert!(LocalTaskState::WaitingInput.can_transition_to(LocalTaskState::Running));
        assert!(!LocalTaskState::Draft.can_transition_to(LocalTaskState::Completed));
        assert!(!LocalTaskState::Completed.can_transition_to(LocalTaskState::Running));
        assert!(!LocalTaskState::Failed.can_transition_to(LocalTaskState::Sending));

        let mut task = DelegatedTask::new("desktop-1", "code_edit");
        task.transition(LocalTaskState::Sending).unwrap();
        task.transition(LocalTaskState::Running).unwrap();
        task.transition(LocalTaskState::Completed).unwrap();
        let err = task.transition(LocalTaskState::Running).unwrap_err();
        assert_eq!(err.category(), "invalid_state");
    }

    #[test]
    fn idempotent_same_state_transition_is_allowed() {
        let mut task = DelegatedTask::new("desktop-1", "shell");
        task.transition(LocalTaskState::Sending).unwrap();
        task.transition(LocalTaskState::Running).unwrap();
        task.transition(LocalTaskState::Running).unwrap();
        assert_eq!(task.state, LocalTaskState::Running);
    }

    #[test]
    fn binds_remote_task_and_maps_states() {
        let mut task = DelegatedTask::new("desktop-1", "code_edit");
        task.transition(LocalTaskState::Sending).unwrap();
        let remote = Task {
            id: "remote-1".into(),
            context_id: Some("ctx-1".into()),
            status: TaskStatus {
                state: TaskState::InputRequired,
                message: Some(Message::agent(vec![crate::types::Part::text("need input")])),
                timestamp: None,
            },
            artifacts: Vec::new(),
            history: Vec::new(),
            metadata: None,
        };
        task.bind_remote(&remote);
        task.apply_remote_state(remote.status.state).unwrap();
        assert_eq!(task.state, LocalTaskState::WaitingInput);
        assert_eq!(task.remote_task_id.as_deref(), Some("remote-1"));
        assert_eq!(task.context_id.as_deref(), Some("ctx-1"));
    }

    #[test]
    fn task_records_serde_roundtrip() {
        let task = DelegatedTask::new("desktop-1", "shell");
        let json = serde_json::to_string(&task).unwrap();
        let decoded: DelegatedTask = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, task);
        assert_eq!(serde_json::to_value(task.state).unwrap(), "draft");
    }
}
