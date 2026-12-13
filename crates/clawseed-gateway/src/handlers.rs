//! Axum handler functions for the gateway: health, metrics, pairing, webhook, admin.

use crate::AppState;
use crate::ratelimit::{RATE_LIMIT_WINDOW_SECS, client_key_from_request};
use anyhow::{Context, Result};
use axum::{
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Json},
};
use clawseed_agent::security::pairing::{PairingGuard, constant_time_eq};
use clawseed_config::schema::Config;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Instant;

// ── Helper functions ──────────────────────────────────────────────────────────

pub(crate) fn webhook_session_id(headers: &HeaderMap) -> Option<String> {
    const MAX_SESSION_ID_LEN: usize = 128;
    headers
        .get("X-Session-Id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .filter(|value| value.len() <= MAX_SESSION_ID_LEN)
        .filter(|value| {
            value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        })
        .map(str::to_owned)
}

pub(crate) fn hash_webhook_secret(value: &str) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(value.as_bytes());
    hex::encode(digest)
}

// ── Prometheus helpers ────────────────────────────────────────────────────────

/// Prometheus content type for text exposition format.
pub(crate) const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

pub(crate) fn prometheus_disabled_hint() -> String {
    String::from(
        "# Prometheus backend not enabled. Set [observability] backend = \"prometheus\" in config.\n",
    )
}

#[cfg(feature = "observability-prometheus")]
pub(crate) fn prometheus_observer_from_state(
    observer: &dyn clawseed_agent::observability::Observer,
) -> Option<&clawseed_agent::observability::PrometheusObserver> {
    observer
        .as_any()
        .downcast_ref::<clawseed_agent::observability::PrometheusObserver>()
}

// ── Handler functions ─────────────────────────────────────────────────────────

/// GET /health -- always public (no secrets leaked)
pub async fn handle_health(State(state): State<AppState>) -> impl IntoResponse {
    let body = serde_json::json!({
        "status": "ok",
        "paired": state.pairing.is_paired(),
        "require_pairing": state.pairing.require_pairing(),
        "runtime": serde_json::json!({}),
    });
    Json(body)
}

/// GET /metrics -- Prometheus text exposition format
pub async fn handle_metrics(State(state): State<AppState>) -> impl IntoResponse {
    let body = {
        #[cfg(feature = "observability-prometheus")]
        {
            if let Some(prom) = prometheus_observer_from_state(state.observer.as_ref()) {
                prom.encode()
            } else {
                prometheus_disabled_hint()
            }
        }
        #[cfg(not(feature = "observability-prometheus"))]
        {
            let _ = &state;
            prometheus_disabled_hint()
        }
    };

    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, PROMETHEUS_CONTENT_TYPE)],
        body,
    )
}

/// POST /pair -- exchange one-time code for bearer token
pub async fn handle_pair(
    State(state): State<AppState>,
    ConnectInfo(peer_addr): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let rate_key =
        client_key_from_request(Some(peer_addr), &headers, state.trust_forwarded_headers);
    if !state.rate_limiter.allow_pair(&rate_key) {
        tracing::warn!("/pair rate limit exceeded");
        let err = serde_json::json!({
            "error": "Too many pairing requests. Please retry later.",
            "retry_after": RATE_LIMIT_WINDOW_SECS,
        });
        return (StatusCode::TOO_MANY_REQUESTS, Json(err));
    }

    // -- Auth rate limiting (brute-force protection) --
    if let Err(e) = state.auth_limiter.check_rate_limit(&rate_key) {
        tracing::warn!("Pairing auth rate limit exceeded for {rate_key}");
        let err = serde_json::json!({
            "error": format!("Too many auth attempts. Try again in {}s.", e.retry_after_secs),
            "retry_after": e.retry_after_secs,
        });
        return (StatusCode::TOO_MANY_REQUESTS, Json(err));
    }

    let code = headers
        .get("X-Pairing-Code")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    match state.pairing.try_pair(code, &rate_key).await {
        Ok(Some(token)) => {
            tracing::info!("New client paired successfully");
            if let Err(err) =
                Box::pin(persist_pairing_tokens(state.config.clone(), &state.pairing)).await
            {
                tracing::error!("Pairing succeeded but token persistence failed: {err:#}");
                let body = serde_json::json!({
                    "paired": true,
                    "persisted": false,
                    "token": token,
                    "message": "Paired for this process, but failed to persist token to config.toml. Check config path and write permissions.",
                });
                return (StatusCode::OK, Json(body));
            }

            let body = serde_json::json!({
                "paired": true,
                "persisted": true,
                "token": token,
                "message": "Save this token -- use it as Authorization: Bearer <token>"
            });
            (StatusCode::OK, Json(body))
        }
        Ok(None) => {
            state.auth_limiter.record_attempt(&rate_key);
            tracing::warn!("Pairing attempt with invalid code");
            let err = serde_json::json!({"error": "Invalid pairing code"});
            (StatusCode::FORBIDDEN, Json(err))
        }
        Err(lockout_secs) => {
            tracing::warn!(
                "Pairing locked out -- too many failed attempts ({lockout_secs}s remaining)"
            );
            let err = serde_json::json!({
                "error": format!("Too many failed attempts. Try again in {lockout_secs}s."),
                "retry_after": lockout_secs
            });
            (StatusCode::TOO_MANY_REQUESTS, Json(err))
        }
    }
}

pub async fn persist_pairing_tokens(
    config: Arc<Mutex<Config>>,
    pairing: &PairingGuard,
) -> Result<()> {
    let paired_tokens = pairing.tokens();
    // This is needed because parking_lot's guard is not Send so we clone the inner
    // this should be removed once async mutexes are used everywhere
    let mut updated_cfg = { config.lock().clone() };
    updated_cfg.gateway.paired_tokens = paired_tokens;
    updated_cfg
        .save()
        .context("Failed to persist paired tokens to config.toml")?;

    // Keep shared runtime config in sync with persisted tokens.
    *config.lock() = updated_cfg;
    Ok(())
}

