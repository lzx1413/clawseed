//! Workspace registry API, session cwd binding and the delete transaction.

use super::*;
use crate::session_backend::SessionBackend;
use crate::session_sqlite::SqliteSessionBackend;
use crate::workspace_registry::{BindError, WorkspaceRegistry, resolve_session_workspace};
use axum::extract::Query;
use clawseed_api::provider::ChatMessage;
use clawseed_config::workspace::effective_workspace_roots;
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path as StdPath, PathBuf};

/// Production-like fixture: anchor workspace, SQLite session backend and a
/// persistent registry under `<anchor>/gateway/workspaces.json`.
fn fixture(tmp: &tempfile::TempDir) -> (AppState, PathBuf, Arc<SqliteSessionBackend>) {
    let anchor = tmp.path().join("anchor");
    std::fs::create_dir_all(&anchor).unwrap();
    let backend = Arc::new(SqliteSessionBackend::new(&anchor).unwrap());
    let config = clawseed_config::schema::Config {
        workspace_dir: anchor.clone(),
        ..Default::default()
    };
    let mut state = test_state(config);
    state.session_backend = Some(backend.clone());
    state.workspaces = Arc::new(Mutex::new(
        WorkspaceRegistry::load_or_init(&anchor, anchor.join("gateway").join("workspaces.json"))
            .unwrap(),
    ));
    (state, anchor.canonicalize().unwrap(), backend)
}

fn query(pairs: &[(&str, &str)]) -> Query<HashMap<String, String>> {
    Query(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
    )
}

async fn create_workspace(
    state: &AppState,
    path: &StdPath,
    title: Option<&str>,
) -> axum::response::Response {
    let mut body = json!({ "path": path.to_string_lossy() });
    if let Some(title) = title {
        body["title"] = json!(title);
    }
    handle_api_workspace_create(State(state.clone()), HeaderMap::new(), Json(body))
        .await
        .into_response()
}

async fn delete_session(
    state: &AppState,
    id: &str,
    purge_memory: bool,
) -> axum::response::Response {
    let params = if purge_memory {
        query(&[("purge_memory", "true")])
    } else {
        query(&[])
    };
    handle_api_session_delete(
        State(state.clone()),
        HeaderMap::new(),
        Path(id.to_string()),
        params,
    )
    .await
    .into_response()
}

fn bind(
    state: &AppState,
    backend: &SqliteSessionBackend,
    session_key: &str,
    workspace_id: Option<&str>,
    cwd: Option<&str>,
) -> Result<crate::workspace_registry::SessionWorkspace, BindError> {
    let roots = effective_workspace_roots(&state.config.lock());
    let registry = state.workspaces.lock();
    let dyn_backend: &dyn SessionBackend = backend;
    resolve_session_workspace(
        Some(dyn_backend),
        &registry,
        &roots,
        session_key,
        workspace_id,
        cwd,
    )
}

