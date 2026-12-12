//! media v2 HTTP surface: opaque ids, session-scoped authorization, immutable
//! caching and byte-range reads.

use super::{AppState, require_auth};
use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use clawseed_api::media::MediaError;
use futures_util::StreamExt;

use crate::session_backend::MediaUploadHandle;

fn error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(serde_json::json!({"code": code, "error": message})),
    )
        .into_response()
}

/// Map a media failure onto its stable code and an appropriate HTTP status.
fn media_error(e: MediaError) -> Response {
    let status = match &e {
        MediaError::TooLarge { .. } => StatusCode::PAYLOAD_TOO_LARGE,
        MediaError::UnsupportedType => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        MediaError::Invalid(_) => StatusCode::BAD_REQUEST,
        MediaError::StorageFailed(_) => StatusCode::INTERNAL_SERVER_ERROR,
        MediaError::SessionGone | MediaError::PathUnavailable => StatusCode::GONE,
        MediaError::NotFound => StatusCode::NOT_FOUND,
    };
    error(status, e.code(), &e.to_string())
}

fn unsupported() -> Response {
    error(
        StatusCode::NOT_IMPLEMENTED,
        "MEDIA_UNSUPPORTED",
        "Media storage requires session persistence",
    )
}

fn header_string(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_string())
}

/// Decode a percent-encoded UTF-8 header value.
///
/// Header values must be visible ASCII, so clients percent-encode non-ASCII
/// display names. A malformed escape is kept verbatim instead of failing the
/// upload: the name is sanitized and only used as a label.
fn decode_header_value(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `POST /api/sessions/{id}/media` — streaming upload.
///
/// Body chunks are written straight to a staged file, so memory stays bounded
/// regardless of upload size. `X-Media-Name` carries the display name and
/// Content-Type the declared MIME; both are re-validated against the content.
pub async fn handle_api_media_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(backend) = state.session_backend.clone() else {
        return unsupported();
    };
    let name = header_string(&headers, "x-media-name").map(|value| decode_header_value(&value));
    let declared = header_string(&headers, header::CONTENT_TYPE.as_str());
    let session_key = format!("gw_{id}");

    let begun = tokio::task::spawn_blocking(move || {
        backend.begin_media_upload(
            &session_key,
            crate::LOCAL_OWNER_USER_ID,
            name.as_deref(),
            declared.as_deref(),
        )
    })
    .await;
    let mut ticket: Option<Box<dyn MediaUploadHandle>> = match begun {
        Ok(Ok(ticket)) => Some(ticket),
        Ok(Err(e)) => return media_error(e),
        Err(_) => return media_error(MediaError::StorageFailed("upload task failed".into())),
    };

    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(e) => {
                // Dropping the ticket discards the staged bytes.
                drop(ticket.take());
                return media_error(MediaError::StorageFailed(e.to_string()));
            }
        };
        let Some(mut current) = ticket.take() else {
            return media_error(MediaError::StorageFailed("upload ticket lost".into()));
        };
        let written = tokio::task::spawn_blocking(move || {
            let result = current.write(&chunk);
            (current, result)
        })
        .await;
        match written {
            Ok((returned, Ok(()))) => ticket = Some(returned),
            Ok((returned, Err(e))) => {
                drop(returned);
                return media_error(e);
            }
            Err(_) => return media_error(MediaError::StorageFailed("write task failed".into())),
        }
    }

    let Some(current) = ticket.take() else {
        return media_error(MediaError::StorageFailed("upload ticket lost".into()));
    };
    match tokio::task::spawn_blocking(move || current.finish()).await {
        Ok(Ok(media)) => (StatusCode::CREATED, Json(media)).into_response(),
        Ok(Err(e)) => media_error(e),
        Err(_) => media_error(MediaError::StorageFailed("publish task failed".into())),
    }
}

/// Parse a single byte-range request, including suffix ranges.
fn byte_range(value: &str, size: u64) -> Option<(u64, u64)> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1)?;
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        return (suffix > 0).then_some((size.saturating_sub(suffix), last));
    }
    let start = start.parse().ok()?;
    let end = if end.is_empty() {
        last
    } else {
        end.parse::<u64>().ok()?.min(last)
    };
    (start <= end && start < size).then_some((start, end))
}

