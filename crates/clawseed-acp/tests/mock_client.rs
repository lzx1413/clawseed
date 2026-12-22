//! Fake ACP command-line client test: drives the stdio JSON-RPC server with
//! newline-delimited messages without needing dsh-Go or a real model.

use base64::Engine as _;
use clawseed_acp::{AcpOptions, run_io};
use clawseed_config::schema::Config;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex};
use tokio::net::TcpListener;

fn canonical_display(path: &std::path::Path) -> String {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let text = canonical.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text.into_owned()
    }
}

struct FakeClient {
    writer: DuplexStream,
    lines: tokio::io::Lines<BufReader<DuplexStream>>,
    next_id: i64,
    messages: Vec<Value>,
}

impl FakeClient {
    fn new(writer: DuplexStream, reader: DuplexStream) -> Self {
        Self {
            writer,
            lines: BufReader::new(reader).lines(),
            next_id: 1,
            messages: Vec::new(),
        }
    }

    async fn send_raw(&mut self, line: &str) {
        self.writer.write_all(line.as_bytes()).await.unwrap();
        self.writer.write_all(b"\n").await.unwrap();
        self.writer.flush().await.unwrap();
    }

    async fn recv(&mut self) -> Value {
        let line = self
            .lines
            .next_line()
            .await
            .unwrap()
            .expect("server closed");
        serde_json::from_str(&line).unwrap()
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send_raw(
            &serde_json::to_string(&json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params
            }))
            .unwrap(),
        )
        .await;
        loop {
            let message = self.recv().await;
            if message.get("method").is_none() && message.get("id") == Some(&json!(id)) {
                return message;
            }
            self.messages.push(message);
        }
    }

    async fn notify(&mut self, method: &str, params: Value) {
        self.send_raw(
            &serde_json::to_string(&json!({
                "jsonrpc": "2.0", "method": method, "params": params
            }))
            .unwrap(),
        )
        .await;
    }
}

async fn start_server(workspace: &std::path::Path) -> FakeClient {
    let config = Config {
        workspace_dir: workspace.to_path_buf(),
        ..Config::default()
    };
    start_server_with_config(config).await
}

async fn start_server_with_config(config: Config) -> FakeClient {
    let (client_w, server_r) = duplex(256 * 1024);
    let (server_w, client_r) = duplex(256 * 1024);
    tokio::spawn(async move {
        let _ = run_io(config, AcpOptions::default(), server_r, server_w).await;
    });
    FakeClient::new(client_w, client_r)
}

/// Minimal OpenAI-compatible SSE server used to exercise prompt streaming without external network.
async fn read_http_request(socket: &mut tokio::net::TcpStream) -> String {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = socket.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..pos]).to_ascii_lowercase();
            let len = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if data.len() >= pos + 4 + len {
                break;
            }
        }
    }
    String::from_utf8_lossy(&data).to_string()
}

async fn start_mock_openai(chunks: Vec<String>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let chunks = chunks.clone();
            tokio::spawn(async move {
                let _ = read_http_request(&mut socket).await;
                let mut body = String::new();
                for chunk in &chunks {
                    body.push_str(&format!(
                        "data: {{\"id\":\"mock\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"mock\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":{:?}}},\"finish_reason\":null}}]}}\n\n",
                        chunk
                    ));
                }
                body.push_str("data: {\"id\":\"mock\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"mock\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n");
                body.push_str("data: [DONE]\n\n");
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

fn mock_provider_config(workspace: &std::path::Path, base_url: &str) -> Config {
    let mut config = Config {
        workspace_dir: workspace.to_path_buf(),
        ..Config::default()
    };
    let name = format!("custom:{base_url}");
    config.providers.fallback = Some(name.clone());
    let model = clawseed_config::schema::ModelProviderConfig {
        model: Some("mock".into()),
        base_url: Some(base_url.to_string()),
        api_key: Some("test-key".into()),
        ..Default::default()
    };
    config.providers.models.insert(name, model);
    config.autonomy.level = clawseed_config::schema::AutonomyLevel::Full;
    config
}

fn mock_deepseek_vision_config(workspace: &std::path::Path, base_url: &str) -> Config {
    let mut config = Config {
        workspace_dir: workspace.to_path_buf(),
        ..Config::default()
    };
    config.providers.fallback = Some("deepseek".into());
    let model = clawseed_config::schema::ModelProviderConfig {
        model: Some("deepseek-flash".into()),
        base_url: Some(base_url.to_string()),
        api_key: Some("test-key".into()),
        ..Default::default()
    };
    config.providers.models.insert("deepseek".into(), model);
    config.autonomy.level = clawseed_config::schema::AutonomyLevel::Full;
    config
}

fn test_png_bytes() -> Vec<u8> {
    let image = image::RgbaImage::new(2, 2);
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[tokio::test]
async fn fake_cli_initializes_and_runs_session_lifecycle() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let mut client = start_server(temp.path()).await;

    // Request before initialize is rejected with -32600.
    let before = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    assert_eq!(before["error"]["code"], -32600);

    // Initialize negotiates protocol version 1.
    let init = client.request("initialize", json!({
        "protocolVersion": 1,
        "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
        "clientInfo": { "name": "fake-cli", "version": "0.1" }
    })).await;
    assert_eq!(init["result"]["protocolVersion"], 1);
    assert_eq!(init["result"]["agentCapabilities"]["loadSession"], true);
    assert_eq!(
        init["result"]["agentCapabilities"]["promptCapabilities"]["image"],
        true
    );
    assert_eq!(
        init["result"]["agentCapabilities"]["promptCapabilities"]["embeddedContext"],
        true
    );
    assert_eq!(
        init["result"]["agentCapabilities"]["sessionCapabilities"]["close"],
        json!({})
    );
    assert!(init["result"]["agentCapabilities"]["sessionCapabilities"]["list"].is_object());
    assert!(init["result"]["agentCapabilities"]["sessionCapabilities"]["delete"].is_object());
    assert_eq!(init["result"]["authMethods"], json!([]));

    // Unsupported methods map to -32601.
    let unknown = client
        .request(
            "session/fork",
            json!({ "sessionId": "x", "cwd": cwd, "mcpServers": [] }),
        )
        .await;
    assert_eq!(unknown["error"]["code"], -32601);
    let missing_load = client
        .request(
            "session/load",
            json!({ "sessionId": "x", "cwd": cwd, "mcpServers": [] }),
        )
        .await;
    assert_eq!(missing_load["error"]["code"], -32002);

    // Relative cwd is rejected; valid cwd with non-empty mcpServers is accepted (ignored).
    let bad = client
        .request(
            "session/new",
            json!({ "cwd": "relative", "mcpServers": [] }),
        )
        .await;
    assert_eq!(bad["error"]["code"], -32602);
    let bad_mcp = client
        .request(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": [{ "name": "missing-command" }] }),
        )
        .await;
    assert_eq!(bad_mcp["error"]["code"], -32602);
    let created = client.request("session/new", json!({
        "cwd": cwd,
        "mcpServers": [{ "name": "peer", "command": "node", "args": ["peer.js"], "env": [] }]
    })).await;
    assert!(
        created["result"]["sessionId"].as_str().is_some(),
        "session created: {created}"
    );

    // Unknown session maps to -32002 with data.sessionId.
    let missing = client
        .request(
            "session/prompt",
            json!({
                "sessionId": "sess_missing",
                "prompt": [{ "type": "text", "text": "hi" }]
            }),
        )
        .await;
    assert_eq!(missing["error"]["code"], -32002);
    assert_eq!(missing["error"]["data"]["sessionId"], "sess_missing");

    // Invalid image content is rejected before starting a turn.
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let bad_block = client
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "image", "data": "AA==", "mimeType": "image/png" }]
            }),
        )
        .await;
    assert_eq!(bad_block["error"]["code"], -32602);

    // session/close is idempotent and further prompts report unknown session.
    let closed = client
        .request("session/close", json!({ "sessionId": sid }))
        .await;
    assert_eq!(closed["result"], json!({}));
    let closed_again = client
        .request("session/close", json!({ "sessionId": sid }))
        .await;
    assert_eq!(closed_again["result"], json!({}));
    let after_close = client
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "hi" }]
            }),
        )
        .await;
    assert_eq!(after_close["error"]["code"], -32002);
}

