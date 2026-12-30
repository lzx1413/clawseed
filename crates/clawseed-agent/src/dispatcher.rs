//! Dispatcher: parses tool calls from LLM responses and formats results back.
//!
//! Two implementations: XmlToolDispatcher (prompt-guided) and NativeToolDispatcher.

use clawseed_api::media::MediaKind;
use clawseed_api::provider::{
    ChatMessage, ChatResponse, ConversationMessage, ImageAttachment, ToolResultMessage,
};
use clawseed_api::tool::{ToolPresentation, ToolSpec};
use serde_json::Value;
use std::fmt::Write;

pub use crate::parser::ParsedToolCall;

/// Maximum images fed back to the model from one tool-results batch.
const MAX_TOOL_RESULT_IMAGES: usize = 4;
/// Mirrors the provider multimodal per-image byte ceiling.
const MAX_TOOL_IMAGE_BYTES: u64 = 5 * 1024 * 1024;
/// Request-only delimiter block for tool-result images fed back to vision
/// models. Never persisted into user-facing history.
pub const TOOL_RESULT_IMAGES_HEADER: &str = "[Tool result images]";
pub const TOOL_RESULT_IMAGES_FOOTER: &str = "[/Tool result images]";

/// Result of executing a tool.
#[derive(Debug, Clone)]
pub struct ToolExecutionResult {
    pub name: String,
    pub output: String,
    pub success: bool,
    pub tool_call_id: Option<String>,
    /// Client-facing structured content. It is intentionally omitted when
    /// formatting results for the provider, which only receives `output`.
    pub presentation: Option<ToolPresentation>,
    /// Media produced by this call, admitted into the session media store.
    pub media: Vec<clawseed_api::media::MediaRef>,
    /// Whether successful media from this call may be fed back to the model as
    /// vision input when the target model supports images.
    pub model_visible_media: bool,
}

/// Trait for dispatching tool calls to and from the LLM.
pub trait ToolDispatcher: Send + Sync {
    fn parse_response(&self, response: &ChatResponse) -> (String, Vec<ParsedToolCall>);
    fn format_results(&self, results: &[ToolExecutionResult]) -> ConversationMessage;
    fn prompt_instructions(&self, tools: &[ToolSpec]) -> String;
    fn to_provider_messages(&self, history: &[ConversationMessage]) -> Vec<ChatMessage>;
    /// Provider projection aware of model vision support: model-visible tool
    /// media becomes image inputs for vision models and metadata text
    /// otherwise.
    fn to_provider_messages_for_model(
        &self,
        history: &[ConversationMessage],
        vision: bool,
    ) -> Vec<ChatMessage> {
        let _ = vision;
        self.to_provider_messages(history)
    }
    fn should_send_tool_specs(&self) -> bool;
}

fn collect_tool_media(
    media: &[clawseed_api::media::MediaRef],
    vision: bool,
    attachments: &mut Vec<ImageAttachment>,
    descriptors: &mut Vec<String>,
    metadata: &mut Vec<(String, String)>,
) {
    for item in media {
        let media_id = item.media_id.as_str();
        if item.kind == MediaKind::Image
            && vision
            && !item.offloaded
            && item.bytes <= MAX_TOOL_IMAGE_BYTES
            && attachments.len() < MAX_TOOL_RESULT_IMAGES
        {
            attachments.push(ImageAttachment {
                id: media_id.to_string(),
                mime_type: item.mime.clone(),
                size_bytes: item.bytes,
                width: item.width.unwrap_or(0),
                height: item.height.unwrap_or(0),
                resolved_path: None,
            });
            descriptors.push(format!(
                "[image: {}, {}x{}, media_id={media_id}]",
                item.name,
                item.width.unwrap_or(0),
                item.height.unwrap_or(0),
            ));
        } else {
            metadata.push((
                media_id.to_string(),
                format!("{} media_id={media_id}", item.describe()),
            ));
        }
    }
}

