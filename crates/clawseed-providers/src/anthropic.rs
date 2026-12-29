use crate::traits::{
    ChatMessage, ChatRequest as ProviderChatRequest, ChatResponse as ProviderChatResponse,
    Provider, ProviderCapabilities, ReasoningBlock, StreamChunk, StreamError, StreamEvent,
    StreamOptions, StreamResult, TokenUsage, ToolCall as ProviderToolCall,
};
use async_trait::async_trait;
use base64::Engine as _;
use clawseed_api::tool::ToolSpec;
use futures_util::stream::{self, StreamExt};
use reqwest::Client;
use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Anthropic's API documentation lists 1.0 as the default sampling temperature.
const TEMPERATURE_DEFAULT: f64 = 1.0;
/// Anthropic's public API endpoint. Overrideable via `providers.models.<name>.base-url`.
const BASE_URL: &str = "https://api.anthropic.com";
const DEFAULT_TIMEOUT_SECS: u64 = 120;

pub struct AnthropicProvider {
    reasoning_effort: Option<String>,
    credential: Option<String>,
    base_url: String,
    max_tokens: u32,
    timeout_secs: u64,
    extra_headers: HashMap<String, String>,
    provider_extra: Option<serde_json::Value>,
    vision_override: Option<(String, bool)>,
    default_vision: bool,
    user_agent: Option<String>,
    session_header: Option<String>,
    fallback_session_id: String,
}

#[cfg(test)]
#[derive(Debug, Serialize)]
struct ChatRequest {
    model: String,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    messages: Vec<Message>,
    temperature: f64,
}

#[cfg(test)]
#[derive(Debug, Serialize)]
struct Message {
    role: String,
    content: String,
}

#[cfg(test)]
#[derive(Debug, Deserialize)]
struct ChatResponse {
    content: Vec<ContentBlock>,
}

#[cfg(test)]
#[derive(Debug, Deserialize)]
struct ContentBlock {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Serialize)]
struct NativeChatRequest<'a> {
    model: String,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<SystemPrompt>,
    messages: Vec<NativeMessage>,
    temperature: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<NativeToolSpec<'a>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
}

#[derive(Debug, Serialize)]
struct NativeMessage {
    role: String,
    content: Vec<NativeContentOut>,
}

#[derive(Debug, Serialize)]
struct ImageSource {
    #[serde(rename = "type")]
    source_type: String,
    media_type: String,
    data: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type")]
enum NativeContentOut {
    #[serde(rename = "text")]
    Text {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    #[serde(rename = "image")]
    Image { source: ImageSource },
    #[serde(rename = "tool_use")]
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    #[serde(rename = "tool_result")]
    ToolResult {
        tool_use_id: String,
        content: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    #[serde(rename = "thinking")]
    Thinking { thinking: String, signature: String },
    #[serde(rename = "redacted_thinking")]
    RedactedThinking { data: String },
}

#[derive(Debug, Serialize)]
struct NativeToolSpec<'a> {
    name: &'a str,
    description: &'a str,
    input_schema: &'a serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_control: Option<CacheControl>,
}

#[derive(Debug, Clone, Serialize)]
struct CacheControl {
    #[serde(rename = "type")]
    cache_type: String,
}

impl CacheControl {
    fn ephemeral() -> Self {
        Self {
            cache_type: "ephemeral".to_string(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum SystemPrompt {
    String(String),
    Blocks(Vec<SystemBlock>),
}

#[derive(Debug, Serialize)]
struct SystemBlock {
    #[serde(rename = "type")]
    block_type: String,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_control: Option<CacheControl>,
}

#[derive(Debug, Deserialize)]
struct NativeChatResponse {
    #[serde(default)]
    content: Vec<NativeContentIn>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
}

#[derive(Debug, Deserialize)]
struct AnthropicUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    #[serde(rename = "cache_creation_input_tokens")]
    cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
}

impl AnthropicUsage {
    fn into_token_usage(self) -> TokenUsage {
        TokenUsage {
            input_tokens: self.input_tokens.map(|input| {
                input
                    .saturating_add(self.cache_creation_input_tokens.unwrap_or(0))
                    .saturating_add(self.cache_read_input_tokens.unwrap_or(0))
            }),
            output_tokens: self.output_tokens,
            cached_input_tokens: self.cache_read_input_tokens,
        }
    }
}

#[derive(Debug, Deserialize)]
struct NativeContentIn {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    input: Option<serde_json::Value>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    signature: Option<String>,
    #[serde(default)]
    data: Option<String>,
}

pub(crate) fn thinking_fields(model: &str, effort: &str, max_tokens: u32) -> serde_json::Value {
    let level = match effort.trim().to_ascii_lowercase().as_str() {
        "none" | "off" | "disabled" => "none",
        "minimal" | "min" | "low" => "low",
        "medium" | "balanced" | "enabled" => "medium",
        "high" | "xhigh" | "extra_high" | "extra-high" | "max" => "high",
        _ => "medium",
    };
    if level == "none" {
        return serde_json::json!({"thinking":{"type":"disabled"}});
    }
    if model.contains("claude-3")
        || model.contains("-4-5")
        || model.contains("-4-1")
        || model.ends_with("-4-0")
    {
        let budget: u32 = match level {
            "low" => 1024,
            "medium" => 4096,
            _ => 8192,
        };
        if max_tokens <= 1024 {
            return serde_json::json!({});
        }
        return serde_json::json!({"thinking":{"type":"enabled","budget_tokens": budget.min(max_tokens - 1)}});
    }
    serde_json::json!({"thinking":{"type":"adaptive"},"output_config":{"effort":level}})
}

impl AnthropicProvider {
    async fn chat_once(
        &self,
        request: ProviderChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
        limits: Option<clawseed_api::provider::BackgroundLimits>,
    ) -> anyhow::Result<ProviderChatResponse> {
        let temperature = temperature.unwrap_or(self.default_temperature());
        let credential = self.credential.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "Anthropic credentials not set. Set ANTHROPIC_API_KEY or ANTHROPIC_OAUTH_TOKEN (setup-token)."
            )
        })?;

        let prepared = crate::multimodal::prepare_image_attachments(
            request.messages,
            self.supports_image_attachments(model),
        )?;
        let (system_prompt, mut messages) = Self::convert_messages(&prepared);

        // Auto-cache last message if conversation is long
        if Self::should_cache_conversation(&prepared) {
            Self::apply_cache_to_last_message(&mut messages);
        }

        // Check for tool_choice override from the agent loop (e.g. "any"
        // to force tool use for hardware requests).
        let tool_choice_override = clawseed_api::TOOL_CHOICE_OVERRIDE
            .try_with(Clone::clone)
            .ok()
            .flatten();
        let native_tools = Self::convert_tools(request.tools);
        let tool_choice = if native_tools.is_some() {
            tool_choice_override.map(|tc| serde_json::json!({ "type": tc }))
        } else {
            None
        };

        // For OAuth tokens, prepend Claude Code identity to system prompt
        let system_prompt = if Self::is_setup_token(credential) {
            Self::apply_oauth_system_prompt(system_prompt)
        } else {
            system_prompt
        };
        tracing::debug!(max_tokens = self.max_tokens, model = %model, "Anthropic streaming API request");
        let native_request = NativeChatRequest {
            model: model.to_string(),
            max_tokens: limits.map_or(self.max_tokens, |limit| limit.output_tokens),
            system: system_prompt,
            messages,
            temperature,
            tools: native_tools,
            tool_choice,
            stream: None,
        };

        let native_request =
            self.merge_extra(self.reasoning_payload(serde_json::to_value(native_request)?));
        if let Some(limits) = limits {
            anyhow::ensure!(
                serde_json::to_vec(&native_request)?.len() <= limits.request_bytes,
                "Background request exceeds cold-input budget"
            );
        }
        let session_id = self.session_id_for(request.session_id, request.messages);
        let req = self
            .http_client_for(session_id.as_deref())
            .post(format!("{}/v1/messages", self.base_url))
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .json(&native_request);

        let response = self.apply_auth(req, credential).send().await?;
        if !response.status().is_success() {
            return Err(super::api_error("Anthropic", response).await);
        }

        let native_response: NativeChatResponse = response.json().await?;
        let stop_reason = native_response.stop_reason.clone();
        Ok(Self::parse_native_response(native_response, stop_reason))
    }

    pub fn new(credential: Option<&str>) -> Self {
        Self::with_base_url(credential, None)
    }

    pub fn with_base_url(credential: Option<&str>, base_url: Option<&str>) -> Self {
        let base_url = base_url
            .map(|u| u.trim_end_matches('/'))
            .unwrap_or(BASE_URL)
            .to_string();
        Self {
            reasoning_effort: None,
            credential: credential
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(ToString::to_string),
            base_url,
            max_tokens: clawseed_api::provider::BASELINE_MAX_TOKENS,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            extra_headers: HashMap::new(),
            provider_extra: None,
            vision_override: None,
            default_vision: false,
            user_agent: None,
            session_header: None,
            fallback_session_id: format!("ses_{}", uuid::Uuid::new_v4().simple()),
        }
    }

    /// Apply shared runtime transport and request options from configuration.
    pub fn with_runtime_options(mut self, options: &crate::ProviderRuntimeOptions) -> Self {
        use clawseed_config::schema::VisionMode;
        if let Some(timeout_secs) = options.provider_timeout_secs {
            self.timeout_secs = timeout_secs;
        }
        self.extra_headers = options.extra_headers.clone();
        self.provider_extra = options.provider_extra.clone();
        self.reasoning_effort = options.reasoning_effort.clone();
        if let Some(max_tokens) = options.provider_max_tokens {
            self.max_tokens = max_tokens;
        }
        self.vision_override =
            options
                .vision_model
                .as_ref()
                .and_then(|model| match options.vision {
                    VisionMode::Auto => None,
                    VisionMode::Enabled => Some((model.clone(), true)),
                    VisionMode::Disabled => Some((model.clone(), false)),
                });
        self
    }

    /// Declare that models on this endpoint support image input by default
    /// (for example DeepSeek's Anthropic-compatible endpoint).
    pub fn with_default_vision(mut self, enabled: bool) -> Self {
        self.default_vision = enabled;
        self
    }

    pub fn with_reasoning_effort(mut self, effort: Option<String>) -> Self {
        self.reasoning_effort = effort;
        self
    }

    pub fn with_user_agent(mut self, user_agent: &str) -> Self {
        self.user_agent = Some(user_agent.to_string());
        self
    }

    /// Send a stable per-conversation session id under `header` on every request.
    pub fn with_session_header(mut self, header: &str) -> Self {
        self.session_header = Some(header.to_string());
        self
    }

