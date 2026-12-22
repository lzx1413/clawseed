//! Gateway-side durable task runtime for delegated A2A tasks.

use std::sync::Arc;

use clawseed_a2a::{
    A2aClient, A2aError, DelegatedTask, LocalTaskState, SendMessageConfiguration,
    SendMessageRequest, TaskEvent, TaskStore, ensure_task_watcher, register_event_callback,
};
use serde_json::json;
use uuid::Uuid;

use crate::AppState;

/// Shared runtime view over the workspace A2A task store and current client.
pub struct A2aTaskRuntime {
    pub store: Arc<TaskStore>,
    client: Arc<A2aClient>,
    event_tx: tokio::sync::broadcast::Sender<serde_json::Value>,
}

impl A2aTaskRuntime {
    /// Build a runtime from the gateway's current configuration and register
    /// the gateway event callback used by background task watchers.
    pub fn ensure(state: &AppState) -> Result<Arc<Self>, A2aError> {
        let config = state.config.lock().clone();
        let store = Arc::new(TaskStore::open_in_workspace(&config.workspace_dir)?);
        let client = Arc::new(A2aClient::new(config.a2a.clone())?);
        let event_tx = state.event_tx.clone();
        register_event_callback(
            store.path(),
            Arc::new(move |task: &DelegatedTask, event: &TaskEvent| {
                let _ = event_tx.send(json!({
                    "type": "a2a_task_update",
                    "task": task,
                    "event": event,
                }));
            }),
        );
        let runtime = Arc::new(Self {
            store,
            client,
            event_tx: state.event_tx.clone(),
        });
        runtime.recover_watchers();
        Ok(runtime)
    }

    fn emit(&self, task: &DelegatedTask, event: &TaskEvent) {
        let _ = self.event_tx.send(json!({
            "type": "a2a_task_update",
            "task": task,
            "event": event,
        }));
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
