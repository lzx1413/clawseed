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
    use clawseed_a2a::{DelegatedTask, LocalTaskState, TaskStore};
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

    let list = response_json(
        handle_api_a2a_tasks_list(
            State(state.clone()),
            HeaderMap::new(),
            Query(TaskListQuery {
                limit: Some(10),
                active: None,
            }),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(list["tasks"].as_array().unwrap().len(), 4);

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
    )
    .await
    .into_response();
    assert_eq!(approve_rejected.status(), StatusCode::BAD_REQUEST);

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
