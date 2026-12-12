use super::*;
use crate::session_backend::SessionBackend;
use crate::session_sqlite::SqliteSessionBackend;
use axum::body::Body;

fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::new(width, height);
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn setup() -> (tempfile::TempDir, AppState) {
    let tmp = tempfile::tempdir().unwrap();
    let backend = Arc::new(SqliteSessionBackend::new(tmp.path()).unwrap());
    backend
        .bind_session_user("gw_chat", crate::LOCAL_OWNER_USER_ID)
        .unwrap();
    backend
        .bind_session_user("gw_other", crate::LOCAL_OWNER_USER_ID)
        .unwrap();
    let mut state = test_state(Default::default());
    state.session_backend = Some(backend);
    (tmp, state)
}

async fn upload(
    state: &AppState,
    session: &str,
    name: &str,
    mime: &str,
    bytes: Vec<u8>,
) -> axum::response::Response {
    let mut headers = HeaderMap::new();
    headers.insert("x-media-name", name.parse().unwrap());
    headers.insert("content-type", mime.parse().unwrap());
    handle_api_media_upload(
        State(state.clone()),
        headers,
        Path(session.to_owned()),
        Body::from(bytes),
    )
    .await
}

async fn body_bytes(response: axum::response::Response) -> Vec<u8> {
    response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec()
}

