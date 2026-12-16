//! Content-addressed media store: bytes on disk, identity and ownership in
//! SQLite.
//!
//! Invariants:
//! * A blob is immutable and named by its SHA-256, so identical uploads share
//!   one object and an older message can never observe changed bytes.
//! * `media_refs` joined against a live (non-tombstoned) session is the only
//!   authority for reading a media id.
//! * Server-local paths never leave this module.

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;
use clawseed_api::media::{MediaError, MediaKind, MediaRef};
use clawseed_config::schema::MediaConfig;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::session_sqlite::SqliteSessionBackend;

/// Header bytes inspected for magic-number detection.
const HEADER_LEN: usize = 4096;
/// Decode ceiling so a crafted image cannot exhaust memory.
const MAX_DECODE_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 16384;
/// JPEG re-encode quality for normalized uploads, matching the Android client.
const JPEG_QUALITY: u8 = 88;

/// Strip directory components and control characters from a client-supplied
/// name. The result is only ever a display label, never a path.
pub(crate) fn sanitize_name(name: Option<&str>, fallback: &str) -> String {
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

fn is_probably_text(header: &[u8]) -> bool {
    if header.is_empty() {
        return false;
    }
    // A NUL byte rules out plain text; otherwise require decodable UTF-8. The
    // header is a fixed-size window that may cut a trailing multi-byte
    // character in half, which is still a valid text file.
    if header.contains(&0) {
        return false;
    }
    match std::str::from_utf8(header) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none() && error.valid_up_to() > 0,
    }
}

fn looks_like_markup(header: &[u8]) -> bool {
    let text = String::from_utf8_lossy(header);
    let head = text.trim_start().to_ascii_lowercase();
    head.starts_with("<!doctype html")
        || head.starts_with("<html")
        || head.starts_with("<svg")
        || head.starts_with("<?xml")
        || head.contains("<svg")
        || head.contains("<script")
}

/// Identify kind and MIME from content, never from the declared type alone.
///
/// `declared` and `name` only disambiguate containers that legitimately carry
/// either audio or video (MP4/OGG/WebM).
fn detect(
    header: &[u8],
    declared: Option<&str>,
    name: &str,
) -> Result<(MediaKind, &'static str), MediaError> {
    let invalid = |reason: &str| MediaError::Invalid(reason.to_string());

    if let Ok(format) = image::guess_format(header) {
        let mime = match format {
            image::ImageFormat::Png => "image/png",
            image::ImageFormat::Jpeg => "image/jpeg",
            image::ImageFormat::Gif => "image/gif",
            image::ImageFormat::WebP => "image/webp",
            // SVG and other formats are deliberately not accepted.
            _ => return Err(MediaError::UnsupportedType),
        };
        return Ok((MediaKind::Image, mime));
    }

    let declared_kind = declared.and_then(|m| m.split('/').next()).unwrap_or("");
    let wants_audio = declared_kind == "audio" || name.ends_with(".m4a");

    if header.starts_with(b"%PDF") {
        return Ok((MediaKind::Document, "application/pdf"));
    }
    if header.starts_with(b"PK\x03\x04") {
        // Only Word packages are accepted, not arbitrary ZIP archives.
        let window = &header[..header.len().min(HEADER_LEN)];
        if window.windows(5).any(|w| w == b"word/") {
            return Ok((
                MediaKind::Document,
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ));
        }
        return Err(MediaError::UnsupportedType);
    }
    if header.starts_with(b"RIFF") && header.get(8..12) == Some(b"WAVE") {
        return Ok((MediaKind::Audio, "audio/wav"));
    }
    if header.starts_with(b"fLaC") {
        return Ok((MediaKind::Audio, "audio/flac"));
    }
    if header.starts_with(b"OggS") {
        return Ok(if wants_audio {
            (MediaKind::Audio, "audio/ogg")
        } else {
            (MediaKind::Video, "video/ogg")
        });
    }
    if header.get(4..8) == Some(b"ftyp") {
        return Ok(if wants_audio {
            (MediaKind::Audio, "audio/mp4")
        } else {
            (MediaKind::Video, "video/mp4")
        });
    }
    if header.starts_with(b"ID3")
        || (header.len() > 2 && header[0] == 0xff && header[1] & 0xe6 == 0xe2)
    {
        return Ok((MediaKind::Audio, "audio/mpeg"));
    }
    if header.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        let is_webm = header.windows(4).any(|w| w == b"webm");
        return Ok(match (is_webm, wants_audio) {
            (true, true) => (MediaKind::Audio, "audio/webm"),
            (true, false) => (MediaKind::Video, "video/webm"),
            // Matroska without a webm doctype is treated as video.
            (false, true) => (MediaKind::Audio, "audio/x-matroska"),
            (false, false) => (MediaKind::Video, "video/x-matroska"),
        });
    }
    if header.starts_with(b"\x7fELF") || header.starts_with(b"MZ") {
        return Err(MediaError::UnsupportedType);
    }
    if is_probably_text(header) {
        if looks_like_markup(header) {
            // HTML/SVG are active content and must not be served inline.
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
        return Ok((MediaKind::Document, mime));
    }
    Err(invalid("unrecognized media format"))
}

/// Cross-check a client-declared MIME against the detected one.
fn check_declared(declared: Option<&str>, detected: &str) -> Result<(), MediaError> {
    match declared {
        None | Some("") => Ok(()),
        Some(value) => {
            let value = value.split(';').next().unwrap_or("").trim();
            if value.eq_ignore_ascii_case(detected) {
                Ok(())
            } else {
                Err(MediaError::Invalid(format!(
                    "declared MIME {value} does not match content {detected}"
                )))
            }
        }
    }
}

fn image_dimensions(bytes: &[u8]) -> Result<(u32, u32), MediaError> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    reader.set_format(
        image::guess_format(bytes).map_err(|_| MediaError::Invalid("bad image".into()))?,
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_PIXELS * 4);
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

/// Downscale to `max_side` and re-encode, which also drops EXIF.
///
/// Returns `None` when the original bytes should be kept. Animated GIFs are
/// left untouched so re-encoding cannot discard frames.
fn normalize_image(bytes: &[u8], mime: &str, max_side: u32) -> Result<Option<Vec<u8>>, MediaError> {
    if mime == "image/gif" {
        return Ok(None);
    }
    let (width, height) = image_dimensions(bytes)?;
    let needs_resize = width.max(height) > max_side;
    // JPEG routinely carries EXIF; always re-encode it to strip metadata.
    if !needs_resize && mime != "image/jpeg" {
        return Ok(None);
    }
    let format = image::guess_format(bytes).map_err(|_| MediaError::Invalid("bad image".into()))?;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_PIXELS * 4);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|_| MediaError::Invalid("image decode failed".into()))?;
    let resized = if needs_resize {
        decoded.thumbnail(max_side, max_side)
    } else {
        decoded
    };
    let mut out = std::io::Cursor::new(Vec::new());
    if format == image::ImageFormat::Jpeg {
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
        encoder
            .encode_image(&resized)
            .map_err(|_| MediaError::Invalid("image re-encode failed".into()))?;
    } else {
        resized
            .write_to(&mut out, format)
            .map_err(|_| MediaError::Invalid("image re-encode failed".into()))?;
    }
    Ok(Some(out.into_inner()))
}

/// A blob's on-disk location, sharded by the first two hex characters.
fn blob_path(root: &Path, sha256: &str) -> PathBuf {
    root.join("blobs").join(&sha256[..2]).join(sha256)
}

/// Streaming upload ticket.
///
/// The handler drives [`Self::write`] per body chunk, so memory stays bounded
/// regardless of upload size. Dropping the ticket without finishing removes the
/// temporary file.
pub struct MediaUpload {
    tmp_path: PathBuf,
    file: Option<File>,
    hasher: Sha256,
    written: u64,
    /// Hard ceiling applied while streaming, before the kind is known.
    hard_limit: u64,
    session_key: String,
    user_id: String,
    name: String,
    declared_mime: Option<String>,
    root: PathBuf,
    conn: std::sync::Arc<parking_lot::Mutex<Connection>>,
    config: MediaConfig,
    owner_kind: String,
    owner_id: String,
}

impl MediaUpload {
    pub fn write(&mut self, chunk: &[u8]) -> Result<(), MediaError> {
        let Some(file) = self.file.as_mut() else {
            return Err(MediaError::StorageFailed("upload already finished".into()));
        };
        if self.written + chunk.len() as u64 > self.hard_limit {
            return Err(MediaError::TooLarge {
                kind: "media",
                limit: self.hard_limit,
            });
        }
        file.write_all(chunk)
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        self.hasher.update(chunk);
        self.written += chunk.len() as u64;
        Ok(())
    }

    /// Validate, normalize, deduplicate and atomically publish the upload.
    pub fn finish(mut self) -> Result<MediaRef, MediaError> {
        let mut file = self
            .file
            .take()
            .ok_or_else(|| MediaError::StorageFailed("upload already finished".into()))?;
        if self.written == 0 {
            return Err(MediaError::Invalid("empty upload".into()));
        }
        file.flush()
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        file.sync_all()
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        file.rewind()
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        let mut header = vec![0u8; HEADER_LEN];
        let read = file
            .read(&mut header)
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        header.truncate(read);

        let (kind, mime) = detect(&header, self.declared_mime.as_deref(), &self.name)?;
        check_declared(self.declared_mime.as_deref(), mime)?;
        let limit = self.config.limit_for(kind);
        if self.written > limit {
            return Err(MediaError::TooLarge {
                kind: kind.as_str(),
                limit,
            });
        }

        // Images are normalized in memory; every other kind is published as-is.
        let mut payload: Option<Vec<u8>> = None;
        let mut dimensions = None;
        if kind == MediaKind::Image {
            let mut bytes = Vec::new();
            file.rewind()
                .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
            file.read_to_end(&mut bytes)
                .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
            dimensions = Some(image_dimensions(&bytes)?);
            if !self.config.keep_original_image
                && let Some(normalized) = normalize_image(&bytes, mime, self.config.image_max_side)?
            {
                dimensions = Some(image_dimensions(&normalized)?);
                payload = Some(normalized);
            }
        }

        let (sha256, bytes_len) = match &payload {
            Some(bytes) => {
                let mut hasher = Sha256::new();
                hasher.update(bytes);
                (hex::encode(hasher.finalize()), bytes.len() as u64)
            }
            None => (hex::encode(self.hasher.clone().finalize()), self.written),
        };

        let target = blob_path(&self.root, &sha256);
        let now = chrono::Utc::now().timestamp();
        let mut conn = self.conn.lock();
        let tx = conn
            .transaction()
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        require_live_session(&tx, &self.session_key, &self.user_id)?;

        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM media_objects WHERE sha256 = ?1",
                [&sha256],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;

        let media_id = match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE media_objects SET last_access = ?1 WHERE id = ?2",
                    params![now, id],
                )
                .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
                id
            }
            None => {
                let id = format!("med_{}", uuid::Uuid::new_v4().simple());
                publish_blob(&self.root, &target, &self.tmp_path, payload.as_deref())?;
                let (width, height) = match dimensions {
                    Some((w, h)) => (Some(w), Some(h)),
                    None => (None, None),
                };
                tx.execute(
                    "INSERT INTO media_objects
                        (id, sha256, kind, mime, bytes, width, height, duration_ms, name, created_at, last_access)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,NULL,?8,?9,?9)",
                    params![id, sha256, kind.as_str(), mime, bytes_len as i64, width, height, self.name, now],
                )
                .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
                id
            }
        };

        tx.execute(
            "INSERT INTO media_refs (media_id, session_key, owner_kind, owner_id, name, created_at)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(media_id, session_key, owner_kind, owner_id) DO UPDATE SET name = ?5",
            params![
                media_id,
                self.session_key,
                self.owner_kind,
                self.owner_id,
                self.name,
                now
            ],
        )
        .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        tx.commit()
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;

        Ok(MediaRef {
            media_id,
            kind,
            mime: mime.to_string(),
            bytes: bytes_len,
            width: dimensions.map(|(w, _)| w),
            height: dimensions.map(|(_, h)| h),
            duration_ms: None,
            name: self.name.clone(),
            sha256,
            offloaded: false,
        })
    }
}

