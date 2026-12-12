//! Message content blocks and their two projections.
//!
//! A message is authored once as blocks, then projected twice:
//!
//! * **Model projection** — what the LLM sees. Images become image inputs only
//!   for vision-capable providers; everything else degrades to metadata text.
//!   Server-local paths and raw bytes never appear.
//! * **UI projection** — what a client renders. Only opaque media ids and
//!   metadata; bytes are fetched separately by id.
//!
//! Keeping the two projections explicit is what prevents a workspace path or a
//! base64 blob from leaking into model history.

use serde::{Deserialize, Serialize};

use crate::media::MediaRef;

/// A single piece of message content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        media: MediaRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alt: Option<String>,
    },
    Audio {
        media: MediaRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Video {
        media: MediaRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// A document. `excerpt` is server-generated text for the model; the UI
    /// projection drops it and renders a file card from metadata alone.
    File {
        media: MediaRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        excerpt: Option<String>,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: serde_json::Value,
    },
    ToolResult {
        tool_call_id: String,
        output: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        media: Vec<MediaRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// UI-only rich card. Never projected into model history.
    MediaCard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        media: Vec<MediaRef>,
    },
}

impl ContentBlock {
    /// Media references carried by this block, in presentation order.
    pub fn media_refs(&self) -> Vec<&MediaRef> {
        match self {
            Self::Image { media, .. }
            | Self::Audio { media, .. }
            | Self::Video { media, .. }
            | Self::File { media, .. } => vec![media],
            Self::ToolResult { media, .. } | Self::MediaCard { media, .. } => {
                media.iter().collect()
            }
            Self::Text { .. } | Self::ToolCall { .. } => Vec::new(),
        }
    }
}

/// Result of projecting blocks for a model request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelProjection {
    /// Text to place in the message body.
    pub text: String,
    /// Images the caller must resolve to bytes for a vision-capable provider.
    /// Empty when the provider has no vision support or every image offloaded.
    pub images: Vec<MediaRef>,
}

/// Project blocks into model-visible text plus image inputs.
///
/// `vision` declares whether the target provider accepts image inputs. When it
/// does not, images degrade to the same metadata placeholder used for offloaded
/// media, so history stays meaningful without bytes.
pub fn project_for_model(blocks: &[ContentBlock], vision: bool) -> ModelProjection {
    let mut parts: Vec<String> = Vec::new();
    let mut images: Vec<MediaRef> = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Text { text } => {
                if !text.is_empty() {
                    parts.push(text.clone());
                }
            }
            ContentBlock::Image { media, alt } => {
                if vision && !media.offloaded {
                    images.push(media.clone());
                    if let Some(alt) = alt.as_deref().filter(|a| !a.is_empty()) {
                        parts.push(format!("[image: {alt}]"));
                    }
                } else {
                    parts.push(media.describe());
                }
            }
            // Audio and video are UI media; the model only gets metadata.
            ContentBlock::Audio { media, title } | ContentBlock::Video { media, title } => {
                let mut text = media.describe();
                if let Some(title) = title.as_deref().filter(|t| !t.is_empty()) {
                    text.push_str(&format!(" {title}"));
                }
                parts.push(text);
            }
            ContentBlock::File { media, excerpt } => {
                match excerpt.as_deref().filter(|e| !e.is_empty()) {
                    Some(excerpt) => parts.push(format!("[file: {}]\n{excerpt}", media.name)),
                    None => parts.push(media.describe()),
                }
            }
            ContentBlock::ToolCall {
                name, arguments, ..
            } => {
                parts.push(format!("[tool_call: {name} {arguments}]"));
            }
            ContentBlock::ToolResult {
                output,
                media,
                error,
                ..
            } => {
                if let Some(error) = error.as_deref().filter(|e| !e.is_empty()) {
                    parts.push(format!("[tool_error: {error}]"));
                }
                if !output.is_empty() {
                    parts.push(output.clone());
                }
                for item in media {
                    if vision && !item.offloaded && item.kind.is_model_input() {
                        images.push(item.clone());
                    } else {
                        parts.push(item.describe());
                    }
                }
            }
            // UI-only: never reaches model history.
            ContentBlock::MediaCard { .. } => {}
        }
    }
    ModelProjection {
        text: parts.join("\n\n"),
        images,
    }
}

/// Project blocks for client rendering.
///
/// File excerpts are dropped (they exist for the model) and every media item is
/// represented by its opaque id and metadata only.
pub fn project_for_ui(blocks: &[ContentBlock]) -> Vec<ContentBlock> {
    blocks
        .iter()
        .map(|block| match block {
            ContentBlock::File { media, .. } => ContentBlock::File {
                media: media.clone(),
                excerpt: None,
            },
            other => other.clone(),
        })
        .collect()
}

