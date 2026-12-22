use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clawseed_a2a::{
    A2A_CALL_TOOL, A2aClient, LocalTaskState, TaskStore, a2a_tools, ensure_task_watcher,
};
use clawseed_api::tool_context::{ToolApprovalPrompt, ToolApprovalRequester, ToolContext};
use clawseed_config::schema::{A2aAgentConfig, A2aConfig};
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Ctx {
    workspace: PathBuf,
    approval: Option<Arc<dyn ToolApprovalRequester>>,
}

impl Ctx {
    fn new(path: impl AsRef<Path>) -> Self {
        Self {
            workspace: path.as_ref().to_path_buf(),
            approval: None,
        }
    }

    fn with_approval(mut self, requester: Arc<dyn ToolApprovalRequester>) -> Self {
        self.approval = Some(requester);
        self
    }
}

impl ToolContext for Ctx {
    fn workspace_dir(&self) -> &Path {
        &self.workspace
    }

    fn approval_requester(&self) -> Option<Arc<dyn ToolApprovalRequester>> {
        self.approval.clone()
    }
}

struct FixedApproval(bool);

#[async_trait::async_trait]
impl ToolApprovalRequester for FixedApproval {
    async fn request_approval(&self, _prompt: ToolApprovalPrompt) -> Result<bool, String> {
        Ok(self.0)
    }
}

fn card(server: &MockServer) -> Value {
    json!({
        "name": "Remote Agent",
        "description": "Test agent",
        "version": "1.0.0",
        "supportedInterfaces": [{
            "url": format!("{}/a2a", server.uri()),
            "protocolBinding": "JSONRPC",
            "protocolVersion": "1.0"
        }],
        "capabilities": {"streaming": false},
        "skills": [{"id": "assistant", "name": "Assistant", "description": "Test"}]
    })
}

fn config_for(server: &MockServer) -> A2aConfig {
    A2aConfig {
        enabled: true,
        allow_private_hosts: vec!["127.0.0.1".into()],
        agents: vec![A2aAgentConfig {
            id: "remote-1".into(),
            name: "Remote".into(),
            agent_card_url: server.uri(),
            allowed_skills: vec!["assistant".into()],
            max_task_secs: 5,
            ..A2aAgentConfig::default()
        }],
        ..A2aConfig::default()
    }
}

async fn wait_for_state(
    store: &TaskStore,
    task_id: &str,
    expected: LocalTaskState,
) -> clawseed_a2a::DelegatedTask {
    for _ in 0..40 {
        if let Some(task) = store.get_task(task_id).unwrap()
            && task.state == expected
        {
            return task;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("task {task_id} did not reach {expected:?}");
}

#[tokio::test]
async fn watcher_uses_get_task_fallback_to_complete_local_task() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/.well-known/agent-card.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(card(&server)))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "GetTask"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "id": "remote-9",
                "contextId": "ctx-9",
                "status": {"state": "TASK_STATE_COMPLETED"},
                "artifacts": [{"artifactId": "a1", "name": "result", "parts": [{"text": "remote done"}]}]
            }
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(TaskStore::open_in_workspace(dir.path()).unwrap());
    let config = config_for(&server);
    let client = A2aClient::new(config.clone()).unwrap();
    let agent = config.agents[0].clone();
    let mut local = clawseed_a2a::DelegatedTask::new("remote-1", "assistant");
    local.state = LocalTaskState::Running;
    local.remote_task_id = Some("remote-9".into());
    local.context_id = Some("ctx-9".into());
    store.save_task(&local).unwrap();

    ensure_task_watcher(
        Arc::clone(&store),
        client.into(),
        agent.clone(),
        local.task_id.clone(),
    );
    let completed = wait_for_state(&store, &local.task_id, LocalTaskState::Completed).await;
    assert_eq!(
        completed.result_text.as_deref(),
        Some("result:\nremote done")
    );
    let events = store.list_events(&local.task_id, None).unwrap();
    assert!(events.iter().any(|event| event.kind == "status"));
}

