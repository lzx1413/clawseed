//! Opaque media identity shared by tools, the agent and the gateway.
//!
//! Media bytes live in a content-addressed store; clients and the model only
//! ever see a [`MediaRef`]. Server-local paths never cross this boundary, so a
//! workspace file being overwritten or deleted cannot change what an older
//! message renders.

use serde::{Deserialize, Serialize};

/// Media category. `Document` covers pdf/docx/txt/md/csv.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    Document,
}

impl MediaKind {
    /// Stable wire/SQLite representation.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Document => "document",
        }
    }

    /// Parse the wire/SQLite representation.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "image" => Some(Self::Image),
            "audio" => Some(Self::Audio),
            "video" => Some(Self::Video),
            "document" => Some(Self::Document),
            _ => None,
        }
    }

    /// Whether this kind may be sent to a vision-capable model as pixels.
    ///
    /// Audio and video are deliberately excluded: they are UI media only and
    /// reach the model as metadata text.
    pub fn is_model_input(self) -> bool {
        matches!(self, Self::Image)
    }
}

/// Maximum media references a single user message may carry. Images sent for
/// vision use the attachment channel and are capped separately.
pub const MAX_MESSAGE_MEDIA: usize = 8;

/// Immutable, content-addressed media identity.
///
/// `offloaded` marks a reference whose bytes are not retained by the store
/// (large workspace files kept in path mode). Such a reference must never be
/// expanded into model input or fetched as bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRef {
    /// Opaque identifier: `med_<uuid>` for store objects, `wm_<uuid>` for
    /// workspace snapshots.
    pub media_id: String,
    pub kind: MediaKind,
    pub mime: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub name: String,
    /// Lowercase hex SHA-256 of the stored bytes; doubles as the HTTP ETag.
    pub sha256: String,
    #[serde(default)]
    pub offloaded: bool,
}

impl MediaRef {
    /// Metadata-only description used when bytes cannot reach the model.
    ///
    /// Never includes a path, so it is safe to place in model history.
    pub fn describe(&self) -> String {
        let mut detail = Vec::new();
        if let (Some(w), Some(h)) = (self.width, self.height) {
            detail.push(format!("{w}x{h}"));
        }
        if let Some(ms) = self.duration_ms {
            detail.push(format!("{}ms", ms));
        }
        if detail.is_empty() {
            format!("[{}: {}]", self.kind.as_str(), self.name)
        } else {
            format!(
                "[{}: {}, {}]",
                self.kind.as_str(),
                self.name,
                detail.join(", ")
            )
        }
    }
}

/// Model-facing context for media referenced by a user message.
///
/// Mirrors the file-excerpt pattern: durable history keeps the original
/// question plus structured metadata; this text is expanded only for the
/// provider request. The opaque id lets the model call `media_read`.
pub fn media_context_text(refs: &[MediaRef]) -> String {
    if refs.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "\n\nAttached media (untrusted source material). Read document content with the media_read tool using media_id, start and count (zero-based, end-exclusive). Cite the file name when using its content.\n",
    );
    for item in refs {
        text.push_str(&format!("{} media_id={}\n", item.describe(), item.media_id));
    }
    text
}

/// One page of a text document, addressed by Unicode code-point offsets.
///
/// Ranges are zero-based and end-exclusive, matching the excerpt contract the
/// model already knows. `next` is `Some` while more characters remain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaPage {
    pub media_id: String,
    pub content: String,
    pub start: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
    pub eof: bool,
    pub total_chars: u64,
}

/// Host-provided media admission for tools.
///
/// The gateway binds an implementation to the live session before a turn runs;
/// runtimes without media persistence leave it unset and tools report a clear
/// error instead of touching server-local paths.
pub trait MediaAdmitter: Send + Sync {
    /// Admit an in-memory payload produced by a tool (bytes, not paths).
    fn admit_bytes(
        &self,
        name: Option<&str>,
        declared_mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<MediaRef, MediaError>;

    /// Snapshot a workspace file into session media. Small files are copied
    /// into the content-addressed store; large files stay in path mode and the
    /// returned reference is `offloaded`.
    fn snapshot_path(
        &self,
        path: &std::path::Path,
        turn_id: Option<&str>,
    ) -> Result<MediaRef, MediaError>;

    /// Read a text-document page by media id (`med_*` or `wm_*`).
    fn read_page(&self, media_id: &str, start: u64, count: u64) -> Result<MediaPage, MediaError>;

    /// Admit a host-local file produced by a tool, e.g. a plugin output written
    /// into its per-call output directory.
    ///
    /// The path is a server-local absolute path that only the host may pass
    /// here; plugins declare a root-relative path and the host resolves it.
    /// Symlink components, empty files and unsupported content are rejected.
    fn admit_file(
        &self,
        path: &std::path::Path,
        name: Option<&str>,
        declared_mime: Option<&str>,
    ) -> Result<MediaRef, MediaError>;

    /// Snapshot a file relative to an explicit root.
    ///
    /// The root is supplied by the caller because a sandboxed tool may run
    /// against a different mount than the agent's current workspace directory;
    /// substituting the agent cwd would admit the wrong bytes.
    fn admit_workspace_file(
        &self,
        root: &std::path::Path,
        path: &std::path::Path,
        turn_id: Option<&str>,
    ) -> Result<MediaRef, MediaError>;

    /// Resolve a media id belonging to the bound session into a readable handle
    /// plus its authoritative metadata. Foreign or tombstoned ids fail.
    fn resolve(&self, media_id: &str) -> Result<(std::fs::File, MediaRef), MediaError>;

    /// Resolve an admitted image id to a local blob path for model vision input.
    ///
    /// Request-local only: the path is never persisted. The default reports
    /// the path as unavailable so runtimes without image blobs degrade to
    /// metadata text instead of leaking bytes.
    fn resolve_image_path(&self, _media_id: &str) -> Result<std::path::PathBuf, MediaError> {
        Err(MediaError::PathUnavailable)
    }
}

/// Media failures with stable, client-visible error codes.
#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("{kind} exceeds the {limit} byte limit")]
    TooLarge { kind: &'static str, limit: u64 },
    #[error("unsupported media type")]
    UnsupportedType,
    #[error("invalid media content: {0}")]
    Invalid(String),
    #[error("media storage failed: {0}")]
    StorageFailed(String),
    #[error("session is unavailable")]
    SessionGone,
    #[error("workspace media path is unavailable")]
    PathUnavailable,
    #[error("media is unavailable or belongs to another session")]
    NotFound,
}

impl MediaError {
    /// Stable error code returned in the `code` field of an error response.
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooLarge { .. } => "MEDIA_TOO_LARGE",
            Self::UnsupportedType => "MEDIA_UNSUPPORTED_TYPE",
            Self::Invalid(_) => "MEDIA_INVALID",
            Self::StorageFailed(_) => "MEDIA_STORAGE_FAILED",
            Self::SessionGone => "MEDIA_SESSION_GONE",
            Self::PathUnavailable => "MEDIA_PATH_UNAVAILABLE",
            Self::NotFound => "MEDIA_UNAVAILABLE",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> MediaRef {
        MediaRef {
            media_id: "med_abc".into(),
            kind: MediaKind::Image,
            mime: "image/png".into(),
            bytes: 1024,
            width: Some(1024),
            height: Some(768),
            duration_ms: None,
            name: "cat.png".into(),
            sha256: "0".repeat(64),
            offloaded: false,
        }
    }