/// Full-featured chat with tools for channel and webhook handlers.
pub(crate) async fn run_gateway_chat_with_tools(
    _state: &AppState,
    message: &str,
    session_id: Option<&str>,
    persona: Option<&str>,
    workspace_id: Option<&str>,
) -> anyhow::Result<String> {
    // Tests exercise webhook infrastructure (idempotency, auth, autosave)
    // through handle_webhook, so dispatch to the mock provider directly
    // instead of bootstrapping the full agent runtime.
    #[cfg(test)]
    {
        let _ = (session_id, persona, workspace_id);
        return _state
            .provider
            .chat_with_system(None, message, &_state.model, Some(_state.temperature))
            .await;
    }

    #[cfg(not(test))]
    {
        let config = _state.config.lock().clone();
        let effective_persona = persona.or(Some("default"));

        // Resolve a named persona into config + memory overrides, if requested.
        // Falls back to the global config + shared memory when persona is unset
        // or names an entry with no persona-specific overrides.
        let (config, shared_memory) = match clawseed_agent::persona::resolve_persona(
            &config,
            effective_persona,
            _state.mem.clone(),
        ) {
            Some(ov) => (ov.config, ov.memory.unwrap_or_else(|| _state.mem.clone())),
            None => (config, _state.mem.clone()),
        };

        // Bind the bundle before the await: temporary lock guards in the call
        // arguments would otherwise live across the await and break Send.
        let shared_tools = clawseed_agent::agent::SharedToolBundle {
            tools: _state.shared_builtin_tools.read().clone(),
            sources: _state.shared_tool_sources.read().clone(),
        };
        let mut agent =
            clawseed_agent::agent::Agent::from_config_with_shared_components_and_sources(
                &config,
                _state.provider.clone(),
                shared_memory,
                _state.observer.clone(),
                _state.model.clone(),
                _state.temperature,
                shared_tools,
            )
            .await?;
        if let Some(sid) = session_id {
            if let Some(ref backend) = _state.session_backend {
                let session_key = format!("gw_{sid}");
                if backend.is_session_deleted(&session_key)? {
                    anyhow::bail!("SESSION_DELETING: session is being deleted");
                }
                if !backend.bind_session_user(&session_key, crate::LOCAL_OWNER_USER_ID)? {
                    anyhow::bail!("session belongs to another user");
                }
            }
            agent.set_memory_session_id(Some(sid.to_string()));
            // Workspace binding: an explicit X-Workspace-Id wins; otherwise
            // the persona's auto-generated workspace (default → anchor).
            // Tools operate in the bound directory; internal state stays in
            // the anchor.
            let roots = clawseed_config::workspace::effective_workspace_roots(&config);
            let mut registry = _state.workspaces.lock();
            let requested = workspace_id.map(str::to_owned).or_else(|| {
                crate::workspace_registry::persona_workspace_id_for_session(
                    &mut registry,
                    &config,
                    effective_persona,
                    &roots,
                )
            });
            let ws = crate::workspace_registry::resolve_session_workspace(
                _state.session_backend.as_deref(),
                &registry,
                &roots,
                &format!("gw_{sid}"),
                requested.as_deref(),
                None,
            )
            .map_err(|e| anyhow::anyhow!("{}: {}", e.code(), e))?;
            agent.set_tool_workspace_dir(ws.cwd.clone());
            // Tools admit generated media through the session-scoped store.
            if let Some(backend) = _state.session_backend.clone() {
                agent.set_media_admitter(std::sync::Arc::new(
                    crate::media::SessionMediaAdmitter::new(
                        backend,
                        format!("gw_{sid}"),
                        crate::LOCAL_OWNER_USER_ID.to_string(),
                        ws.cwd,
                    ),
                ));
            }
        }
        agent.set_user_profile_store(
            _state.user_profile_store.clone(),
            config.user_model.max_prompt_items,
        );
        agent.set_user_context(Some(clawseed_api::user_profile::UserContext {
            user_id: crate::LOCAL_OWNER_USER_ID.to_string(),
            session_id: session_id.map(str::to_string),
            persona_id: effective_persona.map(str::to_string),
        }));
        agent.turn(message).await
    }
}

/// Webhook request body
#[derive(serde::Deserialize, Default)]
pub struct WebhookBody {
    pub message: String,
    /// Optional persona name to route this request to a named persona in
    /// `config.agents`. When set, soul/memory/tool overrides are applied.
    #[serde(default)]
    pub persona: Option<String>,
}

