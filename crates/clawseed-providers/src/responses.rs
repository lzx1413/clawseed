use clawseed_api::provider::*;
use futures_util::{StreamExt, stream};
use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use serde_json::{Value, json};
use tokio::sync::mpsc;

pub(crate) struct ResponsesProvider {
    client: reqwest::Client,
    url: String,
    key: Option<String>,
    options: crate::ProviderRuntimeOptions,
    subscription_dir: Option<std::path::PathBuf>,
    user_agent: Option<String>,
    session_header: Option<String>,
    fallback_session_id: String,
}

impl ResponsesProvider {
    pub(crate) fn new(
        url: Option<&str>,
        key: Option<&str>,
        options: &crate::ProviderRuntimeOptions,
    ) -> anyhow::Result<Self> {
        let base = url
            .ok_or_else(|| anyhow::anyhow!("Responses requires a base URL"))?
            .trim_end_matches('/');
        let url = if base.ends_with("/responses") {
            base.to_owned()
        } else {
            format!("{base}/responses")
        };
        Ok(Self {
            url,
            subscription_dir: None,
            key: key.map(String::from),
            options: options.clone(),
            client: clawseed_config::schema::build_runtime_proxy_client_with_timeouts(
                "responses",
                options.provider_timeout_secs.unwrap_or(120),
                10,
            ),
            user_agent: None,
            session_header: None,
            fallback_session_id: format!("ses_{}", uuid::Uuid::new_v4().simple()),
        })
    }

    pub(crate) fn with_user_agent(mut self, user_agent: &str) -> Self {
        self.user_agent = Some(user_agent.to_string());
        self
    }

    /// Send a stable per-conversation session id under `header` on every request.
    pub(crate) fn with_session_header(mut self, header: &str) -> Self {
        self.session_header = Some(header.to_string());
        self
    }

    fn session_id_for(&self, explicit: Option<&str>, messages: &[ChatMessage]) -> Option<String> {
        self.session_header.as_ref()?;
        if let Some(id) = crate::compatible::derive_system_session_id(messages) {
            return Some(id);
        }
        if let Some(id) = explicit.filter(|id| !id.trim().is_empty()) {
            return Some(crate::compatible::normalize_session_id(id));
        }
        Some(
            crate::compatible::derive_session_id(messages)
                .unwrap_or_else(|| self.fallback_session_id.clone()),
        )
    }

    fn streaming_http_client_for(&self, session_id: Option<&str>) -> reqwest::Client {
        self.http_client_for_mode(session_id, true)
    }