#[tokio::test]
async fn fake_cli_handles_malformed_and_notification_messages() {
    let temp = tempfile::tempdir().unwrap();
    let mut client = start_server(temp.path()).await;
    client.send_raw("not json").await;
    let parse_error = client.recv().await;
    assert_eq!(parse_error["error"]["code"], -32700);

    let init = client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    assert_eq!(init["result"]["protocolVersion"], 1);

    // Notifications have no response and must not disturb the connection.
    client
        .notify("session/cancel", json!({ "sessionId": "unknown" }))
        .await;
    client
        .notify("$/cancel_request", json!({ "requestId": 999 }))
        .await;
    let ping = client.request("nope/unknown", json!({})).await;
    assert_eq!(ping["error"]["code"], -32601);
}

#[tokio::test]
async fn fake_cli_streams_prompt_text_with_mock_provider() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let base_url = start_mock_openai(vec!["Hello".into(), " world".into()]).await;
    let mut client = start_server_with_config(mock_provider_config(temp.path(), &base_url)).await;

    let init = client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    assert_eq!(init["result"]["protocolVersion"], 1);
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();

    let prompt_id = client.next_id;
    client.next_id += 1;
    client
        .send_raw(
            &serde_json::to_string(&json!({
                "jsonrpc": "2.0", "id": prompt_id, "method": "session/prompt",
                "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "Say hello" }] }
            }))
            .unwrap(),
        )
        .await;

    let mut text = String::new();
    let response = loop {
        let message = client.recv().await;
        if message.get("method") == Some(&json!("session/update")) {
            let update = &message["params"]["update"];
            if update["sessionUpdate"] == "agent_message_chunk" {
                text.push_str(update["content"]["text"].as_str().unwrap_or(""));
            }
            continue;
        }
        if message.get("id") == Some(&json!(prompt_id)) {
            break message;
        }
    };
    assert_eq!(text, "Hello world");
    assert_eq!(response["result"]["stopReason"], "end_turn");

    let closed = client
        .request("session/close", json!({ "sessionId": sid }))
        .await;
    assert_eq!(closed["result"], json!({}));
}

/// Mock OpenAI SSE server that serves one prebuilt chunk list per accepted request.
async fn start_mock_openai_script(responses: Vec<Vec<String>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let chunks = queue.lock().unwrap().pop_front().unwrap_or_default();
            tokio::spawn(async move {
                let _ = read_http_request(&mut socket).await;
                let mut body = String::new();
                for chunk in chunks {
                    body.push_str(&chunk);
                    body.push_str("\n\n");
                }
                body.push_str("data: [DONE]\n\n");
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{}",
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

fn sse_text(text: &str) -> String {
    format!(
        "data: {{\"id\":\"mock\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"mock\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":{:?}}},\"finish_reason\":null}}]}}",
        text
    )
}

fn sse_finish(reason: &str) -> String {
    format!(
        "data: {{\"id\":\"mock\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"mock\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"{reason}\"}}]}}"
    )
}

fn sse_tool_call(id: &str, name: &str, args_json: &str) -> String {
    format!(
        "data: {{\"id\":\"mock\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"mock\",\"choices\":[{{\"index\":0,\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"{id}\",\"type\":\"function\",\"function\":{{\"name\":\"{name}\",\"arguments\":{args_json:?}}}}}]}},\"finish_reason\":null}}]}}"
    )
}

fn tool_server_responses(command: &str, tool_call_id: &str) -> Vec<Vec<String>> {
    let args = format!("{{\"command\":\"{command}\"}}");
    vec![
        vec![
            sse_tool_call(tool_call_id, "shell", &args),
            sse_finish("tool_calls"),
        ],
        vec![sse_text("done"), sse_finish("stop")],
    ]
}

async fn run_prompt_with_permissions(
    client: &mut FakeClient,
    session_id: &str,
    permission_reply: Option<&str>,
) -> (Value, Vec<Value>, Vec<Value>) {
    let request_id = client.next_id;
    client.next_id += 1;
    client.send_raw(&serde_json::to_string(&json!({
        "jsonrpc": "2.0", "id": request_id, "method": "session/prompt",
        "params": { "sessionId": session_id, "prompt": [{ "type": "text", "text": "run it" }] }
    })).unwrap()).await;
    let mut updates = Vec::new();
    let mut server_requests = Vec::new();
    let response = loop {
        let message = client.recv().await;
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            if let Some(id) = message.get("id") {
                server_requests.push(message.clone());
                if method == "session/request_permission"
                    && let Some(option) = permission_reply
                {
                    client.send_raw(&serde_json::to_string(&json!({
                        "jsonrpc": "2.0", "id": id,
                        "result": { "outcome": { "outcome": "selected", "optionId": option } }
                    })).unwrap()).await;
                }
                // None => intentionally ignore to exercise permission timeout
                continue;
            }
            if method == "session/update" {
                updates.push(message);
            }
            continue;
        }
        if message.get("id") == Some(&json!(request_id)) {
            break message;
        }
    };
    (response, updates, server_requests)
}

fn supervised_mock_config(
    workspace: &std::path::Path,
    base_url: &str,
    timeout_secs: u64,
) -> Config {
    let mut config = mock_provider_config(workspace, base_url);
    config.autonomy.level = clawseed_config::schema::AutonomyLevel::Supervised;
    config.autonomy.auto_approve.clear();
    config.autonomy.always_ask.clear();
    config.acp.permission_timeout_secs = timeout_secs;
    config
}

#[tokio::test]
async fn permission_allow_once_executes_tool() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let base_url =
        start_mock_openai_script(tool_server_responses("touch allowed.txt", "call_1")).await;
    let mut client =
        start_server_with_config(supervised_mock_config(temp.path(), &base_url, 10)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();

    let (response, updates, requests) =
        run_prompt_with_permissions(&mut client, &sid, Some("allow_once")).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "session/request_permission");
    assert_eq!(requests[0]["params"]["options"][0]["kind"], "allow_once");
    assert!(cwd.join("allowed.txt").exists());
    assert!(
        updates
            .iter()
            .any(|u| u["params"]["update"]["sessionUpdate"] == "tool_call")
    );
    assert!(updates.iter().any(
        |u| u["params"]["update"]["sessionUpdate"] == "tool_call_update"
            && u["params"]["update"]["status"] == "completed"
    ));
}

#[tokio::test]
async fn permission_reject_once_does_not_execute_tool() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let base_url =
        start_mock_openai_script(tool_server_responses("touch rejected.txt", "call_2")).await;
    let mut client =
        start_server_with_config(supervised_mock_config(temp.path(), &base_url, 10)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();

    let (response, updates, requests) =
        run_prompt_with_permissions(&mut client, &sid, Some("reject_once")).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert_eq!(requests.len(), 1);
    assert!(!cwd.join("rejected.txt").exists());
    assert!(updates.iter().any(
        |u| u["params"]["update"]["sessionUpdate"] == "tool_call_update"
            && u["params"]["update"]["status"] == "failed"
    ));
}

#[tokio::test]
async fn permission_timeout_does_not_execute_tool() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let base_url =
        start_mock_openai_script(tool_server_responses("touch timed_out.txt", "call_3")).await;
    let mut client =
        start_server_with_config(supervised_mock_config(temp.path(), &base_url, 1)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();

    let (response, _updates, requests) = run_prompt_with_permissions(&mut client, &sid, None).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert_eq!(requests.len(), 1);
    assert!(!cwd.join("timed_out.txt").exists());
}

#[tokio::test]
async fn session_cancel_stops_streaming_turn() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    // Slow mock server: send one chunk, then delay before closing.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let _ = read_http_request(&mut socket).await;
        let headers =
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        let _ = socket.write_all(headers.as_bytes()).await;
        let _ = socket
            .write_all(format!("{}\n\n", sse_text("partial")).as_bytes())
            .await;
        let _ = socket.flush().await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let base_url = format!("http://{addr}");
    let mut config = mock_provider_config(temp.path(), &base_url);
    config.autonomy.level = clawseed_config::schema::AutonomyLevel::Full;
    let mut client = start_server_with_config(config).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();

    let request_id = client.next_id;
    client.next_id += 1;
    client.send_raw(&serde_json::to_string(&json!({
        "jsonrpc": "2.0", "id": request_id, "method": "session/prompt",
        "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "write a lot" }] }
    })).unwrap()).await;
    loop {
        let message = client.recv().await;
        if message.get("method") == Some(&json!("session/update"))
            && message["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        {
            break;
        }
    }
    client
        .notify("session/cancel", json!({ "sessionId": sid }))
        .await;
    let response = loop {
        let message = client.recv().await;
        if message.get("id") == Some(&json!(request_id)) {
            break message;
        }
    };
    assert_eq!(response["result"]["stopReason"], "cancelled");
    let closed = client
        .request("session/close", json!({ "sessionId": sid }))
        .await;
    assert_eq!(closed["result"], json!({}));
}

