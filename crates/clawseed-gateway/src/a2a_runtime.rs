//! Gateway-side durable task runtime for delegated A2A tasks.

use std::sync::Arc;

use clawseed_a2a::{
    A2aClient, A2aError, DelegatedTask, LocalTaskState, SendMessageConfiguration,
    SendMessageRequest, TaskEvent, TaskStore, ensure_task_watcher, message_parts_text,
    register_event_callback,
};
use clawseed_api::tool::{ContentBlock, ToolPresentation};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::session_backend::AssistantTurnCommit;

/// Shared runtime view over the workspace A2A task store and current client.
pub struct A2aTaskRuntime {
    pub store: Arc<TaskStore>,
    client: Arc<A2aClient>,
    state: AppState,
}

impl A2aTaskRuntime {
    /// Build a runtime from the gateway's current configuration and register
    /// the gateway event callback used by background task watchers.
    pub fn ensure(state: &AppState) -> Result<Arc<Self>, A2aError> {
        let config = state.config.lock().clone();
        let store = Arc::new(TaskStore::open_in_workspace(&config.workspace_dir)?);
        let client = Arc::new(A2aClient::new(config.a2a.clone())?);
        let callback_state = state.clone();
        let callback_store = Arc::clone(&store);
        register_event_callback(
            store.path(),
            Arc::new(move |task: &DelegatedTask, event: &TaskEvent| {
                let session_id = task_session_id(task);
                let _ = callback_state.event_tx.send(json!({
                    "type": "a2a_task_update",
                    "task": task,
                    "event": event,
                    "session_id": session_id,
                }));
                maybe_inject_session(&callback_state, &callback_store, task, event);
            }),
        );
        let runtime = Arc::new(Self {
            store,
            client,
            state: state.clone(),
        });
        runtime.recover_watchers();
        Ok(runtime)
    }

    fn emit(&self, task: &DelegatedTask, event: &TaskEvent) {
        let session_id = task_session_id(task);
        let _ = self.state.event_tx.send(json!({
            "type": "a2a_task_update",
            "task": task,
            "event": event,
            "session_id": session_id,
        }));
        maybe_inject_session(&self.state, &self.store, task, event);
    }

    /// Ensure watchers exist for every non-terminal persisted task.
    pub fn recover_watchers(&self) {
        if let Ok(tasks) = self.store.list_active_tasks() {
            for task in tasks {
                self.ensure_watcher(&task);
            }
        }
    }

    fn ensure_watcher(&self, task: &DelegatedTask) {
        if task.state.is_terminal() || task.remote_task_id.is_none() {
            return;
        }
        let Ok(agent) = self.client.agent_config(&task.agent_id).cloned() else {
            return;
        };
        ensure_task_watcher(
            Arc::clone(&self.store),
            Arc::clone(&self.client),
            agent,
            task.task_id.clone(),
        );
    }

    pub fn list_tasks_page(
        &self,
        limit: usize,
        offset: usize,
        state: Option<&str>,
        agent_id: Option<&str>,
        active_only: bool,
    ) -> Result<(Vec<DelegatedTask>, usize), A2aError> {
        self.store
            .list_tasks_page(limit, offset, state, agent_id, active_only)
    }

    pub fn delete_task(&self, local_task_id: &str) -> Result<bool, A2aError> {
        let Some(local) = self.store.get_task(local_task_id)? else {
            return Ok(false);
        };
        if !local.state.is_terminal() {
            return Err(A2aError::InvalidArguments(format!(
                "task '{local_task_id}' must be terminal before deletion ({})",
                local.state
            )));
        }
        self.store.delete_task(local_task_id)
    }

    pub fn prune_tasks(&self, older_than_days: u64) -> Result<usize, A2aError> {
        let cutoff =
            now_millis().saturating_sub(older_than_days.saturating_mul(24 * 60 * 60 * 1000));
        self.store.prune_terminal_before(cutoff)
    }

    pub fn get_task(&self, task_id: &str) -> Result<Option<DelegatedTask>, A2aError> {
        self.store.get_task(task_id)
    }

    pub fn list_events(
        &self,
        task_id: &str,
        after_seq: Option<i64>,
    ) -> Result<Vec<TaskEvent>, A2aError> {
        self.store.list_events(task_id, after_seq)
    }

