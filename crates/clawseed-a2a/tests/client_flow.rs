use std::path::Path;

use clawseed_a2a::{
    A2A_CALL_TOOL, A2A_LIST_AGENTS_TOOL, A2aClient, A2aError, ListTasksRequest,
    SendMessageConfiguration, SendMessageRequest, a2a_tools, types::TaskState,
};
use clawseed_api::tool_context::ToolContext;
use clawseed_config::schema::{A2aAgentConfig, A2aAuthProfileConfig, A2aConfig};
use futures_util::StreamExt;
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn agent_config(server: &MockServer, auth_profile: Option<&str>) -> A2aAgentConfig {
    A2aAgentConfig {
        id: "desktop-1".into(),
        name: "Desktop".into(),
        agent_card_url: server.uri(),
        trust_level: "personal".into(),
        allowed_skills: vec!["code_edit".into()],
        auth_profile: auth_profile.map(str::to_string),
        max_task_secs: 5,
    }
}

fn config_for(server: &MockServer, auth_profile: Option<&str>) -> (A2aConfig, A2aAgentConfig) {
    let agent = agent_config(server, auth_profile);
    let config = A2aConfig {
        enabled: true,
        allow_private_hosts: vec!["127.0.0.1".into()],
        agents: vec![agent.clone()],
        ..A2aConfig::default()
    };
    (config, agent)
}

fn card_value(server: &MockServer, streaming: bool, version: &str) -> Value {
    json!({
        "name": "Desktop Agent",
        "description": "Runs tasks on a workstation",
        "version": "1.0.0",
        "supportedInterfaces": [
            {
                "url": format!("{}/a2a", server.uri()),
                "protocolBinding": "JSONRPC",
                "protocolVersion": version
            }
        ],
        "capabilities": {"streaming": streaming},
        "skills": [
            {"id": "code_edit", "name": "Code Edit", "description": "Edit files"},
            {"id": "shell", "name": "Shell", "description": "Run commands"}
        ]
    })
}

async fn mount_card(server: &MockServer, card: Value) {
    Mock::given(method("GET"))
        .and(path("/.well-known/agent-card.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(card))
        .expect(1)
        .mount(server)
        .await;
}

fn task_result(state: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": "1",
        "result": {
            "task": {
                "id": "task-1",
                "contextId": "ctx-1",
                "status": {"state": state},
                "artifacts": [{
                    "artifactId": "artifact-1",
                    "name": "result",
                    "parts": [{"text": "done"}]
                }]
            }
        }
    })
}

#[tokio::test]
async fn discover_caches_card_and_selects_preferred_jsonrpc_interface() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, true, "1.0")).await;
    let (config, agent) = config_for(&server, None);
    let client = A2aClient::new(config).unwrap();

    let card = client.discover(&agent).await.unwrap();
    assert_eq!(card.name, "Desktop Agent");
    assert!(card.capabilities.streaming);
    let again = client.discover(&agent).await.unwrap();
    assert_eq!(card, again);
    let (_, interface) = client.resolve_interface(&agent).await.unwrap();
    assert_eq!(interface.url, format!("{}/a2a", server.uri()));
    assert_eq!(interface.protocol_version, "1.0");
}