async fn start_capturing_mock_openai(captured: Arc<Mutex<Vec<String>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let captured = Arc::clone(&captured);
            tokio::spawn(async move {
                let request = read_http_request(&mut socket).await;
                captured.lock().unwrap().push(request);
                let body = format!(
                    "{}\n\n{}\n\ndata: [DONE]\n\n",
                    sse_text("ok"),
                    sse_finish("stop")
                );
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{}",
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

async fn start_capturing_mock_openai_script(
    responses: Vec<Vec<String>>,
    captured: Arc<Mutex<Vec<String>>>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let chunks = queue.lock().unwrap().pop_front().unwrap_or_default();
            let captured = Arc::clone(&captured);
            tokio::spawn(async move {
                let request = read_http_request(&mut socket).await;
                captured.lock().unwrap().push(request);
                let mut body = String::new();
                for chunk in chunks {
                    body.push_str(&chunk);
                    body.push_str("\n\n");
                }
                body.push_str("data: [DONE]\n\n");
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

fn captured_request_json(raw: &str) -> Value {
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or(raw);
    serde_json::from_str(body).unwrap()
}

async fn start_mock_openai_error(status: &'static str, body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let body = body.clone();
            tokio::spawn(async move {
                let _ = read_http_request(&mut socket).await;
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn resource_link_prompt_blocks_are_mapped_without_fetching() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let base_url = start_capturing_mock_openai(Arc::clone(&captured)).await;
    let mut client = start_server_with_config(mock_provider_config(temp.path(), &base_url)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();

    let response = client.request("session/prompt", json!({
        "sessionId": sid,
        "prompt": [
            { "type": "text", "text": "check this file" },
            { "type": "resource_link", "uri": "file:///tmp/notes.txt", "name": "notes.txt", "mimeType": "text/plain" }
        ]
    })).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let bodies = captured.lock().unwrap();
    let request_body = bodies.join("\n");
    assert!(
        request_body.contains("check this file"),
        "user text missing: {request_body}"
    );
    assert!(
        request_body.contains("[resource_link: notes.txt (file:///tmp/notes.txt)]"),
        "resource link mapping missing: {request_body}"
    );
}

#[tokio::test]
async fn cancel_request_notification_cancels_matching_prompt() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let _ = read_http_request(&mut socket).await;
        let headers =
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        let _ = socket.write_all(headers.as_bytes()).await;
        let _ = socket
            .write_all(format!("{}\n\n", sse_text("partial")).as_bytes())
            .await;
        let _ = socket.flush().await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let base_url = format!("http://{addr}");
    let mut config = mock_provider_config(temp.path(), &base_url);
    config.autonomy.level = clawseed_config::schema::AutonomyLevel::Full;
    let mut client = start_server_with_config(config).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();

    let prompt_id = 77;
    client
        .send_raw(
            &serde_json::to_string(&json!({
                "jsonrpc": "2.0", "id": prompt_id, "method": "session/prompt",
                "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "long task" }] }
            }))
            .unwrap(),
        )
        .await;
    loop {
        let message = client.recv().await;
        if message.get("method") == Some(&json!("session/update"))
            && message["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        {
            break;
        }
    }
    client
        .notify("$/cancel_request", json!({ "requestId": prompt_id }))
        .await;
    let response = loop {
        let message = client.recv().await;
        if message.get("id") == Some(&json!(prompt_id)) {
            break message;
        }
    };
    assert_eq!(response["result"]["stopReason"], "cancelled");
}

#[tokio::test]
async fn session_busy_and_session_limit_errors() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();

    // Session limit: one active session only.
    let mut limit_config = mock_provider_config(temp.path(), "http://127.0.0.1:9");
    limit_config.acp.max_concurrent_sessions = 1;
    let mut client = start_server_with_config(limit_config).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let first = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = first["result"]["sessionId"].as_str().unwrap().to_string();
    let second = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    assert_eq!(second["error"]["code"], -33001);
    client
        .request("session/close", json!({ "sessionId": sid }))
        .await;
    let reopened = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    assert!(reopened["result"]["sessionId"].as_str().is_some());

    // Session busy: second prompt while the first turn is active.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let _ = read_http_request(&mut socket).await;
        let headers =
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        let _ = socket.write_all(headers.as_bytes()).await;
        let _ = socket
            .write_all(format!("{}\n\n", sse_text("partial")).as_bytes())
            .await;
        let _ = socket.flush().await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let mut busy_config = mock_provider_config(temp.path(), &format!("http://{addr}"));
    busy_config.autonomy.level = clawseed_config::schema::AutonomyLevel::Full;
    let mut client = start_server_with_config(busy_config).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();

    let prompt_id = 88;
    client
        .send_raw(
            &serde_json::to_string(&json!({
                "jsonrpc": "2.0", "id": prompt_id, "method": "session/prompt",
                "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "first" }] }
            }))
            .unwrap(),
        )
        .await;
    loop {
        let message = client.recv().await;
        if message.get("method") == Some(&json!("session/update"))
            && message["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        {
            break;
        }
    }
    let busy = client
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "second" }]
            }),
        )
        .await;
    assert_eq!(busy["error"]["code"], -33000);
    client
        .notify("session/cancel", json!({ "sessionId": sid }))
        .await;
    let response = loop {
        let message = client.recv().await;
        if message.get("id") == Some(&json!(prompt_id)) {
            break message;
        }
    };
    assert_eq!(response["result"]["stopReason"], "cancelled");
}

#[tokio::test]
async fn session_resume_restores_persisted_history() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();

    // First process: create a session and complete one turn.
    let base1 =
        start_mock_openai_script(vec![vec![sse_text("answer one"), sse_finish("stop")]]).await;
    let mut client1 = start_server_with_config(mock_provider_config(temp.path(), &base1)).await;
    client1
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client1
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let response = client1
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "first question" }]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");

    // Second process/server: resume the same session id and continue.
    let captured = Arc::new(Mutex::new(Vec::new()));
    let base2 = start_capturing_mock_openai(Arc::clone(&captured)).await;
    let mut client2 = start_server_with_config(mock_provider_config(temp.path(), &base2)).await;
    let init = client2
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    assert_eq!(
        init["result"]["agentCapabilities"]["sessionCapabilities"]["resume"],
        json!({})
    );
    let resumed = client2
        .request(
            "session/resume",
            json!({
                "sessionId": sid,
                "cwd": cwd,
                "mcpServers": []
            }),
        )
        .await;
    assert!(
        resumed["result"]["configOptions"].is_array(),
        "resume should return configOptions: {resumed}"
    );
    let response = client2
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "second question" }]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let bodies = captured.lock().unwrap().join("\n");
    assert!(
        bodies.contains("first question"),
        "missing prior user message: {bodies}"
    );
    assert!(
        bodies.contains("answer one"),
        "missing prior assistant message: {bodies}"
    );
    assert!(
        bodies.contains("second question"),
        "missing new user message: {bodies}"
    );
}

