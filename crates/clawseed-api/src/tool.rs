//! Tool trait and related types.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::tool_context::ToolContext;

/// Versioned, client-facing content emitted alongside a tool's text result.
///
/// `ToolResult::output` remains the plain-text context passed back to the LLM.
/// A presentation is optional and is never parsed from that text, so clients can
/// render rich content without making the agent history less reliable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolPresentation {
    pub version: u16,
    pub blocks: Vec<ContentBlock>,
}

impl ToolPresentation {
    pub const VERSION: u16 = 1;
    /// Media v2 presentation: media/file blocks reference opaque media ids.
    pub const VERSION_V2: u16 = 2;
    pub const MAX_BLOCKS: usize = 20;
    pub const MAX_SEARCH_RESULTS: usize = 10;
    pub const MAX_PROFILE_ITEMS: usize = 100;
    pub const MAX_MEDIA_ITEMS: usize = 20;
    /// Presentation v2 is persisted as JSON and never carries binary bytes.
    pub const MAX_V2_BYTES: usize = 16 * 1024;
    /// Largest self-contained HTML/SVG document carried by a `web` block.
    pub const MAX_WEB_BYTES: usize = 256 * 1024;

    pub fn new(blocks: Vec<ContentBlock>) -> Self {
        Self {
            version: Self::VERSION,
            blocks,
        }
    }

    pub fn new_v2(blocks: Vec<ContentBlock>) -> Self {
        Self {
            version: Self::VERSION_V2,
            blocks,
        }
    }

    /// True when this presentation uses the media v2 schema.
    pub fn is_v2(&self) -> bool {
        self.version == Self::VERSION_V2
    }

    /// Every opaque media id this presentation references, posters included.
    ///
    /// The gateway uses this to prove each id belongs to the session before a
    /// presentation is persisted or replayed to a client.
    pub fn media_ids(&self) -> Vec<&str> {
        let mut ids = Vec::new();
        for block in &self.blocks {
            let items = match block {
                ContentBlock::Media { items, .. } | ContentBlock::File { items } => items,
                _ => continue,
            };
            for item in items {
                if let Some(id) = item.media_id.as_deref() {
                    ids.push(id);
                }
                if let Some(poster) = item.poster_media_id.as_deref() {
                    ids.push(poster);
                }
            }
        }
        ids
    }

