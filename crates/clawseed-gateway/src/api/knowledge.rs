use super::{AppState, require_auth};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json},
};
use clawseed_api::knowledge::{
    Capture, EntityQuery, KnowledgeScope, KnowledgeStore, LOCAL_OWNER_USER_ID, Relate,
};
use clawseed_memory::knowledge::SqliteKnowledgeStore;
use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, Deserialize, Default)]
pub struct KnowledgeScopeQuery {
    pub namespace: Option<String>,
    pub persona: Option<String>,
}

fn error_response(status: StatusCode, message: impl Into<String>) -> axum::response::Response {
    (status, Json(serde_json::json!({"error": message.into()}))).into_response()
}

fn scope(
    state: &AppState,
    query: &KnowledgeScopeQuery,
) -> Result<KnowledgeScope, Box<axum::response::Response>> {
    if query.namespace.is_some() && query.persona.is_some() {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "Specify namespace or persona, not both",
        )));
    }
    let config = state.config.lock();
    let default_namespace = config.memory.namespace.as_deref().unwrap_or("default");
    let namespace = if let Some(persona) = query.persona.as_deref() {
        let Some(entry) = config.agents.get(persona) else {
            return Err(Box::new(error_response(
                StatusCode::NOT_FOUND,
                "Persona not found",
            )));
        };
        entry
            .memory_namespace
            .as_deref()
            .unwrap_or(default_namespace)
            .to_owned()
    } else if let Some(namespace) = query.namespace.as_deref() {
        let authorized = namespace == default_namespace
            || namespace == clawseed_memory::namespaced::PUBLIC_NAMESPACE
            || config
                .agents
                .values()
                .any(|entry| entry.memory_namespace.as_deref() == Some(namespace));
        if !authorized {
            return Err(Box::new(error_response(
                StatusCode::FORBIDDEN,
                "Knowledge namespace is not authorized",
            )));
        }
        namespace.to_owned()
    } else {
        default_namespace.to_owned()
    };
    Ok(KnowledgeScope {
        user_id: LOCAL_OWNER_USER_ID.to_owned(),
        namespace,
    })
}

fn store(state: &AppState) -> SqliteKnowledgeStore {
    let workspace = state.config.lock().workspace_dir.clone();
    SqliteKnowledgeStore::new(&workspace)
}

pub async fn handle_api_knowledge_capture(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<KnowledgeScopeQuery>,
    Json(body): Json<Capture>,
) -> impl IntoResponse {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let scope = match scope(&state, &query) {
        Ok(scope) => scope,
        Err(error) => return *error,
    };
    let knowledge_store = store(&state);
    match knowledge_store.capture(&scope, body).await {
        Ok(result) => {
            // Manual capture materializes the entity in the same transaction.
            // Acknowledge its bookkeeping row immediately so the mobile UI
            // does not present already-visible data as pending work.
            match knowledge_store
                .claim_outbox(&scope, "manual_capture", "1", Duration::from_secs(30))
                .await
            {
                Ok(Some(lease)) => {
                    if let Err(error) = knowledge_store.complete_outbox(&scope, &lease).await {
                        tracing::warn!(%error, "manual knowledge capture acknowledgement failed");
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, "manual knowledge capture queue acknowledgement failed");
                }
            }
            (StatusCode::OK, Json(serde_json::json!(result))).into_response()
        }
        Err(error) => error_response(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

pub async fn handle_api_knowledge_search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(scope_query): Query<KnowledgeScopeQuery>,
    Json(query): Json<EntityQuery>,
) -> impl IntoResponse {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let scope = match scope(&state, &scope_query) {
        Ok(scope) => scope,
        Err(error) => return *error,
    };
    match store(&state).search(&scope, query).await {
        Ok(entities) => (
            StatusCode::OK,
            Json(serde_json::json!({"entities": entities})),
        )
            .into_response(),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

pub async fn handle_api_knowledge_relate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<KnowledgeScopeQuery>,
    Json(body): Json<Relate>,
) -> impl IntoResponse {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let scope = match scope(&state, &query) {
        Ok(scope) => scope,
        Err(error) => return *error,
    };
    match store(&state).relate(&scope, body).await {
        Ok(result) => (StatusCode::OK, Json(serde_json::json!(result))).into_response(),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

pub async fn handle_api_knowledge_stats(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<KnowledgeScopeQuery>,
) -> impl IntoResponse {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let scope = match scope(&state, &query) {
        Ok(scope) => scope,
        Err(error) => return *error,
    };
    match store(&state).stats(&scope).await {
        Ok(stats) => (StatusCode::OK, Json(serde_json::json!(stats))).into_response(),
        Err(error) => error_response(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    }
}

pub async fn handle_api_knowledge_relations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(entity_id): Path<String>,
    Query(query): Query<KnowledgeScopeQuery>,
) -> impl IntoResponse {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let scope = match scope(&state, &query) {
        Ok(scope) => scope,
        Err(error) => return *error,
    };
    match store(&state).expand(&scope, entity_id, Some(100), 0).await {
        Ok(relations) => (
            StatusCode::OK,
            Json(serde_json::json!({"relations": relations})),
        )
            .into_response(),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

pub async fn handle_api_knowledge_evidence(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(evidence_id): Path<String>,
    Query(query): Query<KnowledgeScopeQuery>,
) -> impl IntoResponse {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let scope = match scope(&state, &query) {
        Ok(scope) => scope,
        Err(error) => return *error,
    };
    match store(&state).get_evidence(&scope, evidence_id).await {
        Ok(evidence) => (StatusCode::OK, Json(serde_json::json!(evidence))).into_response(),
        Err(_) => error_response(StatusCode::NOT_FOUND, "Evidence not found"),
    }
}

pub async fn handle_api_knowledge_outbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<KnowledgeScopeQuery>,
) -> impl IntoResponse {
    if let Err(error) = require_auth(&state, &headers) {
        return error.into_response();
    }
    let scope = match scope(&state, &query) {
        Ok(scope) => scope,
        Err(error) => return *error,
    };
    match store(&state).outbox_stats(&scope).await {
        Ok(stats) => (StatusCode::OK, Json(serde_json::json!(stats))).into_response(),
        Err(error) => error_response(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    }
}