#[tokio::test]
async fn workspace_crud_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let (state, anchor, _backend) = fixture(&tmp);

    // The anchor is registered as the default entry and listed first.
    let list = response_json(
        handle_api_workspaces_list(State(state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    let default_id = list["workspaces"][0]["id"].as_str().unwrap().to_string();
    assert!(default_id.starts_with("ws_"));
    assert_eq!(
        list["workspaces"][0]["path"].as_str().unwrap(),
        anchor.to_string_lossy()
    );

    let project = anchor.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("keep.txt"), "data").unwrap();

    let created = response_json(create_workspace(&state, &project, Some("我的项目")).await).await;
    let id = created["workspace"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["workspace"]["title"], "我的项目");
    assert_eq!(
        created["workspace"]["path"].as_str().unwrap(),
        project.canonicalize().unwrap().to_string_lossy()
    );

    // Canonical duplicates return the existing entry instead of a new id.
    let again = response_json(create_workspace(&state, &project, None).await).await;
    assert_eq!(again["workspace"]["id"].as_str().unwrap(), id);

    // Rename touches the title only; the path is immutable.
    let renamed = response_json(
        handle_api_workspace_rename(
            State(state.clone()),
            HeaderMap::new(),
            Path(id.clone()),
            Json(json!({ "title": "  新名字  " })),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(renamed["workspace"]["title"], "新名字");
    assert_eq!(
        renamed["workspace"]["path"].as_str().unwrap(),
        project.canonicalize().unwrap().to_string_lossy()
    );

    // Unregistering leaves files on disk untouched.
    let deleted = response_json(
        handle_api_workspace_delete(State(state.clone()), HeaderMap::new(), Path(id.clone()))
            .await
            .into_response(),
    )
    .await;
    assert_eq!(deleted["deleted"], json!(true));
    assert!(project.join("keep.txt").exists());
    let list = response_json(
        handle_api_workspaces_list(State(state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    assert_eq!(list["workspaces"].as_array().unwrap().len(), 1);

    // The default entry cannot be removed; unknown ids are 404.
    let response = handle_api_workspace_delete(
        State(state.clone()),
        HeaderMap::new(),
        Path(default_id.clone()),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response_json(response).await["code"],
        json!("WORKSPACE_INVALID")
    );
    let response =
        handle_api_workspace_delete(State(state.clone()), HeaderMap::new(), Path(id.clone()))
            .await
            .into_response();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response_json(response).await["code"],
        json!("WORKSPACE_NOT_FOUND")
    );
}

#[tokio::test]
async fn workspace_create_rejects_invalid_and_forbidden_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let (state, anchor, _backend) = fixture(&tmp);

    // Missing / empty path.
    for body in [json!({}), json!({ "path": "   " })] {
        let response =
            handle_api_workspace_create(State(state.clone()), HeaderMap::new(), Json(body))
                .await
                .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            response_json(response).await["code"],
            json!("WORKSPACE_INVALID")
        );
    }

    // Non-existent directory.
    let response = create_workspace(&state, &anchor.join("missing"), None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response_json(response).await["code"],
        json!("WORKSPACE_INVALID")
    );

    // Outside the allowed roots (anchor only by default).
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let response = create_workspace(&state, &outside, None).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        response_json(response).await["code"],
        json!("WORKSPACE_FORBIDDEN")
    );

    // Internal state directories are forbidden even inside the roots.
    for name in ["gateway", "memory", "user_model", "cron"] {
        let internal = anchor.join(name);
        std::fs::create_dir_all(&internal).unwrap();
        let response = create_workspace(&state, &internal, None).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            response_json(response).await["code"],
            json!("WORKSPACE_FORBIDDEN")
        );
    }

    // A configured extra root widens registration.
    state.config.lock().gateway.workspace_roots = vec![outside.clone()];
    let created = response_json(create_workspace(&state, &outside, Some("外部")).await).await;
    assert_eq!(created["workspace"]["title"], "外部");
}

#[tokio::test]
async fn directories_browse_only_subdirectories_within_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let (state, anchor, _backend) = fixture(&tmp);
    std::fs::create_dir_all(anchor.join("zeta")).unwrap();
    std::fs::create_dir_all(anchor.join("alpha")).unwrap();
    std::fs::write(anchor.join("file.txt"), "x").unwrap();

    let body = response_json(
        handle_api_directories(
            State(state.clone()),
            HeaderMap::new(),
            query(&[("path", anchor.to_string_lossy().as_ref())]),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(body["path"].as_str().unwrap(), anchor.to_string_lossy());
    let names: Vec<&str> = body["directories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    // Sorted, directories only (gateway/ is internal state but still browsable).
    assert!(names.contains(&"alpha"));
    assert!(names.contains(&"zeta"));
    assert!(!names.contains(&"file.txt"));
    assert!(names.windows(2).all(|w| w[0] <= w[1]));

    // Missing path parameter.
    let response = handle_api_directories(State(state.clone()), HeaderMap::new(), query(&[]))
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // Outside the roots.
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let response = handle_api_directories(
        State(state.clone()),
        HeaderMap::new(),
        query(&[("path", outside.to_string_lossy().as_ref())]),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        response_json(response).await["code"],
        json!("WORKSPACE_FORBIDDEN")
    );
}

#[tokio::test]
async fn session_binding_is_write_once_and_validates_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let (state, anchor, backend) = fixture(&tmp);
    let project = anchor.join("project");
    let other = anchor.join("other");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let id = response_json(create_workspace(&state, &project, Some("项目")).await).await["workspace"]
        ["id"]
        .as_str()
        .unwrap()
        .to_string();
    let other_id =
        response_json(create_workspace(&state, &other, None).await).await["workspace"]["id"]
            .as_str()
            .unwrap()
            .to_string();

    // First bind by registry id.
    let bound = bind(&state, &backend, "gw_s1", Some(&id), None).unwrap();
    assert_eq!(bound.cwd, project.canonicalize().unwrap());
    assert_eq!(bound.workspace_id.as_deref(), Some(id.as_str()));
    assert_eq!(bound.title.as_deref(), Some("项目"));

    // Resume ignores a different id/cwd: the stored binding is authoritative.
    let resumed = bind(
        &state,
        &backend,
        "gw_s1",
        Some(&other_id),
        Some(other.to_string_lossy().as_ref()),
    )
    .unwrap();
    assert_eq!(resumed.cwd, project.canonicalize().unwrap());
    assert_eq!(resumed.workspace_id.as_deref(), Some(id.as_str()));
    assert_eq!(
        backend.get_session_workspace("gw_s1").unwrap(),
        Some((Some(id.clone()), Some(project.canonicalize().unwrap())))
    );

    // Binding by cwd alone resolves the registry id when registered.
    let by_cwd = bind(
        &state,
        &backend,
        "gw_s2",
        None,
        Some(project.to_string_lossy().as_ref()),
    )
    .unwrap();
    assert_eq!(by_cwd.workspace_id.as_deref(), Some(id.as_str()));

    // No id and no cwd → the default anchor workspace.
    let default = bind(&state, &backend, "gw_s3", None, None).unwrap();
    assert_eq!(default.cwd, anchor);
    assert_eq!(
        default.workspace_id.as_deref(),
        Some(state.workspaces.lock().list()[0].id.as_str())
    );

    // Conflicting id/cwd on first bind.
    let err = bind(
        &state,
        &backend,
        "gw_s4",
        Some(&id),
        Some(anchor.to_string_lossy().as_ref()),
    )
    .unwrap_err();
    assert_eq!(err.code(), "WORKSPACE_CONFLICT");

    // cwd outside the allowed roots.
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let err = bind(
        &state,
        &backend,
        "gw_s5",
        None,
        Some(outside.to_string_lossy().as_ref()),
    )
    .unwrap_err();
    assert_eq!(err.code(), "WORKSPACE_FORBIDDEN");

    // Unknown registry id.
    let err = bind(&state, &backend, "gw_s6", Some("ws_missing"), None).unwrap_err();
    assert_eq!(err.code(), "WORKSPACE_NOT_FOUND");

    // Rejected requests must not leave a binding behind.
    assert!(backend.get_session_workspace("gw_s4").unwrap().is_none());
    assert!(backend.get_session_workspace("gw_s5").unwrap().is_none());
}

#[tokio::test]
async fn binding_to_removed_directory_reports_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let (state, anchor, backend) = fixture(&tmp);
    let project = anchor.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let id = response_json(create_workspace(&state, &project, None).await).await["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    bind(&state, &backend, "gw_gone", Some(&id), None).unwrap();

    std::fs::remove_dir_all(&project).unwrap();
    let err = bind(&state, &backend, "gw_gone", None, None).unwrap_err();
    assert!(matches!(err, BindError::NotFound));
    assert_eq!(err.code(), "WORKSPACE_NOT_FOUND");
}

#[tokio::test]
async fn workspace_sessions_and_session_list_expose_binding() {
    let tmp = tempfile::tempdir().unwrap();
    let (state, anchor, backend) = fixture(&tmp);
    let project = anchor.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let created = response_json(create_workspace(&state, &project, Some("项目")).await).await;
    let id = created["workspace"]["id"].as_str().unwrap().to_string();
    let default_id = state.workspaces.lock().list()[0].id.clone();

    backend
        .append("gw_bound", &ChatMessage::user("hi"))
        .unwrap();
    bind(&state, &backend, "gw_bound", Some(&id), None).unwrap();
    // Legacy session without any binding.
    backend
        .append("gw_legacy", &ChatMessage::user("old"))
        .unwrap();

    let bound_list = response_json(
        handle_api_workspace_sessions(State(state.clone()), HeaderMap::new(), Path(id.clone()))
            .await
            .into_response(),
    )
    .await;
    let entries = bound_list["sessions"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["session_id"], json!("bound"));
    assert_eq!(entries[0]["workspace_id"].as_str().unwrap(), id);
    assert_eq!(entries[0]["workspace_title"], json!("项目"));
    assert_eq!(
        entries[0]["cwd"].as_str().unwrap(),
        project.canonicalize().unwrap().to_string_lossy()
    );

    // The default workspace also shows legacy sessions without a binding.
    let default_list = response_json(
        handle_api_workspace_sessions(
            State(state.clone()),
            HeaderMap::new(),
            Path(default_id.clone()),
        )
        .await
        .into_response(),
    )
    .await;
    let ids: Vec<&str> = default_list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["session_id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"legacy"));
    assert!(!ids.contains(&"bound"));

    // GET /api/sessions carries the same optional fields.
    let all = response_json(
        handle_api_sessions_list(State(state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    let bound = all["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == json!("bound"))
        .unwrap();
    assert_eq!(bound["workspace_title"], json!("项目"));
    let legacy = all["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == json!("legacy"))
        .unwrap();
    assert!(legacy.get("workspace_id").is_none());
    assert!(legacy.get("cwd").is_none());

    // Unknown workspace id.
    let response = handle_api_workspace_sessions(
        State(state.clone()),
        HeaderMap::new(),
        Path("ws_missing".to_string()),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response_json(response).await["code"],
        json!("WORKSPACE_NOT_FOUND")
    );
}

#[tokio::test]
async fn session_delete_is_idempotent_and_blocks_late_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let (state, _anchor, backend) = fixture(&tmp);
    backend
        .append("gw_del", &ChatMessage::user("hello"))
        .unwrap();
    backend
        .append("gw_mem", &ChatMessage::user("memory"))
        .unwrap();

    let body = response_json(delete_session(&state, "del", false).await).await;
    assert_eq!(body["deleted"], json!(true));
    assert_eq!(body["session_id"], json!("del"));
    assert!(backend.is_session_deleted("gw_del").unwrap());

    // Repeated deletes stay successful (tombstone retained).
    let body = response_json(delete_session(&state, "del", false).await).await;
    assert_eq!(body["deleted"], json!(true));

    // Late writes from an in-flight turn are rejected.
    let err = backend
        .append("gw_del", &ChatMessage::assistant("late"))
        .unwrap_err();
    assert!(err.to_string().contains("SESSION_DELETING"));

    // Transcript endpoint reports the session as gone.
    let response = handle_api_session_messages(
        State(state.clone()),
        HeaderMap::new(),
        Path("del".to_string()),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response_json(response).await["code"],
        json!("SESSION_NOT_FOUND")
    );

    // Deleted sessions disappear from the list.
    let all = response_json(
        handle_api_sessions_list(State(state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    assert!(
        !all["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["session_id"] == json!("del"))
    );

    // purge_memory=true is best-effort: an unsupported memory backend must not
    // fail the delete transaction.
    let body = response_json(delete_session(&state, "mem", true).await).await;
    assert_eq!(body["deleted"], json!(true));

    // Unknown session.
    let response = delete_session(&state, "missing", false).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response_json(response).await["code"],
        json!("SESSION_NOT_FOUND")
    );
}

#[tokio::test]
async fn session_metadata_patch_updates_list_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let (state, _anchor, backend) = fixture(&tmp);
    backend
        .append("gw_meta", &ChatMessage::user("hello"))
        .unwrap();

    let response = handle_api_session_patch(
        State(state.clone()),
        HeaderMap::new(),
        Path("meta".to_string()),
        Json(json!({
            "name": " Renamed ",
            "archived": true,
            "pinned": true,
        })),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["session_id"], json!("meta"));
    assert_eq!(body["name"], json!("Renamed"));
    assert_eq!(body["archived"], json!(true));
    assert_eq!(body["pinned"], json!(true));

    let list = response_json(
        handle_api_sessions_list(State(state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    let entry = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["session_id"] == json!("meta"))
        .unwrap();
    assert_eq!(entry["name"], json!("Renamed"));
    assert_eq!(entry["archived"], json!(true));
    assert_eq!(entry["pinned"], json!(true));

    // Partial update clears archived and leaves other metadata untouched.
    let response = handle_api_session_patch(
        State(state.clone()),
        HeaderMap::new(),
        Path("meta".to_string()),
        Json(json!({"archived": false})),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["archived"], json!(false));
    assert!(body.get("pinned").is_none());
    let list = response_json(
        handle_api_sessions_list(State(state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    let entry = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["session_id"] == json!("meta"))
        .unwrap();
    assert_eq!(entry["archived"], json!(false));
    assert_eq!(entry["pinned"], json!(true));

    // Validation and missing session errors.
    for body in [json!({}), json!({"name": "  "}), json!({"archived": "yes"})] {
        let response = handle_api_session_patch(
            State(state.clone()),
            HeaderMap::new(),
            Path("meta".to_string()),
            Json(body),
        )
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let missing = handle_api_session_patch(
        State(state.clone()),
        HeaderMap::new(),
        Path("missing".to_string()),
        Json(json!({"archived": true})),
    )
    .await
    .into_response();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    // task_bound marks scheduled-task ownership and rejects archive=true.
    let response = handle_api_session_patch(
        State(state.clone()),
        HeaderMap::new(),
        Path("meta".to_string()),
        Json(json!({"task_bound": true})),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let conflict = handle_api_session_patch(
        State(state.clone()),
        HeaderMap::new(),
        Path("meta".to_string()),
        Json(json!({"task_bound": true, "archived": true})),
    )
    .await
    .into_response();
    assert_eq!(conflict.status(), StatusCode::BAD_REQUEST);
    let list = response_json(
        handle_api_sessions_list(State(state.clone()), HeaderMap::new())
            .await
            .into_response(),
    )
    .await;
    let entry = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["session_id"] == json!("meta"))
        .unwrap();
    assert_eq!(entry["task_bound"], json!(true));

    // Tombstoned sessions cannot be patched.
    assert!(backend.delete_session("gw_meta").unwrap());
    let deleted = handle_api_session_patch(
        State(state.clone()),
        HeaderMap::new(),
        Path("meta".to_string()),
        Json(json!({"archived": true})),
    )
    .await
    .into_response();
    assert_eq!(deleted.status(), StatusCode::NOT_FOUND);
}