fn append_missing_metadata(content: &mut String, metadata: Vec<(String, String)>) {
    for (media_id, line) in metadata {
        if !content.contains(&media_id) {
            content.push('\n');
            content.push_str(&line);
        }
    }
}

fn tool_result_images_message(
    attachments: Vec<ImageAttachment>,
    descriptors: &[String],
) -> ChatMessage {
    let mut message = ChatMessage::user(format!(
        "{TOOL_RESULT_IMAGES_HEADER}\n{}\n{TOOL_RESULT_IMAGES_FOOTER}",
        descriptors.join("\n")
    ));
    message.attachments = attachments;
    message
}

/// XML-based tool dispatcher for prompt-guided tool calling.
#[derive(Default)]
pub struct XmlToolDispatcher;

impl XmlToolDispatcher {
    const TOOL_CALL_START: &'static str = "◁";
    const TOOL_CALL_END: &'static str = "▷";

    fn parse_xml_tool_calls(response: &str) -> (String, Vec<ParsedToolCall>) {
        let cleaned = crate::parser::strip_think_tags(response);
        let mut text_parts = Vec::new();
        let mut calls = Vec::new();
        let mut remaining = cleaned.as_str();

        while let Some(start) = remaining.find(Self::TOOL_CALL_START) {
            let before = &remaining[..start];
            if !before.trim().is_empty() {
                text_parts.push(before.trim().to_string());
            }

            let after_start = &remaining[start + Self::TOOL_CALL_START.len()..];
            if let Some(end) = after_start.find(Self::TOOL_CALL_END) {
                let inner = &after_start[..end];
                match serde_json::from_str::<Value>(inner.trim()) {
                    Ok(parsed) => {
                        let name = parsed
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        if name.is_empty() {
                            remaining = &after_start[end + Self::TOOL_CALL_END.len()..];
                            continue;
                        }
                        let arguments = parsed
                            .get("arguments")
                            .cloned()
                            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
                        calls.push(ParsedToolCall {
                            name,
                            arguments,
                            tool_call_id: None,
                            argument_error: None,
                        });
                    }
                    Err(e) => {
                        tracing::warn!("Malformed ◁ JSON: {e}");
                    }
                }
                remaining = &after_start[end + Self::TOOL_CALL_END.len()..];
            } else {
                break;
            }
        }

        if !remaining.trim().is_empty() {
            text_parts.push(remaining.trim().to_string());
        }

        (text_parts.join("\n"), calls)
    }

    pub fn tool_specs(tools: &[Box<dyn clawseed_api::tool::Tool>]) -> Vec<ToolSpec> {
        tools.iter().map(|tool| tool.spec()).collect()
    }
}

impl ToolDispatcher for XmlToolDispatcher {
    fn parse_response(&self, response: &ChatResponse) -> (String, Vec<ParsedToolCall>) {
        let text = response.text_or_empty();
        let (cleaned, calls) = Self::parse_xml_tool_calls(text);
        if !calls.is_empty() {
            return (cleaned, calls);
        }
        // Fallback: comprehensive multi-format parser for non-cooperative LLMs
        crate::parser::parse_tool_calls(text)
    }

    fn format_results(&self, results: &[ToolExecutionResult]) -> ConversationMessage {
        let mut content = String::new();
        let mut attachments = Vec::new();
        let mut descriptors = Vec::new();
        for result in results {
            let status = if result.success { "ok" } else { "error" };
            let mut entry = format!(
                "<tool_result name=\"{}\" status=\"{}\">\n{}\n</tool_result>",
                result.name, status, result.output
            );
            if result.success && result.model_visible_media {
                let mut metadata = Vec::new();
                collect_tool_media(
                    &result.media,
                    true,
                    &mut attachments,
                    &mut descriptors,
                    &mut metadata,
                );
                append_missing_metadata(&mut entry, metadata);
            }
            content.push_str(&entry);
            content.push('\n');
        }
        if !attachments.is_empty() {
            let _ = write!(
                content,
                "\n{TOOL_RESULT_IMAGES_HEADER}\n{}\n{TOOL_RESULT_IMAGES_FOOTER}\n",
                descriptors.join("\n")
            );
        }
        let mut message = ChatMessage::user(format!("[Tool results]\n{content}"));
        message.attachments = attachments;
        ConversationMessage::Chat(message)
    }