#[tokio::test]
async fn session_resume_unknown_returns_resource_not_found() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let mut client = start_server(temp.path()).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let resumed = client
        .request(
            "session/resume",
            json!({
                "sessionId": "sess_does_not_exist",
                "cwd": cwd,
                "mcpServers": []
            }),
        )
        .await;
    assert_eq!(resumed["error"]["code"], -32002);
    assert_eq!(resumed["error"]["data"]["sessionId"], "sess_does_not_exist");
}

fn sse_finish_with_usage(reason: &str, prompt_tokens: u64, completion_tokens: u64) -> String {
    let value = json!({
        "id": "mock",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "mock",
        "choices": [{"index": 0, "delta": {}, "finish_reason": reason}],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens + completion_tokens
        }
    });
    format!("data: {value}")
}

#[tokio::test]
async fn config_options_allow_switching_model() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let base_url = start_capturing_mock_openai(Arc::clone(&captured)).await;
    let mut config = Config {
        workspace_dir: temp.path().to_path_buf(),
        ..Config::default()
    };
    let profile = clawseed_config::schema::ModelProviderConfig {
        model: Some("model-a".into()),
        models: vec!["model-a".into(), "model-b".into()],
        base_url: Some(base_url),
        api_key: Some("test-key".into()),
        ..Default::default()
    };
    config.providers.fallback = Some("openai".into());
    config.providers.models.insert("openai".into(), profile);
    config.agent.context_window_tokens = Some(1000);
    config.autonomy.level = clawseed_config::schema::AutonomyLevel::Full;

    let mut client = start_server_with_config(config).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let options = created["result"]["configOptions"].as_array().unwrap();
    assert_eq!(options[0]["id"], "model");
    assert_eq!(options[0]["category"], "model");
    assert_eq!(options[0]["currentValue"], "model-a");
    let values: Vec<&str> = options[0]["options"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|option| option["value"].as_str())
        .collect();
    assert!(values.contains(&"model-a"));
    assert!(values.contains(&"model-b"));

    let switched = client
        .request(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "model", "value": "model-b" }),
        )
        .await;
    assert_eq!(
        switched["result"]["configOptions"][0]["currentValue"],
        "model-b"
    );
    assert!(
        client.messages.iter().any(|message| {
            message["method"] == "session/update"
                && message["params"]["update"]["sessionUpdate"] == "config_option_update"
                && message["params"]["update"]["configOptions"][0]["currentValue"] == "model-b"
        }),
        "missing config_option_update notification: {:?}",
        client.messages
    );

    let response = client
        .request(
            "session/prompt",
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "hi" }] }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let bodies = captured.lock().unwrap().join("\n");
    assert!(
        bodies.contains("\"model\":\"model-b\""),
        "model switch not sent: {bodies}"
    );

    let bad = client
        .request(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "model", "value": "missing-model" }),
        )
        .await;
    assert_eq!(bad["error"]["code"], -32602);
}

#[tokio::test]
async fn usage_update_notification_reports_context_tokens() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let base_url = start_mock_openai_script(vec![vec![
        sse_text("hi"),
        sse_finish_with_usage("stop", 42, 5),
    ]])
    .await;
    let mut config = mock_provider_config(temp.path(), &base_url);
    config.agent.context_window_tokens = Some(1000);
    let mut client = start_server_with_config(config).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let prompt_id = client.next_id;
    client.next_id += 1;
    client
        .send_raw(
            &serde_json::to_string(&json!({
                "jsonrpc": "2.0", "id": prompt_id, "method": "session/prompt",
                "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "hi" }] }
            }))
            .unwrap(),
        )
        .await;
    let mut usage = None;
    loop {
        let message = client.recv().await;
        if message.get("method") == Some(&json!("session/update")) {
            let update = &message["params"]["update"];
            if update["sessionUpdate"] == "usage_update" {
                usage = Some(update.clone());
            }
            continue;
        }
        if message.get("id") == Some(&json!(prompt_id)) {
            assert_eq!(message["result"]["stopReason"], "end_turn");
            break;
        }
    }
    let usage = usage.expect("usage_update notification missing");
    assert_eq!(usage["used"], 42);
    assert_eq!(usage["size"], 1000);
}

#[tokio::test]
async fn image_prompt_blocks_are_admitted_and_sent_to_deepseek_vision() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir_all(cwd.join(".dsh-go/uploads")).unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let base_url = start_capturing_mock_openai(Arc::clone(&captured)).await;
    let mut client =
        start_server_with_config(mock_deepseek_vision_config(temp.path(), &base_url)).await;
    let init = client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    assert_eq!(
        init["result"]["agentCapabilities"]["promptCapabilities"]["image"],
        true
    );
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let png = test_png_bytes();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&png);
    let response = client
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [
                    { "type": "text", "text": "describe this screenshot" },
                    { "type": "image", "data": encoded, "mimeType": "image/png" }
                ]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let bodies = captured.lock().unwrap();
    let body = bodies.join("\n");
    assert!(body.contains("describe this screenshot"), "{body}");
    assert!(body.contains("\"type\":\"image_url\""), "{body}");
    assert!(body.contains("data:image/png;base64,"), "{body}");
    drop(bodies);
    let media_index = temp.path().join("acp/media").join(&sid).join("index.json");
    assert!(
        media_index.is_file(),
        "session media index should exist at {media_index:?}"
    );
}