/// Serve an opened file with immutable caching, ETag and range support.
async fn serve_file(
    file: std::fs::File,
    mime: &str,
    etag: &str,
    disposition_name: Option<&str>,
    headers: &HeaderMap,
) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    let quoted = format!("\"{etag}\"");
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|value| value.split(',').any(|tag| tag.trim() == quoted))
    {
        return (
            StatusCode::NOT_MODIFIED,
            [
                (header::ETAG, quoted),
                (header::CACHE_CONTROL, immutable().to_string()),
            ],
        )
            .into_response();
    }

    let size = match file.metadata() {
        Ok(metadata) => metadata.len(),
        Err(_) => return media_error(MediaError::StorageFailed("stat failed".into())),
    };
    let mut file = tokio::fs::File::from_std(file);
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, &quoted)
        .header(header::CACHE_CONTROL, immutable())
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if let Some(name) = disposition_name {
        // The store already stripped separators and control characters.
        let safe: String = name
            .chars()
            .filter(|c| *c != '"' && !c.is_control())
            .collect();
        builder = builder.header(
            header::CONTENT_DISPOSITION,
            format!("inline; filename=\"{safe}\""),
        );
    }

    let length = if let Some(range) = headers.get(header::RANGE) {
        let Some((start, end)) = range.to_str().ok().and_then(|s| byte_range(s, size)) else {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{size}"))],
            )
                .into_response();
        };
        if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
            return media_error(MediaError::StorageFailed("seek failed".into()));
        }
        builder = builder
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
        end - start + 1
    } else {
        size
    };

    builder
        .header(header::CONTENT_LENGTH, length)
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(
            file.take(length),
        )))
        .unwrap()
}

fn immutable() -> &'static str {
    "private, max-age=31536000, immutable"
}

/// `GET /api/sessions/{id}/media/{media_id}`
pub async fn handle_api_media_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((session_id, media_id)): Path<(String, String)>,
) -> Response {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(backend) = state.session_backend.clone() else {
        return unsupported();
    };
    let opened = tokio::task::spawn_blocking(move || {
        backend.open_media(
            &format!("gw_{session_id}"),
            crate::LOCAL_OWNER_USER_ID,
            &media_id,
        )
    })
    .await;
    match opened {
        Ok(Ok((file, media))) => {
            serve_file(
                file,
                &media.mime,
                &media.sha256,
                Some(&media.name),
                &headers,
            )
            .await
        }
        Ok(Err(e)) => media_error(e),
        Err(_) => media_error(MediaError::StorageFailed("read task failed".into())),
    }
}

/// `GET /api/sessions/{id}/workspace-media/{wm_id}` — tool output snapshots.
///
/// Copy mode serves the immutable blob; path mode re-validates the live file
/// and returns 410 `MEDIA_PATH_UNAVAILABLE` when it was removed or rewritten.
pub async fn handle_api_workspace_media_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((session_id, wm_id)): Path<(String, String)>,
) -> Response {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(backend) = state.session_backend.clone() else {
        return unsupported();
    };
    let opened = tokio::task::spawn_blocking(move || {
        backend.open_workspace_media(
            &format!("gw_{session_id}"),
            crate::LOCAL_OWNER_USER_ID,
            &wm_id,
        )
    })
    .await;
    match opened {
        Ok(Ok((file, media))) => {
            serve_file(
                file,
                &media.mime,
                &media.sha256,
                Some(&media.name),
                &headers,
            )
            .await
        }
        Ok(Err(e)) => media_error(e),
        Err(_) => media_error(MediaError::StorageFailed("read task failed".into())),
    }
}

/// `GET /api/sessions/{id}/media/{media_id}/thumb`
pub async fn handle_api_media_thumb(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((session_id, media_id)): Path<(String, String)>,
) -> Response {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(backend) = state.session_backend.clone() else {
        return unsupported();
    };
    let opened = tokio::task::spawn_blocking(move || {
        let key = format!("gw_{session_id}");
        let (_, media) = backend.open_media(&key, crate::LOCAL_OWNER_USER_ID, &media_id)?;
        let (file, mime) =
            backend.open_media_thumbnail(&key, crate::LOCAL_OWNER_USER_ID, &media_id)?;
        Ok::<_, MediaError>((file, mime, media.sha256))
    })
    .await;
    match opened {
        Ok(Ok((file, mime, sha))) => {
            // Derivatives are keyed by the source hash plus a variant suffix.
            serve_file(file, &mime, &format!("{sha}-thumb"), None, &headers).await
        }
        Ok(Err(e)) => media_error(e),
        Err(_) => media_error(MediaError::StorageFailed("thumbnail task failed".into())),
    }
}