/// Whether a tool output or presentation string leaks a server-local absolute
/// path. Workspace-relative paths are allowed in `output`, never in
/// presentations.
pub fn contains_absolute_path(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | ',' | ';'))
        .any(|token| {
            let token = token.trim_start_matches("file://");
            token.starts_with('/')
                || (token.len() > 2
                    && token.as_bytes()[1] == b':'
                    && token.as_bytes()[2] == b'\\'
                    && token.as_bytes()[0].is_ascii_alphabetic())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::MediaKind;

    fn media(id: &str, kind: MediaKind, name: &str) -> MediaRef {
        MediaRef {
            media_id: id.into(),
            kind,
            mime: match kind {
                MediaKind::Image => "image/png",
                MediaKind::Audio => "audio/mpeg",
                MediaKind::Video => "video/mp4",
                MediaKind::Document => "text/plain",
            }
            .into(),
            bytes: 100,
            width: matches!(kind, MediaKind::Image).then_some(1024),
            height: matches!(kind, MediaKind::Image).then_some(768),
            duration_ms: matches!(kind, MediaKind::Audio | MediaKind::Video).then_some(4200),
            name: name.into(),
            sha256: "a".repeat(64),
            offloaded: false,
        }
    }

    fn image(id: &str) -> ContentBlock {
        ContentBlock::Image {
            media: media(id, MediaKind::Image, "cat.png"),
            alt: None,
        }
    }

    #[test]
    fn vision_provider_gets_image_inputs_and_text() {
        let blocks = vec![
            ContentBlock::Text {
                text: "look at this".into(),
            },
            image("med_1"),
        ];
        let projection = project_for_model(&blocks, true);
        assert_eq!(projection.text, "look at this");
        assert_eq!(projection.images.len(), 1);
        assert_eq!(projection.images[0].media_id, "med_1");
    }

    #[test]
    fn non_vision_provider_degrades_images_to_metadata() {
        let projection = project_for_model(&[image("med_1")], false);
        assert!(projection.images.is_empty());
        assert_eq!(projection.text, "[image: cat.png, 1024x768]");
    }

    #[test]
    fn offloaded_images_never_become_model_inputs() {
        let mut offloaded = media("med_1", MediaKind::Image, "big.png");
        offloaded.offloaded = true;
        let blocks = vec![ContentBlock::Image {
            media: offloaded,
            alt: None,
        }];
        for vision in [true, false] {
            let projection = project_for_model(&blocks, vision);
            assert!(projection.images.is_empty(), "vision={vision}");
            assert_eq!(projection.text, "[image: big.png, 1024x768]");
        }
    }

    #[test]
    fn audio_and_video_are_metadata_only_even_with_vision() {
        let blocks = vec![
            ContentBlock::Audio {
                media: media("med_a", MediaKind::Audio, "clip.mp3"),
                title: Some("demo".into()),
            },
            ContentBlock::Video {
                media: media("med_v", MediaKind::Video, "clip.mp4"),
                title: None,
            },
        ];
        let projection = project_for_model(&blocks, true);
        assert!(projection.images.is_empty());
        assert_eq!(
            projection.text,
            "[audio: clip.mp3, 4200ms] demo\n\n[video: clip.mp4, 4200ms]"
        );
    }

    #[test]
    fn file_excerpt_reaches_model_but_not_ui() {
        let blocks = vec![ContentBlock::File {
            media: media("med_f", MediaKind::Document, "notes.txt"),
            excerpt: Some("first line".into()),
        }];
        let projection = project_for_model(&blocks, true);
        assert_eq!(projection.text, "[file: notes.txt]\nfirst line");
        assert!(!projection.text.contains('/'));

        let ui = project_for_ui(&blocks);
        match &ui[0] {
            ContentBlock::File { media, excerpt } => {
                assert_eq!(media.media_id, "med_f");
                assert!(excerpt.is_none(), "UI must not carry the model excerpt");
            }
            other => panic!("unexpected block {other:?}"),
        }
    }

    #[test]
    fn file_without_excerpt_falls_back_to_metadata() {
        let blocks = vec![ContentBlock::File {
            media: media("med_f", MediaKind::Document, "notes.txt"),
            excerpt: None,
        }];
        assert_eq!(
            project_for_model(&blocks, true).text,
            "[document: notes.txt]"
        );
    }

    #[test]
    fn media_card_is_excluded_from_model_history() {
        let blocks = vec![
            ContentBlock::Text {
                text: "before".into(),
            },
            ContentBlock::MediaCard {
                title: Some("gallery".into()),
                media: vec![media("med_1", MediaKind::Image, "a.png")],
            },
            ContentBlock::Text {
                text: "after".into(),
            },
        ];
        let projection = project_for_model(&blocks, true);
        assert_eq!(projection.text, "before\n\nafter");
        assert!(projection.images.is_empty());
        // The UI still renders the card.
        assert_eq!(project_for_ui(&blocks).len(), 3);
    }

    #[test]
    fn tool_result_media_follows_vision_and_offload_rules() {
        let mut offloaded = media("med_big", MediaKind::Image, "big.png");
        offloaded.offloaded = true;
        let blocks = vec![ContentBlock::ToolResult {
            tool_call_id: "call_1".into(),
            output: "generated 2 images".into(),
            media: vec![
                media("med_1", MediaKind::Image, "a.png"),
                offloaded,
                media("med_v", MediaKind::Video, "b.mp4"),
            ],
            error: None,
        }];
        let projection = project_for_model(&blocks, true);
        assert_eq!(projection.images.len(), 1);
        assert_eq!(projection.images[0].media_id, "med_1");
        assert!(projection.text.contains("generated 2 images"));
        assert!(projection.text.contains("[image: big.png, 1024x768]"));
        assert!(projection.text.contains("[video: b.mp4, 4200ms]"));

        let without_vision = project_for_model(&blocks, false);
        assert!(without_vision.images.is_empty());
        assert!(without_vision.text.contains("[image: a.png, 1024x768]"));
    }

    #[test]
    fn tool_error_is_surfaced_to_the_model() {
        let blocks = vec![ContentBlock::ToolResult {
            tool_call_id: "call_1".into(),
            output: String::new(),
            media: Vec::new(),
            error: Some("permission denied".into()),
        }];
        assert_eq!(
            project_for_model(&blocks, true).text,
            "[tool_error: permission denied]"
        );
    }

    #[test]
    fn media_refs_enumerates_every_carrier() {
        let blocks = [
            image("med_1"),
            ContentBlock::ToolResult {
                tool_call_id: "c".into(),
                output: String::new(),
                media: vec![
                    media("med_2", MediaKind::Image, "b.png"),
                    media("med_3", MediaKind::Video, "c.mp4"),
                ],
                error: None,
            },
            ContentBlock::MediaCard {
                title: None,
                media: vec![media("med_4", MediaKind::Image, "d.png")],
            },
            ContentBlock::Text { text: "x".into() },
        ];
        let ids: Vec<_> = blocks
            .iter()
            .flat_map(|b| b.media_refs())
            .map(|m| m.media_id.as_str())
            .collect();
        assert_eq!(ids, vec!["med_1", "med_2", "med_3", "med_4"]);
    }

    #[test]
    fn absolute_path_detection_covers_posix_and_windows() {
        assert!(contains_absolute_path("saved to /home/u/x.png"));
        assert!(contains_absolute_path("C:\\Users\\u\\x.png"));
        assert!(contains_absolute_path("file:///etc/passwd"));
        assert!(!contains_absolute_path("saved to generated/x.png"));
        assert!(!contains_absolute_path("relative/path.png"));
        assert!(!contains_absolute_path("no paths here"));
    }

    #[test]
    fn blocks_roundtrip_through_json() {
        let blocks = vec![
            image("med_1"),
            ContentBlock::File {
                media: media("med_f", MediaKind::Document, "a.txt"),
                excerpt: Some("x".into()),
            },
            ContentBlock::MediaCard {
                title: None,
                media: vec![media("med_2", MediaKind::Image, "b.png")],
            },
        ];
        let json = serde_json::to_value(&blocks).unwrap();
        assert_eq!(json[0]["type"], "image");
        assert_eq!(json[1]["type"], "file");
        assert_eq!(json[2]["type"], "media_card");
        let parsed: Vec<ContentBlock> = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, blocks);
    }

    #[test]
    fn from_blocks_populates_content_and_attachments_by_vision() {
        let blocks = vec![
            ContentBlock::Text {
                text: "see this".into(),
            },
            image("med_1"),
            ContentBlock::MediaCard {
                title: Some("card".into()),
                media: vec![media("med_2", MediaKind::Image, "b.png")],
            },
        ];
        let vision = crate::provider::ChatMessage::from_blocks("user", &blocks, true);
        assert_eq!(vision.role, "user");
        assert_eq!(vision.content, "see this");
        assert_eq!(vision.attachments.len(), 1);
        assert_eq!(vision.attachments[0].id, "med_1");
        assert_eq!(vision.attachments[0].mime_type, "image/png");
        assert_eq!(vision.attachments[0].width, 1024);
        assert!(vision.attachments[0].resolved_path.is_none());

        // Without vision the image degrades to text and carries no attachment.
        let plain = crate::provider::ChatMessage::from_blocks("user", &blocks, false);
        assert!(plain.attachments.is_empty());
        assert!(plain.content.contains("[image: cat.png, 1024x768]"));
        assert!(!plain.content.contains("card"));
    }
}