#[tokio::test]
async fn read_image_tool_uses_acp_media_admission_and_maps_content() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir_all(cwd.join(".dsh-go/uploads")).unwrap();
    let png = test_png_bytes();
    std::fs::write(cwd.join(".dsh-go/uploads/shot.png"), &png).unwrap();
    let args = json!({ "path": ".dsh-go/uploads/shot.png" }).to_string();
    let base_url = start_mock_openai_script(vec![
        vec![
            sse_tool_call("call_img", "read_image", &args),
            sse_finish("tool_calls"),
        ],
        vec![sse_text("done"), sse_finish("stop")],
    ])
    .await;
    let mut client = start_server_with_config(mock_provider_config(temp.path(), &base_url)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let request_id = client.next_id;
    client.next_id += 1;
    client
        .send_raw(
            &serde_json::to_string(&json!({
                "jsonrpc": "2.0", "id": request_id, "method": "session/prompt",
                "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "look at shot.png" }] }
            }))
            .unwrap(),
        )
        .await;
    let mut updates = Vec::new();
    let response = loop {
        let message = client.recv().await;
        if message.get("method") == Some(&json!("session/update")) {
            updates.push(message);
            continue;
        }
        if message.get("id") == Some(&json!(request_id)) {
            break message;
        }
    };
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert!(
        updates.iter().any(|update| {
            update["params"]["update"]["sessionUpdate"] == "tool_call_update"
                && update["params"]["update"]["toolCallId"] == "call_img"
                && update["params"]["update"]["status"] == "in_progress"
        }),
        "expected in_progress tool update: {updates:?}"
    );
    let tool_result = updates
        .iter()
        .find(|update| {
            update["params"]["update"]["sessionUpdate"] == "tool_call_update"
                && update["params"]["update"]["toolCallId"] == "call_img"
                && update["params"]["update"]["status"] == "completed"
        })
        .expect("completed read_image tool_call_update missing");
    let update = &tool_result["params"]["update"];
    assert_eq!(update["status"], "completed");
    assert!(
        update["rawOutput"]
            .as_str()
            .is_some_and(|output| output.contains("media_id=med_")),
        "unexpected rawOutput: {}",
        update["rawOutput"]
    );
    let image_item = update["content"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["type"] == "content" && item["content"]["type"] == "image")
        })
        .expect("tool image content missing");
    let image_data = image_item["content"]["data"]
        .as_str()
        .expect("tool image data missing");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(image_data)
            .unwrap(),
        png
    );
    assert_eq!(image_item["content"]["mimeType"], "image/png");
}

#[tokio::test]
async fn structured_resume_preserves_tool_history_and_prompt_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let args = json!({"function": "add", "values": [1, 2]}).to_string();
    let base = start_capturing_mock_openai_script(
        vec![
            vec![
                sse_tool_call("call_calc", "calculator", &args),
                sse_finish("tool_calls"),
            ],
            vec![sse_text("first done"), sse_finish("stop")],
            vec![sse_text("second done"), sse_finish("stop")],
        ],
        Arc::clone(&captured),
    )
    .await;
    let mut client1 = start_server_with_config(mock_provider_config(temp.path(), &base)).await;
    client1
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client1
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let response = client1
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "use the calculator" }]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let live_count = captured.lock().unwrap().len();
    assert_eq!(live_count, 2, "expected tool call + final model requests");
    let live_messages = {
        let requests = captured.lock().unwrap();
        let live = captured_request_json(&requests[1]);
        live["messages"].as_array().unwrap().clone()
    };
    assert!(
        live_messages.iter().any(|m| m.get("tool_calls").is_some()),
        "live request should carry structured assistant tool_calls: {live_messages:?}"
    );
    assert!(
        live_messages.iter().any(|m| m["role"] == "tool"),
        "live request should carry structured tool result: {live_messages:?}"
    );
    let persisted: Value = serde_json::from_slice(
        &std::fs::read(temp.path().join("acp/sessions").join(format!("{sid}.json"))).unwrap(),
    )
    .unwrap();
    assert!(
        persisted["history"]
            .as_array()
            .is_some_and(|h| !h.is_empty()),
        "structured history should be persisted: {persisted}"
    );
    client1
        .request("session/close", json!({ "sessionId": sid }))
        .await;

    let mut client2 = start_server_with_config(mock_provider_config(temp.path(), &base)).await;
    client2
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let resumed = client2
        .request(
            "session/resume",
            json!({ "sessionId": sid, "cwd": cwd, "mcpServers": [] }),
        )
        .await;
    assert!(resumed["result"].is_object());
    let response = client2
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "second question" }]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");

    let resumed_messages = {
        let requests = captured.lock().unwrap();
        assert_eq!(requests.len(), live_count + 1);
        captured_request_json(&requests[live_count])["messages"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert_eq!(
        &resumed_messages[..live_messages.len()],
        live_messages.as_slice(),
        "resumed request must keep the live provider-visible prefix byte-for-byte"
    );
    assert_eq!(
        resumed_messages[0], live_messages[0],
        "system prompt changed"
    );
    assert!(
        resumed_messages
            .iter()
            .any(|m| m.get("tool_calls").is_some()),
        "resumed request lost assistant tool_calls"
    );
    assert!(
        resumed_messages.iter().any(|m| m["role"] == "tool"),
        "resumed request lost tool results"
    );
    let last_user = resumed_messages.last().unwrap().to_string();
    assert!(last_user.contains("second question"), "{last_user}");
}

#[tokio::test]
async fn resume_preserves_image_attachments_and_sends_them_again() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let base = start_capturing_mock_openai_script(
        vec![
            vec![sse_text("saw image"), sse_finish("stop")],
            vec![sse_text("followed up"), sse_finish("stop")],
        ],
        Arc::clone(&captured),
    )
    .await;
    let config = mock_deepseek_vision_config(temp.path(), &base);
    let mut client1 = start_server_with_config(config.clone()).await;
    client1
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client1
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let encoded = base64::engine::general_purpose::STANDARD.encode(test_png_bytes());
    let response = client1
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [
                    { "type": "text", "text": "describe this screenshot" },
                    { "type": "image", "data": encoded, "mimeType": "image/png" }
                ]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    client1
        .request("session/close", json!({ "sessionId": sid }))
        .await;

    let mut client2 = start_server_with_config(config).await;
    client2
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    client2
        .request(
            "session/resume",
            json!({ "sessionId": sid, "cwd": cwd, "mcpServers": [] }),
        )
        .await;
    let response = client2
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "follow up question" }]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");

    let requests = captured.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let live = requests[0].clone();
    let resumed = requests[1].clone();
    assert!(live.contains("data:image/png;base64,"));
    assert!(
        resumed.contains("data:image/png;base64,"),
        "resumed request lost historical image bytes: {resumed}"
    );
    assert!(resumed.contains("describe this screenshot"));
    assert!(resumed.contains("follow up question"));
}

async fn prompt_stop_reason(base_url: &str, configure: impl FnOnce(&mut Config)) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let mut config = mock_provider_config(temp.path(), base_url);
    configure(&mut config);
    let mut client = start_server_with_config(config).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    client
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "test stop reason" }]
            }),
        )
        .await
}

#[tokio::test]
async fn maps_max_tokens_refusal_and_max_turn_requests_stop_reasons() {
    let base =
        start_mock_openai_script(vec![vec![sse_text("partial answer"), sse_finish("length")]])
            .await;
    let response = prompt_stop_reason(&base, |_| {}).await;
    assert_eq!(response["result"]["stopReason"], "max_tokens", "{response}");

    let base = start_mock_openai_script(vec![vec![
        sse_text("cannot comply"),
        sse_finish("content_filter"),
    ]])
    .await;
    let response = prompt_stop_reason(&base, |_| {}).await;
    assert_eq!(response["result"]["stopReason"], "refusal", "{response}");

    let args = json!({"function": "add", "values": [1, 2]}).to_string();
    let base = start_mock_openai_script(vec![vec![
        sse_tool_call("call_limit", "calculator", &args),
        sse_finish("tool_calls"),
    ]])
    .await;
    let response = prompt_stop_reason(&base, |config| {
        config.agent.max_tool_iterations = 1;
    })
    .await;
    assert_eq!(
        response["result"]["stopReason"], "max_turn_requests",
        "{response}"
    );
}