/// `GET /api/sessions/{id}/media` — album listing.
pub async fn handle_api_media_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Response {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(backend) = state.session_backend.clone() else {
        return unsupported();
    };
    let listed = tokio::task::spawn_blocking(move || {
        backend.list_media(&format!("gw_{session_id}"), crate::LOCAL_OWNER_USER_ID)
    })
    .await;
    match listed {
        Ok(Ok(items)) => {
            (StatusCode::OK, Json(serde_json::json!({"media": items}))).into_response()
        }
        Ok(Err(e)) => media_error(e),
        Err(_) => media_error(MediaError::StorageFailed("list task failed".into())),
    }
}

/// `DELETE /api/sessions/{id}/media/{media_id}` — idempotent reference removal.
pub async fn handle_api_media_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((session_id, media_id)): Path<(String, String)>,
) -> Response {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(backend) = state.session_backend.clone() else {
        return unsupported();
    };
    let deleted = tokio::task::spawn_blocking(move || {
        backend.delete_media_ref(
            &format!("gw_{session_id}"),
            crate::LOCAL_OWNER_USER_ID,
            &media_id,
        )
    })
    .await;
    match deleted {
        // Idempotent: an already-removed reference still reports success.
        Ok(Ok(_)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(e)) => media_error(e),
        Err(_) => media_error(MediaError::StorageFailed("delete task failed".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_range_handles_open_ended_and_suffix_ranges() {
        assert_eq!(byte_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(byte_range("bytes=500-", 1000), Some((500, 999)));
        assert_eq!(byte_range("bytes=-100", 1000), Some((900, 999)));
        // Clamped to the last byte, and rejects unsatisfiable requests.
        assert_eq!(byte_range("bytes=0-9999", 1000), Some((0, 999)));
        assert_eq!(byte_range("bytes=1000-", 1000), None);
        assert_eq!(byte_range("bytes=900-100", 1000), None);
        assert_eq!(byte_range("bytes=-0", 1000), None);
        assert_eq!(byte_range("bytes=abc", 1000), None);
        assert_eq!(byte_range("items=0-1", 1000), None);
        assert_eq!(byte_range("bytes=0-0", 0), None);
    }

    #[test]
    fn media_name_header_decodes_percent_encoded_utf8() {
        assert_eq!(decode_header_value("cat.png"), "cat.png");
        assert_eq!(
            decode_header_value("%E4%B8%AD%E6%96%87%20report.png"),
            "中文 report.png"
        );
        // Malformed escapes survive verbatim; the label is sanitized later.
        assert_eq!(decode_header_value("a%zzb%2"), "a%zzb%2");
        assert_eq!(decode_header_value("%FF"), "\u{fffd}");
    }

    #[test]
    fn media_errors_map_to_stable_codes_and_statuses() {
        let cases = [
            (
                MediaError::TooLarge {
                    kind: "image",
                    limit: 1,
                },
                StatusCode::PAYLOAD_TOO_LARGE,
                "MEDIA_TOO_LARGE",
            ),
            (
                MediaError::UnsupportedType,
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "MEDIA_UNSUPPORTED_TYPE",
            ),
            (
                MediaError::Invalid("x".into()),
                StatusCode::BAD_REQUEST,
                "MEDIA_INVALID",
            ),
            (
                MediaError::SessionGone,
                StatusCode::GONE,
                "MEDIA_SESSION_GONE",
            ),
            (
                MediaError::PathUnavailable,
                StatusCode::GONE,
                "MEDIA_PATH_UNAVAILABLE",
            ),
            (
                MediaError::NotFound,
                StatusCode::NOT_FOUND,
                "MEDIA_UNAVAILABLE",
            ),
        ];
        for (error_value, status, code) in cases {
            assert_eq!(error_value.code(), code);
            let response = media_error(error_value);
            assert_eq!(response.status(), status);
        }
    }
}
