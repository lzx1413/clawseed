use super::*;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use clawseed_agent::security::pairing::PairingGuard;
use clawseed_config::schema::McpTransport;

fn input(name: &str, transport: McpTransport, enabled: bool) -> crate::api::McpServerInput {
    crate::api::McpServerInput {
        name: Some(name.into()),
        enabled: Some(enabled),
        transport: Some(transport),
        ..Default::default()
    }
}

#[tokio::test]
async fn mcp_crud_redacts_secrets_and_persists_config() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("clawseed.toml");
    let config = clawseed_config::schema::Config {
        config_path: config_path.clone(),
        workspace_dir: dir.path().join("workspace"),
        ..Default::default()
    };
    config.save().unwrap();
    let state = test_state(config);

    let mut create = input("docs", McpTransport::StreamableHttp, false);
    create.url = Some("https://example.com/mcp".into());
    create.headers = Some(std::collections::BTreeMap::from([(
        "Authorization".to_string(),
        "Bearer top-secret".to_string(),
    )]));
    let response = crate::api::handle_api_mcp_create(
        State(state.clone()),
        HeaderMap::new(),
        axum::Json(create),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = response_json(response).await;
    assert_eq!(body["server"]["name"], "docs");
    assert_eq!(body["server"]["status"], "disabled");
    assert_eq!(body["server"]["headers_configured"], true);
    assert_eq!(body["server"]["configured_headers"][0], "Authorization");
    let serialized = body.to_string();
    assert!(!serialized.contains("top-secret"), "{serialized}");

    let stored = state.config.lock().clone();
    assert_eq!(stored.mcp.servers.len(), 1);
    assert_eq!(
        stored.mcp.servers[0]
            .headers
            .get("Authorization")
            .map(String::as_str),
        Some("Bearer top-secret")
    );
    let disk = std::fs::read_to_string(&config_path).unwrap();
    assert!(disk.contains("top-secret"));

    // Duplicate names are rejected without touching the config.
    let duplicate = crate::api::handle_api_mcp_create(
        State(state.clone()),
        HeaderMap::new(),
        axum::Json(input("docs", McpTransport::Stdio, false)),
    )
    .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    let duplicate_body = response_json(duplicate).await;
    assert_eq!(duplicate_body["code"], "duplicate-name");

    // Missing command is a validation error.
    let invalid = crate::api::handle_api_mcp_create(
        State(state.clone()),
        HeaderMap::new(),
        axum::Json(input("broken", McpTransport::Stdio, true)),
    )
    .await;
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response_json(invalid).await["code"], "invalid-config");

    // List never returns header or env values.
    let list = crate::api::handle_api_mcp_list(State(state.clone()), HeaderMap::new()).await;
    assert_eq!(list.status(), StatusCode::OK);
    let list_body = response_json(list).await;
    assert_eq!(list_body["servers"][0]["name"], "docs");
    assert!(!list_body.to_string().contains("top-secret"));

    // Update only replaces provided fields and keeps stored secrets.
    let update = crate::api::handle_api_mcp_update(
        State(state.clone()),
        HeaderMap::new(),
        Path("docs".into()),
        axum::Json(crate::api::McpServerInput {
            tool_call_timeout_ms: Some(15_000),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(update.status(), StatusCode::OK);
    let update_body = response_json(update).await;
    assert_eq!(update_body["server"]["tool_call_timeout_ms"], 15000);
    assert_eq!(
        state.config.lock().mcp.servers[0]
            .headers
            .get("Authorization")
            .map(String::as_str),
        Some("Bearer top-secret")
    );

    let delete = crate::api::handle_api_mcp_delete(
        State(state.clone()),
        HeaderMap::new(),
        Path("docs".into()),
    )
    .await;
    assert_eq!(delete.status(), StatusCode::OK);
    assert!(state.config.lock().mcp.servers.is_empty());
    let missing =
        crate::api::handle_api_mcp_delete(State(state), HeaderMap::new(), Path("docs".into()))
            .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn mcp_api_requires_auth_when_pairing_enabled() {
    let mut state = test_state(clawseed_config::schema::Config::default());
    state.pairing = Arc::new(PairingGuard::new(true, &[]));
    let response = crate::api::handle_api_mcp_list(State(state.clone()), HeaderMap::new()).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let create = crate::api::handle_api_mcp_create(
        State(state),
        HeaderMap::new(),
        axum::Json(input("docs", McpTransport::Stdio, false)),
    )
    .await;
    assert_eq!(create.status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn mcp_secrets_are_masked_and_restored_through_config_api() {
    let mut current = clawseed_config::schema::Config::default();
    current
        .mcp
        .servers
        .push(clawseed_config::schema::McpServerConfig {
            name: "docs".into(),
            command: Some("server".into()),
            env: std::collections::BTreeMap::from([(
                "API_TOKEN".to_string(),
                "env-secret".to_string(),
            )]),
            headers: std::collections::BTreeMap::from([(
                "Authorization".to_string(),
                "Bearer header-secret".to_string(),
            )]),
            ..Default::default()
        });
    let masked = mask_sensitive_fields(&current);
    let masked_server = &masked.mcp.servers[0];
    assert_eq!(masked_server.env["API_TOKEN"], MASKED_SECRET);
    assert_eq!(masked_server.headers["Authorization"], MASKED_SECRET);

    let mut incoming = masked.clone();
    incoming.mcp.servers[0]
        .env
        .insert("NEW_TOKEN".into(), "new-secret".into());
    let hydrated = hydrate_config_for_save(incoming, &current);
    let server = &hydrated.mcp.servers[0];
    assert_eq!(server.env["API_TOKEN"], "env-secret");
    assert_eq!(server.headers["Authorization"], "Bearer header-secret");
    assert_eq!(server.env["NEW_TOKEN"], "new-secret");

    let mut removed = masked;
    removed.mcp.servers.clear();
    let hydrated = hydrate_config_for_save(removed, &current);
    assert!(hydrated.mcp.servers.is_empty());
}

async fn mock_mcp_http(listener: tokio::net::TcpListener, full: bool) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            break;
        };
        tokio::spawn(async move {
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end;
            loop {
                let Ok(read) = socket.read(&mut chunk).await else {
                    return;
                };
                if read == 0 {
                    return;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if let Some(pos) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                    header_end = pos + 4;
                    break;
                }
            }
            let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while buffer.len() < header_end + content_length {
                let Ok(read) = socket.read(&mut chunk).await else {
                    return;
                };
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            let body = &buffer[header_end..buffer.len().min(header_end + content_length)];
            let message: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let Some(id) = message.get("id").cloned() else {
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                    )
                    .await;
                return;
            };
            let method = message
                .get("method")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let result = match method {
                "initialize" => {
                    if full {
                        serde_json::json!({
                            "protocolVersion": "2024-11-05",
                            "capabilities": {"tools": {}, "resources": {}, "prompts": {}}
                        })
                    } else {
                        serde_json::json!({
                            "protocolVersion": "2024-11-05",
                            "capabilities": {"tools": {}}
                        })
                    }
                }
                "tools/list" => serde_json::json!({"tools": [{
                    "name": "ping",
                    "description": "Ping the remote peer",
                    "inputSchema": {"type": "object"}
                }]}),
                "tools/call" => serde_json::json!({
                    "content": [{"type": "text", "text": "pong"}]
                }),
                "resources/list" => serde_json::json!({"resources": [{
                    "uri": "file:///doc.txt",
                    "name": "doc",
                    "description": "A document",
                    "mimeType": "text/plain"
                }]}),
                "resources/templates/list" => serde_json::json!({"resourceTemplates": [{
                    "uriTemplate": "file:///{path}",
                    "name": "file",
                    "mimeType": "text/plain"
                }]}),
                "resources/read" => serde_json::json!({"contents": [
                    {"uri": message["params"]["uri"], "mimeType": "text/plain", "text": "resource body"},
                    {"uri": "file:///image.png", "mimeType": "image/png", "blob": "aGVsbG8="}
                ]}),
                "prompts/list" => serde_json::json!({"prompts": [{
                    "name": "greet",
                    "description": "Greeting",
                    "arguments": [{"name": "who", "description": "Name", "required": true}]
                }]}),
                "prompts/get" => {
                    let who = message["params"]["arguments"]["who"]
                        .as_str()
                        .unwrap_or("world");
                    serde_json::json!({
                        "description": "Greeting",
                        "messages": [{"role": "user", "content": {"type": "text", "text": format!("hello {who}")}}]
                    })
                }
                _ => serde_json::json!({}),
            };
            let payload = serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result});
            let body = serde_json::to_string(&payload).unwrap();
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nmcp-session-id: s1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(response.as_bytes()).await;
        });
    }
}

