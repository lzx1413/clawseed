use super::*;

#[tokio::test]
async fn status_exposes_embedding_repair_progress() {
    let state = test_state(clawseed_config::schema::Config::default());
    let response = handle_api_status(State(state), HeaderMap::new())
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["memory"]["embedding_repair"]["state"], "idle");
    assert_eq!(body["memory"]["embedding_repair"]["pending"], 2);
}

#[tokio::test]
async fn embedding_repair_endpoint_returns_progress_snapshot() {
    let mut state = test_state(clawseed_config::schema::Config::default());
    state.pairing = Arc::new(PairingGuard::new(true, &[]));
    let unauthorized = handle_api_memory_repair_embeddings(State(state.clone()), HeaderMap::new())
        .await
        .into_response();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    state.pairing = Arc::new(PairingGuard::new(false, &[]));
    let response = handle_api_memory_repair_embeddings(State(state), HeaderMap::new())
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["status"], "ok");
    assert_eq!(body["repair"]["state"], "completed");
    assert_eq!(body["repair"]["processed"], 2);
    assert_eq!(body["repair"]["total"], 2);
    assert_eq!(body["repair"]["pending"], 0);
}
