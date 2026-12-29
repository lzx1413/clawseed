use super::{AppState, require_auth};
use crate::session_runtime::DeleteOutcome;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json},
};
use std::collections::HashMap;

/// GET /api/sessions — list gateway sessions
pub async fn handle_api_sessions_list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let Some(ref backend) = state.session_backend else {
        return Json(serde_json::json!({
            "sessions": [],
            "message": "Session persistence is disabled"
        }))
        .into_response();
    };

    let all_metadata = backend.list_sessions_with_metadata();
    let snapshots = state.session_runtimes.snapshots().await;
    let registry = state.workspaces.lock();
    let gw_sessions: Vec<serde_json::Value> = all_metadata
        .iter()
        .filter_map(|meta| {
            let title = meta
                .workspace_id
                .as_deref()
                .and_then(|id| registry.get(id))
                .or_else(|| meta.cwd.as_deref().and_then(|p| registry.find_by_path(p)))
                .map(|w| w.title);
            let (runtime_state, turn_id): (Option<String>, Option<String>) =
                if let Some(snapshot) = snapshots.get(&meta.key) {
                    (Some(snapshot.state.clone()), snapshot.turn_id.clone())
                } else {
                    match backend.get_session_state(&meta.key) {
                        Ok(Some(ss)) => (Some(ss.state), ss.turn_id),
                        _ => (None, None),
                    }
                };
            session_entry_json(
                meta,
                title.as_deref(),
                runtime_state.as_deref().unwrap_or("idle"),
                turn_id.as_deref(),
            )
        })
        .collect();

    Json(serde_json::json!({ "sessions": gw_sessions })).into_response()
}

/// Build one `/api/sessions` list entry. Returns None for non-gateway keys.
pub(super) fn session_entry_json(
    meta: &crate::session_backend::SessionMetadata,
    workspace_title: Option<&str>,
    state: &str,
    turn_id: Option<&str>,
) -> Option<serde_json::Value> {
    let session_id = meta.key.strip_prefix("gw_")?;
    let mut entry = serde_json::json!({
        "session_id": session_id,
        "created_at": meta.created_at.to_rfc3339(),
        "last_activity": meta.last_activity.to_rfc3339(),
        "message_count": meta.message_count,
        "state": state,
        "running": state == "running",
    });
    if let Some(turn_id) = turn_id {
        entry["turn_id"] = serde_json::Value::String(turn_id.to_string());
    }
    if let Some(name) = &meta.name {
        entry["name"] = serde_json::Value::String(name.clone());
    }
    if let Some(persona) = &meta.persona {
        entry["persona"] = serde_json::Value::String(persona.clone());
    }
    if let Some(workspace_id) = &meta.workspace_id {
        entry["workspace_id"] = serde_json::Value::String(workspace_id.clone());
    }
    if let Some(cwd) = &meta.cwd {
        entry["cwd"] = serde_json::Value::String(cwd.to_string_lossy().into_owned());
    }
    if let Some(title) = workspace_title {
        entry["workspace_title"] = serde_json::Value::String(title.to_string());
    }
    entry["archived"] = serde_json::Value::Bool(meta.archived_at.is_some());
    entry["pinned"] = serde_json::Value::Bool(meta.pinned_at.is_some());
    entry["task_bound"] = serde_json::Value::Bool(meta.task_bound);
    Some(entry)
}

/// GET /api/sessions/{id}/messages — load persisted gateway WebSocket chat transcript
pub async fn handle_api_session_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let Some(ref backend) = state.session_backend else {
        return Json(serde_json::json!({
            "session_id": id,
            "messages": [],
            "session_persistence": false,
        }))
        .into_response();
    };

    let session_key = format!("gw_{id}");
    if backend
        .get_session_user(&session_key)
        .ok()
        .flatten()
        .is_some_and(|owner| owner != crate::LOCAL_OWNER_USER_ID)
    {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error":"Session belongs to another user"})),
        )
            .into_response();
    }
    if backend.is_session_deleted(&session_key).unwrap_or(false) {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "Session not found",
                "code": "SESSION_NOT_FOUND",
            })),
        )
            .into_response();
    }
    let msgs = backend.load_with_presentations(&session_key);
    let messages: Vec<serde_json::Value> = msgs
        .into_iter()
        .map(|m| {
            serde_json::json!({
                "id": m.id,
                "role": m.role,
                "content": m.content,
                "presentation": m.presentation,
                "metrics": m.metrics,
                "attachments": m.attachments,
                "media": m.media,
                "timeline": m.timeline,
                "turn_id": m.turn_id,
                "status": m.status,
            })
        })
        .collect();

    Json(serde_json::json!({
        "session_id": id,
        "messages": messages,
        "history_version": backend.history_version(&session_key),
        "session_persistence": true,
    }))
    .into_response()
}