/// POST /webhook -- main webhook endpoint
pub async fn handle_webhook(
    State(state): State<AppState>,
    ConnectInfo(peer_addr): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<WebhookBody>, axum::extract::rejection::JsonRejection>,
) -> impl IntoResponse {
    let rate_key =
        client_key_from_request(Some(peer_addr), &headers, state.trust_forwarded_headers);
    if !state.rate_limiter.allow_webhook(&rate_key) {
        tracing::warn!("/webhook rate limit exceeded");
        let err = serde_json::json!({
            "error": "Too many webhook requests. Please retry later.",
            "retry_after": RATE_LIMIT_WINDOW_SECS,
        });
        return (StatusCode::TOO_MANY_REQUESTS, Json(err));
    }

    // -- Bearer token auth (pairing) with auth rate limiting --
    if state.pairing.require_pairing() {
        if let Err(e) = state.auth_limiter.check_rate_limit(&rate_key) {
            tracing::warn!("Webhook: auth rate limit exceeded for {rate_key}");
            let err = serde_json::json!({
                "error": format!("Too many auth attempts. Try again in {}s.", e.retry_after_secs),
                "retry_after": e.retry_after_secs,
            });
            return (StatusCode::TOO_MANY_REQUESTS, Json(err));
        }
        let auth = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let token = auth.strip_prefix("Bearer ").unwrap_or("");
        if !state.pairing.is_authenticated(token) {
            state.auth_limiter.record_attempt(&rate_key);
            tracing::warn!("Webhook: rejected -- not paired / invalid bearer token");
            let err = serde_json::json!({
                "error": "Unauthorized -- pair first via POST /pair, then send Authorization: Bearer <token>"
            });
            return (StatusCode::UNAUTHORIZED, Json(err));
        }
    }

    // -- Webhook secret auth (optional, additional layer) --
    if let Some(ref secret_hash) = state.webhook_secret_hash {
        let header_hash = headers
            .get("X-Webhook-Secret")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(hash_webhook_secret);
        match header_hash {
            Some(val) if constant_time_eq(&val, secret_hash.as_ref()) => {}
            _ => {
                tracing::warn!("Webhook: rejected request -- invalid or missing X-Webhook-Secret");
                let err = serde_json::json!({"error": "Unauthorized -- invalid or missing X-Webhook-Secret header"});
                return (StatusCode::UNAUTHORIZED, Json(err));
            }
        }
    }

    // -- Parse body --
    let Json(webhook_body) = match body {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("Webhook JSON parse error: {e}");
            let err = serde_json::json!({
                "error": "Invalid JSON body. Expected: {\"message\": \"...\"}"
            });
            return (StatusCode::BAD_REQUEST, Json(err));
        }
    };

    // -- Idempotency (optional) --
    if let Some(idempotency_key) = headers
        .get("X-Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && !state.idempotency_store.record_if_new(idempotency_key)
    {
        tracing::info!("Webhook duplicate ignored (idempotency key: {idempotency_key})");
        let body = serde_json::json!({
            "status": "duplicate",
            "idempotent": true,
            "message": "Request already processed for this idempotency key"
        });
        return (StatusCode::OK, Json(body));
    }

    let message = &webhook_body.message;
    let session_id = webhook_session_id(&headers);
    let workspace_id = headers
        .get("X-Workspace-Id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);

    // Persona selection: X-Persona header takes precedence over the body field.
    let persona = headers
        .get("X-Persona")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .or(webhook_body.persona.clone());

    // Persist user message to session store if session_id is provided.
    // A tombstoned session rejects new work explicitly instead of silently
    // dropping the transcript entry.
    let session_key = session_id.as_ref().map(|sid| format!("gw_{sid}"));
    if let (Some(skey), Some(backend)) = (&session_key, &state.session_backend) {
        if backend.is_session_deleted(skey).unwrap_or(false) {
            let err = serde_json::json!({
                "error": "Session is being deleted",
                "code": "SESSION_DELETING",
            });
            return (StatusCode::CONFLICT, Json(err));
        }
        if let Err(e) = backend.append(
            skey,
            &clawseed_api::provider::ChatMessage {
                media: Vec::new(),
                role: "user".to_string(),
                content: message.clone(),
                attachments: Vec::new(),
                stable_prefix: None,
            },
        ) {
            if e.to_string().contains("SESSION_DELETING") {
                let err = serde_json::json!({
                    "error": "Session is being deleted",
                    "code": "SESSION_DELETING",
                });
                return (StatusCode::CONFLICT, Json(err));
            }
            tracing::warn!(session_key = %skey, %e, "webhook user message persist failed");
        }
    }

    let provider_label = state
        .config
        .lock()
        .providers
        .fallback
        .clone()
        .unwrap_or_else(|| "unknown".to_string());
    let model_label = state.model.clone();
    let started_at = Instant::now();

    state
        .observer
        .record_event(&clawseed_agent::observability::ObserverEvent::AgentStart {
            provider: provider_label.clone(),
            model: model_label.clone(),
        });
    state
        .observer
        .record_event(&clawseed_agent::observability::ObserverEvent::LlmRequest {
            provider: provider_label.clone(),
            model: model_label.clone(),
            messages_count: 1,
        });

    match run_gateway_chat_with_tools(
        &state,
        message,
        session_id.as_deref(),
        persona.as_deref(),
        workspace_id.as_deref(),
    )
    .await
    {
        Ok(response) => {
            // Persist assistant response to session store
            if let (Some(skey), Some(backend)) = (&session_key, &state.session_backend)
                && let Err(e) = backend.append(
                    skey,
                    &clawseed_api::provider::ChatMessage {
                        media: Vec::new(),
                        role: "assistant".to_string(),
                        content: response.clone(),
                        attachments: Vec::new(),
                        stable_prefix: None,
                    },
                )
            {
                tracing::warn!(session_key = %skey, %e, "webhook assistant message persist failed");
            }

            let duration = started_at.elapsed();
            state.observer.record_event(
                &clawseed_agent::observability::ObserverEvent::LlmResponse {
                    provider: provider_label.clone(),
                    model: model_label.clone(),
                    duration,
                    success: true,
                    error_message: None,
                    input_tokens: None,
                    output_tokens: None,
                },
            );
            state.observer.record_metric(
                &clawseed_agent::observability::traits::ObserverMetric::RequestLatency(duration),
            );
            state
                .observer
                .record_event(&clawseed_agent::observability::ObserverEvent::AgentEnd {
                    provider: provider_label,
                    model: model_label,
                    duration,
                    tokens_used: None,
                    cost_usd: None,
                });

            let body = serde_json::json!({"response": response, "model": state.model, "session_id": session_id});
            (StatusCode::OK, Json(body))
        }
        Err(e) => {
            // Deletion races surface as an explicit conflict, not a generic
            // LLM failure.
            if e.to_string().contains("SESSION_DELETING") {
                let err = serde_json::json!({
                    "error": "Session is being deleted",
                    "code": "SESSION_DELETING",
                });
                return (StatusCode::CONFLICT, Json(err));
            }
            // Workspace binding failures keep their specific status/code.
            let msg = e.to_string();
            for (code, status) in [
                ("WORKSPACE_NOT_FOUND", StatusCode::NOT_FOUND),
                ("WORKSPACE_CONFLICT", StatusCode::BAD_REQUEST),
                ("WORKSPACE_FORBIDDEN", StatusCode::FORBIDDEN),
                ("WORKSPACE_INVALID", StatusCode::BAD_REQUEST),
            ] {
                if msg.contains(code) {
                    let err = serde_json::json!({"error": msg, "code": code});
                    return (status, Json(err));
                }
            }
            let duration = started_at.elapsed();
            let sanitized = clawseed_providers::sanitize_api_error(&e.to_string());

            state.observer.record_event(
                &clawseed_agent::observability::ObserverEvent::LlmResponse {
                    provider: provider_label.clone(),
                    model: model_label.clone(),
                    duration,
                    success: false,
                    error_message: Some(sanitized.clone()),
                    input_tokens: None,
                    output_tokens: None,
                },
            );
            state.observer.record_metric(
                &clawseed_agent::observability::traits::ObserverMetric::RequestLatency(duration),
            );
            state
                .observer
                .record_event(&clawseed_agent::observability::ObserverEvent::Error {
                    component: "gateway".to_string(),
                    message: sanitized.clone(),
                });
            state
                .observer
                .record_event(&clawseed_agent::observability::ObserverEvent::AgentEnd {
                    provider: provider_label,
                    model: model_label,
                    duration,
                    tokens_used: None,
                    cost_usd: None,
                });

            tracing::error!("Webhook provider error: {}", sanitized);
            let err = serde_json::json!({"error": "LLM request failed"});
            (StatusCode::INTERNAL_SERVER_ERROR, Json(err))
        }
    }
}

// ── Admin handlers ────────────────────────────────────────────────────────────

/// Response for admin endpoints
#[derive(serde::Serialize)]
pub(crate) struct AdminResponse {
    pub(crate) success: bool,
    pub(crate) message: String,
}

/// Reject requests that do not originate from a loopback address.
pub(crate) fn require_localhost(
    peer: &std::net::SocketAddr,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if peer.ip().is_loopback() {
        Ok(())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "Admin endpoints are restricted to localhost"
            })),
        ))
    }
}