    fn prompt_instructions(&self, _tools: &[ToolSpec]) -> String {
        let mut instructions = String::new();
        instructions.push_str("## Tool Use Protocol\n\n");
        instructions.push_str("To use a tool, wrap a JSON object in ◁▷ tags:\n\n");
        instructions.push_str(
            "```\n◁\n{\"name\": \"tool_name\", \"arguments\": {\"param\": \"value\"}}\n▷\n```\n\n",
        );
        instructions
    }

    fn to_provider_messages(&self, history: &[ConversationMessage]) -> Vec<ChatMessage> {
        history
            .iter()
            .flat_map(|msg| match msg {
                ConversationMessage::Chat(chat) => {
                    vec![chat.with_media_context()]
                }
                ConversationMessage::AssistantToolCalls { text, .. } => {
                    vec![ChatMessage::assistant(text.clone().unwrap_or_default())]
                }
                ConversationMessage::ToolResults(results) => {
                    let mut content = String::new();
                    for result in results {
                        let _ = writeln!(
                            content,
                            "<tool_result id=\"{}\">\n{}\n</tool_result>",
                            result.tool_call_id, result.content
                        );
                    }
                    vec![ChatMessage::user(format!("[Tool results]\n{content}"))]
                }
            })
            .collect()
    }

    fn to_provider_messages_for_model(
        &self,
        history: &[ConversationMessage],
        vision: bool,
    ) -> Vec<ChatMessage> {
        history
            .iter()
            .flat_map(|msg| match msg {
                ConversationMessage::Chat(chat) => {
                    let mut chat = chat.with_media_context();
                    if !vision && chat.content.contains(TOOL_RESULT_IMAGES_HEADER) {
                        chat.attachments.clear();
                    }
                    vec![chat]
                }
                ConversationMessage::AssistantToolCalls { text, .. } => {
                    vec![ChatMessage::assistant(text.clone().unwrap_or_default())]
                }
                ConversationMessage::ToolResults(results) => {
                    let mut content = String::new();
                    for result in results {
                        let _ = writeln!(
                            content,
                            "<tool_result id=\"{}\">\n{}\n</tool_result>",
                            result.tool_call_id, result.content
                        );
                    }
                    vec![ChatMessage::user(format!("[Tool results]\n{content}"))]
                }
            })
            .collect()
    }

    fn should_send_tool_specs(&self) -> bool {
        false
    }
}

/// Native tool dispatcher for providers that support tool calling natively.
pub struct NativeToolDispatcher;

impl ToolDispatcher for NativeToolDispatcher {
    fn parse_response(&self, response: &ChatResponse) -> (String, Vec<ParsedToolCall>) {
        let text = response.text.clone().unwrap_or_default();
        let calls = response
            .tool_calls
            .iter()
            .map(|tc| {
                let (arguments, argument_error) = match serde_json::from_str::<Value>(&tc.arguments)
                {
                    Ok(arguments) => (arguments, None),
                    Err(error) => {
                        tracing::warn!(
                            tool = %tc.name,
                            %error,
                            "Failed to parse native tool call arguments as JSON"
                        );
                        (
                            Value::Object(serde_json::Map::new()),
                            Some(format!(
                                "Invalid JSON arguments for tool '{}': {error}",
                                tc.name
                            )),
                        )
                    }
                };
                ParsedToolCall {
                    name: tc.name.clone(),
                    arguments,
                    tool_call_id: Some(tc.id.clone()),
                    argument_error,
                }
            })
            .collect();
        (text, calls)
    }

