//! Provider trait and LLM communication types.

use std::fmt::Write;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};

use crate::tool::ToolSpec;

/// Durable image metadata. The gateway resolves the opaque ID after checking
/// ownership; clients cannot supply a filesystem path through this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageAttachment {
    pub id: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    /// Request-local source, never accepted from JSON or persisted in history.
    #[serde(skip)]
    pub resolved_path: Option<std::path::PathBuf>,
}

/// A single message in a conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ImageAttachment>,
    /// Media v2 references attached to a user message (documents, audio,
    /// video). Expanded into model text only at request time; durable history
    /// keeps the original question plus this structured metadata.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<crate::media::MediaRef>,
    /// When `Some`, indicates the prefix portion of `content` that providers
    /// supporting prompt caching should mark as cacheable. Only meaningful on
    /// system messages. `content` always contains the full text (stable + dynamic)
    /// so non-supporting providers ignore this field transparently.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_prefix: Option<String>,
}

impl ChatMessage {
    /// Expand media v2 references in a user-role provider message.
    ///
    /// Durable history keeps the original
    /// question and structured metadata; the model sees the description plus
    /// the opaque id it can pass to `media_read`.
    pub fn with_media_context(&self) -> Self {
        let mut message = self.clone();
        if self.role == "user" && !self.media.is_empty() {
            message
                .content
                .push_str(&crate::media::media_context_text(&self.media));
        }
        message
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: content.into(),
            attachments: Vec::new(),
            media: Vec::new(),
            stable_prefix: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
            attachments: Vec::new(),
            media: Vec::new(),
            stable_prefix: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
            attachments: Vec::new(),
            media: Vec::new(),
            stable_prefix: None,
        }
    }

    pub fn tool(content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: content.into(),
            attachments: Vec::new(),
            media: Vec::new(),
            stable_prefix: None,
        }
    }

    /// Build a message from content blocks using the model projection.
    ///
    /// `vision` declares whether the target provider accepts image inputs.
    /// Images that survive the projection become attachments keyed by their
    /// opaque `media_id`; the caller resolves their bytes from the media store.
    /// UI-only cards and file excerpts never reach the model text.
    pub fn from_blocks(
        role: impl Into<String>,
        blocks: &[crate::message::ContentBlock],
        vision: bool,
    ) -> Self {
        let projection = crate::message::project_for_model(blocks, vision);
        Self {
            role: role.into(),
            content: projection.text,
            attachments: projection
                .images
                .iter()
                .map(|media| ImageAttachment {
                    id: media.media_id.clone(),
                    mime_type: media.mime.clone(),
                    size_bytes: media.bytes,
                    width: media.width.unwrap_or(0),
                    height: media.height.unwrap_or(0),
                    resolved_path: None,
                })
                .collect(),
            media: Vec::new(),
            stable_prefix: None,
        }
    }

    /// Create a partitioned system message with a cacheable stable prefix.
    /// `content` is set to `full` (the complete prompt text), and `stable_prefix`
    /// is set to `Some(stable)` so providers that support prompt caching can
    /// split the content into a cacheable prefix + dynamic suffix.
    ///
    /// Invariant: `full.starts_with(&stable)` must hold. Providers split the
    /// content at exactly `stable.len()` to recover the dynamic portion.
    pub fn system_partitioned(stable: String, full: String) -> Self {
        debug_assert!(
            full.starts_with(&stable),
            "system_partitioned: full must start with stable"
        );
        Self {
            media: Vec::new(),
            role: "system".into(),
            content: full,
            attachments: Vec::new(),
            stable_prefix: if !stable.is_empty() {
                Some(stable)
            } else {
                None
            },
        }
    }
}

/// A tool call requested by the LLM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// Raw token counts from a single LLM API response.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Total input, including cache reads and writes. Missing is not zero.
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
}

/// UI-only statistics for a complete assistant turn (including tool iterations).
/// Input and cached-input counts refer to the latest provider request; output
/// counts and generation speed aggregate the complete tool loop.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResponseMetrics {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    /// Fraction of total input served by cache, in [0, 1].
    pub cache_hit_ratio: Option<f64>,
    /// Output tokens / streaming generation time; excludes tools and first-token wait.
    pub output_tokens_per_second: Option<f64>,
    pub elapsed_ms: u64,
}

/// Reason the LLM stopped generating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StopReason {
    /// Normal completion — the model finished its response naturally.
    #[default]
    EndTurn,
    /// Output was truncated because the max_tokens limit was reached.
    MaxTokens,
    /// The provider refused to continue (safety/content policy or refusal).
    Refusal,
    /// The model stopped to invoke one or more tools.
    ToolUse,
}

