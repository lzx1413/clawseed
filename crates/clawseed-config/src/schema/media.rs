//! Content-addressed media store limits and location.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Media store configuration.
///
/// Bytes are stored under `blob_dir` as `<sha256[0:2]>/<sha256>`; identity and
/// session references live in SQLite. An empty `blob_dir` resolves to
/// `<workspace_dir>/media` at runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaConfig {
    /// Blob store root. Empty means `<workspace_dir>/media`.
    #[serde(default)]
    pub blob_dir: PathBuf,

    /// Maximum accepted image size in bytes.
    #[serde(default = "default_max_image_bytes")]
    pub max_image_bytes: u64,

    /// Maximum accepted document size in bytes.
    #[serde(default = "default_max_file_bytes")]
    pub max_file_bytes: u64,

    /// Maximum accepted audio/video size in bytes.
    #[serde(default = "default_max_video_bytes")]
    pub max_video_bytes: u64,

    /// Maximum total media bytes referenced by a single message.
    #[serde(default = "default_max_message_bytes")]
    pub max_message_bytes: u64,

    /// Workspace files at or below this size are copied into the blob store;
    /// larger ones stay in path mode and may become unavailable.
    #[serde(default = "default_snapshot_max_bytes")]
    pub snapshot_max_bytes: u64,

    /// Total blob store budget. Unreferenced objects are evicted LRU beyond it.
    #[serde(default = "default_max_total_bytes")]
    pub max_total_bytes: u64,

    /// Longest side of generated thumbnails.
    #[serde(default = "default_thumbnail_max_side")]
    pub thumbnail_max_side: u32,

    /// Grace period before an unreferenced object becomes collectable.
    #[serde(default = "default_gc_grace_secs")]
    pub gc_grace_secs: u64,

    /// Normalize uploaded images to this longest side and strip EXIF.
    #[serde(default = "default_image_max_side")]
    pub image_max_side: u32,

    /// Keep the original uploaded image bytes instead of normalizing.
    #[serde(default)]
    pub keep_original_image: bool,
}

fn default_max_image_bytes() -> u64 {
    20 * 1024 * 1024
}
fn default_max_file_bytes() -> u64 {
    200 * 1024 * 1024
}
fn default_max_video_bytes() -> u64 {
    300 * 1024 * 1024
}
fn default_max_message_bytes() -> u64 {
    400 * 1024 * 1024
}
fn default_snapshot_max_bytes() -> u64 {
    32 * 1024 * 1024
}
fn default_max_total_bytes() -> u64 {
    2 * 1024 * 1024 * 1024
}
fn default_thumbnail_max_side() -> u32 {
    512
}
fn default_gc_grace_secs() -> u64 {
    3600
}
fn default_image_max_side() -> u32 {
    2560
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            blob_dir: PathBuf::new(),
            max_image_bytes: default_max_image_bytes(),
            max_file_bytes: default_max_file_bytes(),
            max_video_bytes: default_max_video_bytes(),
            max_message_bytes: default_max_message_bytes(),
            snapshot_max_bytes: default_snapshot_max_bytes(),
            max_total_bytes: default_max_total_bytes(),
            thumbnail_max_side: default_thumbnail_max_side(),
            gc_grace_secs: default_gc_grace_secs(),
            image_max_side: default_image_max_side(),
            keep_original_image: false,
        }
    }
}

impl MediaConfig {
    /// Per-kind upload limit in bytes.
    pub fn limit_for(&self, kind: clawseed_api::media::MediaKind) -> u64 {
        use clawseed_api::media::MediaKind;
        match kind {
            MediaKind::Image => self.max_image_bytes,
            MediaKind::Document => self.max_file_bytes,
            MediaKind::Audio | MediaKind::Video => self.max_video_bytes,
        }
    }

    /// Resolve the blob root against the workspace directory.
    pub fn resolve_blob_dir(&self, workspace_dir: &std::path::Path) -> PathBuf {
        if self.blob_dir.as_os_str().is_empty() {
            workspace_dir.join("media")
        } else {
            self.blob_dir.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_api::media::MediaKind;

    #[test]
    fn defaults_match_the_plan_and_section_is_optional() {
        let media = MediaConfig::default();
        assert_eq!(media.max_image_bytes, 20_971_520);
        assert_eq!(media.max_file_bytes, 209_715_200);
        assert_eq!(media.max_video_bytes, 314_572_800);
        assert_eq!(media.max_message_bytes, 419_430_400);
        assert_eq!(media.snapshot_max_bytes, 33_554_432);
        assert_eq!(media.max_total_bytes, 2_147_483_648);
        assert_eq!(media.thumbnail_max_side, 512);
        assert_eq!(media.gc_grace_secs, 3600);
        assert!(media.blob_dir.as_os_str().is_empty());
        assert!(!media.keep_original_image);

        let parsed: MediaConfig = toml::from_str("").unwrap();
        assert_eq!(parsed.max_image_bytes, media.max_image_bytes);
    }

    #[test]
    fn limits_are_per_kind() {
        let media = MediaConfig::default();
        assert_eq!(media.limit_for(MediaKind::Image), 20_971_520);
        assert_eq!(media.limit_for(MediaKind::Document), 209_715_200);
        assert_eq!(media.limit_for(MediaKind::Audio), 314_572_800);
        assert_eq!(media.limit_for(MediaKind::Video), 314_572_800);
    }

    #[test]
    fn blob_dir_defaults_under_workspace_and_honours_override() {
        let workspace = std::path::Path::new("/tmp/ws");
        let media = MediaConfig::default();
        assert_eq!(
            media.resolve_blob_dir(workspace),
            std::path::Path::new("/tmp/ws/media")
        );
        let configured: MediaConfig =
            toml::from_str("blob_dir = \"/data/blobs\"\nmax_image_bytes = 1024\n").unwrap();
        assert_eq!(
            configured.resolve_blob_dir(workspace),
            std::path::Path::new("/data/blobs")
        );
        assert_eq!(configured.max_image_bytes, 1024);
        assert_eq!(configured.max_file_bytes, 209_715_200);
    }
}
