//! Lightweight session-scoped media admission for the ACP runtime.
//!
//! ACP does not have the gateway SQLite media store, but tools such as
//! `read_image` and `media_read` expect an `MediaAdmitter` bound to the agent.
//! This store keeps immutable, content-addressed blobs plus a small JSON index
//! under `<workspace>/acp/media/<session_id>` and enforces the same workspace
//! boundary and validation rules for images and text documents.

use clawseed_api::media::{MediaAdmitter, MediaError, MediaKind, MediaPage, MediaRef};
use clawseed_config::schema::MediaConfig;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const HEADER_LEN: usize = 4096;
const MAX_PAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 16384;
/// Top-level directories holding internal state, never user media.
const INTERNAL_DIRS: &[&str] = &["gateway", "memory", ".clawseed-input", ".git", "acp"];

type DetectedMedia = (MediaKind, &'static str, Option<(u32, u32)>);

pub(crate) struct AcpMediaStore {
    workspace: PathBuf,
    root: PathBuf,
    config: MediaConfig,
    entries: Mutex<HashMap<String, MediaRef>>,
}

impl AcpMediaStore {
    pub(crate) fn open(
        workspace: PathBuf,
        root: PathBuf,
        config: MediaConfig,
    ) -> Result<Self, MediaError> {
        let storage = |error: std::io::Error| MediaError::StorageFailed(error.to_string());
        std::fs::create_dir_all(root.join("blobs")).map_err(storage)?;
        let entries = std::fs::read(root.join("index.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<HashMap<String, MediaRef>>(&bytes).ok())
            .unwrap_or_default();
        Ok(Self {
            workspace,
            root,
            config,
            entries: Mutex::new(entries),
        })
    }

    /// Path of the immutable blob for an admitted media ref.
    pub(crate) fn blob_path(&self, media: &MediaRef) -> PathBuf {
        self.blob_path_for_sha(&media.sha256)
    }

    fn blob_path_for_sha(&self, sha256: &str) -> PathBuf {
        self.root.join("blobs").join(&sha256[..2]).join(sha256)
    }

    fn save_index(&self, entries: &HashMap<String, MediaRef>) -> Result<(), MediaError> {
        let storage = |error: std::io::Error| MediaError::StorageFailed(error.to_string());
        let bytes = serde_json::to_vec(entries)
            .map_err(|error| MediaError::StorageFailed(error.to_string()))?;
        let temporary = self
            .root
            .join(format!("index.{}.tmp", uuid::Uuid::new_v4().simple()));
        std::fs::write(&temporary, bytes).map_err(storage)?;
        let index = self.root.join("index.json");
        // Windows rename does not replace an existing destination atomically.
        if cfg!(windows) && index.exists() {
            let _ = std::fs::remove_file(&index);
        }
        std::fs::rename(&temporary, &index).map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            storage(error)
        })
    }

    fn store_blob(&self, sha256: &str, bytes: &[u8]) -> Result<(), MediaError> {
        let storage = |error: std::io::Error| MediaError::StorageFailed(error.to_string());
        let target = self.blob_path_for_sha(sha256);
        if target.is_file() {
            return Ok(());
        }
        let parent = target
            .parent()
            .ok_or_else(|| MediaError::StorageFailed("media blob path has no parent".into()))?;
        std::fs::create_dir_all(parent).map_err(storage)?;
        let temporary = parent.join(format!(".{sha256}.{}.tmp", uuid::Uuid::new_v4().simple()));
        {
            use std::io::Write;
            let mut file = File::create(&temporary).map_err(storage)?;
            file.write_all(bytes).map_err(storage)?;
            file.sync_all().map_err(storage)?;
        }
        match std::fs::rename(&temporary, &target) {
            Ok(()) => Ok(()),
            Err(_) if target.is_file() => {
                let _ = std::fs::remove_file(&temporary);
                Ok(())
            }
            Err(error) => {
                let _ = std::fs::remove_file(&temporary);
                Err(storage(error))
            }
        }
    }

    fn admit_payload(
        &self,
        name: Option<&str>,
        declared_mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<MediaRef, MediaError> {
        if bytes.is_empty() {
            return Err(MediaError::Invalid("empty media".into()));
        }
        let name = sanitize_name(name, "media");
        let (kind, mime, dimensions) = detect(&name, declared_mime, bytes)?;
        let limit = self.config.limit_for(kind);
        if bytes.len() as u64 > limit {
            return Err(MediaError::TooLarge {
                kind: kind.as_str(),
                limit,
            });
        }
        let sha256 = hex::encode(Sha256::digest(bytes));
        {
            let entries = self
                .entries
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(existing) = entries
                .values()
                .find(|media| media.sha256 == sha256 && media.kind == kind)
            {
                return Ok(existing.clone());
            }
        }
        self.store_blob(&sha256, bytes)?;
        let media_id = format!("med_{}", uuid::Uuid::new_v4().simple());
        let media = MediaRef {
            media_id: media_id.clone(),
            kind,
            mime: mime.to_string(),
            bytes: bytes.len() as u64,
            width: dimensions.map(|(width, _)| width),
            height: dimensions.map(|(_, height)| height),
            duration_ms: None,
            name,
            sha256,
            offloaded: false,
        };
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        entries.insert(media_id.clone(), media.clone());
        if let Err(error) = self.save_index(&entries) {
            entries.remove(&media_id);
            return Err(error);
        }
        Ok(media)
    }

    fn snapshot_from_root(&self, root: &Path, path: &Path) -> Result<MediaRef, MediaError> {
        let root = root
            .canonicalize()
            .map_err(|_| MediaError::PathUnavailable)?;
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        let canonical = joined
            .canonicalize()
            .map_err(|_| MediaError::PathUnavailable)?;
        let relative = canonical
            .strip_prefix(&root)
            .map_err(|_| MediaError::Invalid("path escapes the session workspace".into()))?;
        if let Some(std::path::Component::Normal(first)) = relative.components().next()
            && INTERNAL_DIRS
                .iter()
                .any(|directory| first.to_string_lossy() == *directory)
        {
            return Err(MediaError::Invalid(
                "internal state directories are not media".into(),
            ));
        }
        let metadata = std::fs::metadata(&canonical).map_err(|_| MediaError::PathUnavailable)?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(MediaError::Invalid("not a nonempty regular file".into()));
        }
        let max_limit = self.config.max_image_bytes.max(self.config.max_file_bytes);
        if metadata.len() > max_limit {
            return Err(MediaError::TooLarge {
                kind: "file",
                limit: max_limit,
            });
        }
        let name = canonical
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string);
        let bytes = std::fs::read(&canonical).map_err(|_| MediaError::PathUnavailable)?;
        self.admit_payload(name.as_deref(), None, &bytes)
    }
}