/// DELETE /api/sessions/{id} — delete a gateway session.
///
/// Deletion is a tombstone transaction, not a bare row delete:
/// 1. mark the tombstone so late writes from an in-flight turn fail;
/// 2. cancel any running turn and wait for the session actor queue so no
///    turn is mid-write while data is purged;
/// 3. purge transcript/persona/compaction/media, optionally session memory;
/// 4. reclaim orphaned image files.
///
/// `?purge_memory=true` also removes memories scoped to this session.
/// Repeated deletes are idempotent. A busy session returns 409 SESSION_BUSY
/// with the tombstone retained so the client can retry.
pub async fn handle_api_session_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let Some(ref backend) = state.session_backend else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "Session persistence is disabled"})),
        )
            .into_response();
    };

    let session_key = format!("gw_{id}");
    if backend
        .get_session_user(&session_key)
        .ok()
        .flatten()
        .is_some_and(|owner| owner != crate::LOCAL_OWNER_USER_ID)
    {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error":"Session belongs to another user"})),
        )
            .into_response();
    }

    // 1. Tombstone first: every subsequent mutator rejects this session.
    match backend.mark_session_deleted(&session_key) {
        Ok(true) => {}
        Ok(false) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({
                    "error": "Session not found",
                    "code": "SESSION_NOT_FOUND",
                })),
            )
                .into_response();
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": format!("Failed to delete session: {e}")})),
            )
                .into_response();
        }
    }

    // 2. Delegate to the live runtime when present: cancel any running turn,
    //    wait for TurnFinished, then purge data. Without a runtime, use the
    //    session actor queue as a write barrier for any legacy in-flight writer.
    if let Some(runtime) = state.session_runtimes.get(&session_key) {
        match runtime.delete().await {
            DeleteOutcome::Deleted => {}
            DeleteOutcome::Failed(error) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(
                        serde_json::json!({"error": format!("Failed to delete session: {error}")}),
                    ),
                )
                    .into_response();
            }
            DeleteOutcome::Busy => {
                return (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({
                        "error": "Session is deleting; retry shortly",
                        "code": "SESSION_DELETING",
                    })),
                )
                    .into_response();
            }
        }
    } else {
        let _guard = match state.session_queue.acquire(&session_key).await {
            Ok(guard) => guard,
            Err(e) => {
                tracing::warn!(session_key, error = %e, "session delete busy");
                return (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({
                        "error": "Session is busy; retry shortly",
                        "code": "SESSION_BUSY",
                    })),
                )
                    .into_response();
            }
        };
        if let Err(e) = backend.purge_session_data(&session_key) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": format!("Failed to delete session: {e}")})),
            )
                .into_response();
        }
    }

    let purge_memory = params
        .get("purge_memory")
        .is_some_and(|v| v == "true" || v == "1");
    if purge_memory {
        // Memory rows are scoped by the raw session id (no gw_ prefix).
        match state.mem.purge_session(&id).await {
            Ok(count) => tracing::info!(session_key, count, "session memory purged"),
            Err(e) => tracing::warn!(session_key, %e, "session memory purge failed"),
        }
    }

    // 4. Reclaim unreferenced media blobs.
    if let Err(error) = backend.cleanup_media() {
        tracing::warn!(%error, "Media blob cleanup failed");
    }
    Json(serde_json::json!({"deleted": true, "session_id": id})).into_response()
}