#[tokio::test]
async fn a2a_call_return_immediately_persists_and_watches_task() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/.well-known/agent-card.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(card(&server)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "SendMessage"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "task": {
                    "id": "remote-10",
                    "contextId": "ctx-10",
                    "status": {"state": "TASK_STATE_WORKING"},
                    "history": []
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "GetTask"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "id": "remote-10",
                "contextId": "ctx-10",
                "status": {
                    "state": "TASK_STATE_COMPLETED",
                    "message": {"messageId": "m1", "role": "ROLE_AGENT", "parts": [{"text": "done"}]}
                },
                "artifacts": [{"artifactId": "a1", "name": "result", "parts": [{"text": "done"}]}]
            }
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let config = config_for(&server);
    let tools = a2a_tools(&config);
    let tool = tools
        .iter()
        .find(|tool| tool.name() == A2A_CALL_TOOL)
        .unwrap();
    let ctx = Ctx::new(dir.path());
    let result = tool
        .execute(
            json!({
                "agent": "remote-1",
                "skill": "assistant",
                "message": "long running task",
                "request_id": "stable-req-1",
                "return_immediately": true
            }),
            &ctx,
        )
        .await
        .unwrap();
    assert!(result.success);
    assert!(result.output.contains("A2A task TASK_STATE_WORKING"));

    let store = TaskStore::open_in_workspace(dir.path()).unwrap();
    let tasks = store.list_tasks(10).unwrap();
    assert_eq!(tasks.len(), 1);
    let completed = wait_for_state(&store, &tasks[0].task_id, LocalTaskState::Completed).await;
    assert_eq!(completed.remote_task_id.as_deref(), Some("remote-10"));
    assert!(completed.result_text.unwrap_or_default().contains("done"));
    let events = store.list_events(&completed.task_id, None).unwrap();
    let kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    assert!(kinds.contains(&"created"));
    assert!(kinds.contains(&"sending"));
    assert!(kinds.contains(&"status"));
    assert!(
        events
            .iter()
            .any(|event| { event.message.as_deref() == Some("TASK_STATE_COMPLETED") })
    );

    // Retrying with the same request_id reuses the persisted task and result
    // without sending a second SendMessage.
    let retry = tool
        .execute(
            json!({
                "agent": "remote-1",
                "skill": "assistant",
                "message": "long running task",
                "request_id": "stable-req-1"
            }),
            &ctx,
        )
        .await
        .unwrap();
    assert!(retry.success);
    assert!(retry.output.contains("A2A task TASK_STATE_COMPLETED"));
    assert_eq!(store.list_tasks(10).unwrap().len(), 1);
}

#[tokio::test]
async fn watcher_follows_subscribe_sse_progress_and_terminal_event() {
    let server = MockServer::start().await;
    let mut streaming_card = card(&server);
    streaming_card["capabilities"]["streaming"] = json!(true);
    Mock::given(method("GET"))
        .and(path("/.well-known/agent-card.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(streaming_card))
        .mount(&server)
        .await;
    let progress = json!({
        "jsonrpc": "2.0",
        "id": "1",
        "result": {
            "statusUpdate": {
                "taskId": "remote-sse",
                "contextId": "ctx-sse",
                "status": {"state": "TASK_STATE_WORKING"},
                "metadata": {"progress": {"kind": "tool_call", "message": "shell"}}
            }
        }
    });
    let completed = json!({
        "jsonrpc": "2.0",
        "id": "1",
        "result": {
            "statusUpdate": {
                "taskId": "remote-sse",
                "contextId": "ctx-sse",
                "status": {
                    "state": "TASK_STATE_COMPLETED",
                    "message": {
                        "messageId": "m1",
                        "role": "ROLE_AGENT",
                        "parts": [{"text": "finished"}]
                    }
                }
            }
        }
    });
    let sse = format!("data: {progress}\n\ndata: {completed}\n\n");
    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "SubscribeToTask"})))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(TaskStore::open_in_workspace(dir.path()).unwrap());
    let config = config_for(&server);
    let client = A2aClient::new(config.clone()).unwrap();
    let agent = config.agents[0].clone();
    let mut local = clawseed_a2a::DelegatedTask::new("remote-1", "assistant");
    local.state = LocalTaskState::Running;
    local.remote_task_id = Some("remote-sse".into());
    local.context_id = Some("ctx-sse".into());
    store.save_task(&local).unwrap();

    ensure_task_watcher(
        Arc::clone(&store),
        client.into(),
        agent,
        local.task_id.clone(),
    );
    let completed = wait_for_state(&store, &local.task_id, LocalTaskState::Completed).await;
    assert_eq!(completed.progress, None);
    assert!(
        completed
            .result_text
            .unwrap_or_default()
            .contains("finished")
    );
    let events = store.list_events(&local.task_id, None).unwrap();
    assert!(
        events.iter().any(|event| event.kind == "progress"
            && event.message.as_deref() == Some("tool_call: shell"))
    );
    assert!(
        events
            .iter()
            .any(|event| event.message.as_deref() == Some("TASK_STATE_COMPLETED"))
    );
}