impl Drop for MediaUpload {
    fn drop(&mut self) {
        // An unfinished or failed upload must not leave a temporary file.
        self.file.take();
        let _ = std::fs::remove_file(&self.tmp_path);
    }
}

impl crate::session_backend::MediaUploadHandle for MediaUpload {
    fn write(&mut self, chunk: &[u8]) -> Result<(), MediaError> {
        MediaUpload::write(self, chunk)
    }

    fn finish(self: Box<Self>) -> Result<MediaRef, MediaError> {
        MediaUpload::finish(*self)
    }
}

/// Move the staged bytes into their content-addressed location.
///
/// `payload` is present when the bytes were transformed (normalized image or a
/// generated derivative) and therefore differ from the staged file. `tmp_path`
/// may equal `target` for in-memory payloads that have no staged file; it is
/// only unlinked when it is a distinct path.
fn publish_blob(
    root: &Path,
    target: &Path,
    tmp_path: &Path,
    payload: Option<&[u8]>,
) -> Result<(), MediaError> {
    let storage = |e: std::io::Error| MediaError::StorageFailed(e.to_string());
    let discard_stage = || {
        if tmp_path != target {
            let _ = std::fs::remove_file(tmp_path);
        }
    };
    if target.exists() {
        // Same content already published; the staged copy is redundant.
        discard_stage();
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(storage)?;
    }
    match payload {
        Some(bytes) => {
            let mut staged = tempfile::NamedTempFile::new_in(target.parent().unwrap_or(root))
                .map_err(storage)?;
            staged.write_all(bytes).map_err(storage)?;
            staged.as_file().sync_all().map_err(storage)?;
            staged
                .persist_noclobber(target)
                .map_err(|e| MediaError::StorageFailed(e.error.to_string()))?;
            discard_stage();
        }
        None => {
            std::fs::rename(tmp_path, target).map_err(storage)?;
        }
    }
    Ok(())
}

/// Reject tombstoned or foreign sessions before any media mutation.
fn require_live_session(
    conn: &Connection,
    session_key: &str,
    user_id: &str,
) -> Result<(), MediaError> {
    let live: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions
                WHERE session_key = ?1 AND user_id = ?2 AND deleted_at IS NULL)",
            params![session_key, user_id],
            |row| row.get(0),
        )
        .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
    if live {
        Ok(())
    } else {
        Err(MediaError::SessionGone)
    }
}