    fn http_client_for_mode(&self, session_id: Option<&str>, streaming: bool) -> reqwest::Client {
        let timeout = self.options.provider_timeout_secs.unwrap_or(120);
        if self.user_agent.is_none()
            && self.session_header.is_none()
            && self.options.extra_headers.is_empty()
        {
            if streaming {
                return clawseed_config::schema::build_runtime_proxy_streaming_client_with_timeouts(
                    "responses",
                    timeout,
                    10,
                );
            }
            return self.client.clone();
        }
        let mut headers = HeaderMap::new();
        if let Some(user_agent) = self.user_agent.as_deref()
            && let Ok(value) = HeaderValue::from_str(user_agent)
        {
            headers.insert(USER_AGENT, value);
        }
        if let Some(header) = self.session_header.as_deref() {
            let value = session_id.unwrap_or(self.fallback_session_id.as_str());
            match (
                reqwest::header::HeaderName::from_bytes(header.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                (Ok(name), Ok(value)) => {
                    headers.insert(name, value);
                }
                _ => {
                    tracing::warn!(
                        header,
                        "Skipping invalid Responses session header name or value"
                    );
                }
            }
        }
        for (key, value) in &self.options.extra_headers {
            match (
                reqwest::header::HeaderName::from_bytes(key.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                (Ok(name), Ok(value)) => {
                    headers.insert(name, value);
                }
                _ => {
                    tracing::warn!(header = key, "Skipping invalid extra header name or value");
                }
            }
        }
        let mut builder = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .default_headers(headers);
        builder = if streaming {
            builder.read_timeout(std::time::Duration::from_secs(timeout))
        } else {
            builder.timeout(std::time::Duration::from_secs(timeout))
        };
        let builder = clawseed_config::schema::apply_runtime_proxy_to_builder(builder, "responses");
        builder.build().unwrap_or_else(|error| {
            tracing::warn!(%error, "Responses custom-header client failed; using default client");
            if streaming {
                clawseed_config::schema::build_runtime_proxy_streaming_client_with_timeouts(
                    "responses",
                    timeout,
                    10,
                )
            } else {
                self.client.clone()
            }
        })
    }

    pub(crate) fn subscription(options: &crate::ProviderRuntimeOptions) -> anyhow::Result<Self> {
        let mut provider = Self::new(Some(crate::auth::chatgpt_plan::API), None, options)?;
        provider.options.extra_headers.clear();
        provider.options.provider_max_tokens = None;
        provider.subscription_dir = Some(
            options
                .clawseed_dir
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Missing ChatGPT credentials directory"))?,
        );
        Ok(provider)
    }

    fn payload(&self, request: ChatRequest<'_>, model: &str) -> anyhow::Result<Value> {
        let prepared = crate::multimodal::prepare_image_attachments(
            request.messages,
            self.supports_image_attachments(model),
        )?;
        let mut input = Vec::new();
        let mut instructions = Vec::new();
        for msg in &prepared {
            match msg.role.as_str() {
                "system" => instructions.push(msg.content.as_str()),
                "tool" => {
                    let result: ToolResultMessage = serde_json::from_str(&msg.content)?;
                    input.push(json!({"type":"function_call_output","call_id":result.tool_call_id,"output":result.content}));
                }
                "assistant" => {
                    let wrapped = serde_json::from_str::<Value>(&msg.content).ok();
                    if let Some(calls) = wrapped.as_ref().and_then(|v| v["tool_calls"].as_array()) {
                        if let Some(text) = wrapped.as_ref().and_then(|v| v["content"].as_str()) {
                            input.push(json!({"role":"assistant","content":text}));
                        }
                        for call in calls {
                            let call: ToolCall = serde_json::from_value(call.clone())?;
                            input.push(json!({"type":"function_call","call_id":call.id,"name":call.name,"arguments":call.arguments}));
                        }
                    } else {
                        input.push(json!({"role":"assistant","content":msg.content}));
                    }
                }
                _ => {
                    let message = msg.with_media_context();
                    let (cleaned_text, image_refs) =
                        crate::multimodal::parse_image_markers(&message.content);
                    if image_refs.is_empty() {
                        input.push(json!({"role":"user","content":message.content}));
                    } else {
                        let mut parts = Vec::with_capacity(image_refs.len() + 1);
                        let trimmed = cleaned_text.trim();
                        if !trimmed.is_empty() {
                            parts.push(json!({"type":"input_text","text":trimmed}));
                        }
                        for image_ref in image_refs {
                            parts.push(json!({"type":"input_image","image_url":image_ref}));
                        }
                        input.push(json!({"role":"user","content":parts}));
                    }
                }
            }
        }
        let mut body = json!({"model":model,"stream":true,"store":false,"input":input});
        if !instructions.is_empty() {
            body["instructions"] = instructions.join("\n\n").into();
        }
        if let Some(effort) = self.options.reasoning_effort.as_deref().and_then(|value| {
            if value == "none" {
                Some("none".into())
            } else {
                crate::normalize_reasoning_effort(Some(value))
            }
        }) {
            body["reasoning"] = json!({"effort":effort});
        }
        if let Some(tools) = request.tools.filter(|tools| !tools.is_empty()) {
            let definitions: Value = tools.iter().map(|tool| json!({"type":"function","name":tool.name,"description":tool.description,"parameters":tool.parameters})).collect();
            body["tools"] = if self.subscription_dir.is_some() {
                json!([{"type":"namespace","name":"clawseed","description":"ClawSeed tools","tools":definitions}])
            } else {
                definitions
            };
        }
        if let Some(max) = self.options.provider_max_tokens {
            body["max_output_tokens"] = max.into();
        }
        Ok(body)
    }
}

fn events(data: &str) -> anyhow::Result<Vec<StreamEvent>> {
    let value: Value = serde_json::from_str(data)?;
    let response = &value["response"];
    let mut out = Vec::new();
    match value["type"].as_str().unwrap_or("") {
        "response.output_text.delta" => out.push(StreamEvent::TextDelta(StreamChunk::delta(
            value["delta"].as_str().unwrap_or(""),
        ))),
        "response.reasoning_summary_text.delta" => out.push(StreamEvent::TextDelta(
            StreamChunk::reasoning(value["delta"].as_str().unwrap_or("")),
        )),
        "response.output_item.done" if value["item"]["type"] == "function_call" => {
            let item = &value["item"];
            let call = ToolCall {
                id: item["call_id"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing call ID"))?
                    .to_owned(),
                name: item["name"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing function name"))?
                    .to_owned(),
                arguments: item["arguments"].as_str().unwrap_or("{}").to_owned(),
            };
            out.push(StreamEvent::ToolCall(call));
        }
        "response.completed" | "response.incomplete" => {
            let usage = &response["usage"];
            if usage.is_object() {
                out.push(StreamEvent::Usage(TokenUsage {
                    input_tokens: usage["input_tokens"].as_u64(),
                    output_tokens: usage["output_tokens"].as_u64(),
                    cached_input_tokens: usage["input_tokens_details"]["cached_tokens"].as_u64(),
                }));
            }
            let refused = response["incomplete_details"]["reason"].as_str()
                == Some("content_filter")
                || response["output"].as_array().is_some_and(|items| {
                    items.iter().any(|item| {
                        item["content"].as_array().is_some_and(|content| {
                            content
                                .iter()
                                .any(|part| part["type"].as_str() == Some("refusal"))
                        })
                    })
                });
            let reason = if refused {
                StopReason::Refusal
            } else if value["type"] == "response.incomplete" {
                StopReason::MaxTokens
            } else if response["output"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["type"] == "function_call"))
            {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            };
            out.push(StreamEvent::Final {
                stop_reason: reason,
            });
        }
        "error" | "response.failed" => anyhow::bail!(
            "Responses request failed: {}",
            response["error"]["code"]
                .as_str()
                .or(value["code"].as_str())
                .unwrap_or("provider_error")
        ),
        _ => {}
    }
    Ok(out)
}

#[async_trait::async_trait]
impl Provider for ResponsesProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            native_tool_calling: true,
            vision: true,
            ..Default::default()
        }
    }