    fn merge_extra(&self, mut body: serde_json::Value) -> serde_json::Value {
        if let (Some(obj), Some(extra)) = (
            body.as_object_mut(),
            self.provider_extra
                .as_ref()
                .and_then(serde_json::Value::as_object),
        ) {
            for (key, value) in extra {
                obj.insert(key.clone(), value.clone());
            }
        }
        body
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

    fn http_client_for(&self, session_id: Option<&str>) -> Client {
        self.http_client_for_mode(session_id, false)
    }

    fn streaming_http_client_for(&self, session_id: Option<&str>) -> Client {
        self.http_client_for_mode(session_id, true)
    }

    fn streaming_http_client(&self) -> Client {
        clawseed_config::schema::build_runtime_proxy_streaming_client_with_timeouts(
            "provider.anthropic",
            self.timeout_secs,
            10,
        )
    }

    fn http_client_for_mode(&self, session_id: Option<&str>, streaming: bool) -> Client {
        if self.user_agent.is_none()
            && self.session_header.is_none()
            && self.extra_headers.is_empty()
        {
            return if streaming {
                self.streaming_http_client()
            } else {
                self.http_client()
            };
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
                        "Skipping invalid Anthropic session header name or value"
                    );
                }
            }
        }
        for (key, value) in &self.extra_headers {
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
        let mut builder = Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .default_headers(headers);
        builder = if streaming {
            builder.read_timeout(std::time::Duration::from_secs(self.timeout_secs))
        } else {
            builder.timeout(std::time::Duration::from_secs(self.timeout_secs))
        };
        let builder =
            clawseed_config::schema::apply_runtime_proxy_to_builder(builder, "provider.anthropic");
        builder.build().unwrap_or_else(|error| {
            tracing::warn!(%error, "Anthropic custom-header client failed; using default client");
            if streaming {
                self.streaming_http_client()
            } else {
                self.http_client()
            }
        })
    }

    fn reasoning_payload(&self, mut body: serde_json::Value) -> serde_json::Value {
        let Some(effort) = self.reasoning_effort.as_deref().filter(|v| *v != "auto") else {
            return body;
        };
        let fields = thinking_fields(
            body["model"].as_str().unwrap_or_default(),
            effort,
            body["max_tokens"].as_u64().unwrap_or_default() as u32,
        );
        if let Some(obj) = body.as_object_mut() {
            if effort != "none" {
                obj.remove("temperature");
            }
            if let Some(fields) = fields.as_object() {
                obj.extend(fields.clone());
            }
        }
        body
    }

    /// Override the maximum output tokens for API requests.
    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    fn is_setup_token(token: &str) -> bool {
        token.starts_with("sk-ant-oat01-")
    }

    fn apply_auth(
        &self,
        request: reqwest::RequestBuilder,
        credential: &str,
    ) -> reqwest::RequestBuilder {
        if Self::is_setup_token(credential) {
            request
                .header("Authorization", format!("Bearer {credential}"))
                .header(
                    "anthropic-beta",
                    "claude-code-20250219,oauth-2025-04-20,interleaved-thinking-2025-05-14",
                )
                .header("anthropic-dangerous-direct-browser-access", "true")
        } else {
            request.header("x-api-key", credential)
        }
    }

    /// For OAuth tokens, Anthropic requires the system prompt to start with the
    /// Claude Code identity prefix. This prepends it to any existing system prompt.
    fn apply_oauth_system_prompt(system: Option<SystemPrompt>) -> Option<SystemPrompt> {
        let prefix = SystemBlock {
            block_type: "text".to_string(),
            text: "You are Claude Code, Anthropic's official CLI for Claude.".to_string(),
            cache_control: Some(CacheControl::ephemeral()),
        };
        match system {
            Some(SystemPrompt::Blocks(mut blocks)) => {
                blocks.insert(0, prefix);
                Some(SystemPrompt::Blocks(blocks))
            }
            Some(SystemPrompt::String(s)) => Some(SystemPrompt::Blocks(vec![
                prefix,
                SystemBlock {
                    block_type: "text".to_string(),
                    text: s,
                    cache_control: Some(CacheControl::ephemeral()),
                },
            ])),
            None => Some(SystemPrompt::Blocks(vec![prefix])),
        }
    }

    /// Cache system prompts larger than ~1024 tokens (3KB of text)
    #[cfg(test)]
    fn should_cache_system(text: &str) -> bool {
        text.len() > 3072
    }

    /// Cache conversations with more than 1 non-system message (i.e. after first exchange)
    fn should_cache_conversation(messages: &[ChatMessage]) -> bool {
        messages.iter().filter(|m| m.role != "system").count() > 1
    }

    /// Apply cache control to the last message content block
    fn apply_cache_to_last_message(messages: &mut [NativeMessage]) {
        if let Some(last_msg) = messages.last_mut()
            && let Some(last_content) = last_msg.content.last_mut()
        {
            match last_content {
                NativeContentOut::Text { cache_control, .. }
                | NativeContentOut::ToolResult { cache_control, .. } => {
                    *cache_control = Some(CacheControl::ephemeral());
                }
                NativeContentOut::ToolUse { .. }
                | NativeContentOut::Image { .. }
                | NativeContentOut::Thinking { .. }
                | NativeContentOut::RedactedThinking { .. } => {}
            }
        }
    }

    fn convert_tools<'a>(tools: Option<&'a [ToolSpec]>) -> Option<Vec<NativeToolSpec<'a>>> {
        let items = tools?;
        if items.is_empty() {
            return None;
        }
        let mut native_tools: Vec<NativeToolSpec<'a>> = items
            .iter()
            .map(|tool| NativeToolSpec {
                name: &tool.name,
                description: &tool.description,
                input_schema: &tool.parameters,
                cache_control: None,
            })
            .collect();

        // Cache the last tool definition (caches all tools)
        if let Some(last_tool) = native_tools.last_mut() {
            last_tool.cache_control = Some(CacheControl::ephemeral());
        }