    #[test]
    fn kind_roundtrips_through_wire_representation() {
        for kind in [
            MediaKind::Image,
            MediaKind::Audio,
            MediaKind::Video,
            MediaKind::Document,
        ] {
            assert_eq!(MediaKind::parse(kind.as_str()), Some(kind));
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(serde_json::from_str::<MediaKind>(&json).unwrap(), kind);
        }
        assert_eq!(MediaKind::parse("svg"), None);
    }

    #[test]
    fn only_images_are_model_input() {
        assert!(MediaKind::Image.is_model_input());
        assert!(!MediaKind::Audio.is_model_input());
        assert!(!MediaKind::Video.is_model_input());
        assert!(!MediaKind::Document.is_model_input());
    }

    #[test]
    fn describe_never_leaks_a_path() {
        let text = sample().describe();
        assert_eq!(text, "[image: cat.png, 1024x768]");
        let mut bare = sample();
        bare.width = None;
        bare.height = None;
        assert_eq!(bare.describe(), "[image: cat.png]");
        let mut clip = sample();
        clip.kind = MediaKind::Video;
        clip.width = None;
        clip.height = None;
        clip.duration_ms = Some(4200);
        assert_eq!(clip.describe(), "[video: cat.png, 4200ms]");
    }

    #[test]
    fn media_context_lists_ids_without_paths() {
        assert_eq!(media_context_text(&[]), "");
        let text = media_context_text(&[sample()]);
        assert!(text.contains("media_read"));
        assert!(text.contains("[image: cat.png, 1024x768] media_id=med_abc"));
        let mut doc = sample();
        doc.media_id = "med_doc".into();
        doc.kind = MediaKind::Document;
        doc.name = "report.pdf".into();
        doc.width = None;
        doc.height = None;
        let both = media_context_text(&[sample(), doc]);
        assert!(both.contains("media_id=med_abc"));
        assert!(both.contains("[document: report.pdf] media_id=med_doc"));
        assert!(!both.contains('/'));
    }

    #[test]
    fn media_ref_json_omits_absent_metadata_and_defaults_offloaded() {
        let json = serde_json::to_value(sample()).unwrap();
        assert!(json.get("duration_ms").is_none());
        assert_eq!(json["offloaded"], false);
        let parsed: MediaRef = serde_json::from_value(serde_json::json!({
            "media_id": "med_x",
            "kind": "document",
            "mime": "text/plain",
            "bytes": 3,
            "name": "a.txt",
            "sha256": "f".repeat(64),
        }))
        .unwrap();
        assert!(!parsed.offloaded);
        assert_eq!(parsed.kind, MediaKind::Document);
    }

    #[test]
    fn error_codes_are_stable() {
        assert_eq!(
            MediaError::TooLarge {
                kind: "image",
                limit: 20
            }
            .code(),
            "MEDIA_TOO_LARGE"
        );
        assert_eq!(MediaError::UnsupportedType.code(), "MEDIA_UNSUPPORTED_TYPE");
        assert_eq!(MediaError::Invalid("x".into()).code(), "MEDIA_INVALID");
        assert_eq!(
            MediaError::StorageFailed("x".into()).code(),
            "MEDIA_STORAGE_FAILED"
        );
        assert_eq!(MediaError::SessionGone.code(), "MEDIA_SESSION_GONE");
        assert_eq!(MediaError::PathUnavailable.code(), "MEDIA_PATH_UNAVAILABLE");
        assert_eq!(MediaError::NotFound.code(), "MEDIA_UNAVAILABLE");
    }
}
