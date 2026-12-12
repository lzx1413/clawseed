use super::*;
use crate::session_backend::SessionBackend;
use crate::session_sqlite::SqliteSessionBackend;
use clawseed_agent::context::AgentToolContext;
use clawseed_api::provider::{ChatMessage, ImageAttachment};
use clawseed_api::tool::ToolPresentation;
use clawseed_api::user_profile::UserContext;
use serde_json::json;

/// A presentation v2 media card referencing an admitted workspace snapshot.
fn v2_media_presentation(media: &clawseed_api::media::MediaRef) -> ToolPresentation {
    serde_json::from_value(json!({
        "version": 2,
        "blocks": [{
            "type": "media",
            "kind": media.kind.as_str(),
            "items": [{
                "media_id": media.media_id,
                "mime": media.mime,
                "bytes": media.bytes,
                "name": media.name
            }]
        }]
    }))
    .unwrap()
}

#[tokio::test]
async fn workspace_media_presentations_survive_restart_and_session_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = crate::LOCAL_OWNER_USER_ID;
    let backend = SqliteSessionBackend::new(root).unwrap();
    let mut expected = Vec::new();
    for (index, id) in ["chat", "chat", "task"].into_iter().enumerate() {
        let key = format!("gw_{id}");
        backend.bind_session_user(&key, owner).unwrap();
        let img = image::RgbImage::new(2 + index as u32, 3);
        img.save(root.join("output.png")).unwrap();
        let bytes = std::fs::read(root.join("output.png")).unwrap();
        let media = backend
            .snapshot_workspace_file(&key, owner, root, std::path::Path::new("output.png"), None)
            .unwrap();
        let presentation = v2_media_presentation(&media);
        backend
            .append(&key, &ChatMessage::assistant("done"))
            .unwrap();
        backend
            .set_last_assistant_presentation(&key, &presentation)
            .unwrap();
        expected.push((key, presentation, media.media_id, bytes));
    }
    drop(backend);
    let backend = SqliteSessionBackend::new(root).unwrap();
    for (i, (key, presentation, media_id, bytes)) in expected.iter().enumerate() {
        let msgs = backend.load_with_presentations(key);
        assert_eq!(
            msgs[if i == 1 { 1 } else { 0 }].presentation.as_ref(),
            Some(presentation)
        );
        // Clients only ever see an opaque id, never a server-local path.
        let value = serde_json::to_value(presentation).unwrap();
        assert!(value["blocks"][0]["items"][0].get("path").is_none());
        let (mut file, media) = backend.open_workspace_media(key, owner, media_id).unwrap();
        assert_eq!(media.mime, "image/png");
        let mut actual = vec![];
        std::io::Read::read_to_end(&mut file, &mut actual).unwrap();
        assert_eq!(&actual, bytes);
    }
    backend.delete_session("gw_chat").unwrap();
    let error = backend
        .open_workspace_media("gw_chat", owner, &expected[0].2)
        .unwrap_err();
    assert_eq!(error.code(), "MEDIA_SESSION_GONE");
    assert!(
        backend
            .open_workspace_media("gw_task", owner, &expected[2].2)
            .is_ok()
    );
}

#[tokio::test]
async fn session_assets_http_range_auth_and_registration() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let backend = Arc::new(SqliteSessionBackend::new(root).unwrap());
    backend
        .bind_session_user("gw_chat", crate::LOCAL_OWNER_USER_ID)
        .unwrap();
    let mut bytes = vec![0; 6 * 1024 * 1024];
    bytes[4..8].copy_from_slice(b"ftyp");
    let tail = bytes.len() - 2;
    bytes[tail..].copy_from_slice(b"ok");
    // The legacy asset endpoint is fed by the legacy byte store; plugin media
    // now goes through the content-addressed store instead.
    let (id, mime) = backend
        .store_media_bytes(
            "gw_chat",
            crate::LOCAL_OWNER_USER_ID,
            "video",
            Some("video/mp4"),
            &bytes,
        )
        .unwrap();
    assert_eq!(mime, "video/mp4");
    let mut state = test_state(Default::default());
    state.session_backend = Some(backend);
    let path = Path(("chat".to_owned(), id.clone()));
    let mut headers = HeaderMap::new();
    headers.insert("range", "bytes=-2".parse().unwrap());
    let response =
        handle_api_asset_read(State(state.clone()), headers.clone(), Path(path.clone())).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        response.headers()["content-range"],
        format!(
            "bytes {}-{}/{}",
            bytes.len() - 2,
            bytes.len() - 1,
            bytes.len()
        )
    );
    assert_eq!(response.headers()["content-length"], "2");
    assert_eq!(response.headers()["content-type"], "video/mp4");
    assert_eq!(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        b"ok"
    );
    headers.insert("range", "bytes=99999999-".parse().unwrap());
    assert_eq!(
        handle_api_asset_read(State(state.clone()), headers.clone(), Path(path.clone()))
            .await
            .status(),
        StatusCode::RANGE_NOT_SATISFIABLE
    );
    assert_eq!(
        handle_api_asset_read(
            State(state.clone()),
            HeaderMap::new(),
            Path(("other".into(), id))
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    state.pairing = Arc::new(PairingGuard::new(true, &[]));
    assert_eq!(
        handle_api_asset_read(State(state), HeaderMap::new(), path)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[test]
fn remote_media_bytes_are_saved_as_session_assets() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = SqliteSessionBackend::new(tmp.path()).unwrap();
    backend
        .bind_session_user("gw_remote", crate::LOCAL_OWNER_USER_ID)
        .unwrap();
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::new(2, 3))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();

    let (id, mime) = backend
        .store_media_bytes(
            "gw_remote",
            crate::LOCAL_OWNER_USER_ID,
            "image",
            Some("image/png"),
            &bytes,
        )
        .unwrap();
    assert!(id.starts_with("gateway_asset_"));
    assert_eq!(mime, "image/png");
    let (mut file, actual_mime) = backend
        .open_asset("gw_remote", crate::LOCAL_OWNER_USER_ID, &id)
        .unwrap();
    assert_eq!(actual_mime, "image/png");
    let mut saved = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut saved).unwrap();
    assert_eq!(saved, bytes);
}