impl MediaAdmitter for AcpMediaStore {
    fn admit_bytes(
        &self,
        name: Option<&str>,
        declared_mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<MediaRef, MediaError> {
        self.admit_payload(name, declared_mime, bytes)
    }

    fn snapshot_path(&self, path: &Path, _turn_id: Option<&str>) -> Result<MediaRef, MediaError> {
        self.snapshot_from_root(&self.workspace, path)
    }

    fn read_page(&self, media_id: &str, start: u64, count: u64) -> Result<MediaPage, MediaError> {
        let (mut file, media) = self.resolve(media_id)?;
        if !media.mime.starts_with("text/") {
            return Err(MediaError::Invalid(
                "media_read paginates text documents (txt/md/csv) only".into(),
            ));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|error| MediaError::StorageFailed(error.to_string()))?;
        if bytes.len() > MAX_PAGE_BYTES {
            return Err(MediaError::Invalid(
                "document is too large for text paging".into(),
            ));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| MediaError::Invalid("document is not valid UTF-8".into()))?;
        let chars: Vec<char> = text.chars().collect();
        let total = chars.len() as u64;
        let start = start.min(total);
        let end = start.saturating_add(count).min(total);
        let content: String = chars[start as usize..end as usize].iter().collect();
        Ok(MediaPage {
            media_id: media.media_id,
            content,
            start,
            next: (end < total).then_some(end),
            eof: end >= total,
            total_chars: total,
        })
    }

    fn admit_file(
        &self,
        path: &Path,
        name: Option<&str>,
        declared_mime: Option<&str>,
    ) -> Result<MediaRef, MediaError> {
        let metadata = std::fs::symlink_metadata(path).map_err(|_| MediaError::PathUnavailable)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(MediaError::Invalid("not a regular file".into()));
        }
        let bytes = std::fs::read(path).map_err(|_| MediaError::PathUnavailable)?;
        let fallback = path.file_name().and_then(|name| name.to_str());
        self.admit_payload(name.or(fallback), declared_mime, &bytes)
    }

