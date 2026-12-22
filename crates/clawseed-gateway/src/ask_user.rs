use async_trait::async_trait;
use clawseed_api::tool_context::{ToolApprovalPrompt, ToolApprovalRequester};
use clawseed_tools::ask_user::{
    ASK_USER_TIMEOUT, AskUserHandler, AskUserInput, AskUserKind, AskUserRequest, AskUserResponse,
    AskUserStatus, validate_input,
};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::oneshot;

use crate::session_runtime::SessionRuntimeRegistry;

/// Bridges the agent's `ask_user` tool to the owning session runtime.
///
/// Pending questions live exclusively in `SessionRuntime` (`LiveTurn` /
/// session snapshot); this manager only routes the request and waits for the
/// runtime to deliver an answer, cancellation or timeout.
pub struct AskUserManager {
    runtimes: OnceLock<Arc<SessionRuntimeRegistry>>,
}

impl AskUserManager {
    pub fn new(_event_tx: tokio::sync::broadcast::Sender<serde_json::Value>) -> Self {
        Self {
            runtimes: OnceLock::new(),
        }
    }

    /// Bind the process-wide session runtime registry (idempotent).
    pub fn bind_runtimes(&self, runtimes: Arc<SessionRuntimeRegistry>) {
        let _ = self.runtimes.set(runtimes);
    }
}

#[async_trait]
impl AskUserHandler for AskUserManager {
    async fn ask(&self, request: AskUserRequest) -> Result<AskUserResponse, String> {
        let runtimes = self
            .runtimes
            .get()
            .ok_or_else(|| "Session runtime registry unavailable".to_string())?;
        let session_key = format!("gw_{}", request.session_id);
        let runtime = runtimes
            .get(&session_key)
            .ok_or_else(|| "No live session runtime for ask_user".to_string())?;
        let (response_tx, response_rx) = oneshot::channel();
        if !runtime
            .ask_user_requested(request.clone(), response_tx)
            .await
        {
            return Err("Session runtime is not accepting questions".into());
        }

        let wait = ASK_USER_TIMEOUT
            .checked_sub(Duration::from_secs(1))
            .unwrap_or(ASK_USER_TIMEOUT);
        match tokio::time::timeout(wait, response_rx).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(_)) => Ok(AskUserResponse {
                status: AskUserStatus::Cancelled,
                answer: None,
            }),
            Err(_) => {
                runtime.ask_user_timed_out(request.request_id).await;
                Ok(AskUserResponse {
                    status: AskUserStatus::Expired,
                    answer: None,
                })
            }
        }
    }
}

/// Bridges a tool's consent-gated approval prompt to the session's ask_user
/// UI (`kind = confirm`). Returns true only for an explicit confirmation.
pub struct GatewayApprovalRequester {
    manager: Arc<AskUserManager>,
}

impl GatewayApprovalRequester {
    pub fn new(manager: Arc<AskUserManager>) -> Self {
        Self { manager }
    }
}

#[async_trait]
impl ToolApprovalRequester for GatewayApprovalRequester {
    async fn request_approval(&self, prompt: ToolApprovalPrompt) -> Result<bool, String> {
        let session_id = prompt
            .session_id
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "no interactive session is attached".to_string())?;
        let summary = prompt.summary.trim();
        let summary: String = summary.chars().take(380).collect();
        let input = AskUserInput {
            kind: AskUserKind::Confirm,
            question: format!("Approve this action?\n{summary}"),
            options: Vec::new(),
            placeholder: None,
        };
        validate_input(&input)?;
        let request = AskUserRequest {
            request_id: uuid::Uuid::new_v4().to_string(),
            session_id,
            turn_id: prompt.turn_id.unwrap_or_default(),
            tool_call_id: prompt.tool_call_id.unwrap_or_default(),
            input,
        };
        let response = self.manager.ask(request).await?;
        match response.status {
            AskUserStatus::Accepted => Ok(response
                .answer
                .as_ref()
                .and_then(|v| v.as_bool())
                .unwrap_or(false)),
            AskUserStatus::Declined | AskUserStatus::Cancelled | AskUserStatus::Expired => {
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unbound_manager_reports_unavailable() {
        let (event_tx, _) = tokio::sync::broadcast::channel(1);
        let manager = AskUserManager::new(event_tx);
        let request = AskUserRequest {
            request_id: "r1".into(),
            session_id: "s1".into(),
            turn_id: "t1".into(),
            tool_call_id: "c1".into(),
            input: clawseed_tools::ask_user::AskUserInput {
                kind: clawseed_tools::ask_user::AskUserKind::Text,
                question: "Q?".into(),
                options: vec![],
                placeholder: None,
            },
        };
        let error = manager.ask(request).await.unwrap_err();
        assert!(error.contains("unavailable"));
    }
}