    fn format_results(&self, results: &[ToolExecutionResult]) -> ConversationMessage {
        let messages = results
            .iter()
            .map(|result| ToolResultMessage {
                tool_call_id: result
                    .tool_call_id
                    .clone()
                    .unwrap_or_else(|| "unknown".to_string()),
                content: result.output.clone(),
                media: if result.success && result.model_visible_media {
                    result.media.clone()
                } else {
                    Vec::new()
                },
            })
            .collect();
        ConversationMessage::ToolResults(messages)
    }

    fn prompt_instructions(&self, _tools: &[ToolSpec]) -> String {
        String::new()
    }

    fn to_provider_messages(&self, history: &[ConversationMessage]) -> Vec<ChatMessage> {
        history
            .iter()
            .flat_map(|msg| match msg {
                ConversationMessage::Chat(chat) => {
                    vec![chat.with_media_context()]
                }
                ConversationMessage::AssistantToolCalls {
                    text,
                    tool_calls,
                    reasoning_content,
                    reasoning_blocks,
                } => {
                    let mut payload = serde_json::json!({
                        "content": text,
                        "tool_calls": tool_calls,
                    });
                    if let Some(rc) = reasoning_content {
                        payload["reasoning_content"] = serde_json::json!(rc);
                    }
                    if !reasoning_blocks.is_empty() {
                        payload["reasoning_blocks"] = serde_json::json!(reasoning_blocks);
                    }
                    vec![ChatMessage::assistant(payload.to_string())]
                }
                ConversationMessage::ToolResults(results) => results
                    .iter()
                    .map(|result| {
                        ChatMessage::tool(
                            serde_json::json!({
                                "tool_call_id": result.tool_call_id,
                                "content": result.content,
                            })
                            .to_string(),
                        )
                    })
                    .collect(),
            })
            .collect()
    }

    fn to_provider_messages_for_model(
        &self,
        history: &[ConversationMessage],
        vision: bool,
    ) -> Vec<ChatMessage> {
        let mut out = Vec::new();
        for message in history {
            match message {
                ConversationMessage::Chat(chat) => {
                    out.push(chat.with_media_context());
                }
                ConversationMessage::AssistantToolCalls {
                    text,
                    tool_calls,
                    reasoning_content,
                    reasoning_blocks,
                } => {
                    let mut payload = serde_json::json!({
                        "content": text,
                        "tool_calls": tool_calls,
                    });
                    if let Some(rc) = reasoning_content {
                        payload["reasoning_content"] = serde_json::json!(rc);
                    }
                    if !reasoning_blocks.is_empty() {
                        payload["reasoning_blocks"] = serde_json::json!(reasoning_blocks);
                    }
                    out.push(ChatMessage::assistant(payload.to_string()));
                }
                ConversationMessage::ToolResults(results) => {
                    let mut attachments = Vec::new();
                    let mut descriptors = Vec::new();
                    for result in results {
                        let mut content = result.content.clone();
                        let mut metadata = Vec::new();
                        collect_tool_media(
                            &result.media,
                            vision,
                            &mut attachments,
                            &mut descriptors,
                            &mut metadata,
                        );
                        append_missing_metadata(&mut content, metadata);
                        out.push(ChatMessage::tool(
                            serde_json::json!({
                                "tool_call_id": result.tool_call_id,
                                "content": content,
                            })
                            .to_string(),
                        ));
                    }
                    if !attachments.is_empty() {
                        out.push(tool_result_images_message(attachments, &descriptors));
                    }
                }
            }
        }
        out
    }

    fn should_send_tool_specs(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_dispatcher_parses_tool_calls() {
        let response = ChatResponse {
            text: Some(
                "Checking\n◁{\"name\":\"shell\",\"arguments\":{\"command\":\"ls\"}}▷".into(),
            ),
            tool_calls: vec![],
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: clawseed_api::provider::StopReason::EndTurn,
        };
        let dispatcher = XmlToolDispatcher;
        let (_, calls) = dispatcher.parse_response(&response);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "shell");
    }