#[tokio::test]
#[ignore = "requires CLAWSEED_PROOT_RUNTIME_DIR with Python"]
async fn session_media_is_read_by_cetp_and_returned_as_admitted_media() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let backend = Arc::new(SqliteSessionBackend::new(root).unwrap());
    let owner = crate::LOCAL_OWNER_USER_ID;
    backend.bind_session_user("gw_chat", owner).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(2, 3)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    let input = backend
        .admit_media_bytes("gw_chat", owner, Some("cat.png"), Some("image/png"), &png)
        .unwrap();
    let plugin = root.join(".clawseed/plugins/image.probe");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(
        plugin.join("manifest.json"),
        json!({
            "schema_version":1,"plugin_id":"image.probe","name":"Image probe","version":"1",
            "entry":"probe.py","media_contract":2,
            "protocol":{"versions":[2],"transport":"stdio"},
            "runtime":{"language":"python","components":["python"]},
            "permissions":{"workspace":"write","media":"read","network":"deny"}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(plugin.join("probe.py"), r#"import json, os, sys, struct, zlib
from pathlib import Path
for line in sys.stdin:
    req = json.loads(line)
    method = req["method"]
    if method == "execute_tool":
        params = req["params"]
        assert "attachments" not in params
        context = params["context"]
        raw = Path(context["media"][0]["path"]).read_bytes()
        width, height = struct.unpack(">II", raw[16:24])
        offset, compressed = 8, bytearray()
        while offset < len(raw):
            length, kind = struct.unpack(">I4s", raw[offset:offset+8])
            if kind == b"IDAT":
                compressed.extend(raw[offset+8:offset+8+length])
            offset += 12 + length
        assert len(zlib.decompress(compressed)) == height * (1 + width * 3)
        out = Path(context["output_dir"])
        (out / "result.png").write_bytes(raw)
        data = {
            "output": f"{width}x{height}",
            "media": [{"key":"result","kind":"image","root":"out","path":"result.png","mime_type":"image/png"}],
            "presentation": {"version":2,"blocks":[{"type":"media","kind":"image","items":[{"media_key":"result"}]}]},
        }
    elif method == "negotiate":
        data = {"selected_version":2,"session_token":"test"}
    elif method == "get_provider_info":
        data = {"provider_id":"image.probe"}
    else:
        data = {"tools":[{"name":"read","description":"Read PNG","parameters":{"type":"object"}}]}
    print(json.dumps({"id":req["id"],"status":"success","data":data}),flush=True)
"#).unwrap();
    let config = clawseed_config::schema::PluginsConfig {
        enabled: true,
        ..Default::default()
    };
    let tools = clawseed_tools::plugins::load_plugin_tools_with_mounts(root, &config, &[]).await;
    assert_eq!(tools.len(), 1);
    let ctx = AgentToolContext::new(
        root.into(),
        Some(UserContext {
            user_id: owner.into(),
            session_id: Some("chat".into()),
            persona_id: None,
        }),
        None,
        None,
        vec![ImageAttachment {
            id: input.media_id.clone(),
            mime_type: "image/png".into(),
            size_bytes: png.len() as u64,
            width: 2,
            height: 3,
            resolved_path: None,
        }],
    )
    .with_media_admitter(Some(Arc::new(crate::media::SessionMediaAdmitter::new(
        backend.clone(),
        "gw_chat".into(),
        owner.into(),
        root.to_path_buf(),
    ))));
    let result = tools[0].tool.execute(json!({}), &ctx).await.unwrap();
    assert_eq!(result.output, "2x3");
    assert_eq!(result.media.len(), 1);
    let value = serde_json::to_value(result.presentation.unwrap()).unwrap();
    assert_eq!(
        value["blocks"][0]["items"][0]["media_id"].as_str().unwrap(),
        result.media[0].media_id
    );
    assert!(value["blocks"][0]["items"][0].get("media_key").is_none());
    let (mut file, _) = backend
        .open_media("gw_chat", owner, &result.media[0].media_id)
        .unwrap();
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes).unwrap();
    assert_eq!(bytes, png);
    assert!(!plugin.join(".clawseed-input").exists());
}