#[tokio::test]
async fn provider_errors_are_classified_and_secrets_redacted() {
    let secret = "sk-super-secret-value-123456";
    let body = json!({
        "error": {
            "message": format!("Authentication Fails, Your api key: {secret} is invalid"),
            "type": "authentication_error"
        }
    })
    .to_string();
    let base = start_mock_openai_error("401 Unauthorized", body).await;
    let response = prompt_stop_reason(&base, |_| {}).await;
    assert_eq!(response["error"]["code"], -32603, "{response}");
    assert_eq!(response["error"]["data"]["kind"], "authentication");
    let message = response["error"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("Provider authentication failed"),
        "{message}"
    );
    let serialized = response.to_string();
    assert!(
        !serialized.contains(secret),
        "secret leaked in ACP error: {serialized}"
    );
    assert!(message.contains("[REDACTED]"), "{message}");
}

#[tokio::test]
async fn context_overflow_error_is_classified() {
    let body = json!({
        "error": {
            "message": "This model's maximum context length is 131072 tokens",
            "type": "invalid_request_error"
        }
    })
    .to_string();
    let base = start_mock_openai_error("400 Bad Request", body).await;
    let response = prompt_stop_reason(&base, |_| {}).await;
    assert_eq!(response["error"]["code"], -32603, "{response}");
    assert_eq!(response["error"]["data"]["kind"], "context_overflow");
    assert!(
        response["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("Context window exceeded")
    );
}

fn tool_server_responses_with_args(
    name: &str,
    arguments: &Value,
    tool_call_id: &str,
) -> Vec<Vec<String>> {
    vec![
        vec![
            sse_tool_call(tool_call_id, name, &arguments.to_string()),
            sse_finish("tool_calls"),
        ],
        vec![sse_text("done"), sse_finish("stop")],
    ]
}

#[tokio::test]
async fn allow_always_and_reject_always_are_remembered_for_session() {
    // allow_always: second call of the same tool skips request_permission.
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let mut script = tool_server_responses_with_args(
        "shell",
        &json!({"command": "touch always1.txt"}),
        "call_a1",
    );
    script.extend(tool_server_responses_with_args(
        "shell",
        &json!({"command": "touch always2.txt"}),
        "call_a2",
    ));
    let base_url = start_mock_openai_script(script).await;
    let mut client =
        start_server_with_config(supervised_mock_config(temp.path(), &base_url, 10)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let (response, _updates, requests) =
        run_prompt_with_permissions(&mut client, &sid, Some("allow_always")).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert_eq!(requests.len(), 1);
    let kinds: Vec<&str> = requests[0]["params"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|option| option["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"allow_always"), "{kinds:?}");
    assert!(kinds.contains(&"reject_always"), "{kinds:?}");
    assert!(cwd.join("always1.txt").exists());
    let (response, _updates, requests) =
        run_prompt_with_permissions(&mut client, &sid, Some("allow_always")).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert!(requests.is_empty(), "second allow_always should not prompt");
    assert!(cwd.join("always2.txt").exists());

    // reject_always: second call is denied without prompting.
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let mut script = tool_server_responses_with_args(
        "shell",
        &json!({"command": "touch reject1.txt"}),
        "call_r1",
    );
    script.extend(tool_server_responses_with_args(
        "shell",
        &json!({"command": "touch reject2.txt"}),
        "call_r2",
    ));
    let base_url = start_mock_openai_script(script).await;
    let mut client =
        start_server_with_config(supervised_mock_config(temp.path(), &base_url, 10)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let (response, _updates, requests) =
        run_prompt_with_permissions(&mut client, &sid, Some("reject_always")).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert_eq!(requests.len(), 1);
    assert!(!cwd.join("reject1.txt").exists());
    let (response, updates, requests) =
        run_prompt_with_permissions(&mut client, &sid, Some("reject_always")).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert!(requests.is_empty(), "reject_always should not prompt again");
    assert!(!cwd.join("reject2.txt").exists());
    assert!(updates.iter().any(|update| {
        update["params"]["update"]["sessionUpdate"] == "tool_call_update"
            && update["params"]["update"]["status"] == "failed"
    }));
}

#[tokio::test]
async fn tool_events_include_locations_diff_content_and_in_progress() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let args = json!({"path": "note.txt", "content": "hello world\n"});
    let base_url = start_mock_openai_script(tool_server_responses_with_args(
        "file_write",
        &args,
        "call_w1",
    ))
    .await;
    let mut client = start_server_with_config(mock_provider_config(temp.path(), &base_url)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let (response, updates, _) =
        run_prompt_with_permissions(&mut client, &sid, Some("allow_once")).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let call = updates
        .iter()
        .find(|update| update["params"]["update"]["sessionUpdate"] == "tool_call")
        .expect("tool_call update missing");
    let call_update = &call["params"]["update"];
    assert_eq!(
        call_update["locations"][0]["path"],
        canonical_display(&cwd.join("note.txt"))
    );
    assert_eq!(call_update["content"][0]["type"], "diff");
    assert_eq!(call_update["content"][0]["path"], "note.txt");
    assert_eq!(call_update["content"][0]["newText"], "hello world\n");
    assert!(updates.iter().any(|update| {
        let value = &update["params"]["update"];
        value["sessionUpdate"] == "tool_call_update"
            && value["status"] == "in_progress"
            && value["locations"][0]["path"].as_str().is_some()
    }));
    let completed = updates
        .iter()
        .find(|update| {
            let value = &update["params"]["update"];
            value["sessionUpdate"] == "tool_call_update" && value["status"] == "completed"
        })
        .expect("completed update missing");
    let content = completed["params"]["update"]["content"].as_array().unwrap();
    assert!(
        content
            .iter()
            .any(|item| item["type"] == "content" && item["content"]["type"] == "text")
    );
    assert!(content.iter().any(|item| item["type"] == "diff"));
}

#[tokio::test]
async fn resource_prompt_block_is_mapped_into_model_context() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let base_url = start_capturing_mock_openai(Arc::clone(&captured)).await;
    let mut client = start_server_with_config(mock_provider_config(temp.path(), &base_url)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let response = client
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [
                    { "type": "resource", "resource": {
                        "uri": "file:///notes.txt",
                        "mimeType": "text/plain",
                        "text": "embedded resource body"
                    }}
                ]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let bodies = captured.lock().unwrap().join("\n");
    assert!(bodies.contains("[resource: file:///notes.txt]"), "{bodies}");
    assert!(bodies.contains("embedded resource body"), "{bodies}");
}

#[tokio::test]
async fn session_list_load_replays_history_and_delete_removes_it() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let base_url =
        start_mock_openai_script(vec![vec![sse_text("answer one"), sse_finish("stop")]]).await;
    let config = mock_provider_config(temp.path(), &base_url);
    let mut client = start_server_with_config(config).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let response = client
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "first question" }]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert!(
        client.messages.iter().any(|message| {
            message["method"] == "session/update"
                && message["params"]["update"]["sessionUpdate"] == "session_info_update"
                && message["params"]["update"]["title"] == "first question"
        }),
        "missing session_info_update: {:?}",
        client.messages
    );
    client
        .request("session/close", json!({ "sessionId": sid }))
        .await;

    let listed = client.request("session/list", json!({ "cwd": cwd })).await;
    let sessions = listed["result"]["sessions"].as_array().unwrap();
    let row = sessions
        .iter()
        .find(|row| row["sessionId"] == sid)
        .expect("session missing from list");
    assert_eq!(row["cwd"], canonical_display(&cwd));
    assert!(
        row["title"]
            .as_str()
            .unwrap_or("")
            .contains("first question")
    );
    assert!(chrono::DateTime::parse_from_rfc3339(row["updatedAt"].as_str().unwrap()).is_ok());

    client.messages.clear();
    let loaded = client
        .request(
            "session/load",
            json!({ "sessionId": sid, "cwd": cwd, "mcpServers": [] }),
        )
        .await;
    assert!(loaded["result"]["configOptions"].is_array(), "{loaded}");
    assert!(
        client.messages.iter().any(|message| {
            message["params"]["update"]["sessionUpdate"] == "user_message_chunk"
                && message["params"]["update"]["content"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("first question"))
        }),
        "replay missing user message: {:?}",
        client.messages
    );
    assert!(
        client.messages.iter().any(|message| {
            message["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
                && message["params"]["update"]["content"]["text"] == "answer one"
        }),
        "replay missing assistant message: {:?}",
        client.messages
    );

    let deleted = client
        .request("session/delete", json!({ "sessionId": sid }))
        .await;
    assert_eq!(deleted["result"], json!({}));
    let listed = client.request("session/list", json!({ "cwd": cwd })).await;
    assert!(
        !listed["result"]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["sessionId"] == sid)
    );
    let resumed = client
        .request(
            "session/resume",
            json!({ "sessionId": sid, "cwd": cwd, "mcpServers": [] }),
        )
        .await;
    assert_eq!(resumed["error"]["code"], -32002);
}

async fn run_prompt_with_client_requests(
    client: &mut FakeClient,
    session_id: &str,
    prompt: &str,
    mut respond: impl FnMut(&str, &Value) -> Option<Value>,
) -> (Value, Vec<Value>, Vec<(String, Value)>) {
    let request_id = client.next_id;
    client.next_id += 1;
    client
        .send_raw(
            &serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "method": "session/prompt",
                "params": {
                    "sessionId": session_id,
                    "prompt": [{ "type": "text", "text": prompt }]
                }
            }))
            .unwrap(),
        )
        .await;
    let mut updates = Vec::new();
    let mut requests = Vec::new();
    let response = loop {
        let message = client.recv().await;
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            if let Some(id) = message.get("id").cloned() {
                let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
                requests.push((method.to_string(), params.clone()));
                if let Some(result) = respond(method, &params) {
                    client
                        .send_raw(
                            &serde_json::to_string(&json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": result
                            }))
                            .unwrap(),
                        )
                        .await;
                }
                continue;
            }
            if method == "session/update" {
                updates.push(message);
            }
            continue;
        }
        if message.get("id") == Some(&json!(request_id)) {
            break message;
        }
    };
    (response, updates, requests)
}