/// A provider-signed reasoning block that must be replayed verbatim in
/// follow-up requests (for example Anthropic extended thinking with tools).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ReasoningBlock {
    Thinking { thinking: String, signature: String },
    RedactedThinking { data: String },
}

/// An LLM response that may contain text, tool calls, or both.
#[derive(Debug, Clone)]
pub struct ChatResponse {
    pub text: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Option<TokenUsage>,
    pub reasoning_content: Option<String>,
    /// Signed reasoning blocks to replay in the next history request.
    pub reasoning_blocks: Vec<ReasoningBlock>,
    pub stop_reason: StopReason,
}

impl ChatResponse {
    pub fn has_tool_calls(&self) -> bool {
        !self.tool_calls.is_empty()
    }

    pub fn text_or_empty(&self) -> &str {
        self.text.as_deref().unwrap_or("")
    }
}

/// Hard limits for a single background completion, enforced on the final wire payload.
#[derive(Debug, Clone, Copy)]
pub struct BackgroundLimits {
    pub request_bytes: usize,
    pub output_tokens: u32,
}

/// Request payload for provider chat calls.
#[derive(Debug, Clone, Copy)]
pub struct ChatRequest<'a> {
    pub messages: &'a [ChatMessage],
    pub tools: Option<&'a [ToolSpec]>,
    pub provider_extra: Option<&'a serde_json::Value>,
    /// Stable identifier for the conversation this request belongs to.
    /// Providers that require per-session routing (for example OpenCode Go's
    /// `x-opencode-session`) derive their header value from it. `None` lets the
    /// provider derive a stable value from the conversation prefix when it has
    /// one.
    pub session_id: Option<&'a str>,
}

/// A tool result to feed back to the LLM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResultMessage {
    pub tool_call_id: String,
    pub content: String,
    /// Media returned by a model-visible tool (for example `read_image`).
    /// Opaque references only: bytes are resolved at request time when the
    /// target model supports vision. Omitted when empty for history
    /// serialization compatibility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<crate::media::MediaRef>,
}

/// A message in a multi-turn conversation, including tool interactions.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum ConversationMessage {
    Chat(ChatMessage),
    AssistantToolCalls {
        text: Option<String>,
        tool_calls: Vec<ToolCall>,
        reasoning_content: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reasoning_blocks: Vec<ReasoningBlock>,
    },
    ToolResults(Vec<ToolResultMessage>),
}

/// A chunk of content from a streaming response.
#[derive(Debug, Clone)]
pub struct StreamChunk {
    pub delta: String,
    pub reasoning: Option<String>,
    pub is_final: bool,
    pub token_count: usize,
    pub stop_reason: Option<StopReason>,
}

impl StreamChunk {
    pub fn delta(text: impl Into<String>) -> Self {
        Self {
            delta: text.into(),
            reasoning: None,
            is_final: false,
            token_count: 0,
            stop_reason: None,
        }
    }

    pub fn reasoning(text: impl Into<String>) -> Self {
        Self {
            delta: String::new(),
            reasoning: Some(text.into()),
            is_final: false,
            token_count: 0,
            stop_reason: None,
        }
    }

    pub fn final_chunk() -> Self {
        Self {
            delta: String::new(),
            reasoning: None,
            is_final: true,
            token_count: 0,
            stop_reason: None,
        }
    }

    pub fn final_chunk_with_reason(reason: StopReason) -> Self {
        Self {
            delta: String::new(),
            reasoning: None,
            is_final: true,
            token_count: 0,
            stop_reason: Some(reason),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            delta: message.into(),
            reasoning: None,
            is_final: true,
            token_count: 0,
            stop_reason: None,
        }
    }

    pub fn with_token_estimate(mut self) -> Self {
        self.token_count = self.delta.len().div_ceil(4);
        self
    }
}

/// Structured events emitted by provider streaming APIs.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// Cumulative usage snapshot for this model request, never a delta.
    Usage(TokenUsage),
    /// The provider began generating tool arguments (before the completed ToolCall).
    OutputStarted,
    TextDelta(StreamChunk),
    /// Complete signed reasoning block (emitted when the provider finishes it).
    ReasoningBlock(ReasoningBlock),
    ToolCall(ToolCall),
    PreExecutedToolCall {
        name: String,
        args: String,
    },
    PreExecutedToolResult {
        name: String,
        output: String,
    },
    Final {
        stop_reason: StopReason,
    },
}