    fn admit_workspace_file(
        &self,
        root: &Path,
        path: &Path,
        _turn_id: Option<&str>,
    ) -> Result<MediaRef, MediaError> {
        self.snapshot_from_root(root, path)
    }

    fn resolve(&self, media_id: &str) -> Result<(File, MediaRef), MediaError> {
        let media = {
            let entries = self
                .entries
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            entries.get(media_id).cloned().ok_or(MediaError::NotFound)?
        };
        if media.offloaded {
            return Err(MediaError::NotFound);
        }
        let file = File::open(self.blob_path(&media)).map_err(|_| MediaError::PathUnavailable)?;
        Ok((file, media))
    }

    fn resolve_image_path(&self, media_id: &str) -> Result<PathBuf, MediaError> {
        let (_file, media) = <Self as MediaAdmitter>::resolve(self, media_id)?;
        if media.kind != MediaKind::Image {
            return Err(MediaError::Invalid("media is not an image".into()));
        }
        Ok(self.blob_path(&media))
    }
}

fn sanitize_name(name: Option<&str>, fallback: &str) -> String {
    let raw = name.unwrap_or("").trim();
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '\u{7f}')
        .take(255)
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

fn image_dimensions(bytes: &[u8]) -> Result<(u32, u32), MediaError> {
    let format = image::guess_format(bytes).map_err(|_| MediaError::Invalid("bad image".into()))?;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS * 4);
    reader.limits(limits);
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| MediaError::Invalid("image dimensions exceed limits".into()))?;
    if width == 0 || height == 0 {
        return Err(MediaError::Invalid(
            "image dimensions must be nonzero".into(),
        ));
    }
    Ok((width, height))
}

fn normalize_declared_mime(value: &str) -> String {
    let value = value.split(';').next().unwrap_or("").trim();
    if value.eq_ignore_ascii_case("image/jpg") {
        "image/jpeg".to_string()
    } else {
        value.to_ascii_lowercase()
    }
}