/// POST /admin/shutdown -- graceful shutdown from CLI (localhost only)
pub async fn handle_admin_shutdown(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
) -> Result<impl IntoResponse, (StatusCode, Json<serde_json::Value>)> {
    require_localhost(&peer)?;
    tracing::info!("Admin shutdown request received -- initiating graceful shutdown");

    let body = AdminResponse {
        success: true,
        message: "Gateway shutdown initiated".to_string(),
    };

    let _ = state.shutdown_tx.send(true);

    Ok((StatusCode::OK, Json(body)))
}

/// GET /admin/paircode -- fetch current pairing code (localhost only)
pub async fn handle_admin_paircode(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
) -> Result<impl IntoResponse, (StatusCode, Json<serde_json::Value>)> {
    require_localhost(&peer)?;
    let code = state.pairing.pairing_code();

    let body = if let Some(c) = code {
        serde_json::json!({
            "success": true,
            "pairing_required": state.pairing.require_pairing(),
            "pairing_code": c,
            "message": "Use this one-time code to pair"
        })
    } else {
        serde_json::json!({
            "success": true,
            "pairing_required": state.pairing.require_pairing(),
            "pairing_code": null,
            "message": if state.pairing.require_pairing() {
                "Pairing is active but no new code available (already paired or code expired)"
            } else {
                "Pairing is disabled for this gateway"
            }
        })
    };

    Ok((StatusCode::OK, Json(body)))
}

/// POST /admin/paircode/new -- generate a new pairing code (localhost only)
pub async fn handle_admin_paircode_new(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
) -> Result<impl IntoResponse, (StatusCode, Json<serde_json::Value>)> {
    require_localhost(&peer)?;
    match state.pairing.generate_new_pairing_code() {
        Some(code) => {
            tracing::info!("New pairing code generated via admin endpoint");
            let body = serde_json::json!({
                "success": true,
                "pairing_required": state.pairing.require_pairing(),
                "pairing_code": code,
                "message": "New pairing code generated -- use this one-time code to pair"
            });
            Ok((StatusCode::OK, Json(body)))
        }
        None => {
            let body = serde_json::json!({
                "success": false,
                "pairing_required": false,
                "pairing_code": null,
                "message": "Pairing is disabled for this gateway"
            });
            Ok((StatusCode::BAD_REQUEST, Json(body)))
        }
    }
}

