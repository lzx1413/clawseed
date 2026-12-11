//! Immutable session snapshots of workspace media returned by local plugins.
use std::fs::File;
use std::io::{Read, Seek};
use std::path::{Component, Path};

use anyhow::{Context, Result, ensure};
use clawseed_api::tool::{ContentBlock, MediaReference, ToolPresentation};
use clawseed_api::tool_context::ToolContext;
use rusqlite::{Connection, params};

use crate::session_sqlite::SqliteSessionBackend;

const MAX_MEDIA_BYTES: u64 = 512 * 1024 * 1024;

/// Gateway plugin media requires session persistence so clients can fetch an
/// immutable, authenticated asset instead of receiving a server-local path.
pub(crate) struct UnavailablePluginMediaStore;

#[async_trait::async_trait]
impl clawseed_tools::plugins::PluginMediaStore for UnavailablePluginMediaStore {
    async fn snapshot(
        &self,
        _ctx: &dyn ToolContext,
        _workspace: &Path,
        _can_read: bool,
        presentation: &mut ToolPresentation,
    ) -> Result<()> {
        let has_local_media = presentation.blocks.iter().any(|block| match block {
            ContentBlock::Image { media, .. }
            | ContentBlock::Audio { media, .. }
            | ContentBlock::Video { media, .. } => media.path.is_some(),
            ContentBlock::Link {
                thumbnail: Some(media),
                ..
            } => media.path.is_some(),
            ContentBlock::SearchResults { items, .. } => items.iter().any(|item| {
                item.thumbnail
                    .as_ref()
                    .is_some_and(|media| media.path.is_some())
            }),
            _ => false,
        });
        ensure!(
            !has_local_media,
            "Plugin-generated local media requires gateway session persistence"
        );
        Ok(())
    }
}

fn open_input(root: &Path, path: &Path) -> Result<File> {
    ensure!(
        path.components().all(|p| matches!(p, Component::Normal(_)))
            && !path.starts_with("gateway"),
        "Invalid workspace media path"
    );
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, openat};
        let mut file = File::open(root)?;
        for part in path.components() {
            file = openat(
                &file,
                part.as_os_str(),
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?
            .into();
        }
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        let root = root.canonicalize()?;
        let target = root.join(path).canonicalize()?;
        ensure!(
            target.starts_with(&root) && !target.starts_with(root.join("gateway")),
            "Invalid workspace media path"
        );
        Ok(File::open(target)?)
    }
}

fn media_mime(header: &[u8], kind: &str) -> Result<&'static str> {
    let mime = if let Ok(format) = image::guess_format(header) {
        format.to_mime_type()
    } else if header.starts_with(b"RIFF") && header.get(8..12) == Some(b"WAVE") {
        "audio/wav"
    } else if header.starts_with(b"fLaC") {
        "audio/flac"
    } else if header.starts_with(b"OggS") {
        if kind == "video" {
            "video/ogg"
        } else {
            "audio/ogg"
        }
    } else if header.get(4..8) == Some(b"ftyp") {
        if kind == "audio" {
            "audio/mp4"
        } else {
            "video/mp4"
        }
    } else if header.starts_with(b"ID3")
        || (header.len() > 2 && header[0] == 255 && header[1] & 0xe6 == 0xe2)
    {
        "audio/mpeg"
    } else if header.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
        && header.windows(4).any(|w| w == b"webm")
    {
        if kind == "audio" {
            "audio/webm"
        } else {
            "video/webm"
        }
    } else {
        anyhow::bail!("Unrecognized media format")
    };
    ensure!(
        mime.split('/').next() == Some(kind),
        "Media type does not match its presentation"
    );
    Ok(mime)
}