    #[test]
    fn xml_dispatcher_strips_think_before_tool_call() {
        let response = ChatResponse {
            text: Some(
                "<think>I should list files</think>\n◁{\"name\":\"shell\",\"arguments\":{\"command\":\"ls\"}}▷"
                    .into(),
            ),
            tool_calls: vec![],
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
        stop_reason: clawseed_api::provider::StopReason::EndTurn,
        };
        let dispatcher = XmlToolDispatcher;
        let (text, calls) = dispatcher.parse_response(&response);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "shell");
        assert!(!text.contains("<think>"));
    }

    #[test]
    fn native_dispatcher_roundtrip() {
        let response = ChatResponse {
            text: Some("ok".into()),
            tool_calls: vec![clawseed_api::provider::ToolCall {
                id: "tc1".into(),
                name: "file_read".into(),
                arguments: "{\"path\":\"a.txt\"}".into(),
            }],
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: clawseed_api::provider::StopReason::EndTurn,
        };
        let dispatcher = NativeToolDispatcher;
        let (_, calls) = dispatcher.parse_response(&response);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].tool_call_id.as_deref(), Some("tc1"));

        let msg = dispatcher.format_results(&[ToolExecutionResult {
            name: "file_read".into(),
            output: "hello".into(),
            success: true,
            tool_call_id: Some("tc1".into()),
            presentation: None,
            media: Vec::new(),
            model_visible_media: false,
        }]);
        match msg {
            ConversationMessage::ToolResults(results) => {
                assert_eq!(results.len(), 1);
                assert_eq!(results[0].tool_call_id, "tc1");
            }
            _ => panic!("expected tool results"),
        }
    }

    #[test]
    fn xml_format_results_contains_tool_result_tags() {
        let dispatcher = XmlToolDispatcher;
        let msg = dispatcher.format_results(&[ToolExecutionResult {
            name: "shell".into(),
            output: "ok".into(),
            success: true,
            tool_call_id: None,
            presentation: None,
            media: Vec::new(),
            model_visible_media: false,
        }]);
        let rendered = match msg {
            ConversationMessage::Chat(chat) => chat.content,
            _ => String::new(),
        };
        assert!(rendered.contains("<tool_result"));
        assert!(rendered.contains("shell"));
    }

    #[test]
    fn native_dispatcher_serializes_reasoning_blocks_for_replay() {
        let dispatcher = NativeToolDispatcher;
        let history = vec![ConversationMessage::AssistantToolCalls {
            text: Some("checking".into()),
            tool_calls: vec![clawseed_api::provider::ToolCall {
                id: "tc1".into(),
                name: "file_read".into(),
                arguments: "{}".into(),
            }],
            reasoning_content: Some("plan".into()),
            reasoning_blocks: vec![
                clawseed_api::provider::ReasoningBlock::Thinking {
                    thinking: "plan".into(),
                    signature: "sig-1".into(),
                },
                clawseed_api::provider::ReasoningBlock::RedactedThinking {
                    data: "opaque".into(),
                },
            ],
        }];
        let messages = dispatcher.to_provider_messages(&history);
        let payload: serde_json::Value = serde_json::from_str(&messages[0].content).unwrap();
        assert_eq!(payload["reasoning_content"], "plan");
        assert_eq!(payload["reasoning_blocks"][0]["type"], "thinking");
        assert_eq!(payload["reasoning_blocks"][0]["signature"], "sig-1");
        assert_eq!(payload["reasoning_blocks"][1]["type"], "redacted_thinking");
        assert_eq!(payload["reasoning_blocks"][1]["data"], "opaque");
    }

    fn tool_media(id: &str) -> clawseed_api::media::MediaRef {
        clawseed_api::media::MediaRef {
            media_id: id.into(),
            kind: MediaKind::Image,
            mime: "image/png".into(),
            bytes: 3,
            width: Some(320),
            height: Some(240),
            duration_ms: None,
            name: "edges.png".into(),
            sha256: "abc".into(),
            offloaded: false,
        }
    }

    #[test]
    fn model_visible_tool_media_projects_as_vision_input_after_tool_results() {
        let dispatcher = NativeToolDispatcher;
        let message = dispatcher.format_results(&[ToolExecutionResult {
            name: "read_image".into(),
            output: "[image: edges.png, 320x240] media_id=med_edges".into(),
            success: true,
            tool_call_id: Some("tc1".into()),
            presentation: None,
            media: vec![tool_media("med_edges")],
            model_visible_media: true,
        }]);
        let history = vec![message];
        let vision = dispatcher.to_provider_messages_for_model(&history, true);
        assert_eq!(vision.len(), 2);
        assert_eq!(vision[0].role, "tool");
        assert_eq!(vision[1].role, "user");
        assert_eq!(vision[1].attachments.len(), 1);
        assert_eq!(vision[1].attachments[0].id, "med_edges");
        assert!(vision[1].content.starts_with(TOOL_RESULT_IMAGES_HEADER));
        assert!(vision[1].content.contains("media_id=med_edges"));
        assert!(vision[1].content.ends_with(TOOL_RESULT_IMAGES_FOOTER));

        let text_only = dispatcher.to_provider_messages_for_model(&history, false);
        assert_eq!(text_only.len(), 1);
        assert_eq!(text_only[0].role, "tool");
        assert!(text_only[0].attachments.is_empty());
        assert!(text_only[0].content.contains("media_id=med_edges"));
    }

    #[test]
    fn tool_media_is_only_stored_when_tool_opts_in_and_succeeds() {
        let dispatcher = NativeToolDispatcher;
        for (visible, success, expect_media) in
            [(false, true, 0), (true, false, 0), (true, true, 1)]
        {
            let message = dispatcher.format_results(&[ToolExecutionResult {
                name: "media_tool".into(),
                output: "ok".into(),
                success,
                tool_call_id: Some("tc1".into()),
                presentation: None,
                media: vec![tool_media("med_edges")],
                model_visible_media: visible,
            }]);
            let ConversationMessage::ToolResults(results) = message else {
                panic!("expected tool results");
            };
            assert_eq!(results[0].media.len(), expect_media);
        }
    }

    #[test]
    fn empty_tool_result_media_keeps_serialized_history_bytes() {
        let message = ToolResultMessage {
            tool_call_id: "tc1".into(),
            content: "ok".into(),
            media: Vec::new(),
        };
        let json = serde_json::to_value(&message).unwrap();
        assert!(json.get("media").is_none(), "{json}");
        assert_eq!(json["tool_call_id"], "tc1");
    }

    #[test]
    fn tool_result_images_are_capped_per_batch_and_oversize_degrades() {
        let dispatcher = NativeToolDispatcher;
        let mut media: Vec<_> = (0..6)
            .map(|index| tool_media(&format!("med_{index}")))
            .collect();
        media[1].bytes = MAX_TOOL_IMAGE_BYTES + 1;
        media[2].offloaded = true;
        let message = dispatcher.format_results(&[ToolExecutionResult {
            name: "read_image".into(),
            output: "multi".into(),
            success: true,
            tool_call_id: Some("tc1".into()),
            presentation: None,
            media,
            model_visible_media: true,
        }]);
        let vision = dispatcher.to_provider_messages_for_model(&[message], true);
        assert_eq!(vision[1].attachments.len(), MAX_TOOL_RESULT_IMAGES);
        let ids: Vec<_> = vision[1]
            .attachments
            .iter()
            .map(|attachment| attachment.id.as_str())
            .collect();
        assert_eq!(ids, vec!["med_0", "med_3", "med_4", "med_5"]);
        assert!(vision[0].content.contains("med_1"));
        assert!(vision[0].content.contains("med_2"));
    }
}