/// GET /pair/code -- fetch the initial pairing code (no auth, no localhost restriction).
///
/// This endpoint is intentionally public so that Docker and remote users can see
/// the pairing code on the web dashboard without needing terminal access. It only
/// returns a code when the gateway is in its initial un-paired state (no devices
/// paired yet and a pairing code exists). Once the first device pairs, this
/// endpoint stops returning a code.
pub async fn handle_pair_code(State(state): State<AppState>) -> impl IntoResponse {
    let require = state.pairing.require_pairing();
    let is_paired = state.pairing.is_paired();

    // Only expose the code during initial setup (before first pairing)
    let code = if require && !is_paired {
        state.pairing.pairing_code()
    } else {
        None
    };

    let body = serde_json::json!({
        "success": true,
        "pairing_required": require,
        "pairing_code": code,
    });

    (StatusCode::OK, Json(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ratelimit::{GatewayRateLimiter, IdempotencyStore};
    use async_trait::async_trait;
    use axum::http::HeaderValue;
    use axum::response::IntoResponse;
    use clawseed_api::memory_traits::{Memory, MemoryCategory, MemoryEntry};
    use clawseed_api::provider::Provider;
    use http_body_util::BodyExt;
    use parking_lot::Mutex;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use crate::auth_rate_limit;
    use crate::session_queue;
    use crate::{
        EventBuffer, MAX_BODY_SIZE, NodeRegistry, REQUEST_TIMEOUT_SECS,
        gateway_request_timeout_secs,
    };
    use clawseed_agent::security::pairing::PairingGuard;
    use clawseed_agent::tools::CanvasStore;
    use clawseed_config::schema::Config;

    /// Generate a random hex secret at runtime to avoid hard-coded cryptographic values.
    fn generate_test_secret() -> String {
        let bytes: [u8; 32] = rand::random();
        hex::encode(bytes)
    }

    #[test]
    fn security_body_limit_is_64kb() {
        assert_eq!(MAX_BODY_SIZE, 65_536);
    }

    #[test]
    fn security_timeout_default_is_30_seconds() {
        assert_eq!(REQUEST_TIMEOUT_SECS, 30);
    }

    #[test]
    fn gateway_timeout_falls_back_to_default() {
        // When env var is not set, should return the default constant
        // SAFETY: test-only, single-threaded test runner.
        unsafe { std::env::remove_var("CLAWSEED_GATEWAY_TIMEOUT_SECS") };
        assert_eq!(gateway_request_timeout_secs(), 30);
    }

    #[test]
    fn webhook_body_requires_message_field() {
        let valid = r#"{"message": "hello"}"#;
        let parsed: Result<WebhookBody, _> = serde_json::from_str(valid);
        assert!(parsed.is_ok());
        assert_eq!(parsed.unwrap().message, "hello");

        let missing = r#"{"other": "field"}"#;
        let parsed: Result<WebhookBody, _> = serde_json::from_str(missing);
        assert!(parsed.is_err());
    }

    #[test]
    fn app_state_is_clone() {
        fn assert_clone<T: Clone>() {}
        assert_clone::<AppState>();
    }

    #[tokio::test]
    async fn metrics_endpoint_returns_hint_when_prometheus_is_disabled() {
        let state = AppState {
            config: Arc::new(Mutex::new(Config::default())),
            provider: Arc::new(MockProvider::default()),
            model: "test-model".into(),
            temperature: 0.0,
            mem: Arc::new(MockMemory),
            user_profile_store: None,
            auto_save: false,
            webhook_secret_hash: None,
            pairing: Arc::new(PairingGuard::new(false, &[])),
            trust_forwarded_headers: false,
            rate_limiter: Arc::new(GatewayRateLimiter::new(100, 100, 100)),
            auth_limiter: Arc::new(auth_rate_limit::AuthRateLimiter::new()),
            idempotency_store: Arc::new(IdempotencyStore::new(Duration::from_secs(300), 1000)),
            observer: Arc::new(clawseed_agent::observability::NoopObserver),
            tool_registry: Arc::new(clawseed_agent::tool_registry::DefaultToolRegistry::new()),
            shared_builtin_tools: Arc::new(parking_lot::RwLock::new(Arc::new([]))),
            shared_tool_sources: Arc::new(parking_lot::RwLock::new(
                std::collections::HashMap::new(),
            )),
            plugin_sessions: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
            tools_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            skill_index: Arc::new(parking_lot::RwLock::new(Vec::new())),
            skills_excluded: Arc::new(std::sync::Mutex::new(Vec::new())),
            cost_tracker: None,
            event_tx: tokio::sync::broadcast::channel(16).0,
            event_buffer: Arc::new(EventBuffer::new(16)),
            maintenance_lock: Default::default(),
            shutdown_tx: tokio::sync::watch::channel(false).0,
            node_registry: Arc::new(NodeRegistry::new(16)),
            path_prefix: String::new(),
            web_dist_dir: None,
            session_backend: None,
            session_queue: std::sync::Arc::new(session_queue::SessionActorQueue::new(8, 30, 600)),
            workspaces: Arc::new(parking_lot::Mutex::new(
                crate::workspace_registry::WorkspaceRegistry::ephemeral(),
            )),
            canvas_store: CanvasStore::new(),
            cancel_tokens: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            active_turn_ids: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ask_user_manager: Arc::new(crate::ask_user::AskUserManager::new(
                tokio::sync::broadcast::channel(1).0,
            )),
        };

        let response = handle_metrics(State(state)).await.into_response();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some(PROMETHEUS_CONTENT_TYPE)
        );

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.contains("Prometheus backend not enabled"));
    }

    #[cfg(feature = "observability-prometheus")]
    #[tokio::test]
    async fn metrics_endpoint_renders_prometheus_output() {
        let wrapped = clawseed_agent::observability::PrometheusObserver::new();
        clawseed_agent::observability::Observer::record_event(
            &wrapped,
            &clawseed_agent::observability::ObserverEvent::HeartbeatTick,
        );

        let observer: Arc<dyn clawseed_agent::observability::Observer> = Arc::new(wrapped);
        let state = AppState {
            config: Arc::new(Mutex::new(Config::default())),
            provider: Arc::new(MockProvider::default()),
            model: "test-model".into(),
            temperature: 0.0,
            mem: Arc::new(MockMemory),
            user_profile_store: None,
            auto_save: false,
            webhook_secret_hash: None,
            pairing: Arc::new(PairingGuard::new(false, &[])),
            trust_forwarded_headers: false,
            rate_limiter: Arc::new(GatewayRateLimiter::new(100, 100, 100)),
            auth_limiter: Arc::new(auth_rate_limit::AuthRateLimiter::new()),
            idempotency_store: Arc::new(IdempotencyStore::new(Duration::from_secs(300), 1000)),
            observer,
            tool_registry: Arc::new(clawseed_agent::tool_registry::DefaultToolRegistry::new()),
            shared_builtin_tools: Arc::new(parking_lot::RwLock::new(Arc::new([]))),
            shared_tool_sources: Arc::new(parking_lot::RwLock::new(
                std::collections::HashMap::new(),
            )),
            plugin_sessions: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
            tools_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            skill_index: Arc::new(parking_lot::RwLock::new(Vec::new())),
            skills_excluded: Arc::new(std::sync::Mutex::new(Vec::new())),
            cost_tracker: None,
            event_tx: tokio::sync::broadcast::channel(16).0,
            event_buffer: Arc::new(EventBuffer::new(16)),
            maintenance_lock: Default::default(),
            shutdown_tx: tokio::sync::watch::channel(false).0,
            node_registry: Arc::new(NodeRegistry::new(16)),
            path_prefix: String::new(),
            web_dist_dir: None,
            session_backend: None,
            session_queue: std::sync::Arc::new(session_queue::SessionActorQueue::new(8, 30, 600)),
            workspaces: Arc::new(parking_lot::Mutex::new(
                crate::workspace_registry::WorkspaceRegistry::ephemeral(),
            )),
            canvas_store: CanvasStore::new(),
            cancel_tokens: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            active_turn_ids: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ask_user_manager: Arc::new(crate::ask_user::AskUserManager::new(
                tokio::sync::broadcast::channel(1).0,
            )),
        };

        let response = handle_metrics(State(state)).await.into_response();
        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.contains("clawseed_heartbeat_ticks_total 1"));
    }

    #[test]
    fn webhook_session_id_accepts_valid() {
        let mut headers = HeaderMap::new();
        headers.insert("X-Session-Id", HeaderValue::from_static("abc-DEF_123.foo"));
        assert_eq!(webhook_session_id(&headers), Some("abc-DEF_123.foo".into()));
    }

    #[test]
    fn webhook_session_id_trims_whitespace() {
        let mut headers = HeaderMap::new();
        headers.insert("X-Session-Id", HeaderValue::from_static("  my-session  "));
        assert_eq!(webhook_session_id(&headers), Some("my-session".into()));
    }

    #[test]
    fn webhook_session_id_rejects_empty() {
        let mut headers = HeaderMap::new();
        headers.insert("X-Session-Id", HeaderValue::from_static(""));
        assert_eq!(webhook_session_id(&headers), None);

        headers.insert("X-Session-Id", HeaderValue::from_static("   "));
        assert_eq!(webhook_session_id(&headers), None);
    }

    #[test]
    fn webhook_session_id_rejects_missing() {
        let headers = HeaderMap::new();
        assert_eq!(webhook_session_id(&headers), None);
    }

    #[test]
    fn webhook_session_id_rejects_oversized() {
        let mut headers = HeaderMap::new();
        let long = "a".repeat(129);
        headers.insert("X-Session-Id", HeaderValue::from_str(&long).unwrap());
        assert_eq!(webhook_session_id(&headers), None);

        let at_limit = "b".repeat(128);
        headers.insert("X-Session-Id", HeaderValue::from_str(&at_limit).unwrap());
        assert!(webhook_session_id(&headers).is_some());
    }

    #[test]
    fn webhook_session_id_rejects_invalid_chars() {
        let mut headers = HeaderMap::new();
        for bad in &[
            "has/slash",
            "has:colon",
            "has space",
            "has@at",
            "emoji\u{1f600}",
        ] {
            if let Ok(val) = HeaderValue::from_str(bad) {
                headers.insert("X-Session-Id", val);
                assert_eq!(webhook_session_id(&headers), None, "should reject: {bad}");
            }
        }
    }

    #[derive(Default)]
    struct MockMemory;

    #[async_trait]
    impl Memory for MockMemory {
        fn name(&self) -> &str {
            "mock"
        }

        async fn store(
            &self,
            _key: &str,
            _content: &str,
            _category: MemoryCategory,
            _session_id: Option<&str>,
        ) -> anyhow::Result<()> {
            Ok(())
        }

        async fn recall(
            &self,
            _query: &str,
            _limit: usize,
            _session_id: Option<&str>,
            _since: Option<&str>,
            _until: Option<&str>,
            _search_mode: Option<clawseed_api::memory_traits::SearchMode>,
        ) -> anyhow::Result<Vec<MemoryEntry>> {
            Ok(Vec::new())
        }

        async fn get(&self, _key: &str) -> anyhow::Result<Option<MemoryEntry>> {
            Ok(None)
        }

        async fn list(
            &self,
            _category: Option<&MemoryCategory>,
            _session_id: Option<&str>,
        ) -> anyhow::Result<Vec<MemoryEntry>> {
            Ok(Vec::new())
        }

        async fn forget(&self, _key: &str) -> anyhow::Result<bool> {
            Ok(false)
        }

        async fn count(&self) -> anyhow::Result<usize> {
            Ok(0)
        }

        async fn health_check(&self) -> bool {
            true
        }
    }

    #[derive(Default)]
    struct MockProvider {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl Provider for MockProvider {
        async fn chat_with_system(
            &self,
            _system_prompt: Option<&str>,
            _message: &str,
            _model: &str,
            _temperature: Option<f64>,
        ) -> anyhow::Result<String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok("ok".into())
        }
    }

    #[derive(Default)]
    struct TrackingMemory {
        keys: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl Memory for TrackingMemory {
        fn name(&self) -> &str {
            "tracking"
        }

        async fn store(
            &self,
            key: &str,
            _content: &str,
            _category: MemoryCategory,
            _session_id: Option<&str>,
        ) -> anyhow::Result<()> {
            self.keys.lock().push(key.to_string());
            Ok(())
        }

        async fn recall(
            &self,
            _query: &str,
            _limit: usize,
            _session_id: Option<&str>,
            _since: Option<&str>,
            _until: Option<&str>,
            _search_mode: Option<clawseed_api::memory_traits::SearchMode>,
        ) -> anyhow::Result<Vec<MemoryEntry>> {
            Ok(Vec::new())
        }

        async fn get(&self, _key: &str) -> anyhow::Result<Option<MemoryEntry>> {
            Ok(None)
        }

        async fn list(
            &self,
            _category: Option<&MemoryCategory>,
            _session_id: Option<&str>,
        ) -> anyhow::Result<Vec<MemoryEntry>> {
            Ok(Vec::new())
        }

        async fn forget(&self, _key: &str) -> anyhow::Result<bool> {
            Ok(false)
        }

        async fn count(&self) -> anyhow::Result<usize> {
            let size = self.keys.lock().len();
            Ok(size)
        }

        async fn health_check(&self) -> bool {
            true
        }
    }

    fn test_connect_info() -> ConnectInfo<std::net::SocketAddr> {
        ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 30_300)))
    }

    #[tokio::test]
    async fn webhook_idempotency_skips_duplicate_provider_calls() {
        let provider_impl = Arc::new(MockProvider::default());
        let provider: Arc<dyn Provider> = provider_impl.clone();
        let memory: Arc<dyn Memory> = Arc::new(MockMemory);

        let state = AppState {
            config: Arc::new(Mutex::new(Config::default())),
            provider,
            model: "test-model".into(),
            temperature: 0.0,
            mem: memory,
            user_profile_store: None,
            auto_save: false,
            webhook_secret_hash: None,
            pairing: Arc::new(PairingGuard::new(false, &[])),
            trust_forwarded_headers: false,
            rate_limiter: Arc::new(GatewayRateLimiter::new(100, 100, 100)),
            auth_limiter: Arc::new(auth_rate_limit::AuthRateLimiter::new()),
            idempotency_store: Arc::new(IdempotencyStore::new(Duration::from_secs(300), 1000)),
            observer: Arc::new(clawseed_agent::observability::NoopObserver),
            tool_registry: Arc::new(clawseed_agent::tool_registry::DefaultToolRegistry::new()),
            shared_builtin_tools: Arc::new(parking_lot::RwLock::new(Arc::new([]))),
            shared_tool_sources: Arc::new(parking_lot::RwLock::new(
                std::collections::HashMap::new(),
            )),
            plugin_sessions: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
            tools_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            skill_index: Arc::new(parking_lot::RwLock::new(Vec::new())),
            skills_excluded: Arc::new(std::sync::Mutex::new(Vec::new())),
            cost_tracker: None,
            event_tx: tokio::sync::broadcast::channel(16).0,
            event_buffer: Arc::new(EventBuffer::new(16)),
            maintenance_lock: Default::default(),
            shutdown_tx: tokio::sync::watch::channel(false).0,
            node_registry: Arc::new(NodeRegistry::new(16)),
            path_prefix: String::new(),
            web_dist_dir: None,
            session_backend: None,
            session_queue: std::sync::Arc::new(session_queue::SessionActorQueue::new(8, 30, 600)),
            workspaces: Arc::new(parking_lot::Mutex::new(
                crate::workspace_registry::WorkspaceRegistry::ephemeral(),
            )),
            canvas_store: CanvasStore::new(),
            cancel_tokens: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            active_turn_ids: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ask_user_manager: Arc::new(crate::ask_user::AskUserManager::new(
                tokio::sync::broadcast::channel(1).0,
            )),
        };

        let mut headers = HeaderMap::new();
        headers.insert("X-Idempotency-Key", HeaderValue::from_static("abc-123"));

        let body = Ok(Json(WebhookBody {
            message: "hello".into(),
            ..Default::default()
        }));
        let first = handle_webhook(
            State(state.clone()),
            test_connect_info(),
            headers.clone(),
            body,
        )
        .await
        .into_response();
        assert_eq!(first.status(), StatusCode::OK);

        let body = Ok(Json(WebhookBody {
            message: "hello".into(),
            ..Default::default()
        }));
        let second = handle_webhook(State(state), test_connect_info(), headers, body)
            .await
            .into_response();
        assert_eq!(second.status(), StatusCode::OK);

        let payload = second.into_body().collect().await.unwrap().to_bytes();
        let parsed: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(parsed["status"], "duplicate");
        assert_eq!(parsed["idempotent"], true);
        assert_eq!(provider_impl.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn webhook_does_not_copy_raw_requests_into_long_term_memory() {
        let provider_impl = Arc::new(MockProvider::default());
        let provider: Arc<dyn Provider> = provider_impl.clone();

        let tracking_impl = Arc::new(TrackingMemory::default());
        let memory: Arc<dyn Memory> = tracking_impl.clone();

        let state = AppState {
            config: Arc::new(Mutex::new(Config::default())),
            provider,
            model: "test-model".into(),
            temperature: 0.0,
            mem: memory,
            user_profile_store: None,
            auto_save: true,
            webhook_secret_hash: None,
            pairing: Arc::new(PairingGuard::new(false, &[])),
            trust_forwarded_headers: false,
            rate_limiter: Arc::new(GatewayRateLimiter::new(100, 100, 100)),
            auth_limiter: Arc::new(auth_rate_limit::AuthRateLimiter::new()),
            idempotency_store: Arc::new(IdempotencyStore::new(Duration::from_secs(300), 1000)),
            observer: Arc::new(clawseed_agent::observability::NoopObserver),
            tool_registry: Arc::new(clawseed_agent::tool_registry::DefaultToolRegistry::new()),
            shared_builtin_tools: Arc::new(parking_lot::RwLock::new(Arc::new([]))),
            shared_tool_sources: Arc::new(parking_lot::RwLock::new(
                std::collections::HashMap::new(),
            )),
            plugin_sessions: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
            tools_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            skill_index: Arc::new(parking_lot::RwLock::new(Vec::new())),
            skills_excluded: Arc::new(std::sync::Mutex::new(Vec::new())),
            cost_tracker: None,
            event_tx: tokio::sync::broadcast::channel(16).0,
            event_buffer: Arc::new(EventBuffer::new(16)),
            maintenance_lock: Default::default(),
            shutdown_tx: tokio::sync::watch::channel(false).0,
            node_registry: Arc::new(NodeRegistry::new(16)),
            path_prefix: String::new(),
            web_dist_dir: None,
            session_backend: None,
            session_queue: std::sync::Arc::new(session_queue::SessionActorQueue::new(8, 30, 600)),
            workspaces: Arc::new(parking_lot::Mutex::new(
                crate::workspace_registry::WorkspaceRegistry::ephemeral(),
            )),
            canvas_store: CanvasStore::new(),
            cancel_tokens: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            active_turn_ids: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ask_user_manager: Arc::new(crate::ask_user::AskUserManager::new(
                tokio::sync::broadcast::channel(1).0,
            )),
        };

        let headers = HeaderMap::new();

        let body1 = Ok(Json(WebhookBody {
            message: "hello one".into(),
            ..Default::default()
        }));
        let first = handle_webhook(
            State(state.clone()),
            test_connect_info(),
            headers.clone(),
            body1,
        )
        .await
        .into_response();
        assert_eq!(first.status(), StatusCode::OK);

        let body2 = Ok(Json(WebhookBody {
            message: "hello two".into(),
            ..Default::default()
        }));
        let second = handle_webhook(State(state), test_connect_info(), headers, body2)
            .await
            .into_response();
        assert_eq!(second.status(), StatusCode::OK);

        assert!(tracking_impl.keys.lock().is_empty());
        assert_eq!(provider_impl.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn webhook_secret_hash_is_deterministic_and_nonempty() {
        let secret_a = generate_test_secret();
        let secret_b = generate_test_secret();
        let one = hash_webhook_secret(&secret_a);
        let two = hash_webhook_secret(&secret_a);
        let other = hash_webhook_secret(&secret_b);

        assert_eq!(one, two);
        assert_ne!(one, other);
        assert_eq!(one.len(), 64);
    }

    #[tokio::test]
    async fn webhook_secret_hash_rejects_missing_header() {
        let provider_impl = Arc::new(MockProvider::default());
        let provider: Arc<dyn Provider> = provider_impl.clone();
        let memory: Arc<dyn Memory> = Arc::new(MockMemory);
        let secret = generate_test_secret();

        let state = AppState {
            config: Arc::new(Mutex::new(Config::default())),
            provider,
            model: "test-model".into(),
            temperature: 0.0,
            mem: memory,
            user_profile_store: None,
            auto_save: false,
            webhook_secret_hash: Some(Arc::from(hash_webhook_secret(&secret))),
            pairing: Arc::new(PairingGuard::new(false, &[])),
            trust_forwarded_headers: false,
            rate_limiter: Arc::new(GatewayRateLimiter::new(100, 100, 100)),
            auth_limiter: Arc::new(auth_rate_limit::AuthRateLimiter::new()),
            idempotency_store: Arc::new(IdempotencyStore::new(Duration::from_secs(300), 1000)),
            observer: Arc::new(clawseed_agent::observability::NoopObserver),
            tool_registry: Arc::new(clawseed_agent::tool_registry::DefaultToolRegistry::new()),
            shared_builtin_tools: Arc::new(parking_lot::RwLock::new(Arc::new([]))),
            shared_tool_sources: Arc::new(parking_lot::RwLock::new(
                std::collections::HashMap::new(),
            )),
            plugin_sessions: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
            tools_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            skill_index: Arc::new(parking_lot::RwLock::new(Vec::new())),
            skills_excluded: Arc::new(std::sync::Mutex::new(Vec::new())),
            cost_tracker: None,
            event_tx: tokio::sync::broadcast::channel(16).0,
            event_buffer: Arc::new(EventBuffer::new(16)),
            maintenance_lock: Default::default(),
            shutdown_tx: tokio::sync::watch::channel(false).0,
            node_registry: Arc::new(NodeRegistry::new(16)),
            path_prefix: String::new(),
            web_dist_dir: None,
            session_backend: None,
            session_queue: std::sync::Arc::new(session_queue::SessionActorQueue::new(8, 30, 600)),
            workspaces: Arc::new(parking_lot::Mutex::new(
                crate::workspace_registry::WorkspaceRegistry::ephemeral(),
            )),
            canvas_store: CanvasStore::new(),
            cancel_tokens: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            active_turn_ids: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ask_user_manager: Arc::new(crate::ask_user::AskUserManager::new(
                tokio::sync::broadcast::channel(1).0,
            )),
        };

        let response = handle_webhook(
            State(state),
            test_connect_info(),
            HeaderMap::new(),
            Ok(Json(WebhookBody {
                message: "hello".into(),
                ..Default::default()
            })),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(provider_impl.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn webhook_secret_hash_rejects_invalid_header() {
        let provider_impl = Arc::new(MockProvider::default());
        let provider: Arc<dyn Provider> = provider_impl.clone();
        let memory: Arc<dyn Memory> = Arc::new(MockMemory);
        let valid_secret = generate_test_secret();
        let wrong_secret = generate_test_secret();

        let state = AppState {
            config: Arc::new(Mutex::new(Config::default())),
            provider,
            model: "test-model".into(),
            temperature: 0.0,
            mem: memory,
            user_profile_store: None,
            auto_save: false,
            webhook_secret_hash: Some(Arc::from(hash_webhook_secret(&valid_secret))),
            pairing: Arc::new(PairingGuard::new(false, &[])),
            trust_forwarded_headers: false,
            rate_limiter: Arc::new(GatewayRateLimiter::new(100, 100, 100)),
            auth_limiter: Arc::new(auth_rate_limit::AuthRateLimiter::new()),
            idempotency_store: Arc::new(IdempotencyStore::new(Duration::from_secs(300), 1000)),
            observer: Arc::new(clawseed_agent::observability::NoopObserver),
            tool_registry: Arc::new(clawseed_agent::tool_registry::DefaultToolRegistry::new()),
            shared_builtin_tools: Arc::new(parking_lot::RwLock::new(Arc::new([]))),
            shared_tool_sources: Arc::new(parking_lot::RwLock::new(
                std::collections::HashMap::new(),
            )),
            plugin_sessions: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
            tools_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            skill_index: Arc::new(parking_lot::RwLock::new(Vec::new())),
            skills_excluded: Arc::new(std::sync::Mutex::new(Vec::new())),
            cost_tracker: None,
            event_tx: tokio::sync::broadcast::channel(16).0,
            event_buffer: Arc::new(EventBuffer::new(16)),
            maintenance_lock: Default::default(),
            shutdown_tx: tokio::sync::watch::channel(false).0,
            node_registry: Arc::new(NodeRegistry::new(16)),
            path_prefix: String::new(),
            web_dist_dir: None,
            session_backend: None,
            session_queue: std::sync::Arc::new(session_queue::SessionActorQueue::new(8, 30, 600)),
            workspaces: Arc::new(parking_lot::Mutex::new(
                crate::workspace_registry::WorkspaceRegistry::ephemeral(),
            )),
            canvas_store: CanvasStore::new(),
            cancel_tokens: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            active_turn_ids: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ask_user_manager: Arc::new(crate::ask_user::AskUserManager::new(
                tokio::sync::broadcast::channel(1).0,
            )),
        };

        let mut headers = HeaderMap::new();
        headers.insert(
            "X-Webhook-Secret",
            HeaderValue::from_str(&wrong_secret).unwrap(),
        );

        let response = handle_webhook(
            State(state),
            test_connect_info(),
            headers,
            Ok(Json(WebhookBody {
                message: "hello".into(),
                ..Default::default()
            })),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(provider_impl.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn webhook_secret_hash_accepts_valid_header() {
        let provider_impl = Arc::new(MockProvider::default());
        let provider: Arc<dyn Provider> = provider_impl.clone();
        let memory: Arc<dyn Memory> = Arc::new(MockMemory);
        let secret = generate_test_secret();

        let state = AppState {
            config: Arc::new(Mutex::new(Config::default())),
            provider,
            model: "test-model".into(),
            temperature: 0.0,
            mem: memory,
            user_profile_store: None,
            auto_save: false,
            webhook_secret_hash: Some(Arc::from(hash_webhook_secret(&secret))),
            pairing: Arc::new(PairingGuard::new(false, &[])),
            trust_forwarded_headers: false,
            rate_limiter: Arc::new(GatewayRateLimiter::new(100, 100, 100)),
            auth_limiter: Arc::new(auth_rate_limit::AuthRateLimiter::new()),
            idempotency_store: Arc::new(IdempotencyStore::new(Duration::from_secs(300), 1000)),
            observer: Arc::new(clawseed_agent::observability::NoopObserver),
            tool_registry: Arc::new(clawseed_agent::tool_registry::DefaultToolRegistry::new()),
            shared_builtin_tools: Arc::new(parking_lot::RwLock::new(Arc::new([]))),
            shared_tool_sources: Arc::new(parking_lot::RwLock::new(
                std::collections::HashMap::new(),
            )),
            plugin_sessions: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
            tools_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            skill_index: Arc::new(parking_lot::RwLock::new(Vec::new())),
            skills_excluded: Arc::new(std::sync::Mutex::new(Vec::new())),
            cost_tracker: None,
            event_tx: tokio::sync::broadcast::channel(16).0,
            event_buffer: Arc::new(EventBuffer::new(16)),
            maintenance_lock: Default::default(),
            shutdown_tx: tokio::sync::watch::channel(false).0,
            node_registry: Arc::new(NodeRegistry::new(16)),
            path_prefix: String::new(),
            web_dist_dir: None,
            session_backend: None,
            session_queue: std::sync::Arc::new(session_queue::SessionActorQueue::new(8, 30, 600)),
            workspaces: Arc::new(parking_lot::Mutex::new(
                crate::workspace_registry::WorkspaceRegistry::ephemeral(),
            )),
            canvas_store: CanvasStore::new(),
            cancel_tokens: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            active_turn_ids: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ask_user_manager: Arc::new(crate::ask_user::AskUserManager::new(
                tokio::sync::broadcast::channel(1).0,
            )),
        };

        let mut headers = HeaderMap::new();
        headers.insert("X-Webhook-Secret", HeaderValue::from_str(&secret).unwrap());

        let response = handle_webhook(
            State(state),
            test_connect_info(),
            headers,
            Ok(Json(WebhookBody {
                message: "hello".into(),
                ..Default::default()
            })),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(provider_impl.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn require_localhost_accepts_ipv4_loopback() {
        let peer = std::net::SocketAddr::from(([127, 0, 0, 1], 12345));
        assert!(require_localhost(&peer).is_ok());
    }

    #[test]
    fn require_localhost_accepts_ipv6_loopback() {
        let peer = std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 12345));
        assert!(require_localhost(&peer).is_ok());
    }

    #[test]
    fn require_localhost_rejects_non_loopback_ipv4() {
        let peer = std::net::SocketAddr::from(([192, 168, 1, 100], 12345));
        let err = require_localhost(&peer).unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn require_localhost_rejects_non_loopback_ipv6() {
        let peer = std::net::SocketAddr::from((
            std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1),
            12345,
        ));
        let err = require_localhost(&peer).unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn webhook_body_deserializes_persona_field() {
        // Persona is optional; absence must still parse (backward compatible).
        let without: WebhookBody = serde_json::from_str(r#"{"message":"hi"}"#).unwrap();
        assert_eq!(without.message, "hi");
        assert!(without.persona.is_none());

        // Presence parses the persona name.
        let with: WebhookBody =
            serde_json::from_str(r#"{"message":"hi","persona":"analyst"}"#).unwrap();
        assert_eq!(with.message, "hi");
        assert_eq!(with.persona.as_deref(), Some("analyst"));
    }
}