        Some(native_tools)
    }

    fn parse_assistant_tool_call_message(content: &str) -> Option<Vec<NativeContentOut>> {
        let value = serde_json::from_str::<serde_json::Value>(content).ok()?;
        let tool_calls = value
            .get("tool_calls")
            .and_then(|v| serde_json::from_value::<Vec<ProviderToolCall>>(v.clone()).ok())?;

        let mut blocks = Vec::new();
        if let Some(raw_blocks) = value.get("reasoning_blocks")
            && let Ok(reasoning_blocks) =
                serde_json::from_value::<Vec<ReasoningBlock>>(raw_blocks.clone())
        {
            for block in reasoning_blocks {
                match block {
                    ReasoningBlock::Thinking {
                        thinking,
                        signature,
                    } => blocks.push(NativeContentOut::Thinking {
                        thinking,
                        signature,
                    }),
                    ReasoningBlock::RedactedThinking { data } => {
                        blocks.push(NativeContentOut::RedactedThinking { data });
                    }
                }
            }
        }
        if let Some(text) = value
            .get("content")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            blocks.push(NativeContentOut::Text {
                text: text.to_string(),
                cache_control: None,
            });
        }
        for call in tool_calls {
            let input = serde_json::from_str::<serde_json::Value>(&call.arguments)
                .unwrap_or_else(|_| serde_json::Value::Object(serde_json::Map::new()));
            blocks.push(NativeContentOut::ToolUse {
                id: call.id,
                name: call.name,
                input,
                cache_control: None,
            });
        }
        Some(blocks)
    }

    fn parse_tool_result_message(content: &str) -> Option<NativeMessage> {
        let value = serde_json::from_str::<serde_json::Value>(content).ok()?;
        let tool_use_id = value
            .get("tool_call_id")
            .and_then(serde_json::Value::as_str)?
            .to_string();
        let result = value
            .get("content")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();
        Some(NativeMessage {
            role: "user".to_string(),
            content: vec![NativeContentOut::ToolResult {
                tool_use_id,
                content: result,
                cache_control: None,
            }],
        })
    }

    fn convert_messages(messages: &[ChatMessage]) -> (Option<SystemPrompt>, Vec<NativeMessage>) {
        let mut system_text = None;
        let mut system_stable_prefix: Option<String> = None;
        let mut native_messages = Vec::new();

        for msg in messages {
            match msg.role.as_str() {
                "system" => {
                    if system_text.is_none() {
                        system_text = Some(msg.content.clone());
                        system_stable_prefix = msg.stable_prefix.clone();
                    }
                }
                "assistant" => {
                    if let Some(blocks) = Self::parse_assistant_tool_call_message(&msg.content) {
                        native_messages.push(NativeMessage {
                            role: "assistant".to_string(),
                            content: blocks,
                        });
                    } else if !msg.content.trim().is_empty() {
                        native_messages.push(NativeMessage {
                            role: "assistant".to_string(),
                            content: vec![NativeContentOut::Text {
                                text: msg.content.clone(),
                                cache_control: None,
                            }],
                        });
                    }
                }
                "tool" => {
                    let tool_msg = if let Some(tr) = Self::parse_tool_result_message(&msg.content) {
                        tr
                    } else if !msg.content.trim().is_empty() {
                        NativeMessage {
                            role: "user".to_string(),
                            content: vec![NativeContentOut::Text {
                                text: msg.content.clone(),
                                cache_control: None,
                            }],
                        }
                    } else {
                        continue;
                    };
                    // Tool results map to role "user"; merge consecutive ones
                    // into a single message so Anthropic doesn't reject the
                    // request for having adjacent same-role messages.
                    if native_messages
                        .last()
                        .is_some_and(|m| m.role == tool_msg.role)
                    {
                        native_messages
                            .last_mut()
                            .unwrap()
                            .content
                            .extend(tool_msg.content);
                    } else {
                        native_messages.push(tool_msg);
                    }
                }
                _ => {
                    // Parse image markers from user message content
                    let (text, image_refs) = crate::multimodal::parse_image_markers(&msg.content);
                    let mut content_blocks: Vec<NativeContentOut> = Vec::new();

                    // Add image content blocks for each image reference
                    for img_ref in &image_refs {
                        let (media_type, data) = if img_ref.starts_with("data:") {
                            // Data URI format: data:image/jpeg;base64,/9j/4AAQ...
                            if let Some(comma) = img_ref.find(',') {
                                let header = &img_ref[5..comma];
                                let mime =
                                    header.split(';').next().unwrap_or("image/jpeg").to_string();
                                let b64 = img_ref[comma + 1..].trim().to_string();
                                (mime, b64)
                            } else {
                                continue;
                            }
                        } else if std::path::Path::new(img_ref.trim()).exists() {
                            // Local file path
                            match std::fs::read(img_ref.trim()) {
                                Ok(bytes) => {
                                    let b64 =
                                        base64::engine::general_purpose::STANDARD.encode(&bytes);
                                    let ext = std::path::Path::new(img_ref.trim())
                                        .extension()
                                        .and_then(|e| e.to_str())
                                        .unwrap_or("jpg");
                                    let mime = match ext {
                                        "png" => "image/png",
                                        "gif" => "image/gif",
                                        "webp" => "image/webp",
                                        _ => "image/jpeg",
                                    }
                                    .to_string();
                                    (mime, b64)
                                }
                                Err(_) => continue,
                            }
                        } else {
                            continue;
                        };

                        content_blocks.push(NativeContentOut::Image {
                            source: ImageSource {
                                source_type: "base64".to_string(),
                                media_type,
                                data,
                            },
                        });
                    }

                    // Add text content block (skip empty text when images are present)
                    if text.is_empty() && !image_refs.is_empty() {
                        content_blocks.push(NativeContentOut::Text {
                            text: "[image]".to_string(),
                            cache_control: None,
                        });
                    } else if !text.trim().is_empty() {
                        content_blocks.push(NativeContentOut::Text {
                            text,
                            cache_control: None,
                        });
                    }

                    // Merge into previous user message if present (e.g.
                    // when a user message immediately follows tool results
                    // which are also role "user" in Anthropic's format).
                    if native_messages.last().is_some_and(|m| m.role == "user") {
                        native_messages
                            .last_mut()
                            .unwrap()
                            .content
                            .extend(content_blocks);
                    } else {
                        native_messages.push(NativeMessage {
                            role: "user".to_string(),
                            content: content_blocks,
                        });
                    }
                }
            }
        }

        // Build system prompt from partitioned or legacy format
        let system_prompt = system_text.map(|text| {
            if let Some(stable) = system_stable_prefix
                && !stable.is_empty()
                && text.starts_with(&stable)
                && stable.len() < text.len()
            {
                // Partitioned: split at exactly stable.len(). The preamble (if any)
                // is already part of the stable prefix (see prompt.rs
                // build_partitioned), so we only trim the "\n\n" separator
                // between the two halves.
                let dynamic = text[stable.len()..].trim_start_matches('\n').to_string();
                SystemPrompt::Blocks(vec![
                    SystemBlock {
                        block_type: "text".to_string(),
                        text: stable,
                        cache_control: Some(CacheControl::ephemeral()),
                    },
                    SystemBlock {
                        block_type: "text".to_string(),
                        text: dynamic,
                        cache_control: None, // Dynamic block NOT cached
                    },
                ])
            } else {
                // Legacy: single block with cache_control
                SystemPrompt::Blocks(vec![SystemBlock {
                    block_type: "text".to_string(),
                    text,
                    cache_control: Some(CacheControl::ephemeral()),
                }])
            }
        });

        (system_prompt, native_messages)
    }

    fn parse_native_response(
        response: NativeChatResponse,
        stop_reason: Option<String>,
    ) -> ProviderChatResponse {
        let mut text_parts = Vec::new();
        let mut reasoning_parts = Vec::new();
        let mut reasoning_blocks = Vec::new();
        let mut tool_calls = Vec::new();

        let usage = response.usage.map(AnthropicUsage::into_token_usage);

        for block in response.content {
            match block.kind.as_str() {
                "text" => {
                    if let Some(text) = block.text.map(|t| t.trim().to_string())
                        && !text.is_empty()
                    {
                        text_parts.push(text);
                    }
                }
                "thinking" => {
                    let thinking = block.thinking.unwrap_or_default();
                    let signature = block.signature.unwrap_or_default();
                    if !thinking.trim().is_empty() {
                        reasoning_parts.push(thinking.clone());
                    }
                    if !thinking.is_empty() || !signature.is_empty() {
                        reasoning_blocks.push(ReasoningBlock::Thinking {
                            thinking,
                            signature,
                        });
                    }
                }
                "redacted_thinking" => {
                    if let Some(data) = block.data {
                        reasoning_blocks.push(ReasoningBlock::RedactedThinking { data });
                    }
                }
                "tool_use" => {
                    let name = block.name.unwrap_or_default();
                    if name.is_empty() {
                        continue;
                    }
                    let arguments = block
                        .input
                        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
                    tool_calls.push(ProviderToolCall {
                        id: block.id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
                        name,
                        arguments: arguments.to_string(),
                    });
                }
                _ => {}
            }
        }

        ProviderChatResponse {
            text: if text_parts.is_empty() {
                None
            } else {
                Some(text_parts.join("\n"))
            },
            tool_calls,
            usage,
            reasoning_content: if reasoning_parts.is_empty() {
                None
            } else {
                Some(reasoning_parts.join("\n"))
            },
            reasoning_blocks,
            stop_reason: match stop_reason.as_deref() {
                Some("max_tokens") => clawseed_api::provider::StopReason::MaxTokens,
                Some("refusal") => clawseed_api::provider::StopReason::Refusal,
                Some("tool_use") => clawseed_api::provider::StopReason::ToolUse,
                _ => clawseed_api::provider::StopReason::EndTurn,
            },
        }
    }

    fn http_client(&self) -> Client {
        clawseed_config::schema::build_runtime_proxy_client_with_timeouts(
            "provider.anthropic",
            self.timeout_secs,
            10,
        )
    }

    /// Build a streaming request body from a `NativeChatRequest`.
    fn build_streaming_request(request: &NativeChatRequest<'_>) -> serde_json::Value {
        let mut body =
            serde_json::to_value(request).expect("NativeChatRequest should serialize to JSON");
        body["stream"] = serde_json::Value::Bool(true);
        body
    }

    /// Parse Anthropic SSE lines from `response` and send `StreamEvent`s to `tx`.
    async fn parse_anthropic_sse(
        response: reqwest::Response,
        tx: &tokio::sync::mpsc::Sender<StreamResult<StreamEvent>>,
    ) {
        use tokio::io::AsyncBufReadExt;
        use tokio_util::io::StreamReader;

        let byte_stream = response
            .bytes_stream()
            .map(|result| result.map_err(std::io::Error::other));
        let reader = StreamReader::new(byte_stream);
        let mut lines = reader.lines();

        let mut usage = TokenUsage::default();
        let mut tool_id: Option<String> = None;
        let mut tool_name: Option<String> = None;
        let mut tool_input_json = String::new();
        let mut thinking_text = String::new();
        let mut thinking_signature = String::new();
        let mut active_thinking = false;
        let mut last_stop_reason = clawseed_api::provider::StopReason::EndTurn;

        loop {
            let line = match lines.next_line().await {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(error) => {
                    let _ = tx
                        .send(Err(StreamError::Http(crate::options::format_error_chain(
                            &error,
                        ))))
                        .await;
                    return;
                }
            };
            let line = line.trim().to_string();
            if !line.starts_with("data: ") {
                continue;
            }
            let json_str = &line["data: ".len()..];

            let event: serde_json::Value = match serde_json::from_str(json_str) {
                Ok(v) => v,
                Err(_) => continue,
            };

            let event_type = event
                .get("type")
                .and_then(|t| t.as_str())
                .unwrap_or_default();

            match event_type {
                "message_start" => {
                    if let Some(value) = event.pointer("/message/usage")
                        && let Ok(parsed) = serde_json::from_value::<AnthropicUsage>(value.clone())
                    {
                        usage = parsed.into_token_usage();
                        // message_start's output count is provisional.
                        usage.output_tokens = None;
                        let _ = tx.send(Ok(StreamEvent::Usage(usage.clone()))).await;
                    }
                    let model = event
                        .get("message")
                        .and_then(|m| m.get("model"))
                        .and_then(|m| m.as_str())
                        .unwrap_or("unknown");
                    let input_tokens = event
                        .get("message")
                        .and_then(|m| m.get("usage"))
                        .and_then(|u| u.get("input_tokens"))
                        .and_then(|t| t.as_u64())
                        .unwrap_or(0);
                    tracing::debug!(
                        model = %model,
                        input_tokens = input_tokens,
                        "Anthropic stream: message_start"
                    );
                }
                "content_block_start" => {
                    if let Some(block) = event.get("content_block") {
                        let block_type = block
                            .get("type")
                            .and_then(|t| t.as_str())
                            .unwrap_or_default();
                        if block_type == "tool_use" {
                            let _ = tx.send(Ok(StreamEvent::OutputStarted)).await;
                            if let Some(id) = tool_id.take() {
                                let name = tool_name.take().unwrap_or_default();
                                let input = std::mem::take(&mut tool_input_json);
                                let _ = tx
                                    .send(Ok(StreamEvent::ToolCall(ProviderToolCall {
                                        id,
                                        name,
                                        arguments: input,
                                    })))
                                    .await;
                            }
                            tool_id = block
                                .get("id")
                                .and_then(|v| v.as_str())
                                .map(ToString::to_string);
                            tool_name = block
                                .get("name")
                                .and_then(|v| v.as_str())
                                .map(ToString::to_string);
                            tool_input_json.clear();
                        } else if block_type == "thinking" {
                            active_thinking = true;
                            thinking_text.clear();
                            thinking_signature.clear();
                        } else if block_type == "redacted_thinking"
                            && let Some(data) = block.get("data").and_then(|v| v.as_str())
                        {
                            let _ = tx
                                .send(Ok(StreamEvent::ReasoningBlock(
                                    ReasoningBlock::RedactedThinking {
                                        data: data.to_string(),
                                    },
                                )))
                                .await;
                        }
                    }
                }
                "content_block_delta" => {
                    if let Some(delta) = event.get("delta") {
                        let delta_type = delta
                            .get("type")
                            .and_then(|t| t.as_str())
                            .unwrap_or_default();
                        match delta_type {
                            "text_delta" => {
                                if let Some(text) = delta.get("text").and_then(|t| t.as_str())
                                    && !text.is_empty()
                                    && tx
                                        .send(Ok(StreamEvent::TextDelta(StreamChunk::delta(
                                            text.to_string(),
                                        ))))
                                        .await
                                        .is_err()
                                {
                                    return;
                                }
                            }
                            "thinking_delta" => {
                                if let Some(text) = delta.get("thinking").and_then(|v| v.as_str()) {
                                    thinking_text.push_str(text);
                                    let _ = tx
                                        .send(Ok(StreamEvent::TextDelta(StreamChunk::reasoning(
                                            text.to_owned(),
                                        ))))
                                        .await;
                                }
                            }
                            "signature_delta" => {
                                if let Some(signature) =
                                    delta.get("signature").and_then(|v| v.as_str())
                                {
                                    thinking_signature.push_str(signature);
                                }
                            }
                            "input_json_delta" => {
                                if let Some(json) =
                                    delta.get("partial_json").and_then(|j| j.as_str())
                                {
                                    tool_input_json.push_str(json);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "content_block_stop" => {
                    if active_thinking {
                        active_thinking = false;
                        let thinking = std::mem::take(&mut thinking_text);
                        let signature = std::mem::take(&mut thinking_signature);
                        if !signature.is_empty() {
                            let _ = tx
                                .send(Ok(StreamEvent::ReasoningBlock(ReasoningBlock::Thinking {
                                    thinking,
                                    signature,
                                })))
                                .await;
                        }
                    }
                    if let Some(id) = tool_id.take() {
                        let name = tool_name.take().unwrap_or_default();
                        let input = std::mem::take(&mut tool_input_json);
                        let _ = tx
                            .send(Ok(StreamEvent::ToolCall(ProviderToolCall {
                                id,
                                name,
                                arguments: input,
                            })))
                            .await;
                    }
                }
                "message_delta" => {
                    if let Some(output) = event
                        .pointer("/usage/output_tokens")
                        .and_then(|v| v.as_u64())
                    {
                        usage.output_tokens = Some(output);
                        let _ = tx.send(Ok(StreamEvent::Usage(usage.clone()))).await;
                    }
                    let stop_reason_str = event
                        .get("delta")
                        .and_then(|d| d.get("stop_reason"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("none");
                    let output_tokens = event
                        .get("usage")
                        .and_then(|u| u.get("output_tokens"))
                        .and_then(|t| t.as_u64())
                        .unwrap_or(0);
                    last_stop_reason = match stop_reason_str {
                        "max_tokens" => {
                            tracing::warn!(
                                output_tokens = output_tokens,
                                "Anthropic response truncated: hit max_tokens limit."
                            );
                            clawseed_api::provider::StopReason::MaxTokens
                        }
                        "refusal" => clawseed_api::provider::StopReason::Refusal,
                        "tool_use" => clawseed_api::provider::StopReason::ToolUse,
                        _ => {
                            tracing::debug!(
                                stop_reason = %stop_reason_str,
                                output_tokens = output_tokens,
                                "Anthropic stream: message_delta"
                            );
                            clawseed_api::provider::StopReason::EndTurn
                        }
                    };
                }
                "message_stop" => {
                    tracing::debug!("Anthropic stream: message_stop");
                    let _ = tx
                        .send(Ok(StreamEvent::Final {
                            stop_reason: last_stop_reason,
                        }))
                        .await;
                    return;
                }
                "error" => {
                    let msg = event
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                        .unwrap_or("unknown streaming error");
                    let _ = tx.send(Err(StreamError::Provider(msg.to_string()))).await;
                    return;
                }
                _ => {}
            }
        }

        let _ = tx
            .send(Ok(StreamEvent::Final {
                stop_reason: last_stop_reason,
            }))
            .await;
    }
}

#[async_trait]
impl Provider for AnthropicProvider {
    // ── Provider-family defaults ──
    fn default_temperature(&self) -> f64 {
        TEMPERATURE_DEFAULT
    }

    fn default_base_url(&self) -> Option<&str> {
        Some(BASE_URL)
    }

    async fn chat_with_system(
        &self,
        system_prompt: Option<&str>,
        message: &str,
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<String> {
        let temperature = temperature.unwrap_or(self.default_temperature());
        let credential = self.credential.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "Anthropic credentials not set. Set ANTHROPIC_API_KEY or ANTHROPIC_OAUTH_TOKEN (setup-token)."
            )
        })?;

        let system = system_prompt.map(|s| SystemPrompt::String(s.to_string()));
        let system = if Self::is_setup_token(credential) {
            Self::apply_oauth_system_prompt(system)
        } else {
            system
        };

        tracing::debug!(max_tokens = self.max_tokens, model = %model, "Anthropic API request");
        let request = NativeChatRequest {
            model: model.to_string(),
            max_tokens: self.max_tokens,
            system,
            messages: vec![NativeMessage {
                role: "user".to_string(),
                content: vec![NativeContentOut::Text {
                    text: message.to_string(),
                    cache_control: None,
                }],
            }],
            temperature,
            tools: None,
            tool_choice: None,
            stream: None,
        };

        let session_messages = [
            system_prompt.map(ChatMessage::system),
            Some(ChatMessage::user(message)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let session_id = self.session_id_for(None, &session_messages);
        let body = self.merge_extra(self.reasoning_payload(serde_json::to_value(&request)?));
        let request = self
            .http_client_for(session_id.as_deref())
            .post(format!("{}/v1/messages", self.base_url))
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .json(&body);

        let request = self.apply_auth(request, credential);

        let response = request.send().await?;

        if !response.status().is_success() {
            return Err(super::api_error("Anthropic", response).await);
        }

        let chat_response: NativeChatResponse = response.json().await?;
        let parsed = Self::parse_native_response(chat_response, None);
        parsed
            .text
            .ok_or_else(|| anyhow::anyhow!("No response from Anthropic"))
    }

    async fn chat(
        &self,
        request: ProviderChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<ProviderChatResponse> {
        self.chat_once(request, model, temperature, None).await
    }

    async fn background_chat(
        &self,
        request: ProviderChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
        limits: clawseed_api::provider::BackgroundLimits,
    ) -> anyhow::Result<ProviderChatResponse> {
        self.chat_once(request, model, temperature, Some(limits))
            .await
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            native_tool_calling: true,
            vision: true,
            cache_strategy: clawseed_api::provider::CacheStrategy::ExplicitAnthropic,
        }
    }

    fn supports_native_tools(&self) -> bool {
        true
    }

    fn image_attachment_support(&self, model: &str) -> Option<bool> {
        if let Some((configured_model, enabled)) = &self.vision_override
            && configured_model == model
        {
            return Some(*enabled);
        }
        if self.default_vision || model.to_ascii_lowercase().contains("claude") {
            Some(true)
        } else {
            None
        }
    }

    fn supports_image_attachments(&self, model: &str) -> bool {
        self.image_attachment_support(model).unwrap_or(false)
    }

    async fn chat_with_tools(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<ProviderChatResponse> {
        // Convert OpenAI-format tool JSON to ToolSpec so we can reuse the
        // existing `chat()` method which handles full message history,
        // system prompt extraction, caching, and Anthropic native formatting.
        let tool_specs: Vec<ToolSpec> = tools
            .iter()
            .filter_map(|t| {
                let func = t.get("function").or_else(|| {
                    tracing::warn!("Skipping malformed tool definition (missing 'function' key)");
                    None
                })?;
                let name = func.get("name").and_then(|n| n.as_str()).or_else(|| {
                    tracing::warn!("Skipping tool with missing or non-string 'name'");
                    None
                })?;
                Some(ToolSpec {
                    name: name.to_string(),
                    description: func
                        .get("description")
                        .and_then(|d| d.as_str())
                        .unwrap_or("")
                        .to_string(),
                    parameters: func
                        .get("parameters")
                        .cloned()
                        .unwrap_or(serde_json::json!({"type": "object"})),
                })
            })
            .collect();

        let request = ProviderChatRequest {
            messages,
            tools: if tool_specs.is_empty() {
                None
            } else {
                Some(&tool_specs)
            },
            provider_extra: None,
            session_id: None,
        };
        self.chat(request, model, temperature).await
    }

    async fn warmup(&self) -> anyhow::Result<()> {
        if let Some(credential) = self.credential.as_ref() {
            let session_id = self.session_id_for(None, &[]);
            let mut request = self
                .http_client_for(session_id.as_deref())
                .post(format!("{}/v1/messages", self.base_url))
                .header("anthropic-version", "2023-06-01");
            request = self.apply_auth(request, credential);
            // Send a minimal request; the goal is TLS + HTTP/2 setup, not a valid response.
            // Anthropic has no lightweight GET endpoint, so we accept any non-network error.
            let _ = request.send().await?;
        }
        Ok(())
    }

    async fn list_models(&self) -> anyhow::Result<Vec<String>> {
        // Anthropic's /v1/models requires a credential. Onboard pulls the
        // catalog from models.dev before the user has entered a key.
        crate::models_dev::list_models_for("anthropic").await
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_streaming_tool_events(&self) -> bool {
        true
    }

    fn stream_chat(
        &self,
        request: ProviderChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
        options: StreamOptions,
    ) -> stream::BoxStream<'static, StreamResult<StreamEvent>> {
        if !options.enabled {
            return stream::once(async {
                Ok(StreamEvent::Final {
                    stop_reason: clawseed_api::provider::StopReason::EndTurn,
                })
            })
            .boxed();
        }
        let temperature = temperature.unwrap_or(self.default_temperature());

        let credential = match self.credential.as_ref() {
            Some(c) => c.clone(),
            None => {
                return stream::once(async {
                    Err(StreamError::Provider(
                        "Anthropic credentials not set".to_string(),
                    ))
                })
                .boxed();
            }
        };

        let prepared = match crate::multimodal::prepare_image_attachments(
            request.messages,
            self.supports_image_attachments(model),
        ) {
            Ok(messages) => messages,
            Err(error) => {
                return stream::once(async move { Err(StreamError::Provider(error.to_string())) })
                    .boxed();
            }
        };
        let (system_prompt, mut messages) = Self::convert_messages(&prepared);
        if Self::should_cache_conversation(&prepared) {
            Self::apply_cache_to_last_message(&mut messages);
        }

        let tool_choice_override = clawseed_api::TOOL_CHOICE_OVERRIDE
            .try_with(Clone::clone)
            .ok()
            .flatten();
        let native_tools = Self::convert_tools(request.tools);
        let tool_choice = if native_tools.is_some() {
            tool_choice_override.map(|tc| serde_json::json!({ "type": tc }))
        } else {
            None
        };

        let system_prompt = if Self::is_setup_token(&credential) {
            Self::apply_oauth_system_prompt(system_prompt)
        } else {
            system_prompt
        };

        tracing::debug!(max_tokens = self.max_tokens, model = %model, "Anthropic stream_chat request");
        let native_request = NativeChatRequest {
            model: model.to_string(),
            max_tokens: self.max_tokens,
            system: system_prompt,
            messages,
            temperature,
            tools: native_tools,
            tool_choice,
            stream: Some(true),
        };

        let body = self
            .merge_extra(self.reasoning_payload(Self::build_streaming_request(&native_request)));
        let session_id = self.session_id_for(request.session_id, request.messages);
        let client = self.streaming_http_client_for(session_id.as_deref());
        let url = format!("{}/v1/messages", self.base_url);
        let is_oauth = Self::is_setup_token(&credential);

        let (tx, rx) = tokio::sync::mpsc::channel::<StreamResult<StreamEvent>>(64);

        tokio::spawn(async move {
            let mut req = client
                .post(&url)
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json")
                .json(&body);

            if is_oauth {
                req = req
                    .header("Authorization", format!("Bearer {credential}"))
                    .header(
                        "anthropic-beta",
                        "claude-code-20250219,oauth-2025-04-20,interleaved-thinking-2025-05-14",
                    )
                    .header("anthropic-dangerous-direct-browser-access", "true");
            } else {
                req = req.header("x-api-key", &credential);
            }

            let response = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx
                        .send(Err(StreamError::Http(crate::options::format_error_chain(
                            &e,
                        ))))
                        .await;
                    return;
                }
            };

            if !response.status().is_success() {
                let status = response.status();
                let error = response
                    .text()
                    .await
                    .unwrap_or_else(|_| format!("HTTP error: {status}"));
                let _ = tx
                    .send(Err(StreamError::Provider(format!("{status}: {error}"))))
                    .await;
                return;
            }

            Self::parse_anthropic_sse(response, &tx).await;
        });

        stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::anthropic_token::{AnthropicAuthKind, detect_auth_kind};

    #[test]
    fn creates_with_key() {
        let p = AnthropicProvider::new(Some("anthropic-test-credential"));
        assert!(p.credential.is_some());
        assert_eq!(p.credential.as_deref(), Some("anthropic-test-credential"));
        assert_eq!(p.base_url, "https://api.anthropic.com");
    }

    #[test]
    fn creates_without_key() {
        let p = AnthropicProvider::new(None);
        assert!(p.credential.is_none());
        assert_eq!(p.base_url, "https://api.anthropic.com");
    }

    #[test]
    fn creates_with_empty_key() {
        let p = AnthropicProvider::new(Some(""));
        assert!(p.credential.is_none());
    }

    #[test]
    fn creates_with_whitespace_key() {
        let p = AnthropicProvider::new(Some("  anthropic-test-credential  "));
        assert!(p.credential.is_some());
        assert_eq!(p.credential.as_deref(), Some("anthropic-test-credential"));
    }

    #[test]
    fn creates_with_custom_base_url() {
        let p = AnthropicProvider::with_base_url(
            Some("anthropic-credential"),
            Some("https://api.example.com"),
        );
        assert_eq!(p.base_url, "https://api.example.com");
        assert_eq!(p.credential.as_deref(), Some("anthropic-credential"));
    }

    #[test]
    fn custom_base_url_trims_trailing_slash() {
        let p = AnthropicProvider::with_base_url(None, Some("https://api.example.com/"));
        assert_eq!(p.base_url, "https://api.example.com");
    }

    #[test]
    fn default_base_url_when_none_provided() {
        let p = AnthropicProvider::with_base_url(None, None);
        assert_eq!(p.base_url, "https://api.anthropic.com");
    }

    #[tokio::test]
    async fn chat_fails_without_key() {
        let p = AnthropicProvider::new(None);
        let result = p
            .chat_with_system(None, "hello", "claude-3-opus", Some(0.7))
            .await;
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("credentials not set"),
            "Expected key error, got: {err}"
        );
    }

    #[test]
    fn setup_token_detection_works() {
        assert!(AnthropicProvider::is_setup_token("sk-ant-oat01-abcdef"));
        assert!(!AnthropicProvider::is_setup_token("sk-ant-api-key"));
    }

    #[test]
    fn apply_auth_uses_bearer_and_beta_for_setup_tokens() {
        let provider = AnthropicProvider::new(None);
        let request = provider
            .apply_auth(
                provider
                    .http_client()
                    .get("https://api.anthropic.com/v1/models"),
                "sk-ant-oat01-test-token",
            )
            .build()
            .expect("request should build");

        assert_eq!(
            request
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok()),
            Some("Bearer sk-ant-oat01-test-token")
        );
        assert_eq!(
            request
                .headers()
                .get("anthropic-beta")
                .and_then(|v| v.to_str().ok()),
            Some("claude-code-20250219,oauth-2025-04-20,interleaved-thinking-2025-05-14")
        );
        assert_eq!(
            request
                .headers()
                .get("anthropic-dangerous-direct-browser-access")
                .and_then(|v| v.to_str().ok()),
            Some("true")
        );
        assert!(request.headers().get("x-api-key").is_none());
    }

    #[test]
    fn apply_auth_uses_x_api_key_for_regular_tokens() {
        let provider = AnthropicProvider::new(None);
        let request = provider
            .apply_auth(
                provider
                    .http_client()
                    .get("https://api.anthropic.com/v1/models"),
                "sk-ant-api-key",
            )
            .build()
            .expect("request should build");

        assert_eq!(
            request
                .headers()
                .get("x-api-key")
                .and_then(|v| v.to_str().ok()),
            Some("sk-ant-api-key")
        );
        assert!(request.headers().get("authorization").is_none());
        assert!(request.headers().get("anthropic-beta").is_none());
    }

    #[tokio::test]
    async fn chat_with_system_fails_without_key() {
        let p = AnthropicProvider::new(None);
        let result = p
            .chat_with_system(
                Some("You are ClawSeed"),
                "hello",
                "claude-3-opus",
                Some(0.7),
            )
            .await;
        assert!(result.is_err());
    }

    #[test]
    fn chat_request_serializes_without_system() {
        let req = ChatRequest {
            model: "claude-3-opus".to_string(),
            max_tokens: 4096,
            system: None,
            messages: vec![Message {
                role: "user".to_string(),
                content: "hello".to_string(),
            }],
            temperature: 0.7,
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(
            !json.contains("system"),
            "system field should be skipped when None"
        );
        assert!(json.contains("claude-3-opus"));
        assert!(json.contains("hello"));
    }

    #[test]
    fn chat_request_serializes_with_system() {
        let req = ChatRequest {
            model: "claude-3-opus".to_string(),
            max_tokens: 4096,
            system: Some("You are ClawSeed".to_string()),
            messages: vec![Message {
                role: "user".to_string(),
                content: "hello".to_string(),
            }],
            temperature: 0.7,
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"system\":\"You are ClawSeed\""));
    }

    #[test]
    fn chat_response_deserializes() {
        let json = r#"{"content":[{"type":"text","text":"Hello there!"}]}"#;
        let resp: ChatResponse = serde_json::from_str(json).unwrap();
        assert_eq!(resp.content.len(), 1);
        assert_eq!(resp.content[0].kind, "text");
        assert_eq!(resp.content[0].text.as_deref(), Some("Hello there!"));
    }

    #[test]
    fn chat_response_empty_content() {
        let json = r#"{"content":[]}"#;
        let resp: ChatResponse = serde_json::from_str(json).unwrap();
        assert!(resp.content.is_empty());
    }

    #[test]
    fn chat_response_multiple_blocks() {
        let json =
            r#"{"content":[{"type":"text","text":"First"},{"type":"text","text":"Second"}]}"#;
        let resp: ChatResponse = serde_json::from_str(json).unwrap();
        assert_eq!(resp.content.len(), 2);
        assert_eq!(resp.content[0].text.as_deref(), Some("First"));
        assert_eq!(resp.content[1].text.as_deref(), Some("Second"));
    }

    #[test]
    fn temperature_range_serializes() {
        for temp in [0.0, 0.5, 1.0, 2.0] {
            let req = ChatRequest {
                model: "claude-3-opus".to_string(),
                max_tokens: 4096,
                system: None,
                messages: vec![],
                temperature: temp,
            };
            let json = serde_json::to_string(&req).unwrap();
            assert!(json.contains(&format!("{temp}")));
        }
    }

    #[test]
    fn detects_auth_from_jwt_shape() {
        let kind = detect_auth_kind("a.b.c", None);
        assert_eq!(kind, AnthropicAuthKind::Authorization);
    }

    #[test]
    fn cache_control_serializes_correctly() {
        let cache = CacheControl::ephemeral();
        let json = serde_json::to_string(&cache).unwrap();
        assert_eq!(json, r#"{"type":"ephemeral"}"#);
    }

    #[test]
    fn system_prompt_string_variant_serializes() {
        let prompt = SystemPrompt::String("You are a helpful assistant".to_string());
        let json = serde_json::to_string(&prompt).unwrap();
        assert_eq!(json, r#""You are a helpful assistant""#);
    }

    #[test]
    fn system_prompt_blocks_variant_serializes() {
        let prompt = SystemPrompt::Blocks(vec![SystemBlock {
            block_type: "text".to_string(),
            text: "You are a helpful assistant".to_string(),
            cache_control: Some(CacheControl::ephemeral()),
        }]);
        let json = serde_json::to_string(&prompt).unwrap();
        assert!(json.contains(r#""type":"text""#));
        assert!(json.contains("You are a helpful assistant"));
        assert!(json.contains(r#""type":"ephemeral""#));
    }

    #[test]
    fn system_prompt_blocks_without_cache_control() {
        let prompt = SystemPrompt::Blocks(vec![SystemBlock {
            block_type: "text".to_string(),
            text: "Short prompt".to_string(),
            cache_control: None,
        }]);
        let json = serde_json::to_string(&prompt).unwrap();
        assert!(json.contains("Short prompt"));
        assert!(!json.contains("cache_control"));
    }

    #[test]
    fn native_content_text_without_cache_control() {
        let content = NativeContentOut::Text {
            text: "Hello".to_string(),
            cache_control: None,
        };
        let json = serde_json::to_string(&content).unwrap();
        assert!(json.contains(r#""type":"text""#));
        assert!(json.contains("Hello"));
        assert!(!json.contains("cache_control"));
    }

    #[test]
    fn native_content_text_with_cache_control() {
        let content = NativeContentOut::Text {
            text: "Hello".to_string(),
            cache_control: Some(CacheControl::ephemeral()),
        };
        let json = serde_json::to_string(&content).unwrap();
        assert!(json.contains(r#""type":"text""#));
        assert!(json.contains("Hello"));
        assert!(json.contains(r#""cache_control":{"type":"ephemeral"}"#));
    }

    #[test]
    fn native_content_tool_use_without_cache_control() {
        let content = NativeContentOut::ToolUse {
            id: "tool_123".to_string(),
            name: "get_weather".to_string(),
            input: serde_json::json!({"location": "San Francisco"}),
            cache_control: None,
        };
        let json = serde_json::to_string(&content).unwrap();
        assert!(json.contains(r#""type":"tool_use""#));
        assert!(json.contains("tool_123"));
        assert!(json.contains("get_weather"));
        assert!(!json.contains("cache_control"));
    }

    #[test]
    fn native_content_tool_result_with_cache_control() {
        let content = NativeContentOut::ToolResult {
            tool_use_id: "tool_123".to_string(),
            content: "Result data".to_string(),
            cache_control: Some(CacheControl::ephemeral()),
        };
        let json = serde_json::to_string(&content).unwrap();
        assert!(json.contains(r#""type":"tool_result""#));
        assert!(json.contains("tool_123"));
        assert!(json.contains("Result data"));
        assert!(json.contains(r#""cache_control":{"type":"ephemeral"}"#));
    }

    #[test]
    fn native_tool_spec_without_cache_control() {
        let schema = serde_json::json!({"type": "object"});
        let tool = NativeToolSpec {
            name: "get_weather",
            description: "Get weather info",
            input_schema: &schema,
            cache_control: None,
        };
        let json = serde_json::to_string(&tool).unwrap();
        assert!(json.contains("get_weather"));
        assert!(!json.contains("cache_control"));
    }

    #[test]
    fn native_tool_spec_with_cache_control() {
        let schema = serde_json::json!({"type": "object"});
        let tool = NativeToolSpec {
            name: "get_weather",
            description: "Get weather info",
            input_schema: &schema,
            cache_control: Some(CacheControl::ephemeral()),
        };
        let json = serde_json::to_string(&tool).unwrap();
        assert!(json.contains("get_weather"));
        assert!(json.contains(r#""cache_control":{"type":"ephemeral"}"#));
    }

    #[test]
    fn should_cache_system_small_prompt() {
        let small_prompt = "You are a helpful assistant.";
        assert!(!AnthropicProvider::should_cache_system(small_prompt));
    }

    #[test]
    fn should_cache_system_large_prompt() {
        let large_prompt = "a".repeat(3073); // Just over 3072 bytes
        assert!(AnthropicProvider::should_cache_system(&large_prompt));
    }

    #[test]
    fn should_cache_system_boundary() {
        let boundary_prompt = "a".repeat(3072); // Exactly 3072 bytes
        assert!(!AnthropicProvider::should_cache_system(&boundary_prompt));

        let over_boundary = "a".repeat(3073);
        assert!(AnthropicProvider::should_cache_system(&over_boundary));
    }

    #[test]
    fn should_cache_conversation_short() {
        let messages = vec![
            ChatMessage {
                media: Vec::new(),
                role: "system".to_string(),
                content: "System prompt".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "user".to_string(),
                content: "Hello".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
        ];
        // Only 1 non-system message — should not cache
        assert!(!AnthropicProvider::should_cache_conversation(&messages));
    }

    #[test]
    fn should_cache_conversation_long() {
        let mut messages = vec![ChatMessage {
            media: Vec::new(),
            role: "system".to_string(),
            content: "System prompt".to_string(),
            attachments: Vec::new(),
            stable_prefix: None,
        }];
        // Add 3 non-system messages
        for i in 0..3 {
            messages.push(ChatMessage {
                media: Vec::new(),
                role: if i % 2 == 0 { "user" } else { "assistant" }.to_string(),
                content: format!("Message {i}"),
                attachments: Vec::new(),
                stable_prefix: None,
            });
        }
        assert!(AnthropicProvider::should_cache_conversation(&messages));
    }

    #[test]
    fn should_cache_conversation_boundary() {
        let messages = vec![ChatMessage {
            media: Vec::new(),
            role: "user".to_string(),
            content: "Hello".to_string(),
            attachments: Vec::new(),
            stable_prefix: None,
        }];
        // Exactly 1 non-system message — should not cache
        assert!(!AnthropicProvider::should_cache_conversation(&messages));

        // Add one more to cross boundary (>1)
        let messages = vec![
            ChatMessage {
                media: Vec::new(),
                role: "user".to_string(),
                content: "Hello".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "assistant".to_string(),
                content: "Hi".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
        ];
        assert!(AnthropicProvider::should_cache_conversation(&messages));
    }

    #[test]
    fn apply_cache_to_last_message_text() {
        let mut messages = vec![NativeMessage {
            role: "user".to_string(),
            content: vec![NativeContentOut::Text {
                text: "Hello".to_string(),
                cache_control: None,
            }],
        }];

        AnthropicProvider::apply_cache_to_last_message(&mut messages);

        match &messages[0].content[0] {
            NativeContentOut::Text { cache_control, .. } => {
                assert!(cache_control.is_some());
            }
            _ => panic!("Expected Text variant"),
        }
    }

    #[test]
    fn apply_cache_to_last_message_tool_result() {
        let mut messages = vec![NativeMessage {
            role: "user".to_string(),
            content: vec![NativeContentOut::ToolResult {
                tool_use_id: "tool_123".to_string(),
                content: "Result".to_string(),
                cache_control: None,
            }],
        }];

        AnthropicProvider::apply_cache_to_last_message(&mut messages);

        match &messages[0].content[0] {
            NativeContentOut::ToolResult { cache_control, .. } => {
                assert!(cache_control.is_some());
            }
            _ => panic!("Expected ToolResult variant"),
        }
    }

    #[test]
    fn apply_cache_to_last_message_does_not_affect_tool_use() {
        let mut messages = vec![NativeMessage {
            role: "assistant".to_string(),
            content: vec![NativeContentOut::ToolUse {
                id: "tool_123".to_string(),
                name: "get_weather".to_string(),
                input: serde_json::json!({}),
                cache_control: None,
            }],
        }];

        AnthropicProvider::apply_cache_to_last_message(&mut messages);

        // ToolUse should not be affected
        match &messages[0].content[0] {
            NativeContentOut::ToolUse { cache_control, .. } => {
                assert!(cache_control.is_none());
            }
            _ => panic!("Expected ToolUse variant"),
        }
    }

    #[test]
    fn apply_cache_empty_messages() {
        let mut messages = vec![];
        AnthropicProvider::apply_cache_to_last_message(&mut messages);
        // Should not panic
        assert!(messages.is_empty());
    }

    #[test]
    fn convert_tools_adds_cache_to_last_tool() {
        let tools = vec![
            ToolSpec {
                name: "tool1".to_string(),
                description: "First tool".to_string(),
                parameters: serde_json::json!({"type": "object"}),
            },
            ToolSpec {
                name: "tool2".to_string(),
                description: "Second tool".to_string(),
                parameters: serde_json::json!({"type": "object"}),
            },
        ];

        let native_tools = AnthropicProvider::convert_tools(Some(&tools)).unwrap();

        assert_eq!(native_tools.len(), 2);
        assert!(native_tools[0].cache_control.is_none());
        assert!(native_tools[1].cache_control.is_some());
    }

    #[test]
    fn convert_tools_single_tool_gets_cache() {
        let tools = vec![ToolSpec {
            name: "tool1".to_string(),
            description: "Only tool".to_string(),
            parameters: serde_json::json!({"type": "object"}),
        }];

        let native_tools = AnthropicProvider::convert_tools(Some(&tools)).unwrap();

        assert_eq!(native_tools.len(), 1);
        assert!(native_tools[0].cache_control.is_some());
    }

    #[test]
    fn convert_messages_small_system_prompt_uses_blocks_with_cache() {
        let messages = vec![ChatMessage {
            media: Vec::new(),
            role: "system".to_string(),
            content: "Short system prompt".to_string(),
            attachments: Vec::new(),
            stable_prefix: None,
        }];

        let (system_prompt, _) = AnthropicProvider::convert_messages(&messages);

        match system_prompt.unwrap() {
            SystemPrompt::Blocks(blocks) => {
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks[0].text, "Short system prompt");
                assert!(
                    blocks[0].cache_control.is_some(),
                    "Small system prompts should have cache_control"
                );
            }
            SystemPrompt::String(_) => {
                panic!("Expected Blocks variant with cache_control for small prompt")
            }
        }
    }

    #[test]
    fn convert_messages_large_system_prompt() {
        let large_content = "a".repeat(3073);
        let messages = vec![ChatMessage {
            media: Vec::new(),
            role: "system".to_string(),
            content: large_content.clone(),
            attachments: Vec::new(),
            stable_prefix: None,
        }];

        let (system_prompt, _) = AnthropicProvider::convert_messages(&messages);

        match system_prompt.unwrap() {
            SystemPrompt::Blocks(blocks) => {
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks[0].text, large_content);
                assert!(blocks[0].cache_control.is_some());
            }
            SystemPrompt::String(_) => panic!("Expected Blocks variant for large prompt"),
        }
    }

    #[test]
    fn native_chat_request_with_blocks_system() {
        // System prompts now always use Blocks format with cache_control
        let req = NativeChatRequest {
            model: "claude-3-opus".to_string(),
            max_tokens: 4096,
            system: Some(SystemPrompt::Blocks(vec![SystemBlock {
                block_type: "text".to_string(),
                text: "System".to_string(),
                cache_control: Some(CacheControl::ephemeral()),
            }])),
            messages: vec![NativeMessage {
                role: "user".to_string(),
                content: vec![NativeContentOut::Text {
                    text: "Hello".to_string(),
                    cache_control: None,
                }],
            }],
            temperature: 0.7,
            tools: None,
            tool_choice: None,
            stream: None,
        };

        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("System"));
        assert!(
            json.contains(r#""cache_control":{"type":"ephemeral"}"#),
            "System prompt should include cache_control"
        );
    }

    #[tokio::test]
    async fn warmup_without_key_is_noop() {
        let provider = AnthropicProvider::new(None);
        let result = provider.warmup().await;
        assert!(result.is_ok());
    }

    #[test]
    fn convert_messages_preserves_multi_turn_history() {
        let messages = vec![
            ChatMessage {
                media: Vec::new(),
                role: "system".to_string(),
                content: "You are helpful.".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "user".to_string(),
                content: "gen a 2 sum in golang".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "assistant".to_string(),
                content: "```go\nfunc twoSum(nums []int) {}\n```".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "user".to_string(),
                content: "what's meaning of make here?".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
        ];

        let (system, native_msgs) = AnthropicProvider::convert_messages(&messages);

        // System prompt extracted
        assert!(system.is_some());
        // All 3 non-system messages preserved in order
        assert_eq!(native_msgs.len(), 3);
        assert_eq!(native_msgs[0].role, "user");
        assert_eq!(native_msgs[1].role, "assistant");
        assert_eq!(native_msgs[2].role, "user");
    }

    // NOTE: Disabled because `axum` is not a dev-dependency of clawseed-providers.
    // Re-enable after adding axum to [dev-dependencies] in Cargo.toml.
    #[cfg(any())]
    #[tokio::test]
    async fn _disabled_chat_with_tools_sends_full_history_and_native_tools() {
        use axum::{Json, Router, routing::post};
        use std::sync::{Arc, Mutex};
        use tokio::net::TcpListener;

        // Captured request body for assertion
        let captured: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
        let captured_clone = captured.clone();

        let app = Router::new().route(
            "/v1/messages",
            post(move |Json(body): Json<serde_json::Value>| {
                let cap = captured_clone.clone();
                async move {
                    *cap.lock().unwrap() = Some(body);
                    // Return a minimal valid Anthropic response
                    Json(serde_json::json!({
                        "id": "msg_test",
                        "type": "message",
                        "role": "assistant",
                        "content": [{"type": "text", "text": "The make function creates a map."}],
                        "model": "claude-opus-4-6",
                        "stop_reason": "end_turn",
                        "usage": {"input_tokens": 100, "output_tokens": 20}
                    }))
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        // Create provider pointing at mock server
        let provider = AnthropicProvider {
            credential: Some("test-key".to_string()),
            base_url: format!("http://{addr}"),
            max_tokens: 4096,
        };

        // Multi-turn conversation: system → user (Go code) → assistant (code response) → user (follow-up)
        let messages = vec![
            ChatMessage::system("You are a helpful assistant."),
            ChatMessage::user("gen a 2 sum in golang"),
            ChatMessage::assistant(
                "```go\nfunc twoSum(nums []int, target int) []int {\n    m := make(map[int]int)\n    for i, n := range nums {\n        if j, ok := m[target-n]; ok {\n            return []int{j, i}\n        }\n        m[n] = i\n    }\n    return nil\n}\n```",
            ),
            ChatMessage::user("what's meaning of make here?"),
        ];

        let tools = vec![serde_json::json!({
            "type": "function",
            "function": {
                "name": "shell",
                "description": "Run a shell command",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": {"type": "string"}
                    },
                    "required": ["command"]
                }
            }
        })];

        let result = provider
            .chat_with_tools(&messages, &tools, "claude-opus-4-6", Some(0.7))
            .await;
        assert!(result.is_ok(), "chat_with_tools failed: {:?}", result.err());

        let body = captured
            .lock()
            .unwrap()
            .take()
            .expect("No request captured");

        // Verify system prompt extracted to top-level field
        let system = &body["system"];
        assert!(
            system.to_string().contains("helpful assistant"),
            "System prompt missing: {system}"
        );

        // Verify ALL conversation turns present in messages array
        let msgs = body["messages"].as_array().expect("messages not an array");
        assert_eq!(
            msgs.len(),
            3,
            "Expected 3 messages (2 user + 1 assistant), got {}",
            msgs.len()
        );

        // Turn 1: user with Go request
        assert_eq!(msgs[0]["role"], "user");
        let turn1_text = msgs[0]["content"].to_string();
        assert!(
            turn1_text.contains("2 sum"),
            "Turn 1 missing Go request: {turn1_text}"
        );

        // Turn 2: assistant with Go code
        assert_eq!(msgs[1]["role"], "assistant");
        let turn2_text = msgs[1]["content"].to_string();
        assert!(
            turn2_text.contains("make(map[int]int)"),
            "Turn 2 missing Go code: {turn2_text}"
        );

        // Turn 3: user follow-up
        assert_eq!(msgs[2]["role"], "user");
        let turn3_text = msgs[2]["content"].to_string();
        assert!(
            turn3_text.contains("meaning of make"),
            "Turn 3 missing follow-up: {turn3_text}"
        );

        // Verify native tools are present
        let api_tools = body["tools"].as_array().expect("tools not an array");
        assert_eq!(api_tools.len(), 1);
        assert_eq!(api_tools[0]["name"], "shell");
        assert!(
            api_tools[0]["input_schema"].is_object(),
            "Missing input_schema"
        );

        server_handle.abort();
    }

    #[tokio::test]
    async fn streaming_usage_combines_start_counts_with_final_output_snapshot() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let body = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":10,\"cache_creation_input_tokens\":100,\"cache_read_input_tokens\":890,\"output_tokens\":1}}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"thinking\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"answer\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":60}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let bytes_read = socket.read(&mut request).await.unwrap();
            assert!(bytes_read > 0);
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        });
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        AnthropicProvider::parse_anthropic_sse(response, &tx).await;
        drop(tx);
        let mut usages = Vec::new();
        let mut reasoning = String::new();
        while let Some(event) = rx.recv().await {
            match event.unwrap() {
                StreamEvent::Usage(usage) => usages.push(usage),
                StreamEvent::TextDelta(chunk) => {
                    reasoning.push_str(&chunk.reasoning.unwrap_or_default())
                }
                _ => {}
            }
        }
        assert_eq!(usages.len(), 2);
        assert_eq!(usages[0].output_tokens, None);
        assert_eq!(usages[1].input_tokens, Some(1000));
        assert_eq!(usages[1].cached_input_tokens, Some(890));
        assert_eq!(usages[1].output_tokens, Some(60));
        assert_eq!(reasoning, "thinking");
        server.await.unwrap();
    }

    #[test]
    fn native_usage_includes_cache_reads_and_writes_in_total_input() {
        let response: NativeChatResponse = serde_json::from_str(
            r#"{
            "content": [{"type":"text","text":"Hello"}],
            "usage": {"input_tokens": 10, "output_tokens": 20,
                "cache_creation_input_tokens": 100, "cache_read_input_tokens": 890}
        }"#,
        )
        .unwrap();
        let usage = AnthropicProvider::parse_native_response(response, None)
            .usage
            .unwrap();
        assert_eq!(usage.input_tokens, Some(1000));
        assert_eq!(usage.cached_input_tokens, Some(890));
    }

    #[test]
    fn native_response_parses_usage() {
        let json = r#"{
            "content": [{"type": "text", "text": "Hello"}],
            "usage": {"input_tokens": 300, "output_tokens": 75}
        }"#;
        let resp: NativeChatResponse = serde_json::from_str(json).unwrap();
        let result = AnthropicProvider::parse_native_response(resp, None);
        let usage = result.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(300));
        assert_eq!(usage.output_tokens, Some(75));
    }

    #[test]
    fn native_response_parses_without_usage() {
        let json = r#"{"content": [{"type": "text", "text": "Hello"}]}"#;
        let resp: NativeChatResponse = serde_json::from_str(json).unwrap();
        let result = AnthropicProvider::parse_native_response(resp, None);
        assert!(result.usage.is_none());
    }

    #[test]
    fn capabilities_returns_vision_and_native_tools() {
        let provider = AnthropicProvider::new(Some("test-key"));
        let caps = provider.capabilities();
        assert!(
            caps.native_tool_calling,
            "Anthropic should support native tool calling"
        );
        assert!(caps.vision, "Anthropic should support vision");
    }

    #[test]
    fn convert_messages_with_image_marker_data_uri() {
        let messages = vec![ChatMessage {
            media: Vec::new(),
            role: "user".to_string(),
            content: "Check this image: [IMAGE:data:image/jpeg;base64,/9j/4AAQ] What do you see?"
                .to_string(),
            attachments: Vec::new(),
            stable_prefix: None,
        }];

        let (_, native_msgs) = AnthropicProvider::convert_messages(&messages);

        assert_eq!(native_msgs.len(), 1);
        assert_eq!(native_msgs[0].role, "user");
        // Should have 2 content blocks: image + text
        assert_eq!(native_msgs[0].content.len(), 2);

        // First block should be image
        match &native_msgs[0].content[0] {
            NativeContentOut::Image { source } => {
                assert_eq!(source.source_type, "base64");
                assert_eq!(source.media_type, "image/jpeg");
                assert_eq!(source.data, "/9j/4AAQ");
            }
            _ => panic!("Expected Image content block"),
        }

        // Second block should be text (parse_image_markers may leave extra spaces)
        match &native_msgs[0].content[1] {
            NativeContentOut::Text { text, .. } => {
                // The text may have extra spaces where the marker was removed
                assert!(
                    text.contains("Check this image:") && text.contains("What do you see?"),
                    "Expected text to contain 'Check this image:' and 'What do you see?', got: {}",
                    text
                );
            }
            _ => panic!("Expected Text content block"),
        }
    }

    #[test]
    fn convert_messages_with_only_image_marker() {
        let messages = vec![ChatMessage {
            media: Vec::new(),
            role: "user".to_string(),
            content: "[IMAGE:data:image/png;base64,iVBORw0KGgo]".to_string(),
            attachments: Vec::new(),
            stable_prefix: None,
        }];

        let (_, native_msgs) = AnthropicProvider::convert_messages(&messages);

        assert_eq!(native_msgs.len(), 1);
        assert_eq!(native_msgs[0].content.len(), 2);

        // First block should be image
        match &native_msgs[0].content[0] {
            NativeContentOut::Image { source } => {
                assert_eq!(source.media_type, "image/png");
            }
            _ => panic!("Expected Image content block"),
        }

        // Second block should be placeholder text
        match &native_msgs[0].content[1] {
            NativeContentOut::Text { text, .. } => {
                assert_eq!(text, "[image]");
            }
            _ => panic!("Expected Text content block with [image] placeholder"),
        }
    }

    #[test]
    fn convert_messages_without_image_marker() {
        let messages = vec![ChatMessage {
            media: Vec::new(),
            role: "user".to_string(),
            content: "Hello, how are you?".to_string(),
            attachments: Vec::new(),
            stable_prefix: None,
        }];

        let (_, native_msgs) = AnthropicProvider::convert_messages(&messages);

        assert_eq!(native_msgs.len(), 1);
        assert_eq!(native_msgs[0].content.len(), 1);

        match &native_msgs[0].content[0] {
            NativeContentOut::Text { text, .. } => {
                assert_eq!(text, "Hello, how are you?");
            }
            _ => panic!("Expected Text content block"),
        }
    }

    #[test]
    fn image_content_serializes_correctly() {
        let content = NativeContentOut::Image {
            source: ImageSource {
                source_type: "base64".to_string(),
                media_type: "image/jpeg".to_string(),
                data: "testdata".to_string(),
            },
        };
        let json = serde_json::to_string(&content).unwrap();
        // The outer "type" is the enum tag, inner "type" (source_type) is renamed
        assert!(json.contains(r#""type":"image""#), "JSON: {}", json);
        assert!(json.contains(r#""type":"base64""#), "JSON: {}", json); // source_type is serialized as "type"
        assert!(
            json.contains(r#""media_type":"image/jpeg""#),
            "JSON: {}",
            json
        );
        assert!(json.contains(r#""data":"testdata""#), "JSON: {}", json);
    }

    #[test]
    fn convert_messages_merges_consecutive_tool_results() {
        // Simulate a multi-tool-call turn: assistant with two tool_use blocks
        // followed by two separate tool result messages.
        let messages = vec![
            ChatMessage {
                media: Vec::new(),
                role: "system".to_string(),
                content: "You are helpful.".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "user".to_string(),
                content: "Do two things.".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "assistant".to_string(),
                content: serde_json::json!({
                    "content": "",
                    "tool_calls": [
                        {"id": "call_1", "name": "shell", "arguments": "{\"command\":\"ls\"}"},
                        {"id": "call_2", "name": "shell", "arguments": "{\"command\":\"pwd\"}"}
                    ]
                })
                .to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "tool".to_string(),
                content: serde_json::json!({
                    "tool_call_id": "call_1",
                    "content": "file1.txt\nfile2.txt"
                })
                .to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "tool".to_string(),
                content: serde_json::json!({
                    "tool_call_id": "call_2",
                    "content": "/home/user"
                })
                .to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
        ];

        let (system, native_msgs) = AnthropicProvider::convert_messages(&messages);

        assert!(system.is_some());
        // Should be: user, assistant, user (merged tool results)
        // NOT: user, assistant, user, user (which Anthropic rejects)
        assert_eq!(
            native_msgs.len(),
            3,
            "Expected 3 messages (user, assistant, merged tool results), got {}.\nRoles: {:?}",
            native_msgs.len(),
            native_msgs.iter().map(|m| &m.role).collect::<Vec<_>>()
        );
        assert_eq!(native_msgs[0].role, "user");
        assert_eq!(native_msgs[1].role, "assistant");
        assert_eq!(native_msgs[2].role, "user");
        // The merged user message should contain both tool results
        assert_eq!(
            native_msgs[2].content.len(),
            2,
            "Expected 2 tool_result blocks in merged message"
        );
    }

    #[test]
    fn convert_messages_no_adjacent_same_role() {
        // Verify that convert_messages never produces adjacent messages with the
        // same role, regardless of input ordering.
        let messages = vec![
            ChatMessage {
                media: Vec::new(),
                role: "user".to_string(),
                content: "Hello".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "assistant".to_string(),
                content: serde_json::json!({
                    "content": "I'll run a command",
                    "tool_calls": [
                        {"id": "tc1", "name": "shell", "arguments": "{\"command\":\"echo hi\"}"}
                    ]
                })
                .to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "tool".to_string(),
                content: serde_json::json!({
                    "tool_call_id": "tc1",
                    "content": "hi"
                })
                .to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
            ChatMessage {
                media: Vec::new(),
                role: "user".to_string(),
                content: "Thanks!".to_string(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
        ];

        let (_system, native_msgs) = AnthropicProvider::convert_messages(&messages);

        for window in native_msgs.windows(2) {
            assert_ne!(
                window[0].role, window[1].role,
                "Adjacent messages must not share the same role: found two '{}' messages in a row",
                window[0].role
            );
        }
    }

    async fn spawn_capture_server(
        response_json: &'static str,
    ) -> (String, tokio::task::JoinHandle<(String, serde_json::Value)>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let mut chunk = [0u8; 2048];
            let (head_end, content_len) = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert_ne!(n, 0);
                raw.extend_from_slice(&chunk[..n]);
                if let Some(end) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                    let len = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap_or("0")
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                    if raw.len() >= end + 4 + len {
                        break (end, len);
                    }
                }
            };
            let headers = String::from_utf8_lossy(&raw[..head_end]).to_string();
            let body: serde_json::Value =
                serde_json::from_slice(&raw[head_end + 4..head_end + 4 + content_len]).unwrap();
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response_json.len(),
                        response_json
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            (headers, body)
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn structured_image_attachments_are_sent_as_image_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        std::fs::write(&path, b"test-image").unwrap();
        let (base, server) = spawn_capture_server(
            r#"{"content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":1,"output_tokens":1}}"#,
        )
        .await;
        let provider = AnthropicProvider::with_base_url(Some("test-key"), Some(&base));
        assert_eq!(
            provider.image_attachment_support("claude-sonnet-4-6"),
            Some(true)
        );
        assert!(provider.supports_image_attachments("claude-sonnet-4-6"));
        assert!(!provider.supports_image_attachments("custom-text-model"));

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
                ProviderChatRequest {
                    messages: &messages,
                    tools: None,
                    provider_extra: None,
                    session_id: None,
                },
                "claude-sonnet-4-6",
                None,
            )
            .await
            .unwrap();
        assert_eq!(response.text.as_deref(), Some("ok"));

        let (_, body) = server.await.unwrap();
        let blocks = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(blocks[0]["type"], "image");
        assert_eq!(blocks[0]["source"]["type"], "base64");
        assert_eq!(blocks[0]["source"]["media_type"], "image/png");
        assert_eq!(blocks[0]["source"]["data"], "dGVzdC1pbWFnZQ==");
        assert_eq!(blocks[1]["type"], "text");
        assert_eq!(blocks[1]["text"], "describe");
    }

    #[tokio::test]
    async fn runtime_options_apply_headers_provider_extra_and_limits() {
        let (base, server) = spawn_capture_server(
            r#"{"content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":1,"output_tokens":1}}"#,
        )
        .await;
        let provider = AnthropicProvider::with_base_url(Some("test-key"), Some(&base))
            .with_runtime_options(&crate::ProviderRuntimeOptions {
                extra_headers: HashMap::from([("x-test-header".to_string(), "yes".to_string())]),
                provider_extra: Some(serde_json::json!({"metadata": {"trace": "t1"}})),
                provider_timeout_secs: Some(45),
                provider_max_tokens: Some(4096),
                vision: clawseed_config::schema::VisionMode::Disabled,
                vision_model: Some("claude-sonnet-4-6".to_string()),
                ..Default::default()
            });
        assert_eq!(provider.timeout_secs, 45);
        assert_eq!(
            provider.image_attachment_support("claude-sonnet-4-6"),
            Some(false)
        );

        let messages = [ChatMessage::user("hi")];
        provider
            .chat(
                ProviderChatRequest {
                    messages: &messages,
                    tools: None,
                    provider_extra: None,
                    session_id: None,
                },
                "claude-sonnet-4-6",
                Some(0.2),
            )
            .await
            .unwrap();

        let (headers, body) = server.await.unwrap();
        assert!(
            headers.to_ascii_lowercase().contains("x-test-header: yes"),
            "missing extra header in {headers}"
        );
        assert_eq!(body["metadata"]["trace"], "t1");
        assert_eq!(body["max_tokens"], 4096);
    }

    #[test]
    fn native_response_parses_signed_thinking_blocks() {
        let json = r#"{
            "content": [
                {"type": "thinking", "thinking": "plan", "signature": "sig-1"},
                {"type": "redacted_thinking", "data": "opaque"},
                {"type": "text", "text": "Answer"}
            ]
        }"#;
        let response: NativeChatResponse = serde_json::from_str(json).unwrap();
        let result = AnthropicProvider::parse_native_response(response, None);
        assert_eq!(result.reasoning_content.as_deref(), Some("plan"));
        assert_eq!(
            result.reasoning_blocks,
            vec![
                ReasoningBlock::Thinking {
                    thinking: "plan".to_string(),
                    signature: "sig-1".to_string(),
                },
                ReasoningBlock::RedactedThinking {
                    data: "opaque".to_string(),
                },
            ]
        );
        assert_eq!(result.text.as_deref(), Some("Answer"));
    }

    #[test]
    fn assistant_tool_history_replays_signed_thinking_blocks() {
        let assistant = ChatMessage::assistant(
            serde_json::json!({
                "content": "checking",
                "tool_calls": [
                    {"id": "call_1", "name": "lookup", "arguments": "{}"}
                ],
                "reasoning_content": "fallback text without signature",
                "reasoning_blocks": [
                    {"type": "thinking", "thinking": "plan", "signature": "sig-1"},
                    {"type": "redacted_thinking", "data": "opaque"}
                ]
            })
            .to_string(),
        );
        let messages = [
            ChatMessage::user("go"),
            assistant,
            ChatMessage::tool(r#"{"tool_call_id":"call_1","content":"done"}"#),
        ];
        let (_, native) = AnthropicProvider::convert_messages(&messages);
        let assistant = &native[1];
        assert_eq!(assistant.role, "assistant");
        assert_eq!(assistant.content.len(), 4);
        let thinking = serde_json::to_value(&assistant.content[0]).unwrap();
        assert_eq!(thinking["type"], "thinking");
        assert_eq!(thinking["thinking"], "plan");
        assert_eq!(thinking["signature"], "sig-1");
        let redacted = serde_json::to_value(&assistant.content[1]).unwrap();
        assert_eq!(redacted["type"], "redacted_thinking");
        assert_eq!(redacted["data"], "opaque");
        let text = serde_json::to_value(&assistant.content[2]).unwrap();
        assert_eq!(text["type"], "text");
        assert_eq!(text["text"], "checking");
        let tool_use = serde_json::to_value(&assistant.content[3]).unwrap();
        assert_eq!(tool_use["type"], "tool_use");
        assert_eq!(tool_use["id"], "call_1");
    }

    #[tokio::test]
    async fn streaming_emits_signed_thinking_and_redacted_blocks() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let body = concat!(
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"plan\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig-1\"}}\n\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"redacted_thinking\",\"data\":\"opaque\"}}\n\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            assert!(socket.read(&mut request).await.unwrap() > 0);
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
        });
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        AnthropicProvider::parse_anthropic_sse(response, &tx).await;
        drop(tx);
        let mut blocks = Vec::new();
        let mut reasoning = String::new();
        while let Some(event) = rx.recv().await {
            match event.unwrap() {
                StreamEvent::ReasoningBlock(block) => blocks.push(block),
                StreamEvent::TextDelta(chunk) => {
                    reasoning.push_str(&chunk.reasoning.unwrap_or_default())
                }
                _ => {}
            }
        }
        assert_eq!(reasoning, "plan");
        assert_eq!(
            blocks,
            vec![
                ReasoningBlock::Thinking {
                    thinking: "plan".to_string(),
                    signature: "sig-1".to_string(),
                },
                ReasoningBlock::RedactedThinking {
                    data: "opaque".to_string(),
                },
            ]
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn session_and_user_agent_headers_are_sent() {
        let (base, server) = spawn_capture_server(
            r#"{"content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":1,"output_tokens":1}}"#,
        )
        .await;
        let provider = AnthropicProvider::with_base_url(Some("test-key"), Some(&base))
            .with_user_agent("clawseed/test")
            .with_session_header("x-opencode-session");
        let messages = [ChatMessage::user("hi")];
        provider
            .chat(
                ProviderChatRequest {
                    messages: &messages,
                    tools: None,
                    provider_extra: None,
                    session_id: Some("conv_123"),
                },
                "claude-sonnet-4-6",
                None,
            )
            .await
            .unwrap();
        let (headers, _) = server.await.unwrap();
        let headers = headers.to_ascii_lowercase();
        assert!(headers.contains("user-agent: clawseed/test"), "{headers}");
        assert!(
            headers.contains("x-opencode-session: ses_conv_123"),
            "{headers}"
        );
    }
}