#[tokio::test]
async fn client_filesystem_bridge_uses_client_requests_when_enabled() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let args = json!({"path": "note.txt", "content": "from model"});
    let base_url = start_mock_openai_script(tool_server_responses_with_args(
        "file_write",
        &args,
        "call_fw",
    ))
    .await;
    let mut config = mock_provider_config(temp.path(), &base_url);
    config.acp.allow_client_fs = true;
    let mut client = start_server_with_config(config).await;
    client
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": false
                }
            }),
        )
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let (response, updates, requests) =
        run_prompt_with_client_requests(&mut client, &sid, "write note", |method, params| {
            match method {
                "fs/write_text_file" => Some(json!({})),
                "fs/read_text_file" => Some(
                    json!({"content": params.get("path").and_then(Value::as_str).unwrap_or("")}),
                ),
                _ => None,
            }
        })
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let write = requests
        .iter()
        .find(|(method, _)| method == "fs/write_text_file")
        .expect("fs/write_text_file request missing");
    assert!(
        write.1["path"].as_str().unwrap_or("").ends_with("note.txt"),
        "{:?}",
        write.1
    );
    assert_eq!(write.1["content"], "from model");
    assert!(
        !cwd.join("note.txt").exists(),
        "client bridge must not write local file"
    );
    assert!(updates.iter().any(|update| {
        let value = &update["params"]["update"];
        value["sessionUpdate"] == "tool_call_update"
            && value["status"] == "completed"
            && value["rawOutput"]
                .as_str()
                .is_some_and(|output| output.contains("Wrote note.txt"))
    }));
}

#[tokio::test]
async fn client_bridge_disabled_keeps_local_file_tools() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let args = json!({"path": "local.txt", "content": "local content"});
    let base_url = start_mock_openai_script(tool_server_responses_with_args(
        "file_write",
        &args,
        "call_lw",
    ))
    .await;
    let mut client = start_server_with_config(mock_provider_config(temp.path(), &base_url)).await;
    client
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": true
                }
            }),
        )
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let (response, _updates, requests) =
        run_prompt_with_client_requests(&mut client, &sid, "write local", |_, _| None).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert!(
        requests.is_empty(),
        "client bridge must stay disabled: {requests:?}"
    );
    assert_eq!(
        std::fs::read_to_string(cwd.join("local.txt")).unwrap(),
        "local content"
    );
}

#[tokio::test]
async fn client_terminal_bridge_executes_via_client_terminal() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let args = json!({"command": "touch terminal_local.txt"});
    let base_url =
        start_mock_openai_script(tool_server_responses_with_args("shell", &args, "call_term"))
            .await;
    let mut config = mock_provider_config(temp.path(), &base_url);
    config.acp.allow_client_terminal = true;
    let mut client = start_server_with_config(config).await;
    client
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": false, "writeTextFile": false },
                    "terminal": true
                }
            }),
        )
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let (response, updates, requests) = run_prompt_with_client_requests(
        &mut client,
        &sid,
        "run terminal",
        |method, _| match method {
            "terminal/create" => Some(json!({"terminalId": "term_1"})),
            "terminal/wait_for_exit" => Some(json!({"exitCode": 0})),
            "terminal/output" => Some(json!({
                "output": "client terminal output\n",
                "truncated": false,
                "exitStatus": {"exitCode": 0}
            })),
            "terminal/release" => Some(json!({})),
            "terminal/kill" => Some(json!({})),
            _ => None,
        },
    )
    .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let methods: Vec<&str> = requests.iter().map(|(method, _)| method.as_str()).collect();
    assert!(methods.contains(&"terminal/create"), "{methods:?}");
    assert!(methods.contains(&"terminal/wait_for_exit"), "{methods:?}");
    assert!(methods.contains(&"terminal/output"), "{methods:?}");
    assert!(methods.contains(&"terminal/release"), "{methods:?}");
    assert!(
        !cwd.join("terminal_local.txt").exists(),
        "terminal bridge must not execute locally"
    );
    assert!(updates.iter().any(|update| {
        let value = &update["params"]["update"];
        value["sessionUpdate"] == "tool_call_update"
            && value["status"] == "completed"
            && value["rawOutput"]
                .as_str()
                .is_some_and(|output| output.contains("client terminal output"))
    }));
}