/// Prove that every media id in a presentation belongs to this live session.
///
/// Presentations are persisted and later replayed to clients, so a foreign or
/// invented id must never reach storage. Schema violations (including the
/// 16 KiB v2 ceiling) are rejected here too.
pub(crate) fn validate_presentation_media(
    conn: &Connection,
    session_key: &str,
    presentation: &clawseed_api::tool::ToolPresentation,
) -> Result<(), MediaError> {
    let storage = |e: rusqlite::Error| MediaError::StorageFailed(e.to_string());
    let deleted_at: Option<Option<String>> = conn
        .query_row(
            "SELECT deleted_at FROM sessions WHERE session_key = ?1",
            [session_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    match deleted_at {
        None => return Err(MediaError::NotFound),
        Some(Some(_)) => return Err(MediaError::SessionGone),
        Some(None) => {}
    }
    presentation
        .validate()
        .map_err(|e| MediaError::Invalid(e.to_string()))?;
    for media_id in presentation.media_ids() {
        // Both carriers are session-scoped: uploaded/tool media live in
        // media_refs, workspace snapshots in workspace_media.
        let owned: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM media_refs r
                     WHERE r.media_id = ?1 AND r.session_key = ?2
                    UNION ALL
                    SELECT 1 FROM workspace_media w
                     WHERE w.id = ?1 AND w.session_key = ?2)",
                params![media_id, session_key],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if !owned {
            return Err(MediaError::NotFound);
        }
    }
    Ok(())
}

fn row_to_ref(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaRef> {
    let kind: String = row.get("kind")?;
    let ref_name: Option<String> = row.get("ref_name")?;
    Ok(MediaRef {
        media_id: row.get("id")?,
        kind: MediaKind::parse(&kind).unwrap_or(MediaKind::Document),
        mime: row.get("mime")?,
        bytes: row.get::<_, i64>("bytes")? as u64,
        width: row.get::<_, Option<i64>>("width")?.map(|v| v as u32),
        height: row.get::<_, Option<i64>>("height")?.map(|v| v as u32),
        duration_ms: row.get::<_, Option<i64>>("duration_ms")?.map(|v| v as u64),
        name: ref_name.unwrap_or_else(|| row.get("name").unwrap_or_default()),
        sha256: row.get("sha256")?,
        offloaded: false,
    })
}

const REF_SELECT: &str = "SELECT o.id, o.kind, o.mime, o.bytes, o.width, o.height,
        o.duration_ms, o.name, o.sha256, r.name AS ref_name
    FROM media_refs r
    JOIN media_objects o ON o.id = r.media_id
    JOIN sessions s ON s.session_key = r.session_key";

impl SqliteSessionBackend {
    /// Begin a streaming upload. The caller must drive it to `finish` or drop it.
    pub fn begin_media_upload(
        &self,
        session_key: &str,
        user_id: &str,
        name: Option<&str>,
        declared_mime: Option<&str>,
    ) -> Result<MediaUpload, MediaError> {
        self.begin_upload(session_key, user_id, name, declared_mime, "upload", user_id)
    }

    /// Begin a streaming upload owned by a tool result rather than a client
    /// upload, so GC can distinguish the two reference kinds.
    fn begin_tool_upload(
        &self,
        session_key: &str,
        user_id: &str,
        owner_id: &str,
        name: Option<&str>,
        declared_mime: Option<&str>,
    ) -> Result<MediaUpload, MediaError> {
        self.begin_upload(
            session_key,
            user_id,
            name,
            declared_mime,
            "tool_result",
            owner_id,
        )
    }

    fn begin_upload(
        &self,
        session_key: &str,
        user_id: &str,
        name: Option<&str>,
        declared_mime: Option<&str>,
        owner_kind: &str,
        owner_id: &str,
    ) -> Result<MediaUpload, MediaError> {
        {
            let conn = self.conn.lock();
            require_live_session(&conn, session_key, user_id)?;
        }
        let tmp_dir = self.media_dir.join("tmp").join(session_key);
        std::fs::create_dir_all(&tmp_dir).map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        let tmp_path = tmp_dir.join(uuid::Uuid::new_v4().simple().to_string());
        // Read+write: `finish` rewinds to inspect magic bytes and, for images,
        // re-reads the payload for normalization.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        // The largest per-kind ceiling bounds the stream before detection.
        let hard_limit = self
            .media_config
            .max_file_bytes
            .max(self.media_config.max_video_bytes)
            .max(self.media_config.max_image_bytes);
        Ok(MediaUpload {
            tmp_path,
            file: Some(file),
            hasher: Sha256::new(),
            written: 0,
            hard_limit,
            session_key: session_key.to_string(),
            user_id: user_id.to_string(),
            name: sanitize_name(name, "file"),
            declared_mime: declared_mime.map(str::to_string),
            root: self.media_dir.clone(),
            conn: self.conn.clone(),
            config: self.media_config.clone(),
            owner_kind: owner_kind.to_string(),
            owner_id: owner_id.to_string(),
        })
    }

    /// Admit an in-memory payload (tool output, remote fetch).
    pub fn admit_media_bytes(
        &self,
        session_key: &str,
        user_id: &str,
        name: Option<&str>,
        declared_mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<MediaRef, MediaError> {
        let mut upload = self.begin_media_upload(session_key, user_id, name, declared_mime)?;
        upload.write(bytes)?;
        upload.finish()
    }

    /// Admit bytes produced by a tool, referencing them as `tool_result`.
    pub fn admit_tool_media_bytes(
        &self,
        session_key: &str,
        user_id: &str,
        owner_id: &str,
        name: Option<&str>,
        declared_mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<MediaRef, MediaError> {
        let mut upload =
            self.begin_tool_upload(session_key, user_id, owner_id, name, declared_mime)?;
        upload.write(bytes)?;
        upload.finish()
    }

    /// Admit a host-local file produced by a tool, e.g. a plugin output.
    ///
    /// The caller supplies an already-resolved absolute path (a per-call output
    /// directory), so there is no workspace root to resolve against. Every path
    /// component is opened with `O_NOFOLLOW`; content detection, per-kind limits
    /// and image normalization are shared with the upload pipeline.
    pub fn admit_tool_media_path(
        &self,
        session_key: &str,
        user_id: &str,
        owner_id: &str,
        path: &Path,
        name: Option<&str>,
        declared_mime: Option<&str>,
    ) -> Result<MediaRef, MediaError> {
        {
            let conn = self.conn.lock();
            require_live_session(&conn, session_key, user_id)?;
        }
        let storage = |e: std::io::Error| MediaError::StorageFailed(e.to_string());
        let mut file = open_nofollow_absolute(path)?;
        let meta = file.metadata().map_err(storage)?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(MediaError::Invalid("not a nonempty regular file".into()));
        }
        let name = sanitize_name(
            name.or_else(|| path.file_name().and_then(|n| n.to_str())),
            "file",
        );
        let mut header = vec![0u8; HEADER_LEN];
        let read = file.read(&mut header).map_err(storage)?;
        header.truncate(read);
        let (kind, mime) = detect(&header, declared_mime, &name)?;
        check_declared(declared_mime, mime)?;
        let limit = self.media_config.limit_for(kind);
        if meta.len() > limit {
            return Err(MediaError::TooLarge {
                kind: kind.as_str(),
                limit,
            });
        }
        file.rewind().map_err(storage)?;
        let mut upload =
            self.begin_tool_upload(session_key, user_id, owner_id, Some(&name), Some(mime))?;
        let mut buf = vec![0u8; 128 * 1024];
        let mut total = 0u64;
        loop {
            let read = file.read(&mut buf).map_err(storage)?;
            if read == 0 {
                break;
            }
            upload.write(&buf[..read])?;
            total += read as u64;
        }
        if total != meta.len() {
            return Err(MediaError::Invalid("file changed during admission".into()));
        }
        upload.finish()
    }

    /// Resolve a media id for reading, enforcing session ownership.
    pub fn open_media(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
    ) -> Result<(File, MediaRef), MediaError> {
        let conn = self.conn.lock();
        let found = conn
            .query_row(
                &format!(
                    "{REF_SELECT}
                     WHERE r.media_id = ?1 AND r.session_key = ?2
                       AND s.user_id = ?3 AND s.deleted_at IS NULL
                     LIMIT 1"
                ),
                params![media_id, session_key, user_id],
                row_to_ref,
            )
            .optional()
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        let Some(media) = found else {
            // A tombstoned session is reported distinctly from a foreign id.
            let tombstoned: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions
                        WHERE session_key = ?1 AND deleted_at IS NOT NULL)",
                    [session_key],
                    |row| row.get(0),
                )
                .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
            return Err(if tombstoned {
                MediaError::SessionGone
            } else {
                MediaError::NotFound
            });
        };
        let path = blob_path(&self.media_dir, &media.sha256);
        let file = File::open(&path).map_err(|_| MediaError::PathUnavailable)?;
        conn.execute(
            "UPDATE media_objects SET last_access = ?1 WHERE id = ?2",
            params![chrono::Utc::now().timestamp(), media.media_id],
        )
        .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        Ok((file, media))
    }

    /// Metadata-only lookup of a session-owned media id (`med_*` or `wm_*`).
    ///
    /// Unlike [`Self::open_media`] this neither opens the blob nor touches
    /// `last_access`: it serves message composition, where only the
    /// description is needed.
    pub fn describe_media(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
    ) -> Result<MediaRef, MediaError> {
        let conn = self.conn.lock();
        session_media_ref(&conn, session_key, user_id, media_id)
    }

    /// Resolve image media ids into provider attachments with local blob paths.
    ///
    /// Only the image kind is accepted: attachments feed the vision model.
    /// Copy-mode snapshots resolve to their blob; offloaded (path-mode) refs
    /// and non-image kinds are rejected.
    pub fn resolve_media_images(
        &self,
        session_key: &str,
        user_id: &str,
        ids: &[String],
    ) -> Result<Vec<clawseed_api::provider::ImageAttachment>> {
        let conn = self.conn.lock();
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let media = session_media_ref(&conn, session_key, user_id, id)
                .map_err(|e| anyhow::anyhow!("{}: {e}", e.code()))?;
            anyhow::ensure!(
                media.kind == MediaKind::Image,
                "Only image media can be attached to a message"
            );
            anyhow::ensure!(!media.offloaded, "Offloaded media has no retained bytes");
            let path = blob_path(&self.media_dir, &media.sha256);
            anyhow::ensure!(path.is_file(), "Media blob is unavailable");
            out.push(clawseed_api::provider::ImageAttachment {
                id: media.media_id.clone(),
                mime_type: media.mime.clone(),
                size_bytes: media.bytes,
                width: media.width.unwrap_or(0),
                height: media.height.unwrap_or(0),
                resolved_path: Some(path),
            });
        }
        Ok(out)
    }

    /// Album listing for a session, newest first.
    pub fn list_media(
        &self,
        session_key: &str,
        user_id: &str,
    ) -> Result<Vec<MediaRef>, MediaError> {
        let conn = self.conn.lock();
        require_live_session(&conn, session_key, user_id)?;
        let mut stmt = conn
            .prepare(&format!(
                "{REF_SELECT}
                 WHERE r.session_key = ?1 AND s.user_id = ?2 AND s.deleted_at IS NULL
                 GROUP BY o.id ORDER BY MAX(r.created_at) DESC"
            ))
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        let rows = stmt
            .query_map(params![session_key, user_id], row_to_ref)
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| MediaError::StorageFailed(e.to_string()))?);
        }
        Ok(out)
    }

    /// Drop this session's reference. Bytes are reclaimed later by GC so other
    /// sessions sharing the same content keep working.
    pub fn delete_media_ref(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
    ) -> Result<bool, MediaError> {
        let conn = self.conn.lock();
        let changed = conn
            .execute(
                "DELETE FROM media_refs WHERE media_id = ?1 AND session_key = ?2
                   AND ?3 = (SELECT user_id FROM sessions
                             WHERE session_key = ?2 AND deleted_at IS NULL)",
                params![media_id, session_key, user_id],
            )
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        Ok(changed > 0)
    }

    /// Reclaim unreferenced blobs: grace period first, then LRU over budget.
    ///
    /// An object is collectable only when no session reference and no workspace
    /// snapshot points at it, so content shared by several sessions survives
    /// until the last reference is gone. Referenced objects are never evicted,
    /// even when the store is over budget (plan §10).
    pub fn collect_media(&self, conn: &Connection) -> Result<usize, MediaError> {
        let storage = |e: rusqlite::Error| MediaError::StorageFailed(e.to_string());
        let now = chrono::Utc::now().timestamp();
        let grace = self.media_config.gc_grace_secs as i64;
        let budget = self.media_config.max_total_bytes as i64;
        let unreferenced = "NOT EXISTS (SELECT 1 FROM media_refs r WHERE r.media_id = o.id)
             AND NOT EXISTS (SELECT 1 FROM workspace_media w WHERE w.media_id = o.id)";

        let total: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(bytes), 0) FROM media_objects",
                [],
                |row| row.get(0),
            )
            .map_err(storage)?;
        // Oldest first: the same ordering serves both the grace sweep and LRU.
        let candidates: Vec<(String, String, i64, i64)> = conn
            .prepare(&format!(
                "SELECT o.id, o.sha256, o.bytes, o.last_access FROM media_objects o
                 WHERE {unreferenced} ORDER BY o.last_access ASC, o.id ASC"
            ))
            .map_err(storage)?
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;

        let mut remaining = total;
        let mut victims = Vec::new();
        for (id, sha256, bytes, last_access) in candidates {
            let aged = last_access < now - grace;
            if aged || remaining > budget {
                victims.push((id, sha256));
                remaining -= bytes;
            }
        }

        for (id, sha256) in &victims {
            // Derivatives (thumbnails) are separate blobs; collect their hashes
            // before the cascade removes the rows.
            let mut hashes = vec![sha256.clone()];
            let mut stmt = conn
                .prepare("SELECT sha256 FROM media_derivatives WHERE media_id = ?1")
                .map_err(storage)?;
            let rows = stmt
                .query_map([id], |row| row.get::<_, String>(0))
                .map_err(storage)?;
            for row in rows {
                hashes.push(row.map_err(storage)?);
            }
            drop(stmt);
            for hash in hashes {
                let path = blob_path(&self.media_dir, &hash);
                match std::fs::remove_file(&path) {
                    Ok(()) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(MediaError::StorageFailed(e.to_string())),
                }
            }
            conn.execute("DELETE FROM media_objects WHERE id = ?1", [id])
                .map_err(storage)?;
        }
        Ok(victims.len())
    }

    /// Open a cached thumbnail, generating it on first request.
    ///
    /// Only images have thumbnails; other kinds report `NotFound` so clients
    /// fall back to a generic icon.
    pub fn open_media_thumbnail(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
    ) -> Result<(File, String), MediaError> {
        let storage = |e: std::io::Error| MediaError::StorageFailed(e.to_string());
        let (_, media) = self.open_media(session_key, user_id, media_id)?;
        if media.kind != MediaKind::Image {
            return Err(MediaError::NotFound);
        }

        // Serve an existing derivative without touching the original bytes.
        let cached: Option<String> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT sha256 FROM media_derivatives WHERE media_id = ?1 AND variant = 'thumb'",
                [&media.media_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?
        };
        if let Some(sha) = cached {
            let path = blob_path(&self.media_dir, &sha);
            if let Ok(file) = File::open(&path) {
                return Ok((file, "image/png".to_string()));
            }
        }

        let source = blob_path(&self.media_dir, &media.sha256);
        let bytes = std::fs::read(&source).map_err(|_| MediaError::PathUnavailable)?;
        let format =
            image::guess_format(&bytes).map_err(|_| MediaError::Invalid("bad image".into()))?;
        let mut reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
        limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
        limits.max_alloc = Some(MAX_DECODE_PIXELS * 4);
        reader.limits(limits);
        let decoded = reader
            .decode()
            .map_err(|_| MediaError::Invalid("image decode failed".into()))?;
        let side = self.media_config.thumbnail_max_side.max(1);
        let thumb = decoded.thumbnail(side, side);
        let (width, height) = (thumb.width(), thumb.height());
        let mut out = std::io::Cursor::new(Vec::new());
        thumb
            .write_to(&mut out, image::ImageFormat::Png)
            .map_err(|_| MediaError::Invalid("thumbnail encode failed".into()))?;
        let payload = out.into_inner();
        let mut hasher = Sha256::new();
        hasher.update(&payload);
        let sha = hex::encode(hasher.finalize());
        let target = blob_path(&self.media_dir, &sha);
        publish_blob(&self.media_dir, &target, &target, Some(&payload))?;

        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO media_derivatives
                    (media_id, variant, sha256, mime, bytes, width, height)
                 VALUES (?1,'thumb',?2,'image/png',?3,?4,?5)
                 ON CONFLICT(media_id, variant) DO UPDATE SET
                    sha256 = ?2, mime = 'image/png', bytes = ?3, width = ?4, height = ?5",
                params![media.media_id, sha, payload.len() as i64, width, height],
            )
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        }
        let file = File::open(&target).map_err(storage)?;
        Ok((file, "image/png".to_string()))
    }

    /// Snapshot a workspace file into session media.
    ///
    /// The path is resolved against the session cwd, canonicalized and kept
    /// inside it; internal state directories are rejected. Files up to
    /// `snapshot_max_bytes` are copied into the content-addressed store, larger
    /// ones stay in path mode (`media_id = NULL`) and are re-validated on read.
    /// An identical earlier snapshot of the same path is reused; changed
    /// content produces a new `wm_id` so older messages keep their old bytes.
    pub fn snapshot_workspace_file(
        &self,
        session_key: &str,
        user_id: &str,
        workspace: &Path,
        path: &Path,
        turn_id: Option<&str>,
    ) -> Result<MediaRef, MediaError> {
        {
            let conn = self.conn.lock();
            require_live_session(&conn, session_key, user_id)?;
        }
        let storage = |e: std::io::Error| MediaError::StorageFailed(e.to_string());
        let root = workspace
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
        let rel = canonical
            .strip_prefix(&root)
            .map_err(|_| MediaError::Invalid("path escapes the session workspace".into()))?;
        if let Some(std::path::Component::Normal(first)) = rel.components().next()
            && INTERNAL_DIRS.iter().any(|d| first == *d)
        {
            return Err(MediaError::Invalid(
                "internal state directories are not media".into(),
            ));
        }

        let mut file = open_nofollow_relative(&root, rel)?;
        let meta = file.metadata().map_err(storage)?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(MediaError::Invalid("not a nonempty regular file".into()));
        }
        let name = sanitize_name(canonical.file_name().and_then(|n| n.to_str()), "file");
        let mut header = vec![0u8; HEADER_LEN];
        let read = file.read(&mut header).map_err(storage)?;
        header.truncate(read);
        let (kind, mime) = detect(&header, None, &name)?;
        let limit = self.media_config.limit_for(kind);
        if meta.len() > limit {
            return Err(MediaError::TooLarge {
                kind: kind.as_str(),
                limit,
            });
        }
        file.rewind().map_err(storage)?;

        // Stream once: hash the source bytes and, in copy mode, stage them for
        // the regular upload pipeline (validation, normalization, dedup).
        let copy_mode = meta.len() <= self.media_config.snapshot_max_bytes;
        let mut upload = if copy_mode {
            Some(self.begin_tool_upload(
                session_key,
                user_id,
                turn_id.unwrap_or(""),
                Some(&name),
                Some(mime),
            )?)
        } else {
            None
        };
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 128 * 1024];
        let mut total = 0u64;
        loop {
            let read = file.read(&mut buf).map_err(storage)?;
            if read == 0 {
                break;
            }
            hasher.update(&buf[..read]);
            if let Some(ticket) = upload.as_mut() {
                ticket.write(&buf[..read])?;
            }
            total += read as u64;
        }
        if total != meta.len() {
            return Err(MediaError::Invalid("file changed during snapshot".into()));
        }
        let source_sha = hex::encode(hasher.finalize());
        let canonical_str = canonical.to_string_lossy().to_string();

        // Reuse an identical earlier snapshot of the same path.
        let existing: Option<String> = self
            .conn
            .lock()
            .query_row(
                "SELECT id FROM workspace_media
                 WHERE session_key = ?1 AND path = ?2 AND sha256 = ?3",
                params![session_key, canonical_str, source_sha],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        if let Some(wm_id) = existing {
            let reused = {
                let conn = self.conn.lock();
                wm_ref_from_row(&conn, &wm_id)?
            };
            if let Some(media) = reused {
                // Discard the staged bytes; the earlier snapshot is authoritative.
                drop(upload);
                return Ok(media);
            }
        }

        let wm_id = format!("wm_{}", uuid::Uuid::new_v4().simple());
        let now = chrono::Utc::now().timestamp();
        let (media_id, served_sha, dimensions, stored_bytes) = if copy_mode {
            let media = upload
                .expect("copy mode always stages an upload")
                .finish()?;
            (
                Some(media.media_id.clone()),
                media.sha256.clone(),
                (media.width, media.height),
                media.bytes,
            )
        } else {
            (None, source_sha.clone(), (None, None), total)
        };
        {
            let conn = self.conn.lock();
            require_live_session(&conn, session_key, user_id)?;
            conn.execute(
                "INSERT INTO workspace_media
                    (id, session_key, path, sha256, bytes, mime, kind, turn_id, media_id, created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    wm_id, session_key, canonical_str, source_sha, total as i64,
                    mime, kind.as_str(), turn_id, media_id, now
                ],
            )
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        }
        Ok(MediaRef {
            media_id: wm_id,
            kind,
            mime: mime.to_string(),
            bytes: stored_bytes,
            width: dimensions.0,
            height: dimensions.1,
            duration_ms: None,
            name,
            sha256: served_sha,
            offloaded: !copy_mode,
        })
    }

    /// Open a workspace snapshot for reading, enforcing session ownership.
    ///
    /// Copy mode serves the immutable blob. Path mode re-validates the live
    /// file (no symlink components, unchanged size and hash) and reports
    /// `PathUnavailable` when the source was removed or rewritten.
    pub fn open_workspace_media(
        &self,
        session_key: &str,
        user_id: &str,
        wm_id: &str,
    ) -> Result<(File, MediaRef), MediaError> {
        let conn = self.conn.lock();
        let found = wm_ref_from_row(&conn, wm_id)?;
        let Some(media) = found else {
            let tombstoned: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions
                        WHERE session_key = ?1 AND deleted_at IS NOT NULL)",
                    [session_key],
                    |row| row.get(0),
                )
                .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
            return Err(if tombstoned {
                MediaError::SessionGone
            } else {
                MediaError::NotFound
            });
        };
        // Authorization: the snapshot must belong to this live session/user.
        let owned: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_media w
                    JOIN sessions s ON s.session_key = w.session_key
                    WHERE w.id = ?1 AND w.session_key = ?2
                      AND s.user_id = ?3 AND s.deleted_at IS NULL)",
                params![wm_id, session_key, user_id],
                |row| row.get(0),
            )
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        if !owned {
            // A tombstoned session is reported distinctly from a foreign id,
            // matching `open_media`.
            let tombstoned: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions
                        WHERE session_key = ?1 AND deleted_at IS NOT NULL)",
                    [session_key],
                    |row| row.get(0),
                )
                .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
            return Err(if tombstoned {
                MediaError::SessionGone
            } else {
                MediaError::NotFound
            });
        }
        let row = conn
            .query_row(
                "SELECT path, sha256, bytes, media_id FROM workspace_media WHERE id = ?1",
                [wm_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)? as u64,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        let (path, source_sha, source_bytes, object_id) = row;
        if let Some(object_id) = object_id {
            let sha: String = conn
                .query_row(
                    "SELECT sha256 FROM media_objects WHERE id = ?1",
                    [&object_id],
                    |row| row.get(0),
                )
                .map_err(|_| MediaError::PathUnavailable)?;
            let file = File::open(blob_path(&self.media_dir, &sha))
                .map_err(|_| MediaError::PathUnavailable)?;
            conn.execute(
                "UPDATE media_objects SET last_access = ?1 WHERE id = ?2",
                params![chrono::Utc::now().timestamp(), object_id],
            )
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
            Ok((file, media))
        } else {
            let file = open_nofollow_absolute(Path::new(&path))?;
            let meta = file.metadata().map_err(|_| MediaError::PathUnavailable)?;
            if !meta.is_file() || meta.len() != source_bytes {
                return Err(MediaError::PathUnavailable);
            }
            let mut file = file;
            let mut hasher = Sha256::new();
            let mut buf = vec![0u8; 128 * 1024];
            loop {
                let read = file
                    .read(&mut buf)
                    .map_err(|_| MediaError::PathUnavailable)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buf[..read]);
            }
            if hex::encode(hasher.finalize()) != source_sha {
                return Err(MediaError::PathUnavailable);
            }
            file.rewind().map_err(|_| MediaError::PathUnavailable)?;
            Ok((file, media))
        }
    }

    /// Read one text page of a document by media id (`med_*` or `wm_*`).
    ///
    /// Offsets count Unicode code points and ranges are end-exclusive. Binary
    /// documents are not paginated in this phase; the model is told to use a
    /// dedicated extractor instead.
    pub fn read_media_page(
        &self,
        session_key: &str,
        user_id: &str,
        media_id: &str,
        start: u64,
        count: u64,
    ) -> Result<clawseed_api::media::MediaPage, MediaError> {
        let (mut file, media) = if media_id.starts_with("wm_") {
            self.open_workspace_media(session_key, user_id, media_id)?
        } else {
            self.open_media(session_key, user_id, media_id)?
        };
        if !media.mime.starts_with("text/") {
            return Err(MediaError::Invalid(
                "media_read paginates text documents (txt/md/csv) only".into(),
            ));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
        if bytes.len() > 64 * 1024 * 1024 {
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
        Ok(clawseed_api::media::MediaPage {
            media_id: media.media_id,
            content,
            start,
            next: (end < total).then_some(end),
            eof: end >= total,
            total_chars: total,
        })
    }
}

/// Top-level directories holding internal state, never user media.
const INTERNAL_DIRS: &[&str] = &["gateway", "memory", ".clawseed-input", ".git"];

/// Walk a relative path from a trusted root with `O_NOFOLLOW` on every
/// component, so a symlink swapped in after validation cannot redirect reads.
fn open_nofollow_relative(root: &Path, rel: &Path) -> Result<File, MediaError> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, openat};
        let mut names: Vec<&std::ffi::OsStr> = Vec::new();
        for part in rel.components() {
            let std::path::Component::Normal(name) = part else {
                return Err(MediaError::PathUnavailable);
            };
            names.push(name);
        }
        let mut dir = File::open(root).map_err(|_| MediaError::PathUnavailable)?;
        let Some((last, intermediates)) = names.split_last() else {
            return Ok(dir);
        };
        for name in intermediates {
            dir = openat(
                &dir,
                *name,
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| MediaError::PathUnavailable)?
            .into();
        }
        let file = openat(
            &dir,
            *last,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| MediaError::PathUnavailable)?;
        Ok(file.into())
    }
    #[cfg(not(unix))]
    {
        let target = root.join(rel);
        let canonical = target
            .canonicalize()
            .map_err(|_| MediaError::PathUnavailable)?;
        if !canonical.starts_with(root) {
            return Err(MediaError::PathUnavailable);
        }
        File::open(canonical).map_err(|_| MediaError::PathUnavailable)
    }
}