impl StreamEvent {
    pub fn from_chunk(chunk: StreamChunk) -> Self {
        if chunk.is_final {
            Self::Final {
                stop_reason: chunk.stop_reason.unwrap_or_default(),
            }
        } else {
            Self::TextDelta(chunk)
        }
    }
}

/// Options for streaming chat requests.
#[derive(Debug, Clone, Copy, Default)]
pub struct StreamOptions {
    pub enabled: bool,
    pub count_tokens: bool,
}

impl StreamOptions {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            count_tokens: false,
        }
    }
}

/// Result type for streaming operations.
pub type StreamResult<T> = std::result::Result<T, StreamError>;

/// Errors during streaming.
#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    #[error("HTTP error: {0}")]
    Http(String),
    #[error("JSON parse error: {0}")]
    Json(serde_json::Error),
    #[error("Invalid SSE format: {0}")]
    InvalidSse(String),
    #[error("Provider error: {0}")]
    Provider(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// How a provider handles prompt caching for partitioned system prompts.
///
/// With `DateTimeSection` removed from the system prompt, the entire system
/// message is 100% stable across turns — automatic prefix caching (DeepSeek,
/// OpenAI, Groq, etc.) works without any message-level transformation. Only
/// Anthropic and Bedrock need explicit cache markers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CacheStrategy {
    /// No caching optimization. System messages are sent as-is.
    /// Automatic prefix caching works because the entire system prompt is stable.
    #[default]
    None,
    /// Anthropic-style explicit `cache_control: ephemeral` markers or
    /// Bedrock-style `CachePoint` blocks within a single system message.
    ExplicitAnthropic,
}

/// Provider capabilities declaration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderCapabilities {
    pub native_tool_calling: bool,
    pub vision: bool,
    pub cache_strategy: CacheStrategy,
}

/// Provider-specific tool payload formats.
#[derive(Debug, Clone)]
pub enum ToolsPayload {
    Gemini {
        function_declarations: Vec<serde_json::Value>,
    },
    Anthropic {
        tools: Vec<serde_json::Value>,
    },
    OpenAI {
        tools: Vec<serde_json::Value>,
    },
    PromptGuided {
        instructions: String,
    },
}

/// Industry-neutral default temperature.
pub const BASELINE_TEMPERATURE: f64 = 0.7;
/// Default max output tokens (256k — high enough for agent tool-use loops
/// and scheduled task responses that can be lengthy).
pub const BASELINE_MAX_TOKENS: u32 = 262_144;

/// Provider trait — every LLM provider implements this.
#[async_trait]
pub trait Provider: Send + Sync {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    fn default_temperature(&self) -> f64 {
        BASELINE_TEMPERATURE
    }

    fn default_max_tokens(&self) -> u32 {
        BASELINE_MAX_TOKENS
    }

    fn default_timeout_secs(&self) -> u64 {
        120
    }

    fn default_base_url(&self) -> Option<&str> {
        None
    }

    fn default_wire_api(&self) -> &str {
        "chat_completions"
    }

    fn convert_tools(&self, tools: &[ToolSpec]) -> ToolsPayload {
        ToolsPayload::PromptGuided {
            instructions: build_tool_instructions_text(tools),
        }
    }

