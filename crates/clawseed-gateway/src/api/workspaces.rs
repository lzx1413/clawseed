//! Workspace registry REST API and directory browsing.
//!
//! Workspaces are user project directories registered against the anchor
//! (`config.workspace_dir`). Sessions bind their tool cwd to a workspace;
//! internal state always stays in the anchor.

use super::{AppState, require_auth};
use crate::workspace_registry::RegistryError;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json},
};
use clawseed_config::workspace::{
    Workspace, canonical_workspace_path, effective_workspace_roots, path_within_roots,
};
use std::collections::HashMap;

/// Maximum directory entries returned by GET /api/directories.
const MAX_DIRECTORY_ENTRIES: usize = 500;

fn registry_error(e: RegistryError) -> axum::response::Response {
    let status = match &e {
        RegistryError::NotFound => StatusCode::NOT_FOUND,
        RegistryError::Invalid(_) => StatusCode::BAD_REQUEST,
        RegistryError::Forbidden => StatusCode::FORBIDDEN,
        RegistryError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (
        status,
        Json(serde_json::json!({"error": e.to_string(), "code": e.code()})),
    )
        .into_response()
}

pub(super) fn workspace_json(ws: &Workspace) -> serde_json::Value {
    serde_json::json!({
        "id": ws.id,
        "path": ws.path.to_string_lossy(),
        "title": ws.title,
        "created_at": ws.created_at.to_rfc3339(),
        "updated_at": ws.updated_at.to_rfc3339(),
    })
}

/// GET /api/workspaces — list registered workspaces (default first).
pub async fn handle_api_workspaces_list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let workspaces = state.workspaces.lock().list();
    let entries: Vec<serde_json::Value> = workspaces.iter().map(workspace_json).collect();
    Json(serde_json::json!({ "workspaces": entries })).into_response()
}

/// POST /api/workspaces — register a directory `{"path", "title"?}`.
/// Canonical duplicates return the existing entry.
pub async fn handle_api_workspace_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(path) = body["path"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "path is required",
                "code": "WORKSPACE_INVALID",
            })),
        )
            .into_response();
    };
    let roots = effective_workspace_roots(&state.config.lock());
    let result =
        state
            .workspaces
            .lock()
            .create(std::path::Path::new(path), body["title"].as_str(), &roots);
    match result {
        Ok(ws) => Json(serde_json::json!({ "workspace": workspace_json(&ws) })).into_response(),
        Err(e) => registry_error(e),
    }
}

/// PATCH /api/workspaces/{id} — rename `{"title"}`.
pub async fn handle_api_workspace_rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(title) = body["title"].as_str() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "title is required",
                "code": "WORKSPACE_INVALID",
            })),
        )
            .into_response();
    };
    match state.workspaces.lock().rename(&id, title) {
        Ok(ws) => Json(serde_json::json!({ "workspace": workspace_json(&ws) })).into_response(),
        Err(e) => registry_error(e),
    }
}

/// DELETE /api/workspaces/{id} — unregister only; files and session bindings
/// on disk are untouched. The default workspace cannot be removed.
pub async fn handle_api_workspace_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    match state.workspaces.lock().delete(&id) {
        Ok(true) => Json(serde_json::json!({ "deleted": true })).into_response(),
        Ok(false) => registry_error(RegistryError::NotFound),
        Err(e) => registry_error(e),
    }
}

/// GET /api/workspaces/{id}/sessions — sessions bound to a workspace.
/// The default workspace also includes legacy sessions without a binding.
pub async fn handle_api_workspace_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(ref backend) = state.session_backend else {
        return Json(serde_json::json!({ "sessions": [] })).into_response();
    };
    let (workspace, is_default) = {
        let registry = state.workspaces.lock();
        (registry.get(&id), registry.is_default(&id))
    };
    let Some(workspace) = workspace else {
        return registry_error(RegistryError::NotFound);
    };
    let snapshots = state.session_runtimes.snapshots().await;
    let sessions: Vec<serde_json::Value> = backend
        .list_sessions_with_metadata()
        .iter()
        .filter(|meta| {
            meta.workspace_id.as_deref() == Some(workspace.id.as_str())
                || (is_default && meta.workspace_id.is_none())
        })
        .filter_map(|meta| {
            let (runtime_state, turn_id): (Option<String>, Option<String>) =
                if let Some(snapshot) = snapshots.get(&meta.key) {
                    (Some(snapshot.state.clone()), snapshot.turn_id.clone())
                } else {
                    match backend.get_session_state(&meta.key) {
                        Ok(Some(ss)) => (Some(ss.state), ss.turn_id),
                        _ => (None, None),
                    }
                };
            super::sessions::session_entry_json(
                meta,
                Some(&workspace.title),
                runtime_state.as_deref().unwrap_or("idle"),
                turn_id.as_deref(),
            )
        })
        .collect();
    Json(serde_json::json!({ "sessions": sessions })).into_response()
}

/// GET /api/directories?path= — browse subdirectories for the workspace
/// picker. Only directories within the allowed roots are returned, capped
/// at 500 entries; symlinked entries escaping the roots are skipped.
pub async fn handle_api_directories(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }
    let Some(path) = params
        .get("path")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "path is required",
                "code": "WORKSPACE_INVALID",
            })),
        )
            .into_response();
    };
    let canonical = match canonical_workspace_path(std::path::Path::new(path)) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": format!("invalid path: {e}"),
                    "code": "WORKSPACE_INVALID",
                })),
            )
                .into_response();
        }
    };
    let roots = effective_workspace_roots(&state.config.lock());
    if !path_within_roots(&canonical, &roots) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "path is outside the allowed roots",
                "code": "WORKSPACE_FORBIDDEN",
            })),
        )
            .into_response();
    }
    let entries = match std::fs::read_dir(&canonical) {
        Ok(entries) => entries,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": format!("cannot read directory: {e}"),
                    "code": "WORKSPACE_INVALID",
                })),
            )
                .into_response();
        }
    };
    let mut directories = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        // Resolve symlinks so entries escaping the roots are not offered.
        let Ok(target) = entry.path().canonicalize() else {
            continue;
        };
        if !target.is_dir() || !path_within_roots(&target, &roots) {
            continue;
        }
        directories.push(serde_json::json!({
            "name": entry.file_name().to_string_lossy(),
            "path": target.to_string_lossy(),
        }));
    }
    directories.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or("")
            .cmp(b["name"].as_str().unwrap_or(""))
    });
    directories.truncate(MAX_DIRECTORY_ENTRIES);
    Json(serde_json::json!({
        "path": canonical.to_string_lossy(),
        "directories": directories,
    }))
    .into_response()
}