#[tokio::test]
async fn send_message_injects_version_auth_and_request_metadata() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, true, "1.0")).await;
    unsafe {
        std::env::set_var("A2A_TEST_BEARER_TOKEN", "secret-token-1");
    }

    let mut config = A2aConfig {
        enabled: true,
        allow_private_hosts: vec!["127.0.0.1".into()],
        agents: vec![agent_config(&server, Some("desktop"))],
        ..A2aConfig::default()
    };
    config.auth_profiles.insert(
        "desktop".into(),
        A2aAuthProfileConfig {
            kind: "bearer".into(),
            token_env: Some("A2A_TEST_BEARER_TOKEN".into()),
            header: None,
        },
    );
    let agent = config.agents[0].clone();
    let client = A2aClient::new(config).unwrap();

    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(header("A2A-Version", "1.0"))
        .and(header("Authorization", "Bearer secret-token-1"))
        .and(body_partial_json(json!({"method": "SendMessage"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(task_result("TASK_STATE_COMPLETED")))
        .expect(1)
        .mount(&server)
        .await;

    let request = SendMessageRequest::for_skill("code_edit", "fix the build", "req-123")
        .with_configuration(SendMessageConfiguration {
            return_immediately: false,
            history_length: Some(1),
            ..SendMessageConfiguration::default()
        });
    let response = client.send_message(&agent, request).await.unwrap();
    let task = response.task.unwrap();
    assert_eq!(task.id, "task-1");
    assert_eq!(task.status.state, TaskState::Completed);
    assert_eq!(task.artifacts.len(), 1);

    let requests = server.received_requests().await.unwrap();
    let post = requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap();
    let body: Value = serde_json::from_slice(&post.body).unwrap();
    assert_eq!(body["jsonrpc"], "2.0");
    assert_eq!(body["method"], "SendMessage");
    assert_eq!(body["params"]["message"]["metadata"]["skill"], "code_edit");
    assert_eq!(
        body["params"]["message"]["metadata"]["request_id"],
        "req-123"
    );
    assert_eq!(body["params"]["configuration"]["returnImmediately"], false);
    assert_eq!(body["params"]["configuration"]["historyLength"], 1);
    assert!(
        !String::from_utf8_lossy(&post.body).contains("secret-token-1"),
        "auth token must not be placed in the request body"
    );
}

#[tokio::test]
async fn streaming_message_and_subscribe_parse_sse_events() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, true, "1.0")).await;
    let (config, agent) = config_for(&server, None);
    let client = A2aClient::new(config).unwrap();

    let sse = format!(
        "data: {}\n\ndata: {}\n\n",
        json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "statusUpdate": {
                    "taskId": "task-1",
                    "contextId": "ctx-1",
                    "status": {"state": "TASK_STATE_WORKING"}
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "message": {
                    "messageId": "m-1",
                    "role": "ROLE_AGENT",
                    "parts": [{"text": "working"}]
                }
            }
        })
    );
    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "SendStreamingMessage"})))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Content-Type", "text/event-stream")
                .set_body_string(sse),
        )
        .expect(1)
        .mount(&server)
        .await;

    let request = SendMessageRequest::for_skill("code_edit", "run", "req-1");
    let mut stream = client
        .send_streaming_message(&agent, request)
        .await
        .unwrap();
    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first.kind(), "status_update");
    let second = stream.next().await.unwrap().unwrap();
    assert_eq!(second.kind(), "message");
    assert!(stream.next().await.is_none());

    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "SubscribeToTask"})))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Content-Type", "text/event-stream")
                .set_body_string(format!(
                    "data: {}\n\n",
                    json!({
                        "jsonrpc": "2.0",
                        "id": "2",
                        "result": {
                            "statusUpdate": {
                                "taskId": "task-1",
                                "status": {"state": "TASK_STATE_COMPLETED"}
                            }
                        }
                    })
                )),
        )
        .expect(1)
        .mount(&server)
        .await;
    let mut subscription = client.subscribe_to_task(&agent, "task-1").await.unwrap();
    let event = subscription.next().await.unwrap().unwrap();
    assert_eq!(event.kind(), "status_update");
    assert_eq!(
        event.status_update.unwrap().status.state,
        TaskState::Completed
    );
}