#[async_trait::async_trait]
impl clawseed_tools::plugins::PluginMediaStore for SqliteSessionBackend {
    async fn snapshot(
        &self,
        ctx: &dyn ToolContext,
        workspace: &Path,
        can_read: bool,
        presentation: &mut ToolPresentation,
    ) -> Result<()> {
        let mut refs = Vec::new();
        for block in &mut presentation.blocks {
            match block {
                ContentBlock::Image { media, .. } => refs.push(("image", media)),
                ContentBlock::Audio { media, .. } => refs.push(("audio", media)),
                ContentBlock::Video { media, .. } => refs.push(("video", media)),
                ContentBlock::Link {
                    thumbnail: Some(media),
                    ..
                } => refs.push(("image", media)),
                ContentBlock::SearchResults { items, .. } => refs.extend(
                    items
                        .iter_mut()
                        .filter_map(|item| item.thumbnail.as_mut().map(|m| ("image", m))),
                ),
                _ => (),
            }
        }
        refs.retain(|(_, m)| m.path.is_some());
        if refs.is_empty() {
            return Ok(());
        }
        ensure!(can_read, "Plugin has no workspace access");
        let user = ctx.user_context().context("Missing session identity")?;
        let key = format!(
            "gw_{}",
            user.session_id.as_ref().context("Missing session ID")?
        );
        let requests: Vec<_> = refs
            .iter()
            .map(|(kind, m)| (*kind, m.path.clone().unwrap(), m.mime_type.clone()))
            .collect();
        let (user, root, dir, conn) = (
            user.user_id.clone(),
            workspace.to_owned(),
            self.asset_dir.clone(),
            self.conn.clone(),
        );
        let ids = tokio::task::spawn_blocking(move || -> Result<Vec<_>> {
            std::fs::create_dir_all(&dir)?;
            let mut files = Vec::new();
            for (kind, path, declared) in requests {
                let mut input = open_input(&root, Path::new(&path))?;
                let meta = input.metadata()?;
                ensure!(
                    meta.is_file() && (1..=MAX_MEDIA_BYTES).contains(&meta.len()),
                    "Invalid media file or size"
                );
                let mut copy = tempfile::NamedTempFile::new_in(&dir)?;
                let n = std::io::copy(&mut (&mut input).take(MAX_MEDIA_BYTES + 1), &mut copy)?;
                ensure!(n == meta.len(), "Media size changed during snapshot");
                copy.rewind()?;
                let mut header = [0; 128];
                let n = copy.read(&mut header)?;
                let mime = media_mime(&header[..n], kind)?;
                ensure!(
                    declared.as_deref().is_none_or(|m| m == mime),
                    "Declared media MIME does not match file"
                );
                copy.as_file().sync_all()?;
                let id = format!("gateway_asset_{}", uuid::Uuid::new_v4().simple());
                files.push((id, mime, copy));
            }
            let mut conn = conn.lock();
            let tx = conn.transaction()?;
            ensure!(
                tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_key=? AND user_id=? AND deleted_at IS NULL)",
                    params![key, user],
                    |row| row.get::<_, bool>(0)
                )?,
                "Media session is unavailable"
            );
            let mut published = Vec::new();
            let result = (|| -> Result<()> {
                for (id, mime, file) in files {
                    file.persist_noclobber(dir.join(&id))?;
                    published.push((id, mime));
                    let (id, mime) = published.last().unwrap();
                    tx.execute(
                        "INSERT INTO media_assets(id,session_key,mime) VALUES (?,?,?)",
                        params![id, key, mime],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })();
            if let Err(e) = result {
                for (id, _) in published {
                    let _ = std::fs::remove_file(dir.join(id));
                }
                return Err(e);
            }
            Ok(published)
        })
        .await??;
        for ((_, media), (id, mime)) in refs.into_iter().zip(ids) {
            let MediaReference {
                path,
                url,
                asset_id,
                mime_type,
                ..
            } = media;
            *path = None;
            *url = None;
            *asset_id = Some(id);
            *mime_type = Some(mime.into());
        }
        Ok(())
    }
}