/// PATCH /api/sessions/{id} — partial metadata update (name, archived,
/// pinned). Purely organizational state; never touches the transcript.
pub async fn handle_api_session_patch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let Some(ref backend) = state.session_backend else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "Session persistence is disabled"})),
        )
            .into_response();
    };

    let session_key = format!("gw_{id}");
    if backend
        .get_session_user(&session_key)
        .ok()
        .flatten()
        .is_some_and(|owner| owner != crate::LOCAL_OWNER_USER_ID)
    {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error":"Session belongs to another user"})),
        )
            .into_response();
    }
    if !backend.list_sessions().contains(&session_key) {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "Session not found",
                "code": "SESSION_NOT_FOUND",
            })),
        )
            .into_response();
    }

    let has_name = body.get("name").is_some();
    let has_archived = body.get("archived").is_some();
    let has_pinned = body.get("pinned").is_some();
    let has_task_bound = body.get("task_bound").is_some();
    if !(has_name || has_archived || has_pinned || has_task_bound) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "at least one of name, archived, pinned, task_bound is required",
            })),
        )
            .into_response();
    }

    let name = if has_name {
        match body["name"].as_str().map(str::trim) {
            Some(name) if !name.is_empty() => Some(name.to_string()),
            _ => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"error": "name must be a non-empty string"})),
                )
                    .into_response();
            }
        }
    } else {
        None
    };
    let archived = if has_archived {
        match body["archived"].as_bool() {
            Some(value) => Some(value),
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"error": "archived must be a boolean"})),
                )
                    .into_response();
            }
        }
    } else {
        None
    };
    let pinned = if has_pinned {
        match body["pinned"].as_bool() {
            Some(value) => Some(value),
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"error": "pinned must be a boolean"})),
                )
                    .into_response();
            }
        }
    } else {
        None
    };

    let task_bound = if has_task_bound {
        match body["task_bound"].as_bool() {
            Some(value) => Some(value),
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"error": "task_bound must be a boolean"})),
                )
                    .into_response();
            }
        }
    } else {
        None
    };

    if archived == Some(true) {
        let is_task_bound = task_bound == Some(true)
            || backend
                .list_sessions_with_metadata()
                .iter()
                .find(|meta| meta.key == session_key)
                .is_some_and(|meta| meta.task_bound);
        if is_task_bound {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "scheduled-task sessions cannot be archived",
                })),
            )
                .into_response();
        }
    }

    let apply = || -> anyhow::Result<()> {
        if let Some(name) = &name {
            backend.set_session_name(&session_key, name)?;
        }
        if let Some(archived) = archived {
            backend.set_session_archived(&session_key, archived)?;
        }
        if let Some(pinned) = pinned {
            backend.set_session_pinned(&session_key, pinned)?;
        }
        if let Some(task_bound) = task_bound {
            backend.set_session_task_bound(&session_key, task_bound)?;
        }
        Ok(())
    };
    if let Err(e) = apply() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to update session: {e}")})),
        )
            .into_response();
    }

    let mut response = serde_json::json!({ "session_id": id });
    if let Some(name) = &name {
        response["name"] = serde_json::json!(name);
    }
    if let Some(archived) = archived {
        response["archived"] = serde_json::json!(archived);
    }
    if let Some(pinned) = pinned {
        response["pinned"] = serde_json::json!(pinned);
    }
    if let Some(task_bound) = task_bound {
        response["task_bound"] = serde_json::json!(task_bound);
    }
    Json(response).into_response()
}

/// PUT /api/sessions/{id} — rename a gateway session
pub async fn handle_api_session_rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let Some(ref backend) = state.session_backend else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "Session persistence is disabled"})),
        )
            .into_response();
    };

    let name = body["name"].as_str().unwrap_or("").trim();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "name is required"})),
        )
            .into_response();
    }

    let session_key = format!("gw_{id}");

    // Verify the session exists before renaming
    let sessions = backend.list_sessions();
    if !sessions.contains(&session_key) {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "Session not found"})),
        )
            .into_response();
    }

    match backend.set_session_name(&session_key, name) {
        Ok(()) => Json(serde_json::json!({"session_id": id, "name": name})).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to rename session: {e}")})),
        )
            .into_response(),
    }
}