fn detect(
    name: &str,
    declared_mime: Option<&str>,
    bytes: &[u8],
) -> Result<DetectedMedia, MediaError> {
    let header = &bytes[..bytes.len().min(HEADER_LEN)];
    if let Ok(format) = image::guess_format(header) {
        let mime = match format {
            image::ImageFormat::Png => "image/png",
            image::ImageFormat::Jpeg => "image/jpeg",
            image::ImageFormat::Gif => "image/gif",
            image::ImageFormat::WebP => "image/webp",
            _ => return Err(MediaError::UnsupportedType),
        };
        if let Some(declared) = declared_mime
            && !declared.trim().is_empty()
            && normalize_declared_mime(declared) != mime
        {
            return Err(MediaError::Invalid(
                "declared media type does not match content".into(),
            ));
        }
        let dimensions = image_dimensions(bytes)?;
        return Ok((MediaKind::Image, mime, Some(dimensions)));
    }
    if header.contains(&0) {
        return Err(MediaError::UnsupportedType);
    }
    if std::str::from_utf8(bytes).is_err() {
        return Err(MediaError::Invalid("unrecognized media format".into()));
    }
    let text = String::from_utf8_lossy(header);
    let head = text.trim_start().to_ascii_lowercase();
    if head.starts_with("<!doctype html")
        || head.starts_with("<html")
        || head.starts_with("<svg")
        || head.starts_with("<?xml")
        || head.contains("<svg")
        || head.contains("<script")
    {
        return Err(MediaError::UnsupportedType);
    }
    let lower_name = name.to_ascii_lowercase();
    let mime = if lower_name.ends_with(".md") || lower_name.ends_with(".markdown") {
        "text/markdown"
    } else if lower_name.ends_with(".csv") {
        "text/csv"
    } else {
        "text/plain"
    };
    if let Some(declared) = declared_mime
        && !declared.trim().is_empty()
        && normalize_declared_mime(declared) != mime
    {
        return Err(MediaError::Invalid(
            "declared media type does not match content".into(),
        ));
    }
    Ok((MediaKind::Document, mime, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_api::media::MediaKind;

    fn png_bytes() -> Vec<u8> {
        let image = image::RgbaImage::new(2, 2);
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn store(workspace: &Path, root: &Path) -> AcpMediaStore {
        AcpMediaStore::open(
            workspace.to_path_buf(),
            root.to_path_buf(),
            MediaConfig::default(),
        )
        .unwrap()
    }

    #[test]
    fn admits_images_and_paginates_text_documents() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let store = store(&workspace, &temp.path().join("media"));

        let image = store
            .admit_bytes(Some("shot.png"), Some("image/png"), &png_bytes())
            .unwrap();
        assert_eq!(image.kind, MediaKind::Image);
        assert_eq!(image.mime, "image/png");
        assert_eq!(image.width, Some(2));
        assert_eq!(image.height, Some(2));
        let (_, resolved) = store.resolve(&image.media_id).unwrap();
        assert_eq!(resolved.media_id, image.media_id);
        assert!(store.blob_path(&image).is_file());
        assert!(store.resolve_image_path(&image.media_id).unwrap().is_file());

        let doc = store
            .admit_bytes(Some("notes.txt"), Some("text/plain"), "你好abc".as_bytes())
            .unwrap();
        assert_eq!(doc.kind, MediaKind::Document);
        assert!(store.resolve_image_path(&doc.media_id).is_err());
        let page = store.read_page(&doc.media_id, 1, 2).unwrap();
        assert_eq!(page.content, "好a");
        assert_eq!(page.start, 1);
        assert_eq!(page.next, Some(3));
        assert_eq!(page.total_chars, 5);
        assert!(!page.eof);

        assert!(matches!(
            store.admit_bytes(Some("bad.png"), Some("image/png"), b"NOTPNG"),
            Err(MediaError::Invalid(_))
        ));
    }

    #[test]
    fn snapshots_workspace_files_but_rejects_escape_and_internal_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(workspace.join(".dsh-go/uploads")).unwrap();
        std::fs::create_dir_all(workspace.join(".git")).unwrap();
        std::fs::write(workspace.join(".dsh-go/uploads/shot.png"), png_bytes()).unwrap();
        std::fs::write(workspace.join(".git/config"), b"[core]").unwrap();
        let outside = temp.path().join("outside.png");
        std::fs::write(&outside, png_bytes()).unwrap();
        let store = store(&workspace, &temp.path().join("media"));

        let snap = store
            .snapshot_path(Path::new(".dsh-go/uploads/shot.png"), None)
            .unwrap();
        assert_eq!(snap.kind, MediaKind::Image);
        assert!(store.resolve(&snap.media_id).is_ok());

        let escaped = store.snapshot_path(&outside, None).unwrap_err();
        assert!(escaped.to_string().contains("escapes"));
        let internal = store
            .snapshot_path(Path::new(".git/config"), None)
            .unwrap_err();
        assert!(internal.to_string().contains("internal"));
    }
}