    /// Cancel a task locally and on the remote agent when a remote id exists.
    pub async fn cancel_task(&self, local_task_id: &str) -> Result<DelegatedTask, A2aError> {
        let Some(mut local) = self.store.get_task(local_task_id)? else {
            return Err(A2aError::InvalidArguments(format!(
                "unknown A2A task '{local_task_id}'"
            )));
        };
        if local.state.is_terminal() {
            return Ok(local);
        }
        if let Some(remote_id) = local.remote_task_id.clone() {
            let agent = self.client.agent_config(&local.agent_id)?.clone();
            let task = self.client.cancel_task(&agent, &remote_id).await?;
            local.sync_remote_task(&task);
            self.store.save_task(&local)?;
            let event = self.store.append_event(
                local_task_id,
                "status",
                Some(local.state),
                Some(task.status.state.as_str()),
                Some(json!({"source": "gateway_cancel"})),
            )?;
            self.emit(&local, &event);
            return Ok(local);
        }
        local.state = LocalTaskState::Canceled;
        local.updated_at_ms = now_millis();
        self.store.save_task(&local)?;
        let event = self.store.append_event(
            local_task_id,
            "canceled",
            Some(local.state),
            Some("task canceled before remote dispatch"),
            None,
        )?;
        self.emit(&local, &event);
        Ok(local)
    }

    fn check_or_expire_approval(
        &self,
        local_task_id: &str,
        local: &mut DelegatedTask,
        nonce: Option<&str>,
    ) -> Result<(), A2aError> {
        let Some(approval) = &local.approval else {
            return Ok(());
        };
        if approval.expires_at_ms != 0 && now_millis() > approval.expires_at_ms {
            local.state = LocalTaskState::Expired;
            local.last_error = Some("approval expired".into());
            local.updated_at_ms = now_millis();
            self.store.save_task(local)?;
            let event = self.store.append_event(
                local_task_id,
                "expired",
                Some(local.state),
                Some("approval expired"),
                Some(json!({"approval": local.approval})),
            )?;
            self.emit(local, &event);
            return Err(A2aError::InvalidArguments("approval expired".into()));
        }
        let Some(provided) = nonce.map(str::trim).filter(|value| !value.is_empty()) else {
            return Err(A2aError::InvalidArguments(
                "approval nonce is required".into(),
            ));
        };
        if provided != approval.nonce {
            return Err(A2aError::InvalidArguments(
                "approval nonce does not match this task".into(),
            ));
        }
        Ok(())
    }

