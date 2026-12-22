use super::*;
use axum::Json;
use axum::Router;
use axum::routing::get;
use clawseed_api::tool_registry::ToolSource;
use serde_json::json;
use std::path::PathBuf;

async fn start_card_server(description: &'static str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let card = json!({
        "name": "Mock Windows Agent",
        "description": description,
        "version": "1.0.0",
        "supportedInterfaces": [{
            "url": format!("http://{addr}/a2a"),
            "protocolBinding": "JSONRPC",
            "protocolVersion": "1.0"
        }],
        "capabilities": {"streaming": true},
        "skills": [
            {"id": "assistant", "name": "Assistant", "description": "Default work"},
            {"id": "shell", "name": "Shell", "description": "Run commands"}
        ]
    });
    let app = Router::new().route(
        "/.well-known/agent-card.json",
        get(move || {
            let card = card.clone();
            async move { Json(card) }
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

fn fixture(tmp: &tempfile::TempDir) -> (AppState, PathBuf) {
    let config_path = tmp.path().join("clawseed.toml");
    let config = clawseed_config::schema::Config {
        workspace_dir: tmp.path().to_path_buf(),
        config_path: config_path.clone(),
        ..Default::default()
    };
    (test_state(config), config_path)
}

fn tool_names(state: &AppState) -> Vec<String> {
    state
        .shared_builtin_tools
        .read()
        .iter()
        .map(|tool| tool.name().to_string())
        .collect()
}

#[tokio::test]
async fn a2a_agent_crud_persists_card_and_syncs_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let (state, config_path) = fixture(&tmp);
    let card_url = start_card_server("Windows test host").await;

    let response = handle_api_a2a_agent_add(
        State(state.clone()),
        HeaderMap::new(),
        Json(CreateA2aAgentRequest {
            id: Some("win-1".into()),
            name: Some("Windows".into()),
            agent_card_url: card_url.clone(),
            trust_level: Some("personal".into()),
            allowed_skills: Some(vec!["assistant".into()]),
            auth_profile: None,
            max_task_secs: Some(60),
        }),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let created = response_json(response).await;
    assert_eq!(created["agent"]["id"], "win-1");
    assert_eq!(created["agent"]["card"]["name"], "Mock Windows Agent");
    assert_eq!(
        created["agent"]["card"]["skills"].as_array().unwrap().len(),
        2
    );

    {
        let config = state.config.lock();
        assert!(config.a2a.enabled);
        assert_eq!(config.a2a.agents.len(), 1);
        assert_eq!(config.a2a.agents[0].id, "win-1");
        assert!(
            config.a2a.agents[0]
                .allowed_skills
                .contains(&"assistant".to_string())
        );
        assert!(
            config
                .a2a
                .allow_private_hosts
                .iter()
                .any(|host| host == "127.0.0.1")
        );
    }
    assert!(config_path.exists());
    assert!(tmp.path().join("gateway/a2a_cards.json").exists());

    let names = tool_names(&state);
    assert!(names.contains(&"a2a_list_agents".to_string()));
    assert!(names.contains(&"a2a_call".to_string()));
    assert_eq!(
        state
            .tool_registry
            .get_entry("a2a_call")
            .map(|entry| entry.source),
        Some(ToolSource::A2a)
    );
    assert!(state.tools_epoch.load(std::sync::atomic::Ordering::Acquire) > 0);

    // List returns the persisted card snapshot.
    let list = response_json(
        handle_api_a2a_agents_list(State(state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    assert_eq!(list["enabled"], true);
    assert_eq!(list["agents"][0]["id"], "win-1");
    assert_eq!(list["agents"][0]["card"]["version"], "1.0.0");
    assert!(list["auth_profiles"].is_array());

    // Duplicate explicit id is rejected.
    let duplicate = handle_api_a2a_agent_add(
        State(state.clone()),
        HeaderMap::new(),
        Json(CreateA2aAgentRequest {
            id: Some("win-1".into()),
            name: None,
            agent_card_url: card_url.clone(),
            trust_level: None,
            allowed_skills: None,
            auth_profile: None,
            max_task_secs: None,
        }),
    )
    .await
    .into_response();
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);

    // Unknown auth profile is rejected.
    let bad_profile = handle_api_a2a_agent_add(
        State(state.clone()),
        HeaderMap::new(),
        Json(CreateA2aAgentRequest {
            id: Some("win-2".into()),
            name: None,
            agent_card_url: card_url.clone(),
            trust_level: None,
            allowed_skills: None,
            auth_profile: Some("missing-profile".into()),
            max_task_secs: None,
        }),
    )
    .await
    .into_response();
    assert_eq!(bad_profile.status(), StatusCode::BAD_REQUEST);

    // PATCH updates metadata and allowed skills.
    let patched = handle_api_a2a_agent_update(
        State(state.clone()),
        HeaderMap::new(),
        Path("win-1".into()),
        Json(UpdateA2aAgentRequest {
            name: Some("Windows Workstation".into()),
            trust_level: Some("organization".into()),
            allowed_skills: Some(vec!["shell".into()]),
            auth_profile: None,
            max_task_secs: Some(120),
        }),
    )
    .await
    .into_response();
    assert_eq!(patched.status(), StatusCode::OK);
    let patched = response_json(patched).await;
    assert_eq!(patched["agent"]["name"], "Windows Workstation");
    assert_eq!(patched["agent"]["allowed_skills"][0], "shell");

    let unknown_skill = handle_api_a2a_agent_update(
        State(state.clone()),
        HeaderMap::new(),
        Path("win-1".into()),
        Json(UpdateA2aAgentRequest {
            allowed_skills: Some(vec!["not-on-card".into()]),
            ..UpdateA2aAgentRequest::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(unknown_skill.status(), StatusCode::BAD_REQUEST);

    // Refresh fetches the card again and keeps the snapshot.
    let refreshed =
        handle_api_a2a_agent_refresh(State(state.clone()), HeaderMap::new(), Path("win-1".into()))
            .await
            .into_response();
    assert_eq!(refreshed.status(), StatusCode::OK);
    let refreshed = response_json(refreshed).await;
    assert_eq!(refreshed["agent"]["card"]["name"], "Mock Windows Agent");

    // A fresh state read from disk still sees the agent and card snapshot.
    let reloaded_config = clawseed_config::schema::Config::from_file(&config_path).unwrap();
    let reloaded_state = test_state(reloaded_config);
    let list = response_json(
        handle_api_a2a_agents_list(State(reloaded_state), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    assert_eq!(list["agents"].as_array().unwrap().len(), 1);
    assert_eq!(list["agents"][0]["card"]["name"], "Mock Windows Agent");
    assert_eq!(list["agents"][0]["name"], "Windows Workstation");

    // DELETE removes agent, card snapshot, and A2A tools.
    let deleted =
        handle_api_a2a_agent_delete(State(state.clone()), HeaderMap::new(), Path("win-1".into()))
            .await
            .into_response();
    assert_eq!(deleted.status(), StatusCode::OK);
    assert!(state.config.lock().a2a.agents.is_empty());
    assert!(!tool_names(&state).contains(&"a2a_call".to_string()));
    assert!(state.tool_registry.get_entry("a2a_call").is_none());
    let cache: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(tmp.path().join("gateway/a2a_cards.json")).unwrap(),
    )
    .unwrap();
    assert!(cache["cards"].get("win-1").is_none());
}

#[tokio::test]
async fn a2a_task_api_lists_details_cancels_and_continues() {
    use axum::extract::Query;
    use axum::routing::post;
    use clawseed_a2a::{ApprovalInfo, DelegatedTask, LocalTaskState, TaskStore};
    use clawseed_config::schema::{A2aAgentConfig, A2aConfig};

    let tmp = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let card = json!({
        "name": "Mock Agent",
        "description": "Test",
        "version": "1.0.0",
        "supportedInterfaces": [{
            "url": format!("http://{addr}/a2a"),
            "protocolBinding": "JSONRPC",
            "protocolVersion": "1.0"
        }],
        "capabilities": {"streaming": false},
        "skills": [{"id": "assistant", "name": "Assistant", "description": "Default"}]
    });
    let card_route = card.clone();
    let app = Router::new()
        .route(
            "/.well-known/agent-card.json",
            get(move || {
                let card = card_route.clone();
                async move { Json(card) }
            }),
        )
        .route(
            "/a2a",
            post(|Json(body): Json<serde_json::Value>| async move {
                let method = body["method"].as_str().unwrap_or_default();
                let result = match method {
                    "SendMessage" => json!({
                        "task": {
                            "id": "remote-cont",
                            "contextId": "ctx-1",
                            "status": {"state": "TASK_STATE_COMPLETED"},
                            "artifacts": [{
                                "artifactId": "a1",
                                "name": "result",
                                "parts": [{"text": "continued"}]
                            }]
                        }
                    }),
                    "GetTask" => json!({
                        "id": "remote-cont",
                        "contextId": "ctx-1",
                        "status": {"state": "TASK_STATE_COMPLETED"},
                        "artifacts": [{
                            "artifactId": "a1",
                            "name": "result",
                            "parts": [{"text": "continued"}]
                        }]
                    }),
                    _ => json!({}),
                };
                Json(json!({"jsonrpc": "2.0", "id": "1", "result": result}))
            }),
        );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let config = clawseed_config::schema::Config {
        workspace_dir: tmp.path().to_path_buf(),
        config_path: tmp.path().join("clawseed.toml"),
        a2a: A2aConfig {
            enabled: true,
            allow_private_hosts: vec!["127.0.0.1".into()],
            agents: vec![A2aAgentConfig {
                id: "mock".into(),
                name: "Mock".into(),
                agent_card_url: format!("http://{addr}"),
                allowed_skills: vec!["assistant".into()],
                max_task_secs: 5,
                ..A2aAgentConfig::default()
            }],
            ..A2aConfig::default()
        },
        ..Default::default()
    };
    let state = test_state(config);
    let store = TaskStore::open_in_workspace(tmp.path()).unwrap();
    let mut waiting = DelegatedTask::new("mock", "assistant");
    waiting.state = LocalTaskState::WaitingInput;
    waiting.remote_task_id = Some("remote-cont".into());
    waiting.context_id = Some("ctx-1".into());
    waiting.updated_at_ms = 100;
    store.save_task(&waiting).unwrap();
    store
        .append_event(&waiting.task_id, "created", Some(waiting.state), None, None)
        .unwrap();
    let mut cancel_local = DelegatedTask::new("mock", "assistant");
    cancel_local.state = LocalTaskState::Running;
    store.save_task(&cancel_local).unwrap();
    let mut approval = DelegatedTask::new("mock", "assistant");
    approval.state = LocalTaskState::NeedsApproval;
    approval.metadata = Some(json!({
        "message": "approve this task",
        "return_immediately": false
    }));
    store.save_task(&approval).unwrap();
    let mut rejected = DelegatedTask::new("mock", "assistant");
    rejected.state = LocalTaskState::NeedsApproval;
    rejected.metadata = Some(json!({
        "message": "reject this task",
        "return_immediately": false
    }));
    store.save_task(&rejected).unwrap();
    let mut bound = DelegatedTask::new("mock", "assistant");
    bound.state = LocalTaskState::NeedsApproval;
    bound.metadata = Some(json!({
        "message": "bound approval task",
        "return_immediately": false
    }));
    bound.approval = Some(ApprovalInfo {
        nonce: "nonce-bound".into(),
        action_summary: "Send bound task".into(),
        agent_id: "mock".into(),
        skill: "assistant".into(),
        expires_at_ms: u64::MAX / 2,
        decided_at_ms: None,
        decision: None,
        reason: None,
    });
    store.save_task(&bound).unwrap();
    let mut expired = DelegatedTask::new("mock", "assistant");
    expired.state = LocalTaskState::NeedsApproval;
    expired.metadata = Some(json!({
        "message": "expired approval task",
        "return_immediately": false
    }));
    expired.approval = Some(ApprovalInfo {
        nonce: "nonce-expired".into(),
        action_summary: "Send expired task".into(),
        agent_id: "mock".into(),
        skill: "assistant".into(),
        expires_at_ms: 1,
        decided_at_ms: None,
        decision: None,
        reason: None,
    });
    store.save_task(&expired).unwrap();
    let mut active_local = DelegatedTask::new("mock", "assistant");
    active_local.state = LocalTaskState::Running;
    store.save_task(&active_local).unwrap();
    let mut old_terminal = DelegatedTask::new("mock", "assistant");
    old_terminal.state = LocalTaskState::Completed;
    old_terminal.updated_at_ms = 1;
    store.save_task(&old_terminal).unwrap();

    let list = response_json(
        handle_api_a2a_tasks_list(
            State(state.clone()),
            HeaderMap::new(),
            Query(TaskListQuery {
                limit: Some(10),
                offset: None,
                active: None,
                state: None,
                agent: None,
            }),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(list["tasks"].as_array().unwrap().len(), 8);
    assert_eq!(list["total"], 8);

    let detail = response_json(
        handle_api_a2a_task_get(
            State(state.clone()),
            HeaderMap::new(),
            Path(waiting.task_id.clone()),
            Query(TaskEventsQuery::default()),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(detail["task"]["task_id"], waiting.task_id);
    assert_eq!(detail["events"].as_array().unwrap().len(), 1);

    let continued = handle_api_a2a_task_input(
        State(state.clone()),
        HeaderMap::new(),
        Path(waiting.task_id.clone()),
        Json(TaskInputRequest {
            message: "my answer".into(),
            auth_retry: false,
        }),
    )
    .await
    .into_response();
    assert_eq!(continued.status(), StatusCode::OK);
    let continued = response_json(continued).await;
    assert_eq!(continued["task"]["state"], "completed");
    assert!(
        continued["task"]["result_text"]
            .as_str()
            .unwrap_or_default()
            .contains("continued")
    );
    let events = store.list_events(&waiting.task_id, None).unwrap();
    assert!(events.iter().any(|event| event.kind == "continuing"));
    assert!(events.iter().any(|event| event.kind == "status"));

    let canceled = handle_api_a2a_task_cancel(
        State(state.clone()),
        HeaderMap::new(),
        Path(cancel_local.task_id.clone()),
    )
    .await
    .into_response();
    assert_eq!(canceled.status(), StatusCode::OK);
    let canceled = response_json(canceled).await;
    assert_eq!(canceled["task"]["state"], "canceled");

    let invalid_input = handle_api_a2a_task_input(
        State(state.clone()),
        HeaderMap::new(),
        Path(cancel_local.task_id.clone()),
        Json(TaskInputRequest {
            message: "late".into(),
            auth_retry: false,
        }),
    )
    .await
    .into_response();
    assert_eq!(invalid_input.status(), StatusCode::BAD_REQUEST);

    let approved = handle_api_a2a_task_approve(
        State(state.clone()),
        HeaderMap::new(),
        Path(approval.task_id.clone()),
        Json(TaskApproveRequest::default()),
    )
    .await
    .into_response();
    assert_eq!(approved.status(), StatusCode::OK);
    let approved = response_json(approved).await;
    assert_eq!(approved["task"]["state"], "completed");
    assert!(
        approved["task"]["result_text"]
            .as_str()
            .unwrap_or_default()
            .contains("continued")
    );
    let approved_events = store.list_events(&approval.task_id, None).unwrap();
    assert!(approved_events.iter().any(|event| event.kind == "approved"));

    let rejected_response = handle_api_a2a_task_reject(
        State(state.clone()),
        HeaderMap::new(),
        Path(rejected.task_id.clone()),
        Json(TaskRejectRequest {
            reason: Some("user declined".into()),
            nonce: None,
        }),
    )
    .await
    .into_response();
    assert_eq!(rejected_response.status(), StatusCode::OK);
    let rejected_json = response_json(rejected_response).await;
    assert_eq!(rejected_json["task"]["state"], "rejected");
    assert_eq!(rejected_json["task"]["last_error"], "user declined");

    let approve_rejected = handle_api_a2a_task_approve(
        State(state.clone()),
        HeaderMap::new(),
        Path(rejected.task_id.clone()),
        Json(TaskApproveRequest::default()),
    )
    .await
    .into_response();
    assert_eq!(approve_rejected.status(), StatusCode::BAD_REQUEST);

    // Approval nonce binding: missing/wrong nonce rejected, correct nonce allowed.
    let missing_nonce = handle_api_a2a_task_approve(
        State(state.clone()),
        HeaderMap::new(),
        Path(bound.task_id.clone()),
        Json(TaskApproveRequest::default()),
    )
    .await
    .into_response();
    assert_eq!(missing_nonce.status(), StatusCode::BAD_REQUEST);
    let wrong_nonce = handle_api_a2a_task_approve(
        State(state.clone()),
        HeaderMap::new(),
        Path(bound.task_id.clone()),
        Json(TaskApproveRequest {
            nonce: Some("wrong".into()),
        }),
    )
    .await
    .into_response();
    assert_eq!(wrong_nonce.status(), StatusCode::BAD_REQUEST);
    let bound_approved = handle_api_a2a_task_approve(
        State(state.clone()),
        HeaderMap::new(),
        Path(bound.task_id.clone()),
        Json(TaskApproveRequest {
            nonce: Some("nonce-bound".into()),
        }),
    )
    .await
    .into_response();
    assert_eq!(bound_approved.status(), StatusCode::OK);
    let bound_json = response_json(bound_approved).await;
    assert_eq!(bound_json["task"]["state"], "completed");
    assert_eq!(bound_json["task"]["approval"]["decision"], "approved");
    assert!(bound_json["task"]["approval"]["decided_at_ms"].is_number());

    // Expired approval transitions to expired and is rejected.
    let expired_response = handle_api_a2a_task_approve(
        State(state.clone()),
        HeaderMap::new(),
        Path(expired.task_id.clone()),
        Json(TaskApproveRequest {
            nonce: Some("nonce-expired".into()),
        }),
    )
    .await
    .into_response();
    assert_eq!(expired_response.status(), StatusCode::BAD_REQUEST);
    let expired_task = store.get_task(&expired.task_id).unwrap().unwrap();
    assert_eq!(expired_task.state, LocalTaskState::Expired);

    // Pagination + state/agent filters.
    let filtered = response_json(
        handle_api_a2a_tasks_list(
            State(state.clone()),
            HeaderMap::new(),
            Query(TaskListQuery {
                limit: Some(1),
                offset: Some(0),
                active: None,
                state: Some("completed".into()),
                agent: Some("mock".into()),
            }),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(filtered["tasks"].as_array().unwrap().len(), 1);
    assert!(filtered["total"].as_u64().unwrap() >= 2);
    assert_eq!(filtered["tasks"][0]["state"], "completed");

    // Active task cannot be deleted; terminal task can.
    let delete_active = handle_api_a2a_task_delete(
        State(state.clone()),
        HeaderMap::new(),
        Path(active_local.task_id.clone()),
    )
    .await
    .into_response();
    assert_eq!(delete_active.status(), StatusCode::BAD_REQUEST);
    let delete_terminal = handle_api_a2a_task_delete(
        State(state.clone()),
        HeaderMap::new(),
        Path(cancel_local.task_id.clone()),
    )
    .await
    .into_response();
    assert_eq!(delete_terminal.status(), StatusCode::OK);
    assert!(store.get_task(&cancel_local.task_id).unwrap().is_none());
    let delete_again = handle_api_a2a_task_delete(
        State(state.clone()),
        HeaderMap::new(),
        Path(cancel_local.task_id.clone()),
    )
    .await
    .into_response();
    assert_eq!(delete_again.status(), StatusCode::NOT_FOUND);

    // Prune old terminal tasks.
    let pruned = response_json(
        handle_api_a2a_tasks_prune(
            State(state.clone()),
            HeaderMap::new(),
            Json(TaskPruneRequest {
                older_than_days: Some(7),
            }),
        )
        .await
        .into_response(),
    )
    .await;
    assert!(pruned["deleted"].as_u64().unwrap() >= 1);
    assert!(store.get_task(&old_terminal.task_id).unwrap().is_none());

    let missing = handle_api_a2a_task_get(
        State(state),
        HeaderMap::new(),
        Path("missing-task".into()),
        Query(TaskEventsQuery::default()),
    )
    .await
    .into_response();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn background_task_result_is_injected_once_into_session_history() {
    use crate::session_sqlite::SqliteSessionBackend;
    use clawseed_a2a::types::{Message, Part, Task, TaskState, TaskStatus};
    use clawseed_a2a::{DelegatedTask, LocalTaskState, TaskEvent, TaskStore};

    let tmp = tempfile::tempdir().unwrap();
    let config = clawseed_config::schema::Config {
        workspace_dir: tmp.path().to_path_buf(),
        ..Default::default()
    };
    let mut state = test_state(config);
    state.session_backend = Some(Arc::new(SqliteSessionBackend::new(tmp.path()).unwrap()));

    let store = TaskStore::open_in_workspace(tmp.path()).unwrap();
    let mut task = DelegatedTask::new("remote-1", "assistant");
    task.remote_task_id = Some("remote-task".into());
    task.state = LocalTaskState::WaitingInput;
    task.metadata = Some(json!({
        "session_id": "sess-inject",
        "return_immediately": true,
        "require_approval": false,
    }));
    task.remote_task = Some(Task {
        id: "remote-task".into(),
        context_id: Some("ctx-1".into()),
        status: TaskStatus {
            state: TaskState::InputRequired,
            message: Some(Message::agent(vec![Part::text("need confirmation")])),
            timestamp: None,
        },
        artifacts: Vec::new(),
        history: Vec::new(),
        metadata: None,
    });
    store.save_task(&task).unwrap();
    let event = TaskEvent {
        seq: 1,
        task_id: task.task_id.clone(),
        kind: "status".into(),
        state: Some(LocalTaskState::WaitingInput),
        message: Some("TASK_STATE_INPUT_REQUIRED".into()),
        data: None,
        created_at_ms: 1,
    };
    crate::a2a_runtime::maybe_inject_session(&state, &store, &task, &event);
    crate::a2a_runtime::maybe_inject_session(&state, &store, &task, &event);

    let backend = state.session_backend.as_ref().unwrap();
    let history = backend.load_with_presentations("gw_sess-inject");
    let injected: Vec<_> = history
        .iter()
        .filter(|message| message.role == "assistant")
        .collect();
    assert_eq!(injected.len(), 1);
    assert!(injected[0].content.contains("needs input"));
    assert!(injected[0].content.contains("need confirmation"));
    assert!(injected[0].presentation.is_some());
}