    fn image_attachment_support(&self, model: &str) -> Option<bool> {
        if self.options.vision_model.as_deref() == Some(model) {
            match self.options.vision {
                clawseed_config::schema::VisionMode::Auto => {}
                clawseed_config::schema::VisionMode::Enabled => return Some(true),
                clawseed_config::schema::VisionMode::Disabled => return Some(false),
            }
        }
        let lower = model.to_ascii_lowercase();
        let known_vision = lower.starts_with("gpt-")
            || lower.starts_with("o1")
            || lower.starts_with("o3")
            || lower.starts_with("o4")
            || lower.contains("vision")
            || lower.contains("claude")
            || lower.contains("gemini");
        known_vision.then_some(true)
    }

    fn supports_image_attachments(&self, model: &str) -> bool {
        self.image_attachment_support(model) == Some(true)
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_streaming_tool_events(&self) -> bool {
        true
    }

    fn stream_chat(
        &self,
        request: ChatRequest<'_>,
        model: &str,
        _temperature: Option<f64>,
        _options: StreamOptions,
    ) -> stream::BoxStream<'static, StreamResult<StreamEvent>> {
        let body = self.payload(request, model);
        let session_id = self.session_id_for(request.session_id, request.messages);
        let client = self.streaming_http_client_for(session_id.as_deref());
        let mut http = client.post(&self.url);
        if let Some(key) = &self.key {
            http = http.bearer_auth(key);
        }
        let subscription_dir = self.subscription_dir.clone();
        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let result: anyhow::Result<()> = async {
                if let Some(dir) = subscription_dir {
                    http = http.bearer_auth(crate::auth::chatgpt_plan::access_token(&dir).await?);
                }
                let mut response = http
                    .json(&body?)
                    .send()
                    .await
                    .map_err(|error| anyhow::anyhow!(crate::options::format_error_chain(&error)))?
                    .error_for_status()?;
                let mut pending = Vec::new();
                while let Some(bytes) = response
                    .chunk()
                    .await
                    .map_err(|error| anyhow::anyhow!(crate::options::format_error_chain(&error)))?
                {
                    pending.extend_from_slice(&bytes);
                    while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                        let line: Vec<_> = pending.drain(..=end).collect();
                        let Some(data) = std::str::from_utf8(&line)?.trim().strip_prefix("data:")
                        else {
                            continue;
                        };
                        if data.trim() == "[DONE]" {
                            continue;
                        }
                        for event in events(data.trim())? {
                            let finished = matches!(event, StreamEvent::Final { .. });
                            if tx.send(Ok(event)).await.is_err() || finished {
                                return Ok(());
                            }
                        }
                    }
                    anyhow::ensure!(
                        pending.len() < 32 * 1024 * 1024,
                        "Oversized Responses event"
                    );
                }
                anyhow::bail!("Responses stream ended before completion")
            }
            .await;
            if let Err(e) = result {
                let _ = tx.send(Err(StreamError::Provider(e.to_string()))).await;
            }
        });
        tokio_stream::wrappers::ReceiverStream::new(rx).boxed()
    }

    async fn chat(
        &self,
        request: ChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<ChatResponse> {
        let mut result = ChatResponse {
            text: None,
            tool_calls: Vec::new(),
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: StopReason::EndTurn,
        };
        let mut stream = self.stream_chat(request, model, temperature, StreamOptions::new(true));
        while let Some(event) = stream.next().await {
            match event? {
                StreamEvent::TextDelta(chunk) => {
                    if let Some(reasoning) = chunk.reasoning {
                        result
                            .reasoning_content
                            .get_or_insert_with(String::new)
                            .push_str(&reasoning);
                    }
                    if !chunk.delta.is_empty() {
                        result
                            .text
                            .get_or_insert_with(String::new)
                            .push_str(&chunk.delta);
                    }
                }
                StreamEvent::ToolCall(call) => result.tool_calls.push(call),
                StreamEvent::Usage(usage) => result.usage = Some(usage),
                StreamEvent::Final { stop_reason } => {
                    result.stop_reason = stop_reason;
                    return Ok(result);
                }
                _ => {}
            }
        }
        anyhow::bail!("Responses stream ended before completion")
    }

    async fn chat_with_history(
        &self,
        messages: &[ChatMessage],
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<String> {
        Ok(self
            .chat(
                ChatRequest {
                    messages,
                    tools: None,
                    provider_extra: None,
                    session_id: None,
                },
                model,
                temperature,
            )
            .await?
            .text
            .unwrap_or_default())
    }
    async fn chat_with_system(
        &self,
        system: Option<&str>,
        message: &str,
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<String> {
        let mut messages: Vec<_> = system.into_iter().map(ChatMessage::system).collect();
        messages.push(ChatMessage::user(message));
        self.chat_with_history(&messages, model, temperature).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn stream_routes_native_tools_and_preserves_call_ids() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 2048];
            loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert_ne!(n, 0);
                request.extend_from_slice(&chunk[..n]);
                if let Some(end) = request.windows(4).position(|x| x == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    let size: usize = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if request.len() < end + 4 + size {
                        continue;
                    }
                    assert!(headers.starts_with("post /v1/responses "));
                    assert!(headers.contains("authorization: bearer test-only"));
                    let payload: Value = serde_json::from_slice(&request[end + 4..]).unwrap();
                    assert_eq!(payload["model"], "shared-model");
                    assert_eq!(payload["input"][0]["content"], "lookup");
                    assert_eq!(payload["tools"][0]["name"], "lookup");
                    assert_eq!(payload["input"][1]["type"], "function_call_output");
                    assert_eq!(payload["input"][1]["call_id"], "first");
                    break;
                }
            }
            let body = concat!(
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hello\"}\n\n",
                "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"call_id\":\"next\",\"name\":\"lookup\",\"arguments\":\"{}\"}}\n\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"type\":\"function_call\"}]}}\n\n"
            );
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        });
        let provider =
            ResponsesProvider::new(Some(&url), Some("test-only"), &Default::default()).unwrap();
        let messages = [
            ChatMessage::user("lookup"),
            ChatMessage::tool(r#"{"tool_call_id":"first","content":"result"}"#),
        ];
        let tools = [clawseed_api::tool::ToolSpec {
            name: "lookup".into(),
            description: "test".into(),
            parameters: json!({"type":"object"}),
        }];
        let response = provider
            .chat(
                ChatRequest {
                    messages: &messages,
                    tools: Some(&tools),
                    provider_extra: None,
                    session_id: None,
                },
                "shared-model",
                None,
            )
            .await
            .unwrap();
        assert_eq!(response.text.as_deref(), Some("hello"));
        assert_eq!(response.tool_calls[0].id, "next");
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        server.await.unwrap();
    }

    async fn spawn_capture_server() -> (String, tokio::task::JoinHandle<(String, Value)>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 2048];
            let (head_end, size) = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert_ne!(n, 0);
                request.extend_from_slice(&chunk[..n]);
                if let Some(end) = request.windows(4).position(|x| x == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    let size: usize = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if request.len() >= end + 4 + size {
                        break (end, size);
                    }
                }
            };
            let headers = String::from_utf8_lossy(&request[..head_end]).to_string();
            let payload: Value =
                serde_json::from_slice(&request[head_end + 4..head_end + 4 + size]).unwrap();
            let body = concat!(
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hello\"}\n\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"output\":[]}}\n\n"
            );
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            (headers, payload)
        });
        (format!("http://{addr}/v1"), server)
    }

    #[tokio::test]
    async fn structured_image_attachment_sends_input_image_part() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        std::fs::write(&path, b"test-image").unwrap();
        let (base, server) = spawn_capture_server().await;
        let options = crate::ProviderRuntimeOptions {
            vision: clawseed_config::schema::VisionMode::Enabled,
            vision_model: Some("vision-model".to_string()),
            ..Default::default()
        };
        let provider = ResponsesProvider::new(Some(&base), Some("test-only"), &options).unwrap();
        let mut message = ChatMessage::user("describe");
        message
            .attachments
            .push(clawseed_api::provider::ImageAttachment {
                id: "att_1".into(),
                mime_type: "image/png".into(),
                size_bytes: 10,
                width: 1,
                height: 1,
                resolved_path: Some(path),
            });
        let messages = [message];
        let response = provider
            .chat(
                ChatRequest {
                    messages: &messages,
                    tools: None,
                    provider_extra: None,
                    session_id: None,
                },
                "vision-model",
                None,
            )
            .await
            .unwrap();
        assert_eq!(response.text.as_deref(), Some("hello"));
        let (_, payload) = server.await.unwrap();
        let content = payload["input"][0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "input_text");
        assert_eq!(content[0]["text"], "describe");
        assert_eq!(content[1]["type"], "input_image");
        assert_eq!(
            content[1]["image_url"],
            "data:image/png;base64,dGVzdC1pbWFnZQ=="
        );
    }

    #[test]
    fn image_capability_respects_vision_override() {
        let enabled = ResponsesProvider::new(
            Some("http://127.0.0.1:9/v1"),
            None,
            &crate::ProviderRuntimeOptions {
                vision: clawseed_config::schema::VisionMode::Enabled,
                vision_model: Some("vision-model".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(enabled.image_attachment_support("vision-model"), Some(true));
        assert!(enabled.supports_image_attachments("vision-model"));

        let disabled = ResponsesProvider::new(
            Some("http://127.0.0.1:9/v1"),
            None,
            &crate::ProviderRuntimeOptions {
                vision: clawseed_config::schema::VisionMode::Disabled,
                vision_model: Some("vision-model".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            disabled.image_attachment_support("vision-model"),
            Some(false)
        );
        assert!(!disabled.supports_image_attachments("vision-model"));

        let auto = ResponsesProvider::new(Some("http://127.0.0.1:9/v1"), None, &Default::default())
            .unwrap();
        assert_eq!(auto.image_attachment_support("gpt-5"), Some(true));
        assert_eq!(auto.image_attachment_support("unknown-model"), None);
        assert!(!auto.supports_image_attachments("unknown-model"));
    }
}