/// Walk an absolute (canonical) path from the filesystem root with
/// `O_NOFOLLOW` on every component.
fn open_nofollow_absolute(path: &Path) -> Result<File, MediaError> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open, openat};
        let mut names: Vec<&std::ffi::OsStr> = Vec::new();
        for part in path.components() {
            match part {
                std::path::Component::Normal(name) => names.push(name),
                std::path::Component::RootDir => {}
                _ => return Err(MediaError::PathUnavailable),
            }
        }
        // Every ancestor, including `/`, is opened `O_PATH`: traversal only
        // needs the search/execute bit. An `O_RDONLY` open would demand read
        // permission and fail on Android, where SELinux denies untrusted_app
        // `read` on the root directory (`rootfs`) and `/data` is
        // `drwxrwx--x system system` with no read bit for the app uid. Only the
        // final component is opened for reading.
        let mut dir: File = open("/", OFlags::PATH | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| MediaError::PathUnavailable)?
            .into();
        let Some((last, intermediates)) = names.split_last() else {
            return Ok(dir);
        };
        for name in intermediates {
            dir = openat(
                &dir,
                *name,
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| MediaError::PathUnavailable)?
            .into();
        }
        let file = openat(
            &dir,
            *last,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| MediaError::PathUnavailable)?;
        Ok(file.into())
    }
    #[cfg(not(unix))]
    {
        File::open(path).map_err(|_| MediaError::PathUnavailable)
    }
}