#[tokio::test]
async fn client_file_edit_bridge_reads_and_writes_through_client() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let args = json!({"path": "doc.txt", "old_string": "old", "new_string": "new"});
    let base_url = start_mock_openai_script(tool_server_responses_with_args(
        "file_edit",
        &args,
        "call_fe",
    ))
    .await;
    let mut config = mock_provider_config(temp.path(), &base_url);
    config.acp.allow_client_fs = true;
    let mut client = start_server_with_config(config).await;
    client
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": false
                }
            }),
        )
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let mut content = "old content\n".to_string();
    let mut writes = Vec::new();
    let (response, _updates, requests) = run_prompt_with_client_requests(
        &mut client,
        &sid,
        "edit doc",
        |method, params| match method {
            "fs/read_text_file" => Some(json!({"content": content})),
            "fs/write_text_file" => {
                content = params["content"].as_str().unwrap_or("").to_string();
                writes.push(params.clone());
                Some(json!({}))
            }
            _ => None,
        },
    )
    .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert_eq!(content, "new content\n");
    assert_eq!(writes.len(), 1);
    assert!(
        writes[0]["path"]
            .as_str()
            .unwrap_or("")
            .ends_with("doc.txt")
    );
    assert!(
        requests
            .iter()
            .any(|(method, _)| method == "fs/read_text_file")
    );
    assert!(!cwd.join("doc.txt").exists());
}

#[tokio::test]
async fn session_cancel_cancels_pending_client_request() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let args = json!({"path": "remote.txt"});
    let base_url = start_mock_openai_script(tool_server_responses_with_args(
        "file_read",
        &args,
        "call_fr",
    ))
    .await;
    let mut config = mock_provider_config(temp.path(), &base_url);
    config.acp.allow_client_fs = true;
    let mut client = start_server_with_config(config).await;
    client
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": false
                }
            }),
        )
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let request_id = client.next_id;
    client.next_id += 1;
    client
        .send_raw(
            &serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "method": "session/prompt",
                "params": {
                    "sessionId": sid,
                    "prompt": [{ "type": "text", "text": "read remote" }]
                }
            }))
            .unwrap(),
        )
        .await;
    let mut saw_fs_request = false;
    let response = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let message = client.recv().await;
            if message.get("method") == Some(&json!("fs/read_text_file")) {
                saw_fs_request = true;
                client
                    .notify("session/cancel", json!({ "sessionId": sid }))
                    .await;
                continue;
            }
            if message.get("id") == Some(&json!(request_id)) {
                break message;
            }
        }
    })
    .await
    .expect("pending client request should cancel without waiting for timeout");
    assert!(saw_fs_request);
    assert_eq!(response["result"]["stopReason"], "cancelled", "{response}");
}

#[tokio::test]
async fn thought_level_config_option_controls_reasoning_effort() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let base_url = start_capturing_mock_openai(Arc::clone(&captured)).await;
    let mut client =
        start_server_with_config(mock_deepseek_vision_config(temp.path(), &base_url)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let options = created["result"]["configOptions"].as_array().unwrap();
    let thought = options
        .iter()
        .find(|option| option["id"] == "thought_level")
        .expect("thought_level config option missing");
    assert_eq!(thought["category"], "thought_level");
    assert_eq!(thought["currentValue"], "auto");
    assert!(
        thought["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|option| option["value"] == "high")
    );

    let switched = client
        .request(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "thought_level", "value": "high" }),
        )
        .await;
    let thought = switched["result"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "thought_level")
        .unwrap();
    assert_eq!(thought["currentValue"], "high");
    assert!(client.messages.iter().any(|message| {
        message["method"] == "session/update"
            && message["params"]["update"]["sessionUpdate"] == "config_option_update"
            && message["params"]["update"]["configOptions"]
                .as_array()
                .is_some_and(|options| {
                    options.iter().any(|option| {
                        option["id"] == "thought_level" && option["currentValue"] == "high"
                    })
                })
    }));

    let response = client
        .request(
            "session/prompt",
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "hi" }] }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let bodies = captured.lock().unwrap().join("\n");
    assert!(bodies.contains("\"reasoning_effort\":\"high\""), "{bodies}");
    assert!(
        bodies.contains("\"thinking\":{\"type\":\"enabled\"}"),
        "{bodies}"
    );

    let bad = client
        .request(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "thought_level", "value": "turbo" }),
        )
        .await;
    assert_eq!(bad["error"]["code"], -32602);
}

#[tokio::test]
async fn client_file_read_bridge_supports_offset_and_limit() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let args = json!({"path": "remote.txt", "offset": 1, "limit": 1});
    let base_url = start_mock_openai_script(tool_server_responses_with_args(
        "file_read",
        &args,
        "call_ro",
    ))
    .await;
    let mut config = mock_provider_config(temp.path(), &base_url);
    config.acp.allow_client_fs = true;
    let mut client = start_server_with_config(config).await;
    client
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": false
                }
            }),
        )
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let (response, updates, _requests) = run_prompt_with_client_requests(
        &mut client,
        &sid,
        "read lines",
        |method, _| match method {
            "fs/read_text_file" => Some(json!({"content": "one\ntwo\nthree\n"})),
            _ => None,
        },
    )
    .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let completed = updates
        .iter()
        .find(|update| {
            let value = &update["params"]["update"];
            value["sessionUpdate"] == "tool_call_update" && value["status"] == "completed"
        })
        .expect("completed update missing");
    assert_eq!(completed["params"]["update"]["rawOutput"], "two\n");
}

#[tokio::test]
async fn session_load_replay_includes_image_attachments() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let base_url =
        start_mock_openai_script(vec![vec![sse_text("saw image"), sse_finish("stop")]]).await;
    let config = mock_deepseek_vision_config(temp.path(), &base_url);
    let mut client = start_server_with_config(config).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let encoded = base64::engine::general_purpose::STANDARD.encode(test_png_bytes());
    let response = client
        .request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [
                    { "type": "text", "text": "describe shot" },
                    { "type": "image", "data": encoded, "mimeType": "image/png" }
                ]
            }),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    client
        .request("session/close", json!({ "sessionId": sid }))
        .await;
    client.messages.clear();
    let loaded = client
        .request(
            "session/load",
            json!({ "sessionId": sid, "cwd": cwd, "mcpServers": [] }),
        )
        .await;
    assert!(loaded["result"].is_object(), "{loaded}");
    assert!(
        client.messages.iter().any(|message| {
            let content = &message["params"]["update"]["content"];
            message["params"]["update"]["sessionUpdate"] == "user_message_chunk"
                && content["type"] == "image"
                && content["mimeType"] == "image/png"
                && content["data"]
                    .as_str()
                    .is_some_and(|data| !data.is_empty())
        }),
        "replay missing image chunk: {:?}",
        client.messages
    );
}

#[tokio::test]
async fn long_running_shell_emits_progress_output_before_completion() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let args = json!({"command": "printf first; sleep 0.4; printf second"});
    let base_url =
        start_mock_openai_script(tool_server_responses_with_args("shell", &args, "call_prog"))
            .await;
    let mut client = start_server_with_config(mock_provider_config(temp.path(), &base_url)).await;
    client
        .request("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let created = client
        .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = created["result"]["sessionId"].as_str().unwrap().to_string();
    let (response, updates, _) =
        run_prompt_with_permissions(&mut client, &sid, Some("allow_once")).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    let progress = updates.iter().find(|update| {
        let value = &update["params"]["update"];
        value["sessionUpdate"] == "tool_call_update"
            && value["status"] == "in_progress"
            && value["content"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["content"]["text"]
                        .as_str()
                        .is_some_and(|text| text.contains("first"))
                })
            })
    });
    assert!(
        progress.is_some(),
        "missing in-progress output update: {updates:?}"
    );
    let completed = updates
        .iter()
        .find(|update| {
            let value = &update["params"]["update"];
            value["sessionUpdate"] == "tool_call_update" && value["status"] == "completed"
        })
        .expect("completed update missing");
    assert_eq!(completed["params"]["update"]["rawOutput"], "firstsecond");
}