    async fn simple_chat(
        &self,
        message: &str,
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<String> {
        self.chat_with_system(None, message, model, temperature)
            .await
    }

    async fn chat_with_system(
        &self,
        system_prompt: Option<&str>,
        message: &str,
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<String>;

    async fn list_models(&self) -> anyhow::Result<Vec<String>> {
        anyhow::bail!("live model listing is not supported for this provider")
    }

    async fn chat_with_history(
        &self,
        messages: &[ChatMessage],
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<String> {
        let system = messages
            .iter()
            .find(|m| m.role == "system")
            .map(|m| m.content.as_str());
        let last_user = messages
            .iter()
            .rfind(|m| m.role == "user")
            .map(|m| m.content.as_str())
            .unwrap_or("");
        self.chat_with_system(system, last_user, model, temperature)
            .await
    }

    async fn background_chat(
        &self,
        _request: ChatRequest<'_>,
        _model: &str,
        _temperature: Option<f64>,
        _limits: BackgroundLimits,
    ) -> anyhow::Result<ChatResponse> {
        anyhow::bail!("Provider does not support bounded single-attempt background requests")
    }

    async fn chat(
        &self,
        request: ChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<ChatResponse> {
        if let Some(tools) = request.tools
            && !tools.is_empty()
        {
            if self.supports_native_tools() {
                let tool_values = match self.convert_tools(tools) {
                    ToolsPayload::OpenAI { tools } => tools,
                    ToolsPayload::Anthropic { tools } => tools,
                    ToolsPayload::Gemini {
                        function_declarations,
                    } => function_declarations,
                    ToolsPayload::PromptGuided { .. } => {
                        anyhow::bail!(
                            "Provider returned prompt-guided tools payload while supports_native_tools() is true"
                        )
                    }
                };
                return self
                    .chat_with_tools(request.messages, &tool_values, model, temperature)
                    .await;
            }
            let tool_instructions = match self.convert_tools(tools) {
                ToolsPayload::PromptGuided { instructions } => instructions,
                payload => {
                    anyhow::bail!(
                        "Provider returned non-prompt-guided tools payload ({payload:?}) while supports_native_tools() is false"
                    )
                }
            };
            let mut modified_messages = request.messages.to_vec();
            if let Some(system_message) = modified_messages.iter_mut().find(|m| m.role == "system")
            {
                if !system_message.content.is_empty() {
                    system_message.content.push_str("\n\n");
                }
                system_message.content.push_str(&tool_instructions);
            } else {
                modified_messages.insert(0, ChatMessage::system(tool_instructions));
            }
            let text = self
                .chat_with_history(&modified_messages, model, temperature)
                .await?;
            return Ok(ChatResponse {
                text: Some(text),
                tool_calls: Vec::new(),
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: StopReason::EndTurn,
            });
        }
        let text = self
            .chat_with_history(request.messages, model, temperature)
            .await?;
        Ok(ChatResponse {
            text: Some(text),
            tool_calls: Vec::new(),
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: StopReason::EndTurn,
        })
    }

    fn supports_native_tools(&self) -> bool {
        self.capabilities().native_tool_calling
    }

    fn supports_vision(&self) -> bool {
        self.capabilities().vision
    }

    /// Effective image support; None means the model capability is unknown.
    fn image_attachment_support(&self, model: &str) -> Option<bool> {
        Some(self.supports_image_attachments(model))
    }

    /// Structured attachment support is opt-in for a specific model.
    fn supports_image_attachments(&self, _model: &str) -> bool {
        false
    }

    async fn warmup(&self) -> anyhow::Result<()> {
        Ok(())
    }

    async fn chat_with_tools(
        &self,
        messages: &[ChatMessage],
        _tools: &[serde_json::Value],
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<ChatResponse> {
        let text = self.chat_with_history(messages, model, temperature).await?;
        Ok(ChatResponse {
            text: Some(text),
            tool_calls: Vec::new(),
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: StopReason::EndTurn,
        })
    }

    fn supports_streaming(&self) -> bool {
        false
    }

    fn supports_streaming_tool_events(&self) -> bool {
        false
    }

    fn stream_chat_with_system(
        &self,
        _system_prompt: Option<&str>,
        _message: &str,
        _model: &str,
        _temperature: Option<f64>,
        _options: StreamOptions,
    ) -> stream::BoxStream<'static, StreamResult<StreamChunk>> {
        stream::empty().boxed()
    }

    fn stream_chat_with_history(
        &self,
        messages: &[ChatMessage],
        model: &str,
        temperature: Option<f64>,
        options: StreamOptions,
    ) -> stream::BoxStream<'static, StreamResult<StreamChunk>> {
        let system = messages
            .iter()
            .find(|m| m.role == "system")
            .map(|m| m.content.as_str());
        let last_user = messages
            .iter()
            .rfind(|m| m.role == "user")
            .map(|m| m.content.as_str())
            .unwrap_or("");
        self.stream_chat_with_system(system, last_user, model, temperature, options)
    }

    fn stream_chat(
        &self,
        request: ChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
        options: StreamOptions,
    ) -> stream::BoxStream<'static, StreamResult<StreamEvent>> {
        self.stream_chat_with_history(request.messages, model, temperature, options)
            .map(|chunk_result| chunk_result.map(StreamEvent::from_chunk))
            .boxed()
    }
}

/// Blanket impl: `Arc<T>` delegates to `T`.
#[async_trait]
impl<T: Provider + ?Sized> Provider for Arc<T> {
    fn capabilities(&self) -> ProviderCapabilities {
        self.as_ref().capabilities()
    }
    fn default_temperature(&self) -> f64 {
        self.as_ref().default_temperature()
    }
    fn default_max_tokens(&self) -> u32 {
        self.as_ref().default_max_tokens()
    }
    fn default_timeout_secs(&self) -> u64 {
        self.as_ref().default_timeout_secs()
    }
    fn default_base_url(&self) -> Option<&str> {
        self.as_ref().default_base_url()
    }
    fn default_wire_api(&self) -> &str {
        self.as_ref().default_wire_api()
    }
    fn convert_tools(&self, tools: &[ToolSpec]) -> ToolsPayload {
        self.as_ref().convert_tools(tools)
    }
    fn supports_native_tools(&self) -> bool {
        self.as_ref().supports_native_tools()
    }
    fn supports_vision(&self) -> bool {
        self.as_ref().supports_vision()
    }

    fn image_attachment_support(&self, model: &str) -> Option<bool> {
        self.as_ref().image_attachment_support(model)
    }

    fn supports_image_attachments(&self, model: &str) -> bool {
        self.as_ref().supports_image_attachments(model)
    }

    async fn chat_with_system(
        &self,
        system_prompt: Option<&str>,
        message: &str,
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<String> {
        self.as_ref()
            .chat_with_system(system_prompt, message, model, temperature)
            .await
    }

    async fn chat_with_history(
        &self,
        messages: &[ChatMessage],
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<String> {
        self.as_ref()
            .chat_with_history(messages, model, temperature)
            .await
    }

    async fn background_chat(
        &self,
        request: ChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
        limits: BackgroundLimits,
    ) -> anyhow::Result<ChatResponse> {
        self.as_ref()
            .background_chat(request, model, temperature, limits)
            .await
    }

    async fn chat(
        &self,
        request: ChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<ChatResponse> {
        self.as_ref().chat(request, model, temperature).await
    }

    async fn warmup(&self) -> anyhow::Result<()> {
        self.as_ref().warmup().await
    }

    async fn chat_with_tools(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
        model: &str,
        temperature: Option<f64>,
    ) -> anyhow::Result<ChatResponse> {
        self.as_ref()
            .chat_with_tools(messages, tools, model, temperature)
            .await
    }

    fn supports_streaming(&self) -> bool {
        self.as_ref().supports_streaming()
    }
    fn supports_streaming_tool_events(&self) -> bool {
        self.as_ref().supports_streaming_tool_events()
    }

    fn stream_chat_with_system(
        &self,
        system_prompt: Option<&str>,
        message: &str,
        model: &str,
        temperature: Option<f64>,
        options: StreamOptions,
    ) -> stream::BoxStream<'static, StreamResult<StreamChunk>> {
        self.as_ref()
            .stream_chat_with_system(system_prompt, message, model, temperature, options)
    }

    fn stream_chat_with_history(
        &self,
        messages: &[ChatMessage],
        model: &str,
        temperature: Option<f64>,
        options: StreamOptions,
    ) -> stream::BoxStream<'static, StreamResult<StreamChunk>> {
        self.as_ref()
            .stream_chat_with_history(messages, model, temperature, options)
    }

    fn stream_chat(
        &self,
        request: ChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
        options: StreamOptions,
    ) -> stream::BoxStream<'static, StreamResult<StreamEvent>> {
        self.as_ref()
            .stream_chat(request, model, temperature, options)
    }
}

/// Build tool instructions text for prompt-guided tool calling.
pub fn build_tool_instructions_text(tools: &[ToolSpec]) -> String {
    let mut instructions = String::new();
    instructions.push_str("## Tool Use Protocol\n\n");
    instructions.push_str("To use a tool, wrap a JSON object in ◁ tags:\n\n");
    instructions.push_str("◁\n");
    instructions.push_str(r#"{"name": "tool_name", "arguments": {"param": "value"}}"#);
    instructions.push_str("\n▷\n\n");
    instructions.push_str("You may use multiple tool calls in a single response. ");
    instructions.push_str("After tool execution, results appear in <tool_result> tags. ");
    instructions
        .push_str("Continue reasoning with the results until you can give a final answer.\n\n");
    instructions.push_str("### Available Tools\n\n");
    for tool in tools {
        writeln!(&mut instructions, "**{}**: {}", tool.name, tool.description)
            .expect("writing to String cannot fail");
        let parameters =
            serde_json::to_string(&tool.parameters).unwrap_or_else(|_| "{}".to_string());
        writeln!(&mut instructions, "Parameters: `{parameters}`")
            .expect("writing to String cannot fail");
        instructions.push('\n');
    }
    instructions
}
