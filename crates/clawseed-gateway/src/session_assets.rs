//! Legacy session asset store for the v1 asset endpoints.
//!
//! Plugin media no longer flows through here: the CETP v2 host admits media via
//! [`clawseed_api::media::MediaAdmitter`] into the content-addressed store. These
//! helpers stay only until the v1 asset endpoints are retired.
use std::fs::File;

use anyhow::{Result, ensure};
use rusqlite::{Connection, params};

use crate::session_sqlite::SqliteSessionBackend;

const MAX_MEDIA_BYTES: u64 = 512 * 1024 * 1024;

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