/// GET /api/sessions/running — list sessions currently in "running" state
pub async fn handle_api_sessions_running(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let Some(ref backend) = state.session_backend else {
        return Json(serde_json::json!({
            "sessions": [],
            "message": "Session persistence is disabled"
        }))
        .into_response();
    };

    let snapshots = state.session_runtimes.snapshots().await;
    let mut sessions: Vec<serde_json::Value> = snapshots
        .values()
        .filter(|snapshot| snapshot.state == "running")
        .map(|snapshot| {
            let mut entry = serde_json::json!({
                "session_id": snapshot.session_id,
                "state": snapshot.state,
                "epoch": snapshot.epoch,
                "seq": snapshot.seq,
            });
            if let Some(turn_id) = &snapshot.turn_id {
                entry["turn_id"] = serde_json::Value::String(turn_id.clone());
            }
            entry
        })
        .collect();
    // DB fallback only for sessions with no live runtime.
    for meta in backend.list_running_sessions() {
        if snapshots.contains_key(&meta.key) {
            continue;
        }
        let Some(session_id) = meta.key.strip_prefix("gw_") else {
            continue;
        };
        sessions.push(serde_json::json!({
            "session_id": session_id,
            "created_at": meta.created_at.to_rfc3339(),
            "last_activity": meta.last_activity.to_rfc3339(),
            "message_count": meta.message_count,
            "state": "running",
            "running": true,
        }));
    }
    Json(serde_json::json!({ "sessions": sessions })).into_response()
}

/// GET /api/sessions/{id}/state — get session state
pub async fn handle_api_session_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let Some(ref backend) = state.session_backend else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "Session persistence is disabled"})),
        )
            .into_response();
    };

    let session_key = format!("gw_{id}");
    if let Some(runtime) = state.session_runtimes.get(&session_key)
        && let Some(snapshot) = runtime.snapshot().await
    {
        return Json(snapshot.to_view_json(false)).into_response();
    }
    match backend.get_session_state(&session_key) {
        Ok(Some(ss)) => {
            let mut resp = serde_json::json!({
                "session_id": id,
                "state": ss.state,
                "history_version": ss.history_version,
                "active_turn": null,
            });
            if let Some(turn_id) = ss.turn_id {
                resp["turn_id"] = serde_json::Value::String(turn_id);
            }
            if let Some(started) = ss.turn_started_at {
                resp["turn_started_at"] = serde_json::Value::String(started.to_rfc3339());
            }
            Json(resp).into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "Session not found",
                "code": "SESSION_NOT_FOUND",
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Failed to get session state: {e}")})),
        )
            .into_response(),
    }
}

// ── Session abort endpoint ────────────────────────────────────────

/// POST /api/sessions/{id}/abort — cancel an in-flight agent response.
///
/// Looks up the cancellation token for the given session. If a turn is
/// currently running the token is cancelled, which causes the agent's
/// streaming loop and tool-call loop to exit early. The WebSocket handler
/// is responsible for cleaning up partial state and sending the abort
/// frame to the client.
///
/// Returns 200 with `{"status": "aborted"}` if a running turn was found,
/// or `{"status": "no_active_response"}` if the session was idle (no
/// token present). Both are success — abort is idempotent.
pub async fn handle_api_session_abort(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = require_auth(&state, &headers) {
        return e.into_response();
    }

    let session_key = format!("gw_{id}");
    let outcome = match state.session_runtimes.get(&session_key) {
        Some(runtime) => runtime.abort(None).await,
        None => crate::session_runtime::AbortOutcome::NoActiveResponse,
    };
    match outcome {
        crate::session_runtime::AbortOutcome::Aborted => {
            tracing::info!(session_key, "session abort requested");
            Json(serde_json::json!({ "status": "aborted" })).into_response()
        }
        crate::session_runtime::AbortOutcome::NoActiveResponse => {
            Json(serde_json::json!({ "status": "no_active_response" })).into_response()
        }
    }
}