impl SqliteSessionBackend {
    pub(super) fn store_media_bytes(
        &self,
        session_key: &str,
        user_id: &str,
        kind: &str,
        declared_mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<(String, String)> {
        ensure!(
            (1..=MAX_MEDIA_BYTES).contains(&(bytes.len() as u64)),
            "Invalid media file or size"
        );
        let mime = media_mime(&bytes[..bytes.len().min(128)], kind)?;
        ensure!(
            declared_mime.is_none_or(|declared| declared == mime),
            "Declared media MIME does not match file"
        );

        std::fs::create_dir_all(&self.asset_dir)?;
        let mut copy = tempfile::NamedTempFile::new_in(&self.asset_dir)?;
        std::io::Write::write_all(&mut copy, bytes)?;
        copy.as_file().sync_all()?;
        let id = format!("gateway_asset_{}", uuid::Uuid::new_v4().simple());
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        ensure!(
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_key=? AND user_id=? AND deleted_at IS NULL)",
                params![session_key, user_id],
                |row| row.get::<_, bool>(0)
            )?,
            "Media session is unavailable"
        );
        copy.persist_noclobber(self.asset_dir.join(&id))?;
        if let Err(error) = tx.execute(
            "INSERT INTO media_assets(id,session_key,mime) VALUES (?,?,?)",
            params![id, session_key, mime],
        ) {
            let _ = std::fs::remove_file(self.asset_dir.join(&id));
            return Err(error.into());
        }
        tx.commit()?;
        Ok((id, mime.to_string()))
    }

    pub(super) fn read_asset(&self, key: &str, user: &str, id: &str) -> Result<(File, String)> {
        let conn = self.conn.lock();
        let mime = conn.query_row("SELECT mime FROM media_assets a JOIN sessions s USING(session_key) WHERE a.id=? AND s.session_key=? AND s.user_id=? AND s.deleted_at IS NULL", params![id,key,user], |row| row.get(0))?;
        Ok((File::open(self.asset_dir.join(id))?, mime))
    }

    pub(super) fn collect_assets(&self, conn: &Connection) -> Result<()> {
        // Tombstoned sessions count as absent so their media is reclaimed
        // even though the sessions row is retained for idempotent deletes.
        let ids = conn.prepare("SELECT a.id FROM media_assets a LEFT JOIN sessions s ON s.session_key = a.session_key AND s.deleted_at IS NULL WHERE s.session_key IS NULL")?.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>,_>>()?;
        for id in ids {
            match std::fs::remove_file(self.asset_dir.join(&id)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => (),
            }
            conn.execute("DELETE FROM media_assets WHERE id=?", [id])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod unavailable_store_tests {
    use super::*;
    use clawseed_agent::context::AgentToolContext;
    use clawseed_tools::plugins::PluginMediaStore;
    use serde_json::json;

    #[tokio::test]
    async fn rejects_local_media_without_session_persistence() {
        let root = tempfile::tempdir().unwrap();
        let context = AgentToolContext::new(root.path().to_owned(), None, None, None, vec![]);
        let mut presentation: ToolPresentation = serde_json::from_value(json!({
            "version": 1,
            "blocks": [{
                "type": "image",
                "media": {"path": "result.png", "mime_type": "image/png"}
            }]
        }))
        .unwrap();

        let error = UnavailablePluginMediaStore
            .snapshot(&context, root.path(), true, &mut presentation)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("session persistence"));
    }

    #[tokio::test]
    async fn allows_remote_media_without_session_persistence() {
        let root = tempfile::tempdir().unwrap();
        let context = AgentToolContext::new(root.path().to_owned(), None, None, None, vec![]);
        let mut presentation: ToolPresentation = serde_json::from_value(json!({
            "version": 1,
            "blocks": [{
                "type": "image",
                "media": {"url": "https://example.com/result.png", "mime_type": "image/png"}
            }]
        }))
        .unwrap();

        UnavailablePluginMediaStore
            .snapshot(&context, root.path(), false, &mut presentation)
            .await
            .unwrap();
    }
}