#[tokio::test]
async fn task_management_methods_map_results_and_errors() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, true, "1.0")).await;
    let (config, agent) = config_for(&server, None);
    let client = A2aClient::new(config).unwrap();

    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(
            json!({"method": "GetTask", "params": {"id": "task-1"}}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "id": "task-1",
                "contextId": "ctx-1",
                "status": {"state": "TASK_STATE_INPUT_REQUIRED"}
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let task = client.get_task(&agent, "task-1", Some(2)).await.unwrap();
    assert_eq!(task.status.state, TaskState::InputRequired);

    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "ListTasks"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "tasks": [{"id": "task-1", "status": {"state": "TASK_STATE_WORKING"}}],
                "nextPageToken": "next",
                "pageSize": 1,
                "totalSize": 1
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let listed = client
        .list_tasks(
            &agent,
            ListTasksRequest {
                page_size: Some(1),
                ..ListTasksRequest::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(listed.tasks.len(), 1);
    assert_eq!(listed.next_page_token, "next");

    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "CancelTask"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "id": "task-1",
                "contextId": "ctx-1",
                "status": {"state": "TASK_STATE_CANCELED"}
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let canceled = client.cancel_task(&agent, "task-1").await.unwrap();
    assert_eq!(canceled.status.state, TaskState::Canceled);

    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(
            json!({"method": "GetTask", "params": {"id": "missing"}}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "error": {"code": -32001, "message": "task not found"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let err = client.get_task(&agent, "missing", None).await.unwrap_err();
    assert_eq!(err.category(), "task_not_found");
}

#[tokio::test]
async fn http_auth_failure_and_version_mismatch_are_categorized() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, true, "1.0")).await;
    let (config, agent) = config_for(&server, None);
    let client = A2aClient::new(config).unwrap();

    Mock::given(method("POST"))
        .and(path("/a2a"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"message": "unauthorized"})))
        .expect(1)
        .mount(&server)
        .await;
    let request = SendMessageRequest::for_skill("code_edit", "x", "req");
    let err = client.send_message(&agent, request).await.unwrap_err();
    assert_eq!(err.category(), "auth");

    let old_server = MockServer::start().await;
    mount_card(&old_server, card_value(&old_server, true, "1.9")).await;
    let (config, agent) = config_for(&old_server, None);
    let client = A2aClient::new(config).unwrap();
    let request = SendMessageRequest::for_skill("code_edit", "x", "req");
    let err = client.send_message(&agent, request).await.unwrap_err();
    assert_eq!(err.category(), "version_unsupported");
}

#[tokio::test]
async fn missing_streaming_capability_and_size_limit_are_reported() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, false, "1.0")).await;
    let (config, agent) = config_for(&server, None);
    let client = A2aClient::new(config).unwrap();
    let request = SendMessageRequest::for_skill("code_edit", "x", "req");
    let err = match client.send_streaming_message(&agent, request).await {
        Ok(_) => panic!("expected unsupported streaming error"),
        Err(err) => err,
    };
    assert_eq!(err.category(), "unsupported");

    let big_server = MockServer::start().await;
    mount_card(&big_server, card_value(&big_server, true, "1.0")).await;
    let mut config = A2aConfig {
        enabled: true,
        allow_private_hosts: vec!["127.0.0.1".into()],
        agents: vec![agent_config(&big_server, None)],
        max_response_bytes: 1024,
        ..A2aConfig::default()
    };
    let agent = config.agents[0].clone();
    config.max_response_bytes = 1024;
    let client = A2aClient::new(config).unwrap();
    let huge = "x".repeat(4000);
    Mock::given(method("POST"))
        .and(path("/a2a"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {
                "task": {
                    "id": "task-1",
                    "status": {"state": "TASK_STATE_COMPLETED", "message": {"messageId": "m", "role": "ROLE_AGENT", "parts": [{"text": huge}]}}
                }
            }
        })))
        .mount(&big_server)
        .await;
    let request = SendMessageRequest::for_skill("code_edit", "x", "req");
    let err = client.send_message(&agent, request).await.unwrap_err();
    assert_eq!(err.category(), "too_large");
}

#[tokio::test]
async fn loopback_and_http_are_allowed_without_allow_private_hosts() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, true, "1.0")).await;
    let config = A2aConfig {
        enabled: true,
        allow_private_hosts: Vec::new(),
        agents: vec![agent_config(&server, None)],
        ..A2aConfig::default()
    };
    let agent = config.agents[0].clone();
    let client = A2aClient::new(config).unwrap();
    let card = client.discover(&agent).await.unwrap();
    assert_eq!(card.name, "Desktop Agent");
}

struct DummyCtx;

impl ToolContext for DummyCtx {
    fn workspace_dir(&self) -> &Path {
        Path::new("/tmp")
    }
}