/// Build the client-facing reference for a workspace snapshot row.
///
/// Copy mode reports the stored blob's hash and size (what the endpoint actually
/// serves); path mode reports the source hash and marks the ref `offloaded`.
fn wm_ref_from_row(conn: &Connection, wm_id: &str) -> Result<Option<MediaRef>, MediaError> {
    let row = conn
        .query_row(
            "SELECT w.path, w.sha256, w.bytes, w.mime, w.kind, w.media_id,
                    o.sha256, o.bytes, o.width, o.height, o.duration_ms
             FROM workspace_media w
             LEFT JOIN media_objects o ON o.id = w.media_id
             WHERE w.id = ?1",
            [wm_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? as u64,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                    row.get::<_, Option<i64>>(9)?,
                    row.get::<_, Option<i64>>(10)?,
                ))
            },
        )
        .optional()
        .map_err(|e| MediaError::StorageFailed(e.to_string()))?;
    let Some((path, sha, bytes, mime, kind, object_id, blob_sha, blob_bytes, w, h, d)) = row else {
        return Ok(None);
    };
    let name = sanitize_name(
        Path::new(&path).file_name().and_then(|n| n.to_str()),
        "file",
    );
    let copy_mode = object_id.is_some();
    Ok(Some(MediaRef {
        media_id: wm_id.to_string(),
        kind: MediaKind::parse(&kind).unwrap_or(MediaKind::Document),
        mime,
        bytes: if copy_mode {
            blob_bytes.unwrap_or(bytes as i64) as u64
        } else {
            bytes
        },
        width: w.map(|v| v as u32),
        height: h.map(|v| v as u32),
        duration_ms: d.map(|v| v as u64),
        name,
        sha256: if copy_mode {
            blob_sha.unwrap_or(sha)
        } else {
            sha
        },
        offloaded: !copy_mode,
    }))
}

/// Resolve a session-owned media id to its metadata without opening bytes.
///
/// Shared by message composition and image resolution: `med_*` ids require a
/// live reference row, `wm_*` ids require a live snapshot row. A tombstoned
/// session is reported distinctly from a foreign id.
fn session_media_ref(
    conn: &Connection,
    session_key: &str,
    user_id: &str,
    media_id: &str,
) -> Result<MediaRef, MediaError> {
    let storage = |e: rusqlite::Error| MediaError::StorageFailed(e.to_string());
    let found = if media_id.starts_with("wm_") {
        let owned: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_media w
                    JOIN sessions s ON s.session_key = w.session_key
                    WHERE w.id = ?1 AND w.session_key = ?2
                      AND s.user_id = ?3 AND s.deleted_at IS NULL)",
                params![media_id, session_key, user_id],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if owned {
            wm_ref_from_row(conn, media_id)?
        } else {
            None
        }
    } else {
        conn.query_row(
            &format!(
                "{REF_SELECT}
                 WHERE r.media_id = ?1 AND r.session_key = ?2
                   AND s.user_id = ?3 AND s.deleted_at IS NULL
                 LIMIT 1"
            ),
            params![media_id, session_key, user_id],
            row_to_ref,
        )
        .optional()
        .map_err(storage)?
    };
    match found {
        Some(media) => Ok(media),
        None => {
            let tombstoned: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions
                        WHERE session_key = ?1 AND deleted_at IS NOT NULL)",
                    [session_key],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            Err(if tombstoned {
                MediaError::SessionGone
            } else {
                MediaError::NotFound
            })
        }
    }
}

/// Session-bound [`clawseed_api::media::MediaAdmitter`] injected into agents.
///
/// Identity and cwd are fixed when the gateway binds a session, so tools never
/// handle session keys or server-local roots themselves.
pub struct SessionMediaAdmitter {
    backend: std::sync::Arc<dyn crate::session_backend::SessionBackend>,
    session_key: String,
    user_id: String,
    workspace: PathBuf,
}

impl SessionMediaAdmitter {
    pub fn new(
        backend: std::sync::Arc<dyn crate::session_backend::SessionBackend>,
        session_key: String,
        user_id: String,
        workspace: PathBuf,
    ) -> Self {
        Self {
            backend,
            session_key,
            user_id,
            workspace,
        }
    }
}

impl clawseed_api::media::MediaAdmitter for SessionMediaAdmitter {
    fn admit_bytes(
        &self,
        name: Option<&str>,
        declared_mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<MediaRef, MediaError> {
        self.backend.admit_tool_media_bytes(
            &self.session_key,
            &self.user_id,
            "",
            name,
            declared_mime,
            bytes,
        )
    }

    fn snapshot_path(&self, path: &Path, turn_id: Option<&str>) -> Result<MediaRef, MediaError> {
        self.backend.snapshot_workspace_file(
            &self.session_key,
            &self.user_id,
            &self.workspace,
            path,
            turn_id,
        )
    }

    fn read_page(
        &self,
        media_id: &str,
        start: u64,
        count: u64,
    ) -> Result<clawseed_api::media::MediaPage, MediaError> {
        self.backend
            .read_media_page(&self.session_key, &self.user_id, media_id, start, count)
    }

    fn admit_file(
        &self,
        path: &Path,
        name: Option<&str>,
        declared_mime: Option<&str>,
    ) -> Result<MediaRef, MediaError> {
        self.backend.admit_tool_media_path(
            &self.session_key,
            &self.user_id,
            "",
            path,
            name,
            declared_mime,
        )
    }

    fn admit_workspace_file(
        &self,
        root: &Path,
        path: &Path,
        turn_id: Option<&str>,
    ) -> Result<MediaRef, MediaError> {
        self.backend
            .snapshot_workspace_file(&self.session_key, &self.user_id, root, path, turn_id)
    }

    fn resolve(&self, media_id: &str) -> Result<(File, MediaRef), MediaError> {
        if media_id.starts_with("wm_") {
            self.backend
                .open_workspace_media(&self.session_key, &self.user_id, media_id)
        } else {
            self.backend
                .open_media(&self.session_key, &self.user_id, media_id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An execute-only ancestor must still be traversable: this is the Android
    /// shape of `/data`, which the app uid may enter but not read. Discriminates
    /// when the test process is not root (root bypasses DAC).
    #[test]
    #[cfg(unix)]
    fn nofollow_absolute_traverses_execute_only_ancestors() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let target = locked.join("edges.png");
        std::fs::write(&target, b"payload").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o111)).unwrap();
        let opened = open_nofollow_absolute(&target);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut file = opened.expect("execute-only ancestors must be traversable");
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"payload");
    }