    /// Approve a task paused in `needs_approval` and send it remotely.
    pub async fn approve_task(
        &self,
        local_task_id: &str,
        nonce: Option<&str>,
    ) -> Result<DelegatedTask, A2aError> {
        let Some(mut local) = self.store.get_task(local_task_id)? else {
            return Err(A2aError::InvalidArguments(format!(
                "unknown A2A task '{local_task_id}'"
            )));
        };
        if local.state != LocalTaskState::NeedsApproval {
            return Err(A2aError::InvalidArguments(format!(
                "task '{local_task_id}' is not awaiting approval ({})",
                local.state
            )));
        }
        self.check_or_expire_approval(local_task_id, &mut local, nonce)?;
        let now = now_millis();
        if let Some(approval) = local.approval.as_mut() {
            approval.decided_at_ms = Some(now);
            approval.decision = Some("approved".into());
            approval.reason = None;
        }
        let metadata = local.metadata.clone().unwrap_or(serde_json::Value::Null);
        let message = metadata
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if message.trim().is_empty() {
            return Err(A2aError::InvalidArguments(
                "approval task has no original message".into(),
            ));
        }
        let context_id = metadata
            .get("context_id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let return_immediately = metadata
            .get("return_immediately")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let agent = self.client.agent_config(&local.agent_id)?.clone();
        local.state = LocalTaskState::Sending;
        local.last_error = None;
        local.updated_at_ms = now_millis();
        self.store.save_task(&local)?;
        let approved = self.store.append_event(
            local_task_id,
            "approved",
            Some(local.state),
            Some("local user approved task"),
            Some(json!({"approval": local.approval})),
        )?;
        self.emit(&local, &approved);

        let mut request = SendMessageRequest::for_skill(&local.skill, &message, &local.request_id);
        if let Some(context_id) = context_id {
            request.message.context_id = Some(context_id);
        }
        request = request.with_configuration(SendMessageConfiguration {
            return_immediately,
            ..SendMessageConfiguration::default()
        });
        match self.client.send_message(&agent, request).await {
            Ok(response) => {
                if let Some(task) = &response.task {
                    local.sync_remote_task(task);
                } else if let Some(message) = &response.message {
                    local.state = LocalTaskState::Completed;
                    local.result_text = Some(clawseed_a2a::message_parts_text(message));
                    local.updated_at_ms = now_millis();
                }
                self.store.save_task(&local)?;
                let event = self.store.append_event(
                    local_task_id,
                    "status",
                    Some(local.state),
                    Some(
                        local
                            .remote_task
                            .as_ref()
                            .map(|task| task.status.state.as_str())
                            .unwrap_or("approved"),
                    ),
                    Some(json!({"source": "gateway_approve"})),
                )?;
                self.emit(&local, &event);
                self.ensure_watcher(&local);
                Ok(local)
            }
            Err(error) => {
                local.record_failure(error.to_string());
                self.store.save_task(&local)?;
                let event = self.store.append_event(
                    local_task_id,
                    "failed",
                    Some(local.state),
                    Some(&error.to_string()),
                    Some(error.to_json()),
                )?;
                self.emit(&local, &event);
                Err(error)
            }
        }
    }

    /// Reject a task paused in `needs_approval` without sending it.
    pub fn reject_task(
        &self,
        local_task_id: &str,
        reason: Option<&str>,
        nonce: Option<&str>,
    ) -> Result<DelegatedTask, A2aError> {
        let Some(mut local) = self.store.get_task(local_task_id)? else {
            return Err(A2aError::InvalidArguments(format!(
                "unknown A2A task '{local_task_id}'"
            )));
        };
        if local.state != LocalTaskState::NeedsApproval {
            return Err(A2aError::InvalidArguments(format!(
                "task '{local_task_id}' is not awaiting approval ({})",
                local.state
            )));
        }
        self.check_or_expire_approval(local_task_id, &mut local, nonce)?;
        let reason = reason
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("rejected by local user");
        let now = now_millis();
        if let Some(approval) = local.approval.as_mut() {
            approval.decided_at_ms = Some(now);
            approval.decision = Some("rejected".into());
            approval.reason = Some(reason.to_string());
        }
        local.state = LocalTaskState::Rejected;
        local.last_error = Some(reason.to_string());
        local.updated_at_ms = now;
        self.store.save_task(&local)?;
        let event = self.store.append_event(
            local_task_id,
            "rejected",
            Some(local.state),
            Some(reason),
            Some(json!({"approval": local.approval})),
        )?;
        self.emit(&local, &event);
        Ok(local)
    }

    /// Continue an `input-required` / `auth-required` local task.
    pub async fn continue_task(
        &self,
        local_task_id: &str,
        message: &str,
        auth_retry: bool,
    ) -> Result<DelegatedTask, A2aError> {
        let Some(mut local) = self.store.get_task(local_task_id)? else {
            return Err(A2aError::InvalidArguments(format!(
                "unknown A2A task '{local_task_id}'"
            )));
        };
        if local.state.is_terminal() {
            return Err(A2aError::InvalidArguments(format!(
                "task '{local_task_id}' is already terminal"
            )));
        }
        if !matches!(
            local.state,
            LocalTaskState::WaitingInput | LocalTaskState::NeedsAuth | LocalTaskState::Interrupted
        ) {
            return Err(A2aError::InvalidArguments(format!(
                "task '{local_task_id}' is not waiting for input ({})",
                local.state
            )));
        }
        let remote_id = local
            .remote_task_id
            .clone()
            .ok_or_else(|| A2aError::InvalidArguments("task has no remote task id yet".into()))?;
        let text = if message.trim().is_empty() {
            if auth_retry {
                "Retry after authentication"
            } else {
                return Err(A2aError::InvalidArguments(
                    "input message must not be empty".into(),
                ));
            }
        } else {
            message
        };
        let agent = self.client.agent_config(&local.agent_id)?.clone();
        let request_id = Uuid::new_v4().to_string();
        local.state = LocalTaskState::Running;
        local.last_error = None;
        local.progress = None;
        local.updated_at_ms = now_millis();
        self.store.save_task(&local)?;
        let continuing = self.store.append_event(
            local_task_id,
            "continuing",
            Some(local.state),
            Some(if auth_retry {
                "resuming task after authentication"
            } else {
                "sending user input to remote task"
            }),
            Some(json!({"auth_retry": auth_retry})),
        )?;
        self.emit(&local, &continuing);

        let request = SendMessageRequest::for_skill(&local.skill, text, &request_id)
            .for_task(&remote_id, local.context_id.as_deref())
            .with_configuration(SendMessageConfiguration {
                return_immediately: true,
                ..SendMessageConfiguration::default()
            });
        match self.client.send_message(&agent, request).await {
            Ok(response) => {
                if let Some(task) = &response.task {
                    local.sync_remote_task(task);
                } else if let Some(message) = &response.message {
                    local.state = LocalTaskState::Completed;
                    local.result_text = Some(clawseed_a2a::message_parts_text(message));
                    local.updated_at_ms = now_millis();
                }
                self.store.save_task(&local)?;
                let event = self.store.append_event(
                    local_task_id,
                    "status",
                    Some(local.state),
                    Some(
                        local
                            .remote_task
                            .as_ref()
                            .map(|task| task.status.state.as_str())
                            .unwrap_or("continued"),
                    ),
                    Some(json!({"source": "gateway_continue"})),
                )?;
                self.emit(&local, &event);
                self.ensure_watcher(&local);
                Ok(local)
            }
            Err(error) => {
                local.record_failure(error.to_string());
                self.store.save_task(&local)?;
                let event = self.store.append_event(
                    local_task_id,
                    "failed",
                    Some(local.state),
                    Some(&error.to_string()),
                    Some(error.to_json()),
                )?;
                self.emit(&local, &event);
                Err(error)
            }
        }
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn task_session_id(task: &DelegatedTask) -> Option<String> {
    task.metadata
        .as_ref()
        .and_then(|metadata| metadata.get("session_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn injection_state_key(task: &DelegatedTask, event: &TaskEvent) -> Option<LocalTaskState> {
    let metadata = task.metadata.as_ref();
    let background = metadata
        .and_then(|meta| meta.get("return_immediately"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || metadata
            .and_then(|meta| meta.get("require_approval"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if !background {
        return None;
    }
    let state = event.state.unwrap_or(task.state);
    match state {
        LocalTaskState::WaitingInput
        | LocalTaskState::NeedsAuth
        | LocalTaskState::Completed
        | LocalTaskState::Failed
        | LocalTaskState::Canceled
        | LocalTaskState::Rejected
        | LocalTaskState::Expired => Some(state),
        _ => None,
    }
}

fn state_display(state: LocalTaskState) -> &'static str {
    match state {
        LocalTaskState::WaitingInput => "needs input",
        LocalTaskState::NeedsAuth => "needs authentication",
        LocalTaskState::Completed => "completed",
        LocalTaskState::Failed => "failed",
        LocalTaskState::Canceled => "canceled",
        LocalTaskState::Rejected => "rejected",
        LocalTaskState::Expired => "expired",
        _ => "updated",
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("...[truncated]");
    out
}

fn build_task_injection(task: &DelegatedTask, state: LocalTaskState) -> (String, ToolPresentation) {
    let state_text = state_display(state);
    let task_ref = task
        .remote_task_id
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or(&task.task_id);
    let prompt = task
        .remote_task
        .as_ref()
        .and_then(|remote| remote.status.message.as_ref())
        .map(message_parts_text)
        .unwrap_or_default();
    let mut content = format!(
        "A2A task update: {state_text}\nAgent: {}\nSkill: {}\nTask: {task_ref}\n",
        task.agent_id, task.skill
    );
    if matches!(
        state,
        LocalTaskState::WaitingInput | LocalTaskState::NeedsAuth
    ) && !prompt.trim().is_empty()
    {
        content.push_str(&format!(
            "Remote request: {}\n",
            truncate_chars(prompt.trim(), 500)
        ));
    }
    if let Some(result) = task
        .result_text
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        content.push_str(&format!("Result: {}\n", truncate_chars(result.trim(), 700)));
    }
    if let Some(error) = task
        .last_error
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        content.push_str(&format!("Error: {}\n", truncate_chars(error.trim(), 400)));
    }
    let content = truncate_chars(content.trim_end(), 1400);

    let mut markdown = format!(
        "### A2A task {state_text}\n\n- **Agent**: `{}`\n- **Skill**: `{}`\n- **Task**: `{task_ref}`\n",
        task.agent_id, task.skill
    );
    if matches!(
        state,
        LocalTaskState::WaitingInput | LocalTaskState::NeedsAuth
    ) && !prompt.trim().is_empty()
    {
        markdown.push_str(&format!(
            "\n**Remote request**\n\n{}\n",
            truncate_chars(prompt.trim(), 500)
        ));
    }
    if let Some(result) = task
        .result_text
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        markdown.push_str(&format!(
            "\n**Result**\n\n{}\n",
            truncate_chars(result.trim(), 700)
        ));
    }
    if let Some(error) = task
        .last_error
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        markdown.push_str(&format!(
            "\n**Error**\n\n{}\n",
            truncate_chars(error.trim(), 400)
        ));
    }
    let markdown = truncate_chars(&markdown, 1800);
    let presentation = ToolPresentation::new_v2(vec![ContentBlock::Markdown { text: markdown }]);
    (content, presentation)
}

pub(crate) fn maybe_inject_session(
    state: &AppState,
    store: &TaskStore,
    task: &DelegatedTask,
    event: &TaskEvent,
) {
    let Some(session_id) = task_session_id(task) else {
        return;
    };
    let Some(injection_state) = injection_state_key(task, event) else {
        return;
    };
    let key = format!("session-state:{injection_state}");
    match store.claim_injection(&task.task_id, &key) {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            tracing::warn!(%error, task_id = %task.task_id, "failed to claim A2A session injection");
            return;
        }
    }
    let (content, presentation) = build_task_injection(task, injection_state);
    let session_key = format!("gw_{session_id}");
    if let Some(runtime) = state.session_runtimes.get(&session_key) {
        runtime.inject_task_result(task.task_id.clone(), content, presentation);
        return;
    }
    let Some(backend) = &state.session_backend else {
        return;
    };
    let synthetic_turn = format!("a2a-{}", task.task_id);
    let commit = AssistantTurnCommit {
        turn_id: &synthetic_turn,
        content: &content,
        status: "complete",
        placeholder_saved: false,
        metrics: None,
        presentation: Some(&presentation),
        timeline: None,
        enriched_user_content: None,
        compaction: None,
    };
    if let Err(error) = backend.commit_assistant_turn(&session_key, &commit) {
        tracing::warn!(%error, %session_key, task_id = %task.task_id, "failed to inject A2A task result into persisted session");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_a2a::TaskEvent;
    use clawseed_a2a::types::{Message, Part, Task, TaskState, TaskStatus};

    fn event(state: LocalTaskState) -> TaskEvent {
        TaskEvent {
            seq: 1,
            task_id: "task-1".into(),
            kind: "status".into(),
            state: Some(state),
            message: None,
            data: None,
            created_at_ms: 1,
        }
    }

    fn task(state: LocalTaskState, background: bool) -> DelegatedTask {
        let mut task = DelegatedTask::new("agent-1", "assistant");
        task.task_id = "task-1".into();
        task.remote_task_id = Some("remote-1".into());
        task.state = state;
        task.metadata = Some(json!({
            "session_id": "sess-1",
            "return_immediately": background,
            "require_approval": false,
        }));
        task
    }

    #[test]
    fn injection_selection_requires_background_task_and_actionable_state() {
        let waiting = task(LocalTaskState::WaitingInput, true);
        assert_eq!(
            injection_state_key(&waiting, &event(LocalTaskState::WaitingInput)),
            Some(LocalTaskState::WaitingInput)
        );
        let sync_task = task(LocalTaskState::Completed, false);
        assert!(injection_state_key(&sync_task, &event(LocalTaskState::Completed)).is_none());
        let working = task(LocalTaskState::Running, true);
        assert!(injection_state_key(&working, &event(LocalTaskState::Running)).is_none());
    }

    #[test]
    fn builds_bounded_content_and_markdown_presentation() {
        let mut waiting = task(LocalTaskState::WaitingInput, true);
        waiting.remote_task = Some(Task {
            id: "remote-1".into(),
            context_id: Some("ctx-1".into()),
            status: TaskStatus {
                state: TaskState::InputRequired,
                message: Some(Message::agent(vec![Part::text(
                    "Please confirm the target",
                )])),
                timestamp: None,
            },
            artifacts: Vec::new(),
            history: Vec::new(),
            metadata: None,
        });
        let (content, presentation) = build_task_injection(&waiting, LocalTaskState::WaitingInput);
        assert!(content.contains("A2A task update: needs input"));
        assert!(content.contains("Remote request: Please confirm the target"));
        assert_eq!(presentation.version, ToolPresentation::VERSION_V2);
        assert!(matches!(
            &presentation.blocks[0],
            ContentBlock::Markdown { text }
                if text.contains("A2A task needs input")
                    && text.contains("Please confirm the target")
        ));
        presentation.validate().unwrap();
    }
}
