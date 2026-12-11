use super::*;
use crate::session_backend::SessionBackend;
use crate::session_sqlite::SqliteSessionBackend;
use clawseed_agent::context::AgentToolContext;
use clawseed_api::provider::ChatMessage;
use clawseed_api::tool::ToolPresentation;
use clawseed_api::user_profile::UserContext;
use clawseed_tools::plugins::PluginMediaStore;
use serde_json::json;

fn context(root: &std::path::Path, id: &str) -> AgentToolContext {
    AgentToolContext::new(
        root.into(),
        Some(UserContext {
            user_id: crate::LOCAL_OWNER_USER_ID.into(),
            session_id: Some(id.into()),
            persona_id: None,
        }),
        None,
        None,
        vec![],
    )
}

fn media(path: &str, kind: &str, mime: &str) -> ToolPresentation {
    serde_json::from_value(
        json!({"version":1,"blocks":[{"type":kind,"media":{"mime_type":mime,"path":path}}]}),
    )
    .unwrap()
}

#[tokio::test]
async fn session_assets_preserve_each_turn_after_restart_and_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let backend = SqliteSessionBackend::new(root).unwrap();
    let mut expected = Vec::new();
    for (index, id) in ["chat", "chat", "task"].into_iter().enumerate() {
        let key = format!("gw_{id}");
        backend
            .bind_session_user(&key, crate::LOCAL_OWNER_USER_ID)
            .unwrap();
        let img = image::RgbImage::new(2 + index as u32, 3);
        img.save(root.join("output.png")).unwrap();
        let mut p = media("output.png", "image", "image/png");
        backend
            .snapshot(&context(root, id), root, true, &mut p)
            .await
            .unwrap();
        backend
            .append(&key, &ChatMessage::assistant("done"))
            .unwrap();
        backend.set_last_assistant_presentation(&key, &p).unwrap();
        expected.push((key, p, std::fs::read(root.join("output.png")).unwrap()));
    }
    drop(backend);
    let backend = SqliteSessionBackend::new(root).unwrap();
    for (i, (key, p, bytes)) in expected.iter().enumerate() {
        let msgs = backend.load_with_presentations(key);
        assert_eq!(
            msgs[if i == 1 { 1 } else { 0 }].presentation.as_ref(),
            Some(p)
        );
        let value = serde_json::to_value(p).unwrap();
        let m = &value["blocks"][0]["media"];
        assert!(m.get("path").is_none());
        let (mut file, mime) = backend
            .open_asset(
                key,
                crate::LOCAL_OWNER_USER_ID,
                m["asset_id"].as_str().unwrap(),
            )
            .unwrap();
        assert_eq!(mime, "image/png");
        let mut actual = vec![];
        std::io::Read::read_to_end(&mut file, &mut actual).unwrap();
        assert_eq!(&actual, bytes);
    }
    backend.delete_session("gw_chat").unwrap();
    assert_eq!(
        std::fs::read_dir(root.join("gateway/assets"))
            .unwrap()
            .count(),
        1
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
    std::fs::write(root.join("out.mp4"), &bytes).unwrap();
    let ctx = context(root, "chat");
    let mut p = media("out.mp4", "video", "video/mp4");
    assert!(backend.snapshot(&ctx, root, false, &mut p).await.is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.parent().unwrap(), root.join("outside")).unwrap();
        assert!(
            backend
                .snapshot(
                    &ctx,
                    root,
                    true,
                    &mut media("outside/file", "video", "video/mp4")
                )
                .await
                .is_err()
        );
    }
    assert!(
        backend
            .snapshot(
                &ctx,
                root,
                true,
                &mut media("../out.mp4", "video", "video/mp4")
            )
            .await
            .is_err()
    );
    assert!(
        backend
            .snapshot(
                &ctx,
                root,
                true,
                &mut media("out.mp4", "video", "video/webm")
            )
            .await
            .is_err()
    );
    backend.snapshot(&ctx, root, true, &mut p).await.unwrap();
    let id = serde_json::to_value(&p).unwrap()["blocks"][0]["media"]["asset_id"]
        .as_str()
        .unwrap()
        .to_owned();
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
async fn uploaded_png_is_read_by_cetp_and_returned_as_a_session_asset() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let backend = Arc::new(SqliteSessionBackend::new(root).unwrap());
    let owner = crate::LOCAL_OWNER_USER_ID;
    backend.bind_session_user("gw_chat", owner).unwrap();
    backend.bind_session_user("gw_other", owner).unwrap();
    let mut state = test_state(Default::default());
    state.session_backend = Some(backend.clone());
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(2, 3)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let response = handle_api_image_upload(
        State(state),
        HeaderMap::new(),
        Path("chat".into()),
        png.get_ref().clone().into(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let id = response_json(response).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        backend
            .resolve_images("gw_other", owner, std::slice::from_ref(&id))
            .is_err()
    );
    let images = backend.resolve_images("gw_chat", owner, &[id]).unwrap();
    let plugin = root.join(".clawseed/plugins/image.probe");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(plugin.join("manifest.json"), json!({
        "schema_version":1,"plugin_id":"image.probe","name":"Image probe","version":"1",
        "entry":"probe.py","protocol":{"versions":[2],"transport":"stdio"},
        "runtime":{"language":"python","components":["python"]},"permissions":{"workspace":"write"}
    }).to_string()).unwrap();
    fs::write(plugin.join("probe.py"), r#"import json, sys, struct, zlib
from pathlib import Path
for line in sys.stdin:
    req = json.loads(line)
    method = req["method"]
    if method == "execute_tool":
        params = req["params"]
        assert params["attachments"] == params["context"]["attachments"]
        raw = Path(params["attachments"][0]["path"]).read_bytes()
        width, height = struct.unpack(">II", raw[16:24])
        offset, compressed = 8, bytearray()
        while offset < len(raw):
            length, kind = struct.unpack(">I4s", raw[offset:offset+8])
            if kind == b"IDAT":
                compressed.extend(raw[offset+8:offset+8+length])
            offset += 12 + length
        assert len(zlib.decompress(compressed)) == height * (1 + width * 3)
        Path("/workspace/result.png").write_bytes(raw)
        data = {"output":f"{width}x{height}", "presentation":{"version":1,"blocks":[{"type":"image","media":{"path":"result.png","mime_type":"image/png"}}]}}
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
    let tools = clawseed_tools::plugins::load_plugin_tools_with_media_store(
        root,
        &config,
        Some(backend.clone()),
        &[],
    )
    .await;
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
        images,
    );
    let result = tools[0].tool.execute(json!({}), &ctx).await.unwrap();
    assert_eq!(result.output, "2x3");
    let value = serde_json::to_value(result.presentation.unwrap()).unwrap();
    let asset = value["blocks"][0]["media"]["asset_id"].as_str().unwrap();
    let (mut file, _) = backend.open_asset("gw_chat", owner, asset).unwrap();
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes).unwrap();
    assert_eq!(bytes, png.into_inner());
    assert_eq!(
        fs::read_dir(plugin.join(".clawseed-input"))
            .unwrap()
            .count(),
        0
    );
}