    /// Validates the untrusted, client-facing portion of a tool result before
    /// it crosses the gateway boundary. The LLM-facing `ToolResult::output`
    /// remains available even when a presentation is rejected.
    pub fn validate(&self) -> anyhow::Result<()> {
        if !matches!(self.version, Self::VERSION | Self::VERSION_V2) {
            anyhow::bail!("unsupported presentation version: {}", self.version);
        }
        if self.blocks.len() > Self::MAX_BLOCKS {
            anyhow::bail!("presentation exceeds {} blocks", Self::MAX_BLOCKS);
        }
        let web_bytes: usize = self
            .blocks
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Web { content, .. } => Some(content.len()),
                _ => None,
            })
            .sum();
        if self.version == Self::VERSION_V2 {
            if web_bytes > Self::MAX_WEB_BYTES {
                anyhow::bail!("web content exceeds {} bytes", Self::MAX_WEB_BYTES);
            }
            let size = serde_json::to_vec(self)?.len();
            // JSON escaping can roughly double the text of a web document.
            let limit = Self::MAX_V2_BYTES.saturating_add(web_bytes.saturating_mul(2));
            if size > limit {
                anyhow::bail!("presentation exceeds {limit} bytes");
            }
        }
        for block in &self.blocks {
            match block {
                ContentBlock::Media {
                    status,
                    job_id,
                    items,
                    prompt,
                    revised_prompt,
                    error,
                    ..
                } => {
                    if self.version != Self::VERSION_V2 {
                        anyhow::bail!("media blocks require presentation v2");
                    }
                    validate_media_items(items)?;
                    if let Some(status) = status.as_deref()
                        && !matches!(status, "running" | "done" | "failed")
                    {
                        anyhow::bail!("invalid media status: {status}");
                    }
                    validate_optional_text("media job id", job_id.as_deref(), 128)?;
                    validate_optional_text("media prompt", prompt.as_deref(), 4_096)?;
                    validate_optional_text(
                        "media revised prompt",
                        revised_prompt.as_deref(),
                        4_096,
                    )?;
                    validate_optional_text("media error", error.as_deref(), 1_024)?;
                }
                ContentBlock::File { items } => {
                    if self.version != Self::VERSION_V2 {
                        anyhow::bail!("file blocks require presentation v2");
                    }
                    validate_media_items(items)?;
                }
                ContentBlock::Web { title, content, .. } => {
                    if self.version != Self::VERSION_V2 {
                        anyhow::bail!("web blocks require presentation v2");
                    }
                    validate_optional_text("web title", title.as_deref(), 255)?;
                    validate_text("web content", content, Self::MAX_WEB_BYTES)?;
                    if content.trim().is_empty() {
                        anyhow::bail!("web content must not be empty");
                    }
                    if content.contains('\0') {
                        anyhow::bail!("web content must not contain NUL bytes");
                    }
                }
                ContentBlock::Markdown { text } => validate_text("markdown", text, 16 * 1024)?,
                ContentBlock::Image { media, alt } => {
                    validate_media(media)?;
                    validate_optional_text("image alt", alt.as_deref(), 1_024)?;
                }
                ContentBlock::Audio { media, title } | ContentBlock::Video { media, title } => {
                    validate_media(media)?;
                    validate_optional_text("media title", title.as_deref(), 1_024)?;
                }
                ContentBlock::Link {
                    title,
                    url,
                    description,
                    source,
                    thumbnail,
                } => {
                    validate_text("link title", title, 1_024)?;
                    validate_https_url("link URL", url)?;
                    validate_optional_text("link description", description.as_deref(), 4_096)?;
                    validate_optional_text("link source", source.as_deref(), 512)?;
                    if let Some(thumbnail) = thumbnail {
                        validate_media(thumbnail)?;
                    }
                }
                ContentBlock::SearchResults { query, items } => {
                    validate_text("search query", query, 1_024)?;
                    if items.len() > Self::MAX_SEARCH_RESULTS {
                        anyhow::bail!("search results exceed {} items", Self::MAX_SEARCH_RESULTS);
                    }
                    for item in items {
                        validate_search_result(item)?;
                    }
                }
                ContentBlock::Profile {
                    title,
                    summary,
                    plan_id,
                    operation_id,
                    items,
                    actions,
                    ..
                } => {
                    validate_text("profile title", title, 1_024)?;
                    validate_text("profile summary", summary, 4_096)?;
                    validate_optional_text("profile plan id", plan_id.as_deref(), 128)?;
                    validate_optional_text("profile operation id", operation_id.as_deref(), 128)?;
                    if items.len() > Self::MAX_PROFILE_ITEMS {
                        anyhow::bail!(
                            "profile presentation exceeds {} items",
                            Self::MAX_PROFILE_ITEMS
                        );
                    }
                    for item in items {
                        validate_text("profile item id", &item.id, 128)?;
                        validate_text("profile item key", &item.key, 256)?;
                        validate_optional_json(
                            "profile item before",
                            item.before.as_ref(),
                            8 * 1_024,
                        )?;
                        validate_optional_json(
                            "profile item after",
                            item.after.as_ref(),
                            8 * 1_024,
                        )?;
                        validate_optional_text("profile item source", item.source.as_deref(), 64)?;
                        validate_optional_text("profile item status", item.status.as_deref(), 64)?;
                    }
                    if actions.len() > 3 {
                        anyhow::bail!("profile presentation exceeds 3 actions");
                    }
                    for action in actions {
                        validate_text("profile action id", &action.id, 64)?;
                        validate_text("profile action label", &action.label, 128)?;
                        validate_text("profile action command", &action.command, 512)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn validate_media_items(items: &[PresentationMediaItem]) -> anyhow::Result<()> {
    if items.len() > ToolPresentation::MAX_MEDIA_ITEMS {
        anyhow::bail!(
            "media block exceeds {} items",
            ToolPresentation::MAX_MEDIA_ITEMS
        );
    }
    for item in items {
        match (item.media_id.as_deref(), item.media_key.as_deref()) {
            (Some(_), Some(_)) => {
                anyhow::bail!("media item must carry either media_id or media_key, not both")
            }
            (None, None) => anyhow::bail!("media item requires media_id or media_key"),
            (Some(id), None) => validate_media_id("media id", id)?,
            (None, Some(key)) => {
                validate_text("media key", key, 128)?;
                if key.trim().is_empty() {
                    anyhow::bail!("media key must not be empty");
                }
            }
        }
        if let Some(poster) = item.poster_media_id.as_deref() {
            validate_media_id("poster media id", poster)?;
        }
        validate_optional_text("media item mime", item.mime.as_deref(), 128)?;
        validate_optional_text("media item name", item.name.as_deref(), 255)?;
    }
    Ok(())
}

/// Media ids are opaque store handles that also travel as URL path segments,
/// so they are restricted to a path-safe alphabet in addition to the prefix.
fn validate_media_id(name: &str, value: &str) -> anyhow::Result<()> {
    validate_text(name, value, 64)?;
    if !(value.starts_with("med_") || value.starts_with("wm_"))
        || value.len() <= 4
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        anyhow::bail!("{name} must be an opaque med_/wm_ identifier");
    }
    Ok(())
}

fn validate_optional_json(
    name: &str,
    value: Option<&serde_json::Value>,
    limit: usize,
) -> anyhow::Result<()> {
    if let Some(value) = value
        && serde_json::to_vec(value)?.len() > limit
    {
        anyhow::bail!("{name} exceeds {limit} bytes");
    }
    Ok(())
}

fn validate_search_result(item: &SearchResultItem) -> anyhow::Result<()> {
    validate_optional_text("search result id", item.id.as_deref(), 128)?;
    validate_text("search result title", &item.title, 1_024)?;
    validate_https_url("search result URL", &item.url)?;
    validate_optional_text(
        "search result description",
        item.description.as_deref(),
        4_096,
    )?;
    validate_optional_text("search result source", item.source.as_deref(), 512)?;
    if let Some(thumbnail) = &item.thumbnail {
        validate_media(thumbnail)?;
    }
    Ok(())
}

fn validate_media(media: &MediaReference) -> anyhow::Result<()> {
    if media.path.is_none() && media.asset_id.is_none() && media.url.is_none() {
        anyhow::bail!("media requires a relative path, asset_id, or HTTPS URL");
    }
    if let Some(path) = media.path.as_deref() {
        validate_text("media path", path, 1_024)?;
        if path.trim().is_empty() {
            anyhow::bail!("media path must not be empty");
        }
        let path = std::path::Path::new(path);
        if path.is_absolute()
            || path
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            anyhow::bail!("media path must be relative to the workspace");
        }
    }
    validate_optional_text("media asset id", media.asset_id.as_deref(), 128)?;
    if let Some(url) = media.url.as_deref() {
        validate_https_url("media URL", url)?;
    }
    if let Some(url) = media.thumbnail_url.as_deref() {
        validate_https_url("media thumbnail URL", url)?;
    }
    validate_optional_text("media MIME type", media.mime_type.as_deref(), 128)?;
    Ok(())
}

fn validate_optional_text(name: &str, value: Option<&str>, limit: usize) -> anyhow::Result<()> {
    if let Some(value) = value {
        validate_text(name, value, limit)?;
    }
    Ok(())
}

fn validate_text(name: &str, value: &str, limit: usize) -> anyhow::Result<()> {
    if value.len() > limit {
        anyhow::bail!("{name} exceeds {limit} bytes");
    }
    Ok(())
}

fn validate_https_url(name: &str, value: &str) -> anyhow::Result<()> {
    if !value.starts_with("https://") {
        anyhow::bail!("{name} must use HTTPS");
    }
    Ok(())
}

/// The document language of a presentation `web` block.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WebKind {
    Html,
    Svg,
}

/// A structured content block that a client can render without interpreting
/// model-generated HTML or scraping URLs from tool text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Markdown {
        text: String,
    },
    Image {
        media: MediaReference,
        alt: Option<String>,
    },
    Audio {
        media: MediaReference,
        title: Option<String>,
    },
    Video {
        media: MediaReference,
        title: Option<String>,
    },
    Link {
        title: String,
        url: String,
        description: Option<String>,
        source: Option<String>,
        thumbnail: Option<MediaReference>,
    },
    SearchResults {
        query: String,
        items: Vec<SearchResultItem>,
    },
    /// A media v2 card: items reference admitted media by id (or by a
    /// plugin-declared `media_key` that the host rewrites before persistence).
    /// UI-only; never projected into model history.
    Media {
        kind: crate::media::MediaKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job_id: Option<String>,
        items: Vec<PresentationMediaItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revised_prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A media v2 file card: documents referenced by opaque media id.
    File {
        items: Vec<PresentationMediaItem>,
    },
    /// A self-contained HTML or SVG document rendered in a client sandbox.
    /// UI-only; never projected into model history.
    Web {
        kind: WebKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        content: String,
    },
    /// A deterministic profile view or change preview. Actions are user-visible
    /// commands; applying a plan still requires server-side identity, TTL, and
    /// version validation.
    Profile {
        title: String,
        summary: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        plan_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        operation_id: Option<String>,
        profile_version: u64,
        requires_confirmation: bool,
        items: Vec<ProfilePresentationItem>,
        actions: Vec<PresentationAction>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProfilePresentationItem {
    pub id: String,
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresentationAction {
    pub id: String,
    pub label: String,
    pub command: String,
    pub destructive: bool,
}

/// A media item rendered by the client. Local plugin files use a workspace-
/// relative `path`, while remote media uses an HTTPS URL.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaReference {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// One media item inside a presentation v2 `media`/`file` block.
///
/// Exactly one of `media_id` / `media_key` must be present. Plugins declare
/// `media_key` in their result; the host admits the media and rewrites the key
/// to an opaque `media_id` before the presentation is persisted or sent to a
/// client. Metadata fields are filled from the authoritative store record.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresentationMediaItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster_media_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A single item in a structured web-search result block.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchResultItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub title: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<MediaReference>,
}

/// Result of a tool execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
    /// Optional structured data for clients. This is deliberately separate
    /// from `output`, which is the tool context visible to the LLM.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<ToolPresentation>,
    /// Media produced by this call, admitted into the session media store.
    ///
    /// These are opaque identities, never paths: the host resolves bytes by
    /// `media_id`. `output` must not contain absolute paths or base64 payloads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<crate::media::MediaRef>,
}

/// Description of a tool for the LLM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

/// Core tool trait — implement for any capability.
///
/// Tools only depend on `clawseed-api` traits. Runtime dependencies
/// (memory, etc.) are received via constructor injection.
#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn parameters_schema(&self) -> serde_json::Value;

    /// Execute the tool with given arguments and context.
    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &dyn ToolContext,
    ) -> anyhow::Result<ToolResult>;

    /// Whether successful media returned by this tool may be fed back to the
    /// model as vision input on the next request.
    ///
    /// Defaults to `false`: tool media reaches the user interface and the
    /// model only as metadata text unless the model explicitly calls a tool
    /// that opts in (for example `read_image`).
    fn model_visible_media(&self) -> bool {
        false
    }

    /// Get the full spec for LLM registration.
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name().to_string(),
            description: self.description().to_string(),
            parameters: self.parameters_schema(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_serializes_as_a_versioned_tagged_payload() {
        let presentation = ToolPresentation::new(vec![ContentBlock::SearchResults {
            query: "mars exploration".into(),
            items: vec![SearchResultItem {
                id: Some("nasa-mars".into()),
                title: "NASA Mars Exploration".into(),
                url: "https://mars.nasa.gov/".into(),
                description: Some("Mission information".into()),
                source: Some("NASA".into()),
                thumbnail: None,
            }],
        }]);

        let value = serde_json::to_value(presentation).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["blocks"][0]["type"], "search_results");
    }

    #[test]
    fn presentation_rejects_insecure_media_urls() {
        let presentation = ToolPresentation::new(vec![ContentBlock::Image {
            media: MediaReference {
                path: None,
                asset_id: None,
                url: Some("http://example.test/image.jpg".into()),
                mime_type: Some("image/jpeg".into()),
                thumbnail_url: None,
                width: None,
                height: None,
                duration_ms: None,
            },
            alt: None,
        }]);

        assert!(
            presentation
                .validate()
                .unwrap_err()
                .to_string()
                .contains("HTTPS")
        );
    }

    #[test]
    fn presentation_accepts_workspace_relative_media_path() {
        let presentation = ToolPresentation::new(vec![ContentBlock::Image {
            media: MediaReference {
                path: Some(".clawseed/plugins/demo/generated.png".into()),
                asset_id: None,
                url: None,
                mime_type: Some("image/png".into()),
                thumbnail_url: None,
                width: None,
                height: None,
                duration_ms: None,
            },
            alt: None,
        }]);
        assert!(presentation.validate().is_ok());
    }

    #[test]
    fn profile_presentation_round_trips_and_validates() {
        let presentation = ToolPresentation::new(vec![ContentBlock::Profile {
            title: "About me".into(),
            summary: "One proposed change".into(),
            plan_id: Some("plan-1".into()),
            operation_id: None,
            profile_version: 3,
            requires_confirmation: true,
            items: vec![ProfilePresentationItem {
                id: "item-1".into(),
                key: "preference.response_style".into(),
                before: Some(serde_json::json!("detailed")),
                after: Some(serde_json::json!("concise")),
                source: Some("explicit".into()),
                status: Some("active".into()),
            }],
            actions: vec![PresentationAction {
                id: "confirm".into(),
                label: "Confirm".into(),
                command: "Apply profile plan plan-1".into(),
                destructive: false,
            }],
        }]);
        presentation.validate().unwrap();
        let json = serde_json::to_string(&presentation).unwrap();
        let decoded: ToolPresentation = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, presentation);
    }

    fn media_block(items: Vec<PresentationMediaItem>) -> ContentBlock {
        ContentBlock::Media {
            kind: crate::media::MediaKind::Image,
            status: Some("done".into()),
            job_id: None,
            items,
            prompt: Some("a cat".into()),
            revised_prompt: None,
            error: None,
        }
    }

    fn id_item(id: &str) -> PresentationMediaItem {
        PresentationMediaItem {
            media_id: Some(id.into()),
            ..Default::default()
        }
    }

    #[test]
    fn media_v2_blocks_round_trip_with_opaque_ids() {
        let presentation = ToolPresentation::new_v2(vec![
            media_block(vec![PresentationMediaItem {
                media_id: Some("med_1".into()),
                mime: Some("image/png".into()),
                bytes: Some(12),
                width: Some(4),
                height: Some(4),
                name: Some("cat.png".into()),
                ..Default::default()
            }]),
            ContentBlock::File {
                items: vec![id_item("wm_abc")],
            },
        ]);
        presentation.validate().unwrap();
        let json = serde_json::to_string(&presentation).unwrap();
        assert!(!json.contains("path"));
        let decoded: ToolPresentation = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, presentation);
        assert_eq!(decoded.version, 2);
    }

    #[test]
    fn media_and_file_blocks_require_presentation_v2() {
        for block in [
            media_block(vec![id_item("med_1")]),
            ContentBlock::File {
                items: vec![id_item("med_1")],
            },
        ] {
            let err = ToolPresentation::new(vec![block])
                .validate()
                .unwrap_err()
                .to_string();
            assert!(err.contains("require presentation v2"), "{err}");
        }
    }

    #[test]
    fn media_item_requires_exactly_one_reference() {
        let both = PresentationMediaItem {
            media_id: Some("med_1".into()),
            media_key: Some("cat".into()),
            ..Default::default()
        };
        assert!(
            ToolPresentation::new_v2(vec![media_block(vec![both])])
                .validate()
                .unwrap_err()
                .to_string()
                .contains("not both")
        );
        assert!(
            ToolPresentation::new_v2(vec![media_block(vec![Default::default()])])
                .validate()
                .unwrap_err()
                .to_string()
                .contains("requires media_id or media_key")
        );
        // A plugin-declared key is valid pre-admission.
        ToolPresentation::new_v2(vec![media_block(vec![PresentationMediaItem {
            media_key: Some("cat".into()),
            ..Default::default()
        }])])
        .validate()
        .unwrap();
    }

    #[test]
    fn media_ids_must_be_opaque_store_identifiers() {
        for bad in [
            "/etc/passwd",
            "med_",
            "wm_",
            "wm_2",
            "asset_1",
            "med_../../etc/passwd",
            "med_1 2",
        ] {
            assert!(
                ToolPresentation::new_v2(vec![media_block(vec![id_item(bad)])])
                    .validate()
                    .is_err(),
                "accepted {bad}"
            );
        }
        for good in ["med_1", "wm_abc-def"] {
            ToolPresentation::new_v2(vec![media_block(vec![id_item(good)])])
                .validate()
                .unwrap();
        }
        let poster = PresentationMediaItem {
            media_id: Some("med_1".into()),
            poster_media_id: Some("../escape".into()),
            ..Default::default()
        };
        assert!(
            ToolPresentation::new_v2(vec![media_block(vec![poster])])
                .validate()
                .is_err()
        );
    }

    #[test]
    fn media_block_rejects_unknown_status_and_oversized_items() {
        let bad_status = ContentBlock::Media {
            kind: crate::media::MediaKind::Image,
            status: Some("pending".into()),
            job_id: None,
            items: vec![id_item("med_1")],
            prompt: None,
            revised_prompt: None,
            error: None,
        };
        assert!(
            ToolPresentation::new_v2(vec![bad_status])
                .validate()
                .unwrap_err()
                .to_string()
                .contains("invalid media status")
        );
        let many = (0..=ToolPresentation::MAX_MEDIA_ITEMS)
            .map(|i| id_item(&format!("med_{i}")))
            .collect();
        assert!(
            ToolPresentation::new_v2(vec![media_block(many)])
                .validate()
                .unwrap_err()
                .to_string()
                .contains("items")
        );
    }

    #[test]
    fn presentation_v2_enforces_serialized_byte_budget() {
        let block = ContentBlock::Media {
            kind: crate::media::MediaKind::Image,
            status: None,
            job_id: None,
            items: vec![id_item("med_1")],
            prompt: Some("x".repeat(4_000)),
            revised_prompt: Some("y".repeat(4_000)),
            error: None,
        };
        let blocks = (0..3).map(|_| block.clone()).collect();
        assert!(
            ToolPresentation::new_v2(blocks)
                .validate()
                .unwrap_err()
                .to_string()
                .contains("bytes")
        );
    }

    #[test]
    fn web_block_round_trips_as_v2_and_validates_content() {
        let presentation = ToolPresentation::new_v2(vec![ContentBlock::Web {
            kind: WebKind::Html,
            title: Some("chart.html".into()),
            content: "<!doctype html><html><body><h1>Hi</h1></body></html>".into(),
        }]);
        presentation.validate().unwrap();
        let json = serde_json::to_string(&presentation).unwrap();
        assert!(json.contains(r#""type":"web""#));
        assert!(json.contains(r#""kind":"html""#));
        let decoded: ToolPresentation = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, presentation);

        let svg = ToolPresentation::new_v2(vec![ContentBlock::Web {
            kind: WebKind::Svg,
            title: None,
            content: "<svg xmlns=\"http://www.w3.org/2000/svg\"/>".into(),
        }]);
        svg.validate().unwrap();
        assert!(
            serde_json::to_string(&svg)
                .unwrap()
                .contains(r#""kind":"svg""#)
        );
    }

    #[test]
    fn web_block_requires_v2_and_rejects_invalid_content() {
        let block = ContentBlock::Web {
            kind: WebKind::Html,
            title: None,
            content: "<p>x</p>".into(),
        };
        assert!(
            ToolPresentation::new(vec![block.clone()])
                .validate()
                .unwrap_err()
                .to_string()
                .contains("web blocks require presentation v2")
        );
        for content in ["   ", "<p>\0</p>"] {
            let invalid = ToolPresentation::new_v2(vec![ContentBlock::Web {
                kind: WebKind::Html,
                title: None,
                content: (*content).to_string(),
            }]);
            assert!(invalid.validate().is_err());
        }
        let too_large = ToolPresentation::new_v2(vec![ContentBlock::Web {
            kind: WebKind::Html,
            title: None,
            content: "x".repeat(ToolPresentation::MAX_WEB_BYTES + 1),
        }]);
        assert!(
            too_large
                .validate()
                .unwrap_err()
                .to_string()
                .contains("web content")
        );
        let split = ToolPresentation::new_v2(vec![
            ContentBlock::Web {
                kind: WebKind::Html,
                title: None,
                content: "x".repeat(ToolPresentation::MAX_WEB_BYTES / 2 + 1),
            },
            ContentBlock::Web {
                kind: WebKind::Svg,
                title: None,
                content: "y".repeat(ToolPresentation::MAX_WEB_BYTES / 2 + 1),
            },
        ]);
        assert!(split.validate().is_err());
    }

    #[test]
    fn web_block_allows_content_beyond_plain_v2_budget() {
        let content = format!("<html>{}</html>", "x".repeat(20 * 1024));
        let presentation = ToolPresentation::new_v2(vec![ContentBlock::Web {
            kind: WebKind::Html,
            title: Some("page.html".into()),
            content,
        }]);
        presentation.validate().unwrap();
    }
}