#[tokio::test]
async fn mcp_create_connects_http_server_and_exposes_source() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(mock_mcp_http(listener, false));
    let mut config = clawseed_config::schema::Config::default();
    config.mcp.enabled = true;
    let state = test_state(config);
    let mut create = input("remote", McpTransport::StreamableHttp, true);
    create.url = Some(format!("http://{addr}/mcp"));
    let response = crate::api::handle_api_mcp_create(
        State(state.clone()),
        HeaderMap::new(),
        axum::Json(create),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = response_json(response).await;
    assert_eq!(body["server"]["status"], "connected");
    assert_eq!(body["server"]["tool_count"], 1);

    let names = state.tool_registry.all_tool_names();
    assert!(
        names.contains(&"mcp__remote__ping".to_string()),
        "{names:?}"
    );
    let entry = state.tool_registry.get_entry("mcp__remote__ping").unwrap();
    assert_eq!(
        entry.source,
        clawseed_api::tool_registry::ToolSource::Mcp {
            server: "remote".into()
        }
    );
    let tools_body = response_json(
        crate::api::handle_api_tools(
            State(state.clone()),
            HeaderMap::new(),
            Query(crate::api::ToolsQuery::default()),
        )
        .await
        .into_response(),
    )
    .await;
    let mcp_tool = tools_body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "mcp__remote__ping")
        .expect("MCP tool in /api/tools");
    assert_eq!(mcp_tool["source_type"], "mcp");
    assert_eq!(mcp_tool["source"], "remote");

    let shared = state.shared_builtin_tools.read().clone();
    assert!(shared.iter().any(|tool| tool.name() == "mcp__remote__ping"));
    assert_eq!(
        state.shared_tool_sources.read().get("mcp__remote__ping"),
        Some(&clawseed_api::tool_registry::ToolSource::Mcp {
            server: "remote".into()
        })
    );
    assert_eq!(body["server"]["tools"][0]["name"], "mcp__remote__ping");
    assert_eq!(body["server"]["tools"][0]["enabled"], true);

    // Per-server reconnect refreshes the connection and returns its status.
    let reconnect = crate::api::handle_api_mcp_reconnect(
        State(state.clone()),
        HeaderMap::new(),
        Path("remote".into()),
    )
    .await;
    assert_eq!(reconnect.status(), StatusCode::OK);
    let reconnect_body = response_json(reconnect).await;
    assert_eq!(reconnect_body["server"]["status"], "connected");

    // Tool toggles are persisted as negated filters and applied to the registry.
    let disable = crate::api::handle_api_mcp_toggle_tool(
        State(state.clone()),
        HeaderMap::new(),
        Path("remote".into()),
        axum::Json(crate::api::McpToolToggle {
            tool: "mcp__remote__ping".into(),
            enabled: false,
        }),
    )
    .await;
    assert_eq!(disable.status(), StatusCode::OK);
    let disable_body = response_json(disable).await;
    assert_eq!(disable_body["server"]["tools"][0]["enabled"], false);
    assert_eq!(disable_body["server"]["tool_filters"][0], "!ping");
    assert!(!state.tool_registry.is_tool_enabled("mcp__remote__ping"));
    assert_eq!(
        state
            .config
            .lock()
            .agent
            .mcp_tool_filters
            .get("remote")
            .cloned()
            .unwrap_or_default(),
        vec!["!ping".to_string()]
    );

    let enable = crate::api::handle_api_mcp_toggle_tool(
        State(state.clone()),
        HeaderMap::new(),
        Path("remote".into()),
        axum::Json(crate::api::McpToolToggle {
            tool: "mcp__remote__ping".into(),
            enabled: true,
        }),
    )
    .await;
    assert_eq!(enable.status(), StatusCode::OK);
    let enable_body = response_json(enable).await;
    assert_eq!(enable_body["server"]["tools"][0]["enabled"], true);
    assert!(
        enable_body["server"]["tool_filters"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(state.tool_registry.is_tool_enabled("mcp__remote__ping"));

    let wrong_server = crate::api::handle_api_mcp_toggle_tool(
        State(state.clone()),
        HeaderMap::new(),
        Path("remote".into()),
        axum::Json(crate::api::McpToolToggle {
            tool: "mcp__other__ping".into(),
            enabled: false,
        }),
    )
    .await;
    assert_eq!(wrong_server.status(), StatusCode::BAD_REQUEST);

    server.abort();
}

#[tokio::test]
async fn mcp_resources_and_prompts_endpoints_return_previews() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(mock_mcp_http(listener, true));
    let mut config = clawseed_config::schema::Config::default();
    config.mcp.enabled = true;
    let state = test_state(config);
    let mut create = input("docs", McpTransport::StreamableHttp, true);
    create.url = Some(format!("http://{addr}/mcp"));
    let created = crate::api::handle_api_mcp_create(
        State(state.clone()),
        HeaderMap::new(),
        axum::Json(create),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let created_body = response_json(created).await;
    assert_eq!(created_body["server"]["supports_resources"], true);
    assert_eq!(created_body["server"]["supports_prompts"], true);
    assert_eq!(created_body["server"]["tool_count"], 6);

    let resources = crate::api::handle_api_mcp_resources(
        State(state.clone()),
        HeaderMap::new(),
        Path("docs".into()),
    )
    .await;
    assert_eq!(resources.status(), StatusCode::OK);
    let resources_body = response_json(resources).await;
    assert_eq!(resources_body["resources"][0]["uri"], "file:///doc.txt");
    assert_eq!(resources_body["resource_templates"][0]["name"], "file");

    let read = crate::api::handle_api_mcp_read_resource(
        State(state.clone()),
        HeaderMap::new(),
        Path("docs".into()),
        axum::Json(crate::api::McpResourceReadRequest {
            uri: "file:///doc.txt".into(),
        }),
    )
    .await;
    assert_eq!(read.status(), StatusCode::OK);
    let read_body = response_json(read).await;
    assert_eq!(read_body["contents"][0]["text"], "resource body");
    assert_eq!(read_body["contents"][1]["blob_bytes"], 5);
    assert!(read_body["contents"][1].get("blob").is_none());

    let prompts = crate::api::handle_api_mcp_prompts(
        State(state.clone()),
        HeaderMap::new(),
        Path("docs".into()),
    )
    .await;
    assert_eq!(prompts.status(), StatusCode::OK);
    let prompts_body = response_json(prompts).await;
    assert_eq!(prompts_body["prompts"][0]["name"], "greet");
    assert_eq!(prompts_body["prompts"][0]["arguments"][0]["required"], true);

    let prompt = crate::api::handle_api_mcp_get_prompt(
        State(state.clone()),
        HeaderMap::new(),
        Path("docs".into()),
        axum::Json(crate::api::McpPromptGetRequest {
            name: "greet".into(),
            arguments: Some(serde_json::json!({"who": "Ada"})),
        }),
    )
    .await;
    assert_eq!(prompt.status(), StatusCode::OK);
    let prompt_body = response_json(prompt).await;
    assert_eq!(prompt_body["messages"][0]["role"], "user");
    assert_eq!(prompt_body["messages"][0]["text"], "hello Ada");

    let bad_uri = crate::api::handle_api_mcp_read_resource(
        State(state.clone()),
        HeaderMap::new(),
        Path("docs".into()),
        axum::Json(crate::api::McpResourceReadRequest { uri: "   ".into() }),
    )
    .await;
    assert_eq!(bad_uri.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response_json(bad_uri).await["code"], "invalid-request");

    // A tool-only server rejects resource/prompt endpoints as unsupported.
    let tool_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tool_addr = tool_listener.local_addr().unwrap();
    let tool_server = tokio::spawn(mock_mcp_http(tool_listener, false));
    let mut tool_create = input("tools-only", McpTransport::StreamableHttp, true);
    tool_create.url = Some(format!("http://{tool_addr}/mcp"));
    let tool_created = crate::api::handle_api_mcp_create(
        State(state.clone()),
        HeaderMap::new(),
        axum::Json(tool_create),
    )
    .await;
    assert_eq!(tool_created.status(), StatusCode::CREATED);
    let unsupported = crate::api::handle_api_mcp_resources(
        State(state.clone()),
        HeaderMap::new(),
        Path("tools-only".into()),
    )
    .await;
    assert_eq!(unsupported.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response_json(unsupported).await["code"], "unsupported");

    server.abort();
    tool_server.abort();
}