    /// `O_PATH` traversal must not weaken the symlink refusal.
    #[test]
    #[cfg(unix)]
    fn nofollow_absolute_rejects_symlinked_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("edges.png"), b"payload").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let err = open_nofollow_absolute(&link.join("edges.png")).unwrap_err();
        assert!(matches!(err, MediaError::PathUnavailable));
    }
    use crate::session_backend::SessionBackend;
    use clawseed_api::media::MediaAdmitter;

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::new(width, height);
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn backend() -> (tempfile::TempDir, SqliteSessionBackend) {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
        backend.bind_session_user("gw_a", "alice").unwrap();
        backend.bind_session_user("gw_b", "bob").unwrap();
        (tmp, backend)
    }

    #[test]
    fn names_are_stripped_of_paths_and_control_characters() {
        assert_eq!(sanitize_name(Some("../../etc/passwd"), "f"), "passwd");
        assert_eq!(sanitize_name(Some("a\\b\\c.png"), "f"), "c.png");
        assert_eq!(sanitize_name(Some("  "), "fallback"), "fallback");
        assert_eq!(sanitize_name(None, "fallback"), "fallback");
        assert_eq!(sanitize_name(Some("bad\u{0}name.png"), "f"), "badname.png");
        assert_eq!(sanitize_name(Some("..."), "f"), "f");
    }

    #[test]
    fn detection_uses_content_not_declared_type() {
        let png = png_bytes(2, 2);
        let (kind, mime) = detect(&png, Some("image/png"), "x.png").unwrap();
        assert_eq!((kind, mime), (MediaKind::Image, "image/png"));
        // A PNG declared as PDF is still an image, and the mismatch is rejected.
        let (kind, _) = detect(&png, None, "x.pdf").unwrap();
        assert_eq!(kind, MediaKind::Image);
        assert!(check_declared(Some("application/pdf"), "image/png").is_err());
        assert!(check_declared(Some("image/png"), "image/png").is_ok());
        assert!(check_declared(None, "image/png").is_ok());
        assert!(check_declared(Some("image/png; charset=binary"), "image/png").is_ok());
    }

    #[test]
    fn active_and_executable_content_is_rejected() {
        for payload in [
            &b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"[..],
            b"<!DOCTYPE html><html><body>x</body></html>",
            b"<html><script>alert(1)</script></html>",
            b"\x7fELF\x02\x01\x01",
            b"MZ\x90\x00",
        ] {
            assert!(
                matches!(detect(payload, None, "x"), Err(MediaError::UnsupportedType)),
                "should reject {payload:?}"
            );
        }
    }

    #[test]
    fn documents_and_av_are_classified() {
        assert_eq!(
            detect(b"%PDF-1.7\n", None, "a.pdf").unwrap(),
            (MediaKind::Document, "application/pdf")
        );
        assert_eq!(
            detect(b"hello world\n", None, "a.txt").unwrap(),
            (MediaKind::Document, "text/plain")
        );
        assert_eq!(
            detect(b"a,b\n1,2\n", None, "a.csv").unwrap(),
            (MediaKind::Document, "text/csv")
        );
        assert_eq!(
            detect(b"# title\n", None, "a.md").unwrap(),
            (MediaKind::Document, "text/markdown")
        );
        assert_eq!(
            detect(b"# title\n", None, "a.MD").unwrap(),
            (MediaKind::Document, "text/markdown")
        );
        assert_eq!(
            detect(b"# title\n", None, "a.markdown").unwrap(),
            (MediaKind::Document, "text/markdown")
        );
        for (name, payload) in [
            ("a.json", &b"{\"ok\":true}\n"[..]),
            ("a.yaml", &b"key: value\n"[..]),
            ("a.py", &b"print('hi')\n"[..]),
            ("a.tsv", &b"a\tb\n1\t2\n"[..]),
        ] {
            assert_eq!(
                detect(payload, None, name).unwrap(),
                (MediaKind::Document, "text/plain"),
                "{name}"
            );
        }
        // A header window cutting a multi-byte UTF-8 character in half is still text.
        let mut long = b"# ".to_vec();
        long.extend("中".repeat(1400).as_bytes());
        assert_eq!(
            detect(&long[..HEADER_LEN], None, "notes.md").unwrap(),
            (MediaKind::Document, "text/markdown")
        );
        assert_eq!(
            detect(b"RIFF0000WAVEfmt ", None, "a.wav").unwrap(),
            (MediaKind::Audio, "audio/wav")
        );
        assert_eq!(
            detect(b"0000ftypisom", None, "a.mp4").unwrap(),
            (MediaKind::Video, "video/mp4")
        );
        assert_eq!(
            detect(b"0000ftypM4A ", None, "a.m4a").unwrap(),
            (MediaKind::Audio, "audio/mp4")
        );
        // A bare ZIP is not a Word package.
        assert!(matches!(
            detect(b"PK\x03\x04rest", None, "a.zip"),
            Err(MediaError::UnsupportedType)
        ));
    }

    #[test]
    fn upload_publishes_a_content_addressed_blob_and_deduplicates() {
        let (_tmp, backend) = backend();
        let png = png_bytes(4, 4);
        let first = backend
            .admit_media_bytes("gw_a", "alice", Some("cat.png"), Some("image/png"), &png)
            .unwrap();
        assert!(first.media_id.starts_with("med_"));
        assert_eq!(first.kind, MediaKind::Image);
        assert_eq!((first.width, first.height), (Some(4), Some(4)));
        assert_eq!(first.sha256.len(), 64);

        let expected = backend
            .media_dir
            .join("blobs")
            .join(&first.sha256[..2])
            .join(&first.sha256);
        assert!(expected.is_file());
        assert_eq!(std::fs::read(&expected).unwrap(), png);

        // Identical bytes under another name reuse the object but keep the label.
        let second = backend
            .admit_media_bytes("gw_a", "alice", Some("copy.png"), None, &png)
            .unwrap();
        assert_eq!(second.media_id, first.media_id);
        assert_eq!(second.name, "copy.png");
        let objects: i64 = backend
            .conn
            .lock()
            .query_row("SELECT COUNT(*) FROM media_objects", [], |r| r.get(0))
            .unwrap();
        assert_eq!(objects, 1);
    }

    #[test]
    fn media_is_scoped_to_its_session_and_owner() {
        let (_tmp, backend) = backend();
        let png = png_bytes(2, 2);
        let media = backend
            .admit_media_bytes("gw_a", "alice", Some("a.png"), None, &png)
            .unwrap();
        assert!(backend.open_media("gw_a", "alice", &media.media_id).is_ok());
        // Another session of the same user has no reference.
        assert!(matches!(
            backend.open_media("gw_b", "alice", &media.media_id),
            Err(MediaError::NotFound)
        ));
        // Another user cannot read through the owning session.
        assert!(backend.open_media("gw_a", "bob", &media.media_id).is_err());
        assert!(backend.open_media("gw_a", "alice", "med_nope").is_err());
        assert!(matches!(
            backend.admit_media_bytes("gw_a", "bob", None, None, &png),
            Err(MediaError::SessionGone)
        ));
    }

    // ── message composition ─────────────────────────────────────────

    #[test]
    fn describe_media_reads_metadata_without_touching_last_access() {
        let (_tmp, backend) = backend();
        let png = png_bytes(2, 2);
        let media = backend
            .admit_media_bytes("gw_a", "alice", Some("cat.png"), None, &png)
            .unwrap();
        let last_access = || -> i64 {
            backend
                .conn
                .lock()
                .query_row(
                    "SELECT last_access FROM media_objects WHERE id = ?1",
                    params![media.media_id],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let before = last_access();
        assert_eq!(
            backend
                .describe_media("gw_a", "alice", &media.media_id)
                .unwrap(),
            media
        );
        // Composition must not look like a read: LRU ordering stays intact.
        assert_eq!(last_access(), before);
        assert!(matches!(
            backend.describe_media("gw_b", "alice", &media.media_id),
            Err(MediaError::NotFound)
        ));
        assert!(
            backend
                .describe_media("gw_a", "bob", &media.media_id)
                .is_err()
        );
        assert!(matches!(
            backend.describe_media("gw_a", "alice", "med_nope"),
            Err(MediaError::NotFound)
        ));
        backend.delete_session("gw_a").unwrap();
        assert!(matches!(
            backend.describe_media("gw_a", "alice", &media.media_id),
            Err(MediaError::SessionGone)
        ));
    }

    #[test]
    fn resolve_media_images_accepts_only_live_image_blobs() {
        let (_tmp, backend, ws) = snapshot_setup(0);
        let png = png_bytes(4, 6);
        let image = backend
            .admit_media_bytes("gw_a", "alice", Some("cat.png"), None, &png)
            .unwrap();
        let doc = backend
            .admit_media_bytes(
                "gw_a",
                "alice",
                Some("notes.txt"),
                Some("text/plain"),
                b"hello",
            )
            .unwrap();
        std::fs::write(ws.join("big.png"), &png).unwrap();
        let offloaded = backend
            .snapshot_workspace_file("gw_a", "alice", &ws, Path::new("big.png"), None)
            .unwrap();
        assert!(offloaded.offloaded);

        let resolved = backend
            .resolve_media_images("gw_a", "alice", std::slice::from_ref(&image.media_id))
            .unwrap();
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].id, image.media_id);
        assert_eq!(resolved[0].mime_type, "image/png");
        assert_eq!((resolved[0].width, resolved[0].height), (4, 6));
        assert_eq!(resolved[0].size_bytes, image.bytes);
        let path = resolved[0].resolved_path.clone().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), png);

        // Documents and path-mode snapshots never become vision input.
        for id in [doc.media_id.clone(), offloaded.media_id.clone()] {
            assert!(
                backend
                    .resolve_media_images("gw_a", "alice", &[id])
                    .is_err()
            );
        }
        // A missing blob is reported instead of handing out a dead path.
        std::fs::remove_file(&path).unwrap();
        assert!(
            backend
                .resolve_media_images("gw_a", "alice", std::slice::from_ref(&image.media_id))
                .is_err()
        );
    }

    #[test]
    fn workspace_snapshots_describe_and_resolve_by_wm_id() {
        let (_tmp, backend, ws) = snapshot_setup(1024);
        let png = png_bytes(3, 3);
        std::fs::write(ws.join("shot.png"), &png).unwrap();
        let snap = backend
            .snapshot_workspace_file("gw_a", "alice", &ws, Path::new("shot.png"), Some("t1"))
            .unwrap();
        assert!(snap.media_id.starts_with("wm_"));
        assert_eq!(
            backend
                .describe_media("gw_a", "alice", &snap.media_id)
                .unwrap(),
            snap
        );
        let resolved = backend
            .resolve_media_images("gw_a", "alice", std::slice::from_ref(&snap.media_id))
            .unwrap();
        assert_eq!(resolved[0].id, snap.media_id);
        assert_eq!(resolved[0].size_bytes, snap.bytes);
        assert!(resolved[0].resolved_path.as_ref().unwrap().is_file());
        assert!(matches!(
            backend.describe_media("gw_b", "alice", &snap.media_id),
            Err(MediaError::NotFound)
        ));
    }

    #[test]
    fn tombstoned_session_reports_session_gone() {
        let (tmp, backend) = backend();
        let png = png_bytes(2, 2);
        let media = backend
            .admit_media_bytes("gw_a", "alice", None, None, &png)
            .unwrap();
        backend.delete_session("gw_a").unwrap();
        assert!(matches!(
            backend.open_media("gw_a", "alice", &media.media_id),
            Err(MediaError::SessionGone)
        ));
        assert!(matches!(
            backend.list_media("gw_a", "alice"),
            Err(MediaError::SessionGone)
        ));

        // A plugin/tool that finishes after the session was deleted must not
        // leave a ref, a blob or a temp file behind (plan §14.7).
        let count = |sql: &str| -> i64 {
            backend
                .conn
                .lock()
                .query_row(sql, [], |row| row.get(0))
                .unwrap()
        };
        let refs_before = count("SELECT COUNT(*) FROM media_refs");
        let objects_before = count("SELECT COUNT(*) FROM media_objects");
        let blobs_before = count_blobs(&backend.media_dir);

        let late = tmp.path().join("late.png");
        std::fs::write(&late, &png).unwrap();
        let workspace = tmp.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("report.png"), &png).unwrap();

        assert!(matches!(
            backend.admit_media_bytes("gw_a", "alice", None, None, &png),
            Err(MediaError::SessionGone)
        ));
        assert!(matches!(
            backend.admit_tool_media_bytes("gw_a", "alice", "call_1", None, None, &png),
            Err(MediaError::SessionGone)
        ));
        assert!(matches!(
            backend.admit_tool_media_path("gw_a", "alice", "call_1", &late, None, None),
            Err(MediaError::SessionGone)
        ));
        assert!(matches!(
            backend.snapshot_workspace_file(
                "gw_a",
                "alice",
                &workspace,
                Path::new("report.png"),
                None
            ),
            Err(MediaError::SessionGone)
        ));

        assert_eq!(refs_before, count("SELECT COUNT(*) FROM media_refs"));
        assert_eq!(objects_before, count("SELECT COUNT(*) FROM media_objects"));
        assert_eq!(blobs_before, count_blobs(&backend.media_dir));
        let tmp_dir = backend.media_dir.join("tmp").join("gw_a");
        assert!(
            !tmp_dir.exists() || std::fs::read_dir(&tmp_dir).unwrap().next().is_none(),
            "a rejected admission must not leave a temp file"
        );
    }

    /// Blobs live at `<media_dir>/blobs/<sha[..2]>/<sha>`.
    fn count_blobs(media_dir: &Path) -> usize {
        let root = media_dir.join("blobs");
        let Ok(shards) = std::fs::read_dir(&root) else {
            return 0;
        };
        let mut total = 0;
        for shard in shards.flatten() {
            if let Ok(files) = std::fs::read_dir(shard.path()) {
                total += files.flatten().count();
            }
        }
        total
    }

    #[test]
    fn streaming_upload_enforces_limits_and_cleans_up_on_failure() {
        let (_tmp, backend) = backend();
        let mut upload = backend
            .begin_media_upload("gw_a", "alice", Some("big.png"), None)
            .unwrap();
        let tmp_path = upload.tmp_path.clone();
        assert!(tmp_path.exists());
        // Exceed the hard ceiling in chunks; the ticket must refuse the write.
        let chunk = vec![0u8; 1024 * 1024];
        let mut exceeded = false;
        for _ in 0..400 {
            if upload.write(&chunk).is_err() {
                exceeded = true;
                break;
            }
        }
        assert!(exceeded);
        drop(upload);
        assert!(
            !tmp_path.exists(),
            "failed upload must not leave a temp file"
        );

        // An empty upload is invalid.
        let upload = backend
            .begin_media_upload("gw_a", "alice", None, None)
            .unwrap();
        assert!(matches!(upload.finish(), Err(MediaError::Invalid(_))));
    }

    #[test]
    fn oversized_image_is_rejected_after_detection() {
        let tmp = tempfile::tempdir().unwrap();
        let config = MediaConfig {
            max_image_bytes: 16,
            ..MediaConfig::default()
        };
        let backend = SqliteSessionBackend::new(tmp.path())
            .unwrap()
            .with_media_config(tmp.path(), config);
        backend.bind_session_user("gw_a", "alice").unwrap();
        let png = png_bytes(8, 8);
        assert!(matches!(
            backend.admit_media_bytes("gw_a", "alice", Some("a.png"), None, &png),
            Err(MediaError::TooLarge { kind: "image", .. })
        ));
    }

    #[test]
    fn large_images_are_downscaled_and_metadata_dropped() {
        let (_tmp, backend) = backend();
        let png = png_bytes(3000, 1500);
        let media = backend
            .admit_media_bytes("gw_a", "alice", Some("wide.png"), None, &png)
            .unwrap();
        assert_eq!(media.width, Some(2560));
        assert_eq!(media.height, Some(1280));
        let stored = std::fs::read(blob_path(&backend.media_dir, &media.sha256)).unwrap();
        assert_ne!(
            stored, png,
            "normalized bytes must differ from the original"
        );
        assert_eq!(stored.len() as u64, media.bytes);
    }

    #[test]
    fn delete_removes_only_the_reference_and_listing_deduplicates() {
        let (_tmp, backend) = backend();
        let png = png_bytes(2, 2);
        let a = backend
            .admit_media_bytes("gw_a", "alice", Some("a.png"), None, &png)
            .unwrap();
        backend
            .admit_media_bytes("gw_a", "alice", Some("b.png"), None, &png)
            .unwrap();
        assert_eq!(backend.list_media("gw_a", "alice").unwrap().len(), 1);
        assert!(
            backend
                .delete_media_ref("gw_a", "alice", &a.media_id)
                .unwrap()
        );
        assert!(
            !backend
                .delete_media_ref("gw_a", "alice", &a.media_id)
                .unwrap()
        );
        assert!(backend.list_media("gw_a", "alice").unwrap().is_empty());
        // Bytes survive until GC because deletion only drops references.
        assert!(blob_path(&backend.media_dir, &a.sha256).is_file());
    }

    // ── garbage collection ──────────────────────────────────────────

    fn age_object(backend: &SqliteSessionBackend, media_id: &str, last_access: i64) {
        backend
            .conn
            .lock()
            .execute(
                "UPDATE media_objects SET last_access = ?1 WHERE id = ?2",
                params![last_access, media_id],
            )
            .unwrap();
    }

    fn object_count(backend: &SqliteSessionBackend) -> i64 {
        backend
            .conn
            .lock()
            .query_row("SELECT COUNT(*) FROM media_objects", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn gc_keeps_blobs_shared_with_a_live_session() {
        let (_tmp, backend) = backend();
        let png = png_bytes(2, 2);
        let a = backend
            .admit_media_bytes("gw_a", "alice", Some("a.png"), None, &png)
            .unwrap();
        let b = backend
            .admit_media_bytes("gw_b", "bob", Some("b.png"), None, &png)
            .unwrap();
        // Dedup: both sessions reference the same object.
        assert_eq!(a.media_id, b.media_id);

        backend.delete_session("gw_a").unwrap();
        let refs_a: i64 = backend
            .conn
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM media_refs WHERE session_key = 'gw_a'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(refs_a, 0);
        assert_eq!(backend.list_media("gw_b", "bob").unwrap().len(), 1);
        assert_eq!(backend.cleanup_media().unwrap(), 0);
        assert!(blob_path(&backend.media_dir, &a.sha256).is_file());

        // Last reference gone: the grace period still protects the bytes.
        backend.delete_session("gw_b").unwrap();
        assert_eq!(backend.cleanup_media().unwrap(), 0);
        assert!(blob_path(&backend.media_dir, &a.sha256).is_file());

        age_object(&backend, &a.media_id, 0);
        assert_eq!(backend.cleanup_media().unwrap(), 1);
        assert!(!blob_path(&backend.media_dir, &a.sha256).exists());
        assert_eq!(object_count(&backend), 0);
        // Repeated sweeps are idempotent.
        assert_eq!(backend.cleanup_media().unwrap(), 0);
    }

    #[test]
    fn gc_respects_the_grace_period_for_unreferenced_blobs() {
        let (_tmp, backend) = backend();
        let png = png_bytes(2, 2);
        let m = backend
            .admit_media_bytes("gw_a", "alice", Some("a.png"), None, &png)
            .unwrap();
        backend
            .delete_media_ref("gw_a", "alice", &m.media_id)
            .unwrap();
        // Unreferenced but fresh: nothing is collected.
        assert_eq!(backend.cleanup_media().unwrap(), 0);
        assert_eq!(object_count(&backend), 1);
        assert!(blob_path(&backend.media_dir, &m.sha256).is_file());

        let expired =
            chrono::Utc::now().timestamp() - backend.media_config.gc_grace_secs as i64 - 1;
        age_object(&backend, &m.media_id, expired);
        assert_eq!(backend.cleanup_media().unwrap(), 1);
        assert!(!blob_path(&backend.media_dir, &m.sha256).exists());
        assert_eq!(backend.cleanup_media().unwrap(), 0);
    }

    #[test]
    fn gc_never_evicts_referenced_objects_even_over_budget() {
        let (_tmp, mut backend) = backend();
        backend.media_config.max_total_bytes = 1;
        let png = png_bytes(4, 4);
        let m = backend
            .admit_media_bytes("gw_a", "alice", Some("a.png"), None, &png)
            .unwrap();
        assert_eq!(backend.cleanup_media().unwrap(), 0);
        assert_eq!(object_count(&backend), 1);
        assert!(blob_path(&backend.media_dir, &m.sha256).is_file());
    }

    #[test]
    fn gc_lru_evicts_oldest_unreferenced_until_under_budget() {
        let (_tmp, mut backend) = backend();
        let old = backend
            .admit_media_bytes("gw_a", "alice", Some("old.png"), None, &png_bytes(2, 2))
            .unwrap();
        let new = backend
            .admit_media_bytes("gw_a", "alice", Some("new.png"), None, &png_bytes(16, 16))
            .unwrap();
        assert_ne!(old.sha256, new.sha256);
        backend
            .delete_media_ref("gw_a", "alice", &old.media_id)
            .unwrap();
        backend
            .delete_media_ref("gw_a", "alice", &new.media_id)
            .unwrap();
        let now = chrono::Utc::now().timestamp();
        age_object(&backend, &old.media_id, now - 100);
        age_object(&backend, &new.media_id, now);
        // Budget fits the newer object alone: evicting the older one suffices,
        // even though neither has aged past the grace period.
        backend.media_config.max_total_bytes = new.bytes;
        assert_eq!(backend.cleanup_media().unwrap(), 1);
        assert!(!blob_path(&backend.media_dir, &old.sha256).exists());
        assert!(blob_path(&backend.media_dir, &new.sha256).is_file());
        assert_eq!(object_count(&backend), 1);
    }

    #[test]
    fn gc_removes_thumbnail_derivatives_with_the_object() {
        let (_tmp, backend) = backend();
        let png = png_bytes(8, 8);
        let m = backend
            .admit_media_bytes("gw_a", "alice", Some("a.png"), None, &png)
            .unwrap();
        let (_file, _mime) = backend
            .open_media_thumbnail("gw_a", "alice", &m.media_id)
            .unwrap();
        let thumb_sha: String = backend
            .conn
            .lock()
            .query_row(
                "SELECT sha256 FROM media_derivatives WHERE media_id = ?1",
                [&m.media_id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(blob_path(&backend.media_dir, &thumb_sha).is_file());

        backend
            .delete_media_ref("gw_a", "alice", &m.media_id)
            .unwrap();
        age_object(&backend, &m.media_id, 0);
        assert_eq!(backend.cleanup_media().unwrap(), 1);
        assert!(!blob_path(&backend.media_dir, &m.sha256).exists());
        assert!(!blob_path(&backend.media_dir, &thumb_sha).exists());
        let derivatives: i64 = backend
            .conn
            .lock()
            .query_row("SELECT COUNT(*) FROM media_derivatives", [], |r| r.get(0))
            .unwrap();
        assert_eq!(derivatives, 0);
    }

    #[test]
    fn gc_protects_workspace_snapshots_until_the_session_is_purged() {
        let (_tmp, mut backend, ws) = snapshot_setup(1024);
        std::fs::write(ws.join("note.txt"), b"hello gc\n").unwrap();
        let snap = backend
            .snapshot_workspace_file("gw_a", "alice", &ws, Path::new("note.txt"), None)
            .unwrap();
        let object_id: String = backend
            .conn
            .lock()
            .query_row(
                "SELECT media_id FROM workspace_media WHERE id = ?1",
                [&snap.media_id],
                |r| r.get(0),
            )
            .unwrap();
        // A live snapshot pins the object even under budget pressure.
        backend.media_config.max_total_bytes = 1;
        assert_eq!(backend.cleanup_media().unwrap(), 0);

        backend.delete_session("gw_a").unwrap();
        let snapshots: i64 = backend
            .conn
            .lock()
            .query_row("SELECT COUNT(*) FROM workspace_media", [], |r| r.get(0))
            .unwrap();
        assert_eq!(snapshots, 0);
        // Restore the budget: over-budget LRU would (correctly) evict the now
        // unreferenced object immediately; with headroom the grace period applies.
        backend.media_config.max_total_bytes = MediaConfig::default().max_total_bytes;
        assert_eq!(backend.cleanup_media().unwrap(), 0);
        age_object(&backend, &object_id, 0);
        assert_eq!(backend.cleanup_media().unwrap(), 1);
        assert_eq!(object_count(&backend), 0);
    }

    // ── workspace snapshots ─────────────────────────────────────────

    fn snapshot_setup(threshold: u64) -> (tempfile::TempDir, SqliteSessionBackend, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let config = MediaConfig {
            snapshot_max_bytes: threshold,
            ..MediaConfig::default()
        };
        let backend = SqliteSessionBackend::new(tmp.path())
            .unwrap()
            .with_media_config(tmp.path(), config);
        backend.bind_session_user("gw_a", "alice").unwrap();
        backend.bind_session_user("gw_b", "bob").unwrap();
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        (tmp, backend, ws)
    }

    #[test]
    fn snapshot_copies_small_files_and_reuses_identical_content() {
        let (_tmp, backend, ws) = snapshot_setup(1024);
        std::fs::write(ws.join("note.txt"), b"hello media\n").unwrap();
        let first = backend
            .snapshot_workspace_file("gw_a", "alice", &ws, Path::new("note.txt"), Some("t1"))
            .unwrap();
        assert!(first.media_id.starts_with("wm_"));
        assert!(!first.offloaded);
        assert_eq!(first.kind, MediaKind::Document);
        assert_eq!(first.mime, "text/plain");
        assert_eq!(first.name, "note.txt");

        let (mut file, media) = backend
            .open_workspace_media("gw_a", "alice", &first.media_id)
            .unwrap();
        let mut saved = Vec::new();
        file.read_to_end(&mut saved).unwrap();
        assert_eq!(saved, b"hello media\n");
        assert_eq!(media.media_id, first.media_id);

        // Identical content at the same path reuses the snapshot row.
        let again = backend
            .snapshot_workspace_file("gw_a", "alice", &ws, Path::new("note.txt"), Some("t2"))
            .unwrap();
        assert_eq!(again.media_id, first.media_id);
        let rows: i64 = backend
            .conn
            .lock()
            .query_row("SELECT COUNT(*) FROM workspace_media", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);

        // The copy is owned as a tool result, not a client upload.
        let owner: String = backend
            .conn
            .lock()
            .query_row(
                "SELECT owner_kind FROM media_refs WHERE session_key = 'gw_a'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(owner, "tool_result");

        // Another session cannot read the snapshot.
        assert!(matches!(
            backend.open_workspace_media("gw_b", "bob", &first.media_id),
            Err(MediaError::NotFound)
        ));
    }

    #[test]
    fn snapshot_content_change_keeps_old_snapshot_readable() {
        let (_tmp, backend, ws) = snapshot_setup(1024);
        let file = ws.join("note.txt");
        std::fs::write(&file, b"version one\n").unwrap();
        let old = backend
            .snapshot_workspace_file("gw_a", "alice", &ws, Path::new("note.txt"), None)
            .unwrap();
        std::fs::write(&file, b"version two\n").unwrap();
        let new = backend
            .snapshot_workspace_file("gw_a", "alice", &ws, Path::new("note.txt"), None)
            .unwrap();
        assert_ne!(new.media_id, old.media_id);

        // The old message still renders the old bytes after the overwrite.
        let (mut handle, _) = backend
            .open_workspace_media("gw_a", "alice", &old.media_id)
            .unwrap();
        let mut saved = Vec::new();
        handle.read_to_end(&mut saved).unwrap();
        assert_eq!(saved, b"version one\n");
    }

    #[test]
    fn large_files_use_path_mode_and_revalidate_on_read() {
        let (_tmp, backend, ws) = snapshot_setup(16);
        let file = ws.join("big.txt");
        let content = vec![b'a'; 64];
        std::fs::write(&file, &content).unwrap();
        let media = backend
            .snapshot_workspace_file("gw_a", "alice", &ws, Path::new("big.txt"), None)
            .unwrap();
        assert!(media.offloaded);
        let object_id: Option<String> = backend
            .conn
            .lock()
            .query_row(
                "SELECT media_id FROM workspace_media WHERE id = ?1",
                [&media.media_id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(object_id.is_none());

        let (mut handle, _) = backend
            .open_workspace_media("gw_a", "alice", &media.media_id)
            .unwrap();
        let mut saved = Vec::new();
        handle.read_to_end(&mut saved).unwrap();
        assert_eq!(saved, content);

        // Same size but different content fails the hash re-validation.
        std::fs::write(&file, vec![b'b'; 64]).unwrap();
        assert!(matches!(
            backend.open_workspace_media("gw_a", "alice", &media.media_id),
            Err(MediaError::PathUnavailable)
        ));

        // A removed source reports 410 semantics.
        std::fs::remove_file(&file).unwrap();
        assert!(matches!(
            backend.open_workspace_media("gw_a", "alice", &media.media_id),
            Err(MediaError::PathUnavailable)
        ));
    }

    #[test]
    fn snapshot_rejects_escapes_and_internal_directories() {
        let (tmp, backend, ws) = snapshot_setup(1024);
        std::fs::write(ws.join("ok.txt"), b"fine\n").unwrap();
        // A real file outside the workspace, reachable via parent traversal.
        std::fs::write(tmp.path().join("ok.txt"), b"outside\n").unwrap();

        // Parent traversal and absolute paths outside the workspace.
        assert!(matches!(
            backend.snapshot_workspace_file("gw_a", "alice", &ws, Path::new("../ok.txt"), None),
            Err(MediaError::Invalid(_))
        ));
        assert!(matches!(
            backend.snapshot_workspace_file("gw_a", "alice", &ws, Path::new("/etc/hostname"), None),
            Err(MediaError::Invalid(_))
        ));

        // Internal state directories are never media.
        std::fs::create_dir_all(ws.join("gateway")).unwrap();
        std::fs::write(ws.join("gateway/state.bin"), b"internal\n").unwrap();
        assert!(matches!(
            backend.snapshot_workspace_file(
                "gw_a",
                "alice",
                &ws,
                Path::new("gateway/state.bin"),
                None
            ),
            Err(MediaError::Invalid(_))
        ));

        // Missing files are unavailable, not a panic.
        assert!(matches!(
            backend.snapshot_workspace_file("gw_a", "alice", &ws, Path::new("nope.txt"), None),
            Err(MediaError::PathUnavailable)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_rejects_symlink_escape() {
        let (tmp, backend, ws) = snapshot_setup(1024);
        let outside = tmp.path().join("outside.txt");
        std::fs::write(&outside, b"secret\n").unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("link.txt")).unwrap();
        assert!(matches!(
            backend.snapshot_workspace_file("gw_a", "alice", &ws, Path::new("link.txt"), None),
            Err(MediaError::Invalid(_))
        ));
    }

    #[test]
    fn snapshot_requires_a_live_session() {
        let (_tmp, backend, ws) = snapshot_setup(1024);
        std::fs::write(ws.join("note.txt"), b"hello\n").unwrap();
        backend.delete_session("gw_a").unwrap();
        assert!(matches!(
            backend.snapshot_workspace_file("gw_a", "alice", &ws, Path::new("note.txt"), None),
            Err(MediaError::SessionGone)
        ));
    }

    #[test]
    fn tool_admission_records_tool_result_owner() {
        let (_tmp, backend) = backend();
        let png = png_bytes(2, 2);
        let media = backend
            .admit_tool_media_bytes("gw_a", "alice", "turn-1", Some("gen.png"), None, &png)
            .unwrap();
        let (owner_kind, owner_id): (String, String) = backend
            .conn
            .lock()
            .query_row(
                "SELECT owner_kind, owner_id FROM media_refs WHERE media_id = ?1",
                [&media.media_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(owner_kind, "tool_result");
        assert_eq!(owner_id, "turn-1");
    }

    #[test]
    fn text_pages_paginate_by_codepoints() {
        let (_tmp, backend, ws) = snapshot_setup(1024);
        let text = "你好世界abc";
        let admitted = backend
            .admit_media_bytes(
                "gw_a",
                "alice",
                Some("doc.txt"),
                Some("text/plain"),
                text.as_bytes(),
            )
            .unwrap();
        let page = backend
            .read_media_page("gw_a", "alice", &admitted.media_id, 0, 3)
            .unwrap();
        assert_eq!(page.content, "你好世");
        assert_eq!(page.next, Some(3));
        assert!(!page.eof);
        assert_eq!(page.total_chars, 7);
        let page = backend
            .read_media_page("gw_a", "alice", &admitted.media_id, 3, 100)
            .unwrap();
        assert_eq!(page.content, "界abc");
        assert_eq!(page.next, None);
        assert!(page.eof);

        // Workspace snapshots paginate the same way.
        std::fs::write(ws.join("doc.txt"), text.as_bytes()).unwrap();
        let snap = backend
            .snapshot_workspace_file("gw_a", "alice", &ws, Path::new("doc.txt"), None)
            .unwrap();
        let page = backend
            .read_media_page("gw_a", "alice", &snap.media_id, 1, 2)
            .unwrap();
        assert_eq!(page.content, "好世");

        // Binary media is not paginated in this phase.
        let png = png_bytes(2, 2);
        let image = backend
            .admit_media_bytes("gw_a", "alice", Some("a.png"), None, &png)
            .unwrap();
        assert!(matches!(
            backend.read_media_page("gw_a", "alice", &image.media_id, 0, 10),
            Err(MediaError::Invalid(_))
        ));
    }

    // ── tool file admission (plugin output directories) ─────────────

    #[test]
    fn tool_path_admission_records_owner_and_validates_content() {
        let (tmp, backend) = backend();
        let dir = tmp.path().join("out");
        std::fs::create_dir_all(&dir).unwrap();
        let png = png_bytes(2, 2);
        let path = dir.join("cat.png");
        std::fs::write(&path, &png).unwrap();
        let media = backend
            .admit_tool_media_path(
                "gw_a",
                "alice",
                "call-1",
                &path,
                Some("cat.png"),
                Some("image/png"),
            )
            .unwrap();
        assert_eq!(media.kind, MediaKind::Image);
        assert_eq!(media.bytes, png.len() as u64);
        let (owner_kind, owner_id): (String, String) = backend
            .conn
            .lock()
            .query_row(
                "SELECT owner_kind, owner_id FROM media_refs WHERE media_id = ?1",
                [&media.media_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(owner_kind, "tool_result");
        assert_eq!(owner_id, "call-1");

        // The display name falls back to the file name, and identical content
        // deduplicates to the same object.
        let named = backend
            .admit_tool_media_path("gw_a", "alice", "call-1", &path, None, None)
            .unwrap();
        assert_eq!(named.name, "cat.png");
        assert_eq!(named.media_id, media.media_id);

        assert!(matches!(
            backend.admit_tool_media_path(
                "gw_a",
                "alice",
                "c",
                &path,
                None,
                Some("application/pdf")
            ),
            Err(MediaError::Invalid(_))
        ));
        let empty = dir.join("empty.png");
        std::fs::write(&empty, b"").unwrap();
        assert!(matches!(
            backend.admit_tool_media_path("gw_a", "alice", "c", &empty, None, None),
            Err(MediaError::Invalid(_))
        ));
        assert!(matches!(
            backend.admit_tool_media_path("gw_a", "alice", "c", &dir.join("nope.png"), None, None),
            Err(MediaError::PathUnavailable)
        ));
        // A directory is not a media file.
        assert!(matches!(
            backend.admit_tool_media_path("gw_a", "alice", "c", &dir, None, None),
            Err(MediaError::Invalid(_))
        ));
        let elf = dir.join("bin.png");
        std::fs::write(&elf, b"\x7fELF\x02\x01\x01").unwrap();
        assert!(matches!(
            backend.admit_tool_media_path("gw_a", "alice", "c", &elf, None, None),
            Err(MediaError::UnsupportedType)
        ));
        #[cfg(unix)]
        {
            let outside = tmp.path().join("outside.png");
            std::fs::write(&outside, &png).unwrap();
            std::os::unix::fs::symlink(&outside, dir.join("link.png")).unwrap();
            assert!(matches!(
                backend.admit_tool_media_path(
                    "gw_a",
                    "alice",
                    "c",
                    &dir.join("link.png"),
                    None,
                    None
                ),
                Err(MediaError::PathUnavailable)
            ));
        }
        backend.delete_session("gw_a").unwrap();
        assert!(matches!(
            backend.admit_tool_media_path("gw_a", "alice", "c", &path, None, None),
            Err(MediaError::SessionGone)
        ));
    }

    #[test]
    fn session_admitter_scopes_resolution_and_honors_an_explicit_root() {
        let (tmp, backend, ws) = snapshot_setup(1024);
        let backend = std::sync::Arc::new(backend);
        let admitter =
            SessionMediaAdmitter::new(backend.clone(), "gw_a".into(), "alice".into(), ws.clone());
        let png = png_bytes(2, 2);
        let media = admitter
            .admit_bytes(Some("cat.png"), Some("image/png"), &png)
            .unwrap();
        let (mut file, resolved) = admitter.resolve(&media.media_id).unwrap();
        assert_eq!(resolved.media_id, media.media_id);
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, png);

        // A plugin bound to another session cannot resolve this id.
        let other =
            SessionMediaAdmitter::new(backend.clone(), "gw_b".into(), "bob".into(), ws.clone());
        assert!(other.resolve(&media.media_id).is_err());

        let out = tmp.path().join("out.png");
        std::fs::write(&out, &png).unwrap();
        let admitted = admitter.admit_file(&out, Some("out.png"), None).unwrap();
        assert!(admitted.media_id.starts_with("med_"));
        assert!(admitter.resolve(&admitted.media_id).is_ok());

        // The explicit root is authoritative: the file exists only there, not
        // in the admitter's own workspace.
        let anchor = tmp.path().join("anchor");
        std::fs::create_dir_all(&anchor).unwrap();
        std::fs::write(anchor.join("report.png"), &png).unwrap();
        let snap = admitter
            .admit_workspace_file(&anchor, Path::new("report.png"), None)
            .unwrap();
        assert!(snap.media_id.starts_with("wm_"));
        assert!(admitter.resolve(&snap.media_id).is_ok());
        assert!(matches!(
            admitter.snapshot_path(Path::new("report.png"), None),
            Err(MediaError::PathUnavailable)
        ));
    }
}