#[tokio::test]
async fn upload_read_range_and_conditional_request() {
    let (_tmp, state) = setup();
    let png = png_bytes(6, 4);
    let response = upload(&state, "chat", "cat.png", "image/png", png.clone()).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let media = response_json(response).await;
    let id = media["media_id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("med_"));
    assert_eq!(media["kind"], "image");
    assert_eq!(media["mime"], "image/png");
    assert_eq!(media["name"], "cat.png");
    assert_eq!(media["width"], 6);
    assert_eq!(media["height"], 4);
    let sha = media["sha256"].as_str().unwrap().to_owned();
    assert_eq!(sha.len(), 64);
    // No server-local path may appear in the response.
    assert!(media.get("path").is_none());

    let path = Path(("chat".to_owned(), id.clone()));
    let response =
        handle_api_media_read(State(state.clone()), HeaderMap::new(), Path(path.clone())).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(response.headers()["etag"], format!("\"{sha}\""));
    assert_eq!(
        response.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(response.headers()["accept-ranges"], "bytes");
    assert_eq!(body_bytes(response).await, png);

    // Byte range.
    let mut headers = HeaderMap::new();
    headers.insert("range", "bytes=-2".parse().unwrap());
    let response = handle_api_media_read(State(state.clone()), headers, Path(path.clone())).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        response.headers()["content-range"],
        format!("bytes {}-{}/{}", png.len() - 2, png.len() - 1, png.len())
    );
    assert_eq!(body_bytes(response).await, png[png.len() - 2..]);

    // Unsatisfiable range.
    let mut headers = HeaderMap::new();
    headers.insert("range", "bytes=999999-".parse().unwrap());
    let response = handle_api_media_read(State(state.clone()), headers, Path(path.clone())).await;
    assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    // Conditional request short-circuits to 304.
    let mut headers = HeaderMap::new();
    headers.insert("if-none-match", format!("\"{sha}\"").parse().unwrap());
    let response = handle_api_media_read(State(state.clone()), headers, path).await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
}

#[tokio::test]
async fn media_is_session_scoped_and_deletion_is_idempotent() {
    let (_tmp, state) = setup();
    let png = png_bytes(2, 2);
    let media = response_json(upload(&state, "chat", "a.png", "image/png", png).await).await;
    let id = media["media_id"].as_str().unwrap().to_owned();

    // Another session has no reference to this object.
    let response = handle_api_media_read(
        State(state.clone()),
        HeaderMap::new(),
        Path(("other".to_owned(), id.clone())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response_json(response).await["code"], "MEDIA_UNAVAILABLE");

    // Album listing is per-session.
    let listed = response_json(
        handle_api_media_list(
            State(state.clone()),
            HeaderMap::new(),
            Path("chat".to_owned()),
        )
        .await,
    )
    .await;
    assert_eq!(listed["media"].as_array().unwrap().len(), 1);
    let empty = response_json(
        handle_api_media_list(
            State(state.clone()),
            HeaderMap::new(),
            Path("other".to_owned()),
        )
        .await,
    )
    .await;
    assert!(empty["media"].as_array().unwrap().is_empty());

    // Delete twice: both succeed, and the object becomes unreadable.
    for _ in 0..2 {
        let response = handle_api_media_delete(
            State(state.clone()),
            HeaderMap::new(),
            Path(("chat".to_owned(), id.clone())),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }
    let response = handle_api_media_read(
        State(state.clone()),
        HeaderMap::new(),
        Path(("chat".to_owned(), id.clone())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // A tombstoned session reports GONE rather than NOT_FOUND.
    let backend = state.session_backend.clone().unwrap();
    backend.delete_session("gw_chat").unwrap();
    let response = handle_api_media_read(
        State(state.clone()),
        HeaderMap::new(),
        Path(("chat".to_owned(), id)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::GONE);
    assert_eq!(response_json(response).await["code"], "MEDIA_SESSION_GONE");
}

#[tokio::test]
async fn upload_validates_content_type_and_size() {
    let (_tmp, state) = setup();

    // Active content is refused regardless of the declared type.
    let response = upload(
        &state,
        "chat",
        "x.svg",
        "image/svg+xml",
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".to_vec(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        response_json(response).await["code"],
        "MEDIA_UNSUPPORTED_TYPE"
    );

    let response = upload(
        &state,
        "chat",
        "x.html",
        "text/html",
        b"<!DOCTYPE html><html></html>".to_vec(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // A PNG declared as PDF is a mismatch, not a silent acceptance.
    let response = upload(&state, "chat", "x.png", "application/pdf", png_bytes(2, 2)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response_json(response).await["code"], "MEDIA_INVALID");

    // Empty body is invalid.
    let response = upload(&state, "chat", "x.png", "image/png", Vec::new()).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // Unknown binary content is invalid.
    let response = upload(
        &state,
        "chat",
        "x.bin",
        "application/octet-stream",
        vec![0x00, 0x01, 0x02, 0x03],
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn upload_rejects_oversized_image_with_its_own_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let config = clawseed_config::schema::Config {
        media: clawseed_config::schema::MediaConfig {
            max_image_bytes: 8,
            ..Default::default()
        },
        ..Default::default()
    };
    let backend = Arc::new(
        SqliteSessionBackend::new(tmp.path())
            .unwrap()
            .with_media_config(tmp.path(), config.media.clone()),
    );
    backend
        .bind_session_user("gw_chat", crate::LOCAL_OWNER_USER_ID)
        .unwrap();
    let mut state = test_state(config);
    state.session_backend = Some(backend);

    let response = upload(&state, "chat", "big.png", "image/png", png_bytes(16, 16)).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(response_json(response).await["code"], "MEDIA_TOO_LARGE");
}

#[tokio::test]
async fn thumbnail_is_generated_cached_and_session_scoped() {
    let (_tmp, state) = setup();
    let png = png_bytes(1200, 800);
    let media = response_json(upload(&state, "chat", "wide.png", "image/png", png).await).await;
    let id = media["media_id"].as_str().unwrap().to_owned();
    let path = Path(("chat".to_owned(), id.clone()));

    let response =
        handle_api_media_thumb(State(state.clone()), HeaderMap::new(), Path(path.clone())).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    let first = body_bytes(response).await;
    let decoded = image::load_from_memory(&first).unwrap();
    assert!(decoded.width() <= 512 && decoded.height() <= 512);

    // Second request is served from the cached derivative.
    let response = handle_api_media_thumb(State(state.clone()), HeaderMap::new(), path).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response).await, first);

    // Another session cannot fetch the thumbnail.
    let response = handle_api_media_thumb(
        State(state.clone()),
        HeaderMap::new(),
        Path(("other".to_owned(), id)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn documents_are_accepted_and_kept_verbatim() {
    let (_tmp, state) = setup();
    let text = b"hello media v2\n".to_vec();
    let media =
        response_json(upload(&state, "chat", "note.txt", "text/plain", text.clone()).await).await;
    assert_eq!(media["kind"], "document");
    assert_eq!(media["mime"], "text/plain");
    assert!(media.get("width").is_none());
    let id = media["media_id"].as_str().unwrap().to_owned();
    let response = handle_api_media_read(
        State(state.clone()),
        HeaderMap::new(),
        Path(("chat".to_owned(), id)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response).await, text);
}

#[tokio::test]
async fn upload_name_header_accepts_percent_encoded_utf8() {
    let (_tmp, state) = setup();
    // Header values must be visible ASCII, so the client percent-encodes the
    // display name; the stored label keeps the original characters.
    let media = response_json(
        upload(
            &state,
            "chat",
            "%E4%B8%AD%E6%96%87%20report.txt",
            "text/plain",
            b"hello\n".to_vec(),
        )
        .await,
    )
    .await;
    assert_eq!(media["name"], "中文 report.txt");
    assert_eq!(media["kind"], "document");
}

#[tokio::test]
async fn upload_without_session_persistence_reports_unsupported() {
    let mut state = test_state(Default::default());
    state.session_backend = None;
    let response = upload(&state, "chat", "a.png", "image/png", png_bytes(2, 2)).await;
    assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
    assert_eq!(response_json(response).await["code"], "MEDIA_UNSUPPORTED");
}

#[tokio::test]
async fn workspace_media_serves_snapshots_and_reports_gone_for_removed_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let config = clawseed_config::schema::Config {
        media: clawseed_config::schema::MediaConfig {
            snapshot_max_bytes: 16,
            ..Default::default()
        },
        ..Default::default()
    };
    let backend = Arc::new(
        SqliteSessionBackend::new(tmp.path())
            .unwrap()
            .with_media_config(tmp.path(), config.media.clone()),
    );
    backend
        .bind_session_user("gw_chat", crate::LOCAL_OWNER_USER_ID)
        .unwrap();
    backend
        .bind_session_user("gw_other", crate::LOCAL_OWNER_USER_ID)
        .unwrap();
    let mut state = test_state(config);
    state.session_backend = Some(backend.clone());
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();

    // Copy mode: the snapshot survives source removal.
    std::fs::write(ws.join("small.txt"), b"small\n").unwrap();
    let copied = backend
        .snapshot_workspace_file(
            "gw_chat",
            crate::LOCAL_OWNER_USER_ID,
            &ws,
            std::path::Path::new("small.txt"),
            None,
        )
        .unwrap();
    let response = handle_api_workspace_media_read(
        State(state.clone()),
        HeaderMap::new(),
        Path(("chat".to_owned(), copied.media_id.clone())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/plain");
    assert_eq!(body_bytes(response).await, b"small\n");
    std::fs::remove_file(ws.join("small.txt")).unwrap();
    let response = handle_api_workspace_media_read(
        State(state.clone()),
        HeaderMap::new(),
        Path(("chat".to_owned(), copied.media_id.clone())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    // Path mode: removal surfaces 410 MEDIA_PATH_UNAVAILABLE.
    std::fs::write(ws.join("big.txt"), vec![b'x'; 64]).unwrap();
    let path_mode = backend
        .snapshot_workspace_file(
            "gw_chat",
            crate::LOCAL_OWNER_USER_ID,
            &ws,
            std::path::Path::new("big.txt"),
            None,
        )
        .unwrap();
    assert!(path_mode.offloaded);
    let response = handle_api_workspace_media_read(
        State(state.clone()),
        HeaderMap::new(),
        Path(("chat".to_owned(), path_mode.media_id.clone())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response).await, vec![b'x'; 64]);
    std::fs::remove_file(ws.join("big.txt")).unwrap();
    let response = handle_api_workspace_media_read(
        State(state.clone()),
        HeaderMap::new(),
        Path(("chat".to_owned(), path_mode.media_id.clone())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::GONE);
    assert_eq!(
        response_json(response).await["code"],
        "MEDIA_PATH_UNAVAILABLE"
    );

    // Snapshots are session-scoped.
    let response = handle_api_workspace_media_read(
        State(state.clone()),
        HeaderMap::new(),
        Path(("other".to_owned(), copied.media_id)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

/// An unknown session must keep its SessionGone classification through the
/// upload boundary instead of being flattened into a 500 storage failure.
#[tokio::test]
async fn upload_to_unknown_session_reports_session_gone() {
    let (_tmp, state) = setup();
    let response = upload(&state, "missing", "cat.png", "image/png", png_bytes(4, 4)).await;
    assert_eq!(response.status(), StatusCode::GONE);
    assert_eq!(response_json(response).await["code"], "MEDIA_SESSION_GONE");
}