#[tokio::test]
async fn a2a_call_require_approval_pauses_before_remote_send() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/.well-known/agent-card.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(card(&server)))
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let config = config_for(&server);
    let tools = a2a_tools(&config);
    let tool = tools
        .iter()
        .find(|tool| tool.name() == A2A_CALL_TOOL)
        .unwrap();
    let ctx = Ctx::new(dir.path());
    let result = tool
        .execute(
            json!({
                "agent": "remote-1",
                "skill": "assistant",
                "message": "needs local approval",
                "require_approval": true
            }),
            &ctx,
        )
        .await
        .unwrap();
    assert!(result.success);
    assert!(result.output.contains("A2A task needs_approval"));
    assert!(result.output.contains("local_task_id:"));

    let store = TaskStore::open_in_workspace(dir.path()).unwrap();
    let tasks = store.list_tasks(10).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, LocalTaskState::NeedsApproval);
    assert!(tasks[0].remote_task_id.is_none());
    let metadata = tasks[0].metadata.as_ref().unwrap();
    assert_eq!(metadata["message"], "needs local approval");
    let approval = tasks[0].approval.as_ref().expect("approval record");
    assert!(!approval.nonce.is_empty());
    assert!(approval.action_summary.contains("remote-1"));
    assert!(approval.action_summary.contains("needs local approval"));
    assert!(approval.expires_at_ms > 0);
    assert!(approval.decided_at_ms.is_none());
    assert!(approval.decision.is_none());
    let events = store.list_events(&tasks[0].task_id, None).unwrap();
    let approval_event = events
        .iter()
        .find(|event| event.kind == "approval_required")
        .expect("approval_required event");
    let data = approval_event.data.as_ref().unwrap();
    assert_eq!(data["approval"]["nonce"], approval.nonce);
}

#[tokio::test]
async fn a2a_call_approval_prompt_allows_and_sends() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/.well-known/agent-card.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(card(&server)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "SendMessage"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "task": {
                    "id": "remote-approved",
                    "contextId": "ctx-approved",
                    "status": {"state": "TASK_STATE_COMPLETED"},
                    "artifacts": [{"artifactId": "a1", "name": "result", "parts": [{"text": "approved done"}]}]
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let config = config_for(&server);
    let tools = a2a_tools(&config);
    let tool = tools
        .iter()
        .find(|tool| tool.name() == A2A_CALL_TOOL)
        .unwrap();
    let ctx = Ctx::new(dir.path()).with_approval(Arc::new(FixedApproval(true)));
    let result = tool
        .execute(
            json!({
                "agent": "remote-1",
                "skill": "assistant",
                "message": "approved task",
                "require_approval": true
            }),
            &ctx,
        )
        .await
        .unwrap();
    assert!(result.success);
    assert!(result.output.contains("A2A task TASK_STATE_COMPLETED"));
    assert!(result.output.contains("approved done"));

    let store = TaskStore::open_in_workspace(dir.path()).unwrap();
    let tasks = store.list_tasks(10).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, LocalTaskState::Completed);
    assert_eq!(tasks[0].remote_task_id.as_deref(), Some("remote-approved"));
    let approval = tasks[0].approval.as_ref().unwrap();
    assert_eq!(approval.decision.as_deref(), Some("approved"));
    assert!(approval.decided_at_ms.is_some());
    let events = store.list_events(&tasks[0].task_id, None).unwrap();
    let kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    assert!(kinds.contains(&"approval_required"));
    assert!(kinds.contains(&"approved"));
    assert!(kinds.contains(&"sending"));
    assert!(kinds.contains(&"status"));
}

#[tokio::test]
async fn a2a_call_approval_prompt_decline_never_contacts_remote() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/.well-known/agent-card.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(card(&server)))
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let config = config_for(&server);
    let tools = a2a_tools(&config);
    let tool = tools
        .iter()
        .find(|tool| tool.name() == A2A_CALL_TOOL)
        .unwrap();
    let ctx = Ctx::new(dir.path()).with_approval(Arc::new(FixedApproval(false)));
    let result = tool
        .execute(
            json!({
                "agent": "remote-1",
                "skill": "assistant",
                "message": "denied task",
                "require_approval": true
            }),
            &ctx,
        )
        .await
        .unwrap();
    assert!(!result.success);
    assert!(result.output.contains("policy_denied"));

    let store = TaskStore::open_in_workspace(dir.path()).unwrap();
    let tasks = store.list_tasks(10).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, LocalTaskState::Rejected);
    assert!(tasks[0].remote_task_id.is_none());
    let approval = tasks[0].approval.as_ref().unwrap();
    assert_eq!(approval.decision.as_deref(), Some("rejected"));
    let events = store.list_events(&tasks[0].task_id, None).unwrap();
    assert!(events.iter().any(|event| event.kind == "rejected"));
    assert!(!events.iter().any(|event| event.kind == "sending"));
}
