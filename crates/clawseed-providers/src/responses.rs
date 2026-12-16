use clawseed_api::provider::*;
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use tokio::sync::mpsc;

pub(crate) struct ResponsesProvider {
    client: reqwest::Client,
    url: String,
    key: Option<String>,
    options: crate::ProviderRuntimeOptions,
    subscription_dir: Option<std::path::PathBuf>,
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
        let mut input = Vec::new();
        let mut instructions = Vec::new();
        for msg in request.messages {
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
                    anyhow::ensure!(
                        msg.attachments.is_empty(),
                        "Image input is unavailable for this Responses channel"
                    );
                    input.push(json!({"role":"user","content":msg.with_media_context().content}));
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
            let reason = if value["type"] == "response.incomplete" {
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
            ..Default::default()
        }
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
        let mut http = self.client.post(&self.url);
        for (key, value) in &self.options.extra_headers {
            http = http.header(key, value);
        }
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
                let mut response = http.json(&body?).send().await?.error_for_status()?;
                let mut pending = Vec::new();
                while let Some(bytes) = response.chunk().await? {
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
}