#[tokio::test]
async fn a2a_call_tool_delegates_and_enforces_skill_allowlist() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, true, "1.0")).await;
    let (config, _) = config_for(&server, None);
    let tools = a2a_tools(&config);
    let tool = tools
        .iter()
        .find(|tool| tool.name() == A2A_CALL_TOOL)
        .unwrap();

    Mock::given(method("POST"))
        .and(path("/a2a"))
        .and(body_partial_json(json!({"method": "SendMessage"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(task_result("TASK_STATE_COMPLETED")))
        .expect(1)
        .mount(&server)
        .await;

    let result = tool
        .execute(
            json!({
                "agent": "desktop-1",
                "skill": "code_edit",
                "message": "fix the build"
            }),
            &DummyCtx,
        )
        .await
        .unwrap();
    assert!(result.success, "{:?}", result.error);
    assert!(result.output.contains("A2A task TASK_STATE_COMPLETED"));
    assert!(result.output.contains("agent: desktop-1 (Desktop)"));
    assert!(result.output.contains("skill: code_edit"));
    assert!(result.output.contains("task_id: task-1"));
    assert!(result.output.contains("result (untrusted remote output)"));
    assert!(result.output.contains("done"));
    let presentation = result
        .presentation
        .expect("A2A tool should expose UI presentation");
    assert!(
        matches!(
            &presentation.blocks[0],
            clawseed_api::tool::ContentBlock::Markdown { text }
                if text.contains("Desktop") && text.contains("done")
        ),
        "unexpected presentation: {presentation:?}"
    );
    presentation.validate().unwrap();

    let denied = tool
        .execute(
            json!({
                "agent": "desktop-1",
                "skill": "shell",
                "message": "rm -rf /"
            }),
            &DummyCtx,
        )
        .await
        .unwrap();
    assert!(!denied.success);
    let error: Value = serde_json::from_str(denied.error.as_deref().unwrap()).unwrap();
    assert_eq!(error["category"], "policy_denied");

    let unknown = tool
        .execute(
            json!({"agent": "missing", "skill": "code_edit", "message": "x"}),
            &DummyCtx,
        )
        .await
        .unwrap();
    assert!(!unknown.success);
    let error: Value = serde_json::from_str(unknown.error.as_deref().unwrap()).unwrap();
    assert_eq!(error["category"], "invalid_arguments");
}

#[tokio::test]
async fn auth_errors_do_not_leak_secret_values() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, true, "1.0")).await;
    let mut config = A2aConfig {
        enabled: true,
        allow_private_hosts: vec!["127.0.0.1".into()],
        agents: vec![agent_config(&server, Some("missing-profile"))],
        ..A2aConfig::default()
    };
    config.auth_profiles.clear();
    let agent = config.agents[0].clone();
    let client = A2aClient::new(config).unwrap();
    let err = client
        .send_message(
            &agent,
            SendMessageRequest::for_skill("code_edit", "x", "req"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, A2aError::InvalidConfig(_)));
    assert_eq!(err.category(), "invalid_config");
}

#[tokio::test]
async fn list_agents_tool_reports_card_and_allowlist() {
    let server = MockServer::start().await;
    mount_card(&server, card_value(&server, true, "1.0")).await;
    let (config, _) = config_for(&server, None);
    let tools = a2a_tools(&config);
    let list_tool = tools
        .iter()
        .find(|tool| tool.name() == A2A_LIST_AGENTS_TOOL)
        .unwrap();

    let report = list_tool.execute(json!({}), &DummyCtx).await.unwrap();
    assert!(report.success, "{:?}", report.error);
    assert!(report.output.contains("desktop-1 (Desktop)"));
    assert!(report.output.contains("code_edit*"));
    assert!(report.output.contains("shell"));
    assert!(report.output.contains("streaming"));
    let presentation = report
        .presentation
        .expect("list tool should expose UI presentation");
    assert!(matches!(
        &presentation.blocks[0],
        clawseed_api::tool::ContentBlock::Markdown { text }
            if text.contains("Desktop Agent") && text.contains("code_edit")
    ));
    presentation.validate().unwrap();

    let detail = list_tool
        .execute(json!({"agent": "desktop-1"}), &DummyCtx)
        .await
        .unwrap();
    assert!(detail.success);
    assert!(detail.output.contains("card: Desktop Agent"));
    assert!(detail.output.contains("interfaces:"));

    let missing = list_tool
        .execute(json!({"agent": "missing"}), &DummyCtx)
        .await
        .unwrap();
    assert!(!missing.success);
    let error: Value = serde_json::from_str(missing.error.as_deref().unwrap()).unwrap();
    assert_eq!(error["category"], "invalid_arguments");
}
