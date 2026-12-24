//! Per-session interactive tool approval for gateway chat sessions.

use async_trait::async_trait;
use clawseed_api::hook::{ApprovalDecision, ToolApprovalGate, ToolCall as HookToolCall};
use clawseed_config::schema::{AutonomyConfig, AutonomyLevel};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::session_runtime::SessionRuntimeRegistry;

/// How long a chat session waits for the user to answer an approval card.
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);

/// A tool call sent through the session actor for approval.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingApprovalCall {
    pub request_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub arguments: Value,
}

impl PendingApprovalCall {
    pub fn new(call: &HookToolCall) -> Self {
        let request_id = Uuid::new_v4().to_string();
        let tool_call_id = if call.id.is_empty() {
            request_id.clone()
        } else {
            call.id.clone()
        };
        Self {
            request_id,
            tool_call_id,
            tool_name: call.name.clone(),
            arguments: call.arguments.clone(),
        }
    }
}

/// Approval request exposed to a session's subscribers and snapshots.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ApprovalRequest {
    pub request_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The decision sent back by the chat client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalChoice {
    AllowOnce,
    AllowSession,
    Reject,
}

impl ApprovalChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllowOnce => "allow_once",
            Self::AllowSession => "allow_session",
            Self::Reject => "reject",
        }
    }
}

/// Result of one pending approval request, delivered to the approval gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalOutcome {
    AllowOnce,
    AllowSession,
    Reject(String),
    Expired,
    Cancelled,
}

/// Read-only and UI-state tools that remain safe even in older configs whose
/// saved `auto_approve` list predates newer built-ins. `always_ask` still wins.
const SAFE_TOOLS: &[&str] = &[
    "ask_user",
    "calculator",
    "content_search",
    "file_read",
    "glob_search",
    "media_read",
    "memory_recall",
    "read_image",
    "todo_write",
    "web_fetch",
    "web_search",
    "web_search_tool",
];

/// Whether [tool_name] requires interactive approval under [autonomy].
///
/// `always_ask` wins over both `auto_approve` and the session-wide auto-approve
/// flag. `full` and `readonly` never prompt: readonly is enforced earlier by
/// the synchronous security hook.
pub fn approval_required(
    autonomy: &AutonomyConfig,
    tool_name: &str,
    session_auto_approve: bool,
) -> bool {
    if autonomy.level != AutonomyLevel::Supervised {
        return false;
    }
    let matches = |patterns: &[String]| {
        patterns
            .iter()
            .any(|pattern| pattern == "*" || pattern == tool_name)
    };
    if matches(&autonomy.always_ask) {
        return true;
    }
    if SAFE_TOOLS.contains(&tool_name) {
        return false;
    }
    if session_auto_approve {
        return false;
    }
    if matches(&autonomy.auto_approve) {
        return false;
    }
    true
}

/// Agent tool approval gate bound to one gateway WebSocket session.
pub struct GatewayApprovalGate {
    session_key: String,
    runtimes: Arc<SessionRuntimeRegistry>,
    /// Serialize approvals so one session never overwrites a pending card.
    serialize: tokio::sync::Mutex<()>,
}

impl GatewayApprovalGate {
    pub fn new(session_key: impl Into<String>, runtimes: Arc<SessionRuntimeRegistry>) -> Self {
        Self {
            session_key: session_key.into(),
            runtimes,
            serialize: tokio::sync::Mutex::new(()),
        }
    }
}

#[async_trait]
impl ToolApprovalGate for GatewayApprovalGate {
    async fn request_approval(&self, call: &HookToolCall) -> ApprovalDecision {
        let _guard = self.serialize.lock().await;
        let Some(runtime) = self.runtimes.get(&self.session_key) else {
            return ApprovalDecision::Deny("session runtime unavailable".into());
        };
        let pending = PendingApprovalCall::new(call);
        let request_id = pending.request_id.clone();
        let (response_tx, response_rx) = oneshot::channel();
        if !runtime.approval_requested(pending, Some(response_tx)).await {
            return ApprovalDecision::Deny("session runtime is closed".into());
        }
        let wait = APPROVAL_TIMEOUT
            .checked_sub(Duration::from_secs(1))
            .unwrap_or(APPROVAL_TIMEOUT);
        match tokio::time::timeout(wait, response_rx).await {
            Ok(Ok(ApprovalOutcome::AllowOnce | ApprovalOutcome::AllowSession)) => {
                ApprovalDecision::Allow
            }
            Ok(Ok(ApprovalOutcome::Reject(reason))) => ApprovalDecision::Deny(reason),
            Ok(Ok(ApprovalOutcome::Expired)) | Err(_) => {
                runtime.approval_timed_out(request_id).await;
                ApprovalDecision::Deny("approval timed out".into())
            }
            Ok(Ok(ApprovalOutcome::Cancelled)) | Ok(Err(_)) => {
                ApprovalDecision::Deny("approval cancelled".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn autonomy(level: AutonomyLevel) -> AutonomyConfig {
        AutonomyConfig {
            level,
            auto_approve: vec!["file_read".into(), "todo_write".into()],
            always_ask: vec!["shell".into()],
            ..Default::default()
        }
    }

    #[test]
    fn supervised_prompts_only_for_unlisted_tools() {
        let config = autonomy(AutonomyLevel::Supervised);
        assert!(!approval_required(&config, "file_read", false));
        assert!(!approval_required(&config, "todo_write", false));
        assert!(approval_required(&config, "file_write", false));
    }

    #[test]
    fn always_ask_beats_auto_approve_and_session_auto_approve() {
        let config = autonomy(AutonomyLevel::Supervised);
        assert!(approval_required(&config, "shell", false));
        assert!(approval_required(&config, "shell", true));
    }

    #[test]
    fn session_auto_approve_skips_other_tools() {
        let config = autonomy(AutonomyLevel::Supervised);
        assert!(approval_required(&config, "file_write", false));
        assert!(!approval_required(&config, "file_write", true));
    }

    #[test]
    fn full_and_readonly_do_not_prompt() {
        assert!(!approval_required(
            &autonomy(AutonomyLevel::Full),
            "shell",
            false
        ));
        assert!(!approval_required(
            &autonomy(AutonomyLevel::ReadOnly),
            "shell",
            false
        ));
    }

    #[test]
    fn safe_ui_tools_stay_auto_approved_with_legacy_config() {
        let mut config = autonomy(AutonomyLevel::Supervised);
        config.auto_approve = vec!["file_read".into()];
        assert!(!approval_required(&config, "todo_write", false));
        assert!(!approval_required(&config, "ask_user", false));
        config.always_ask = vec!["todo_write".into()];
        assert!(approval_required(&config, "todo_write", true));
    }

    #[test]
    fn wildcard_patterns_cover_all_tools() {
        let mut config = autonomy(AutonomyLevel::Supervised);
        config.always_ask = vec!["*".into()];
        assert!(approval_required(&config, "anything", true));

        let mut config = autonomy(AutonomyLevel::Supervised);
        config.auto_approve = vec!["*".into()];
        assert!(!approval_required(&config, "anything", false));
    }
}
