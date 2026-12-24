use super::*;

fn config_with_temp_save_path() -> (clawseed_config::schema::Config, tempfile::TempDir) {
    let temp_dir = tempfile::tempdir().expect("temp config dir");
    let config = clawseed_config::schema::Config {
        config_path: temp_dir.path().join("clawseed.toml"),
        ..Default::default()
    };
    (config, temp_dir)
}

#[tokio::test]
async fn persona_api_exposes_a_non_deletable_default_persona() {
    let (mut config, _temp_dir) = config_with_temp_save_path();
    config.providers.fallback = Some("openai".to_string());
    config.providers.models.insert(
        "openai".to_string(),
        serde_json::from_value(serde_json::json!({"model": "gpt-default"})).unwrap(),
    );
    config.agents.insert(
        "default".to_string(),
        clawseed_config::schema::AgentEntryConfig {
            api_key: Some("existing-key".to_string()),
            ..Default::default()
        },
    );
    let state = test_state(config);
    let headers = axum::http::HeaderMap::new();

    let get_response = handle_api_persona_get(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("default".to_string()),
    )
    .await
    .into_response();
    assert_eq!(get_response.status(), axum::http::StatusCode::OK);
    let detail = response_json(get_response).await;
    assert_eq!(detail["is_persona"], true);
    assert_eq!(detail["provider"], "openai");
    assert_eq!(detail["model"], "gpt-default");
    assert_eq!(detail["inherited_max_tool_iterations"], 25);

    let list_response =
        handle_api_personas_list(axum::extract::State(state.clone()), headers.clone())
            .await
            .into_response();
    assert_eq!(list_response.status(), axum::http::StatusCode::OK);
    let list = response_json(list_response).await;
    let defaults: Vec<_> = list["personas"]
        .as_array()
        .expect("personas array")
        .iter()
        .filter(|entry| entry["name"] == "default")
        .collect();
    assert_eq!(defaults.len(), 1);
    assert_eq!(defaults[0]["is_persona"], true);
    assert_eq!(defaults[0]["model"], "gpt-default");

    let delete_response = handle_api_persona_delete(
        axum::extract::State(state),
        headers,
        axum::extract::Path("default".to_string()),
    )
    .await
    .into_response();
    assert_eq!(
        delete_response.status(),
        axum::http::StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn default_persona_with_overrides_inherits_active_provider_and_model() {
    let (mut config, _temp_dir) = config_with_temp_save_path();
    config.providers.fallback = Some("opencode-go".to_string());
    config.providers.models.insert(
        "opencode-go".to_string(),
        serde_json::from_value(serde_json::json!({
            "model": "deepseek-v4.1-flash",
            "vision": "enabled",
            "reasoning_effort": "high"
        }))
        .unwrap(),
    );
    config.agents.insert(
        "default".to_string(),
        clawseed_config::schema::AgentEntryConfig {
            allowed_tools: vec!["shell".to_string()],
            max_tool_iterations: Some(50),
            ..Default::default()
        },
    );
    let state = test_state(config);
    let headers = axum::http::HeaderMap::new();
    let response = handle_api_persona_get(
        axum::extract::State(state),
        headers,
        axum::extract::Path("default".to_string()),
    )
    .await
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let detail = response_json(response).await;
    assert_eq!(detail["is_persona"], true);
    assert_eq!(detail["provider"], "opencode-go");
    assert_eq!(detail["model"], "deepseek-v4.1-flash");
    assert_eq!(detail["reasoning_effort"], "high");
    assert_eq!(detail["vision"], "enabled");
    assert_eq!(detail["thinking_enabled"], false);
    assert_eq!(detail["uses_provider_defaults"], true);
    assert_eq!(detail["max_tool_iterations"], 50);
    assert_eq!(detail["permission_mode"], "readonly");
}

#[tokio::test]
async fn default_persona_overrides_win_over_inherited_llm_defaults() {
    let (mut config, _temp_dir) = config_with_temp_save_path();
    config.providers.fallback = Some("opencode-go".to_string());
    config.providers.models.insert(
        "opencode-go".to_string(),
        serde_json::from_value(serde_json::json!({"model": "active-model"})).unwrap(),
    );
    config.providers.models.insert(
        "other".to_string(),
        serde_json::from_value(serde_json::json!({"model": "other-default"})).unwrap(),
    );
    config.agents.insert(
        "default".to_string(),
        clawseed_config::schema::AgentEntryConfig {
            provider: Some("other".to_string()),
            model: Some("pinned-model".to_string()),
            thinking_enabled: Some(true),
            reasoning_effort: Some("low".to_string()),
            vision: Some(clawseed_config::schema::VisionMode::Disabled),
            allowed_tools: vec!["shell".to_string()],
            ..Default::default()
        },
    );
    let state = test_state(config);
    let headers = axum::http::HeaderMap::new();
    let response = handle_api_persona_get(
        axum::extract::State(state),
        headers,
        axum::extract::Path("default".to_string()),
    )
    .await
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let detail = response_json(response).await;
    assert_eq!(detail["provider"], "other");
    assert_eq!(detail["model"], "pinned-model");
    assert_eq!(detail["reasoning_effort"], "low");
    assert_eq!(detail["vision"], "disabled");
    assert_eq!(detail["thinking_enabled"], true);
    assert_eq!(detail["uses_provider_defaults"], false);
}

#[tokio::test]
async fn persona_api_round_trips_model_thinking_and_visuals() {
    let (config, _temp_dir) = config_with_temp_save_path();
    let state = test_state(config);
    let headers = axum::http::HeaderMap::new();

    let put_response = handle_api_persona_put(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("translator".to_string()),
        axum::Json(PersonaPutBody {
            provider: None,
            identity: None,
            system_prompt: Some("Translate between English and Chinese.".to_string()),
            memory_namespace: Some("translator".to_string()),
            allowed_tools: vec!["web_search".to_string(), "memory_*".to_string()],
            denied_tools: Vec::new(),
            denied_skills: vec!["skill-a".to_string()],
            model: Some("gpt-4.1-mini".to_string()),
            thinking_enabled: Some(true),
            reasoning_effort: Some("high".to_string()),
            max_tool_iterations: Some(40),
            vision: Some(clawseed_config::schema::VisionMode::Disabled),
            avatar: Some("译".to_string()),
            color: Some("#0F766E".to_string()),
            permission_mode: Some(clawseed_config::schema::AutonomyLevel::Supervised),
        }),
    )
    .await
    .into_response();
    assert_eq!(put_response.status(), axum::http::StatusCode::OK);

    let get_response = handle_api_persona_get(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("translator".to_string()),
    )
    .await
    .into_response();
    assert_eq!(get_response.status(), axum::http::StatusCode::OK);
    let detail = response_json(get_response).await;
    assert_eq!(detail["name"], "translator");
    assert_eq!(detail["is_persona"], true);
    assert_eq!(
        detail["system_prompt"],
        "Translate between English and Chinese."
    );
    assert_eq!(detail["memory_namespace"], "translator");
    assert_eq!(detail["allowed_tools"][0], "web_search");
    assert_eq!(detail["denied_skills"][0], "skill-a");
    assert_eq!(detail["model"], "gpt-4.1-mini");
    assert_eq!(detail["thinking_enabled"], true);
    assert_eq!(detail["reasoning_effort"], "high");
    assert_eq!(detail["max_tool_iterations"], 40);
    assert_eq!(detail["vision"], "disabled");
    assert_eq!(detail["avatar"], "译");
    assert_eq!(detail["color"], "#0F766E");

    let list_response = handle_api_personas_list(axum::extract::State(state), headers)
        .await
        .into_response();
    assert_eq!(list_response.status(), axum::http::StatusCode::OK);
    let list = response_json(list_response).await;
    let persona = list["personas"]
        .as_array()
        .expect("personas array")
        .iter()
        .find(|entry| entry["name"] == "translator")
        .expect("translator persona");
    assert_eq!(persona["model"], "gpt-4.1-mini");
    assert_eq!(persona["thinking_enabled"], true);
    assert_eq!(persona["reasoning_effort"], "high");
    assert_eq!(persona["max_tool_iterations"], 40);
    assert_eq!(persona["vision"], "disabled");
    assert_eq!(persona["avatar"], "译");
    assert_eq!(persona["color"], "#0F766E");
    assert_eq!(persona["permission_mode"], "supervised");
}

#[tokio::test]
async fn persona_api_max_tool_iterations_inherits_and_rejects_zero() {
    let (config, _temp_dir) = config_with_temp_save_path();
    let state = test_state(config);
    let headers = axum::http::HeaderMap::new();

    let put_body = |iterations: Option<usize>| PersonaPutBody {
        provider: None,
        identity: None,
        system_prompt: Some("work".to_string()),
        memory_namespace: None,
        allowed_tools: Vec::new(),
        denied_tools: Vec::new(),
        denied_skills: Vec::new(),
        model: None,
        thinking_enabled: None,
        reasoning_effort: None,
        max_tool_iterations: iterations,
        vision: None,
        avatar: None,
        color: None,
        permission_mode: None,
    };

    // Explicit override round-trips through GET.
    let put = handle_api_persona_put(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("worker".to_string()),
        axum::Json(put_body(Some(40))),
    )
    .await
    .into_response();
    assert_eq!(put.status(), axum::http::StatusCode::OK);
    let get = handle_api_persona_get(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("worker".to_string()),
    )
    .await
    .into_response();
    let detail = response_json(get).await;
    assert_eq!(detail["max_tool_iterations"], 40);
    assert_eq!(detail["is_persona"], true);

    // Null clears the override back to inheritance.
    let put = handle_api_persona_put(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("worker".to_string()),
        axum::Json(put_body(None)),
    )
    .await
    .into_response();
    assert_eq!(put.status(), axum::http::StatusCode::OK);
    let get = handle_api_persona_get(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("worker".to_string()),
    )
    .await
    .into_response();
    let detail = response_json(get).await;
    assert!(detail["max_tool_iterations"].is_null());

    // Zero is rejected and leaves the stored entry untouched.
    let put = handle_api_persona_put(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("worker".to_string()),
        axum::Json(put_body(Some(0))),
    )
    .await
    .into_response();
    assert_eq!(put.status(), axum::http::StatusCode::BAD_REQUEST);
    let get = handle_api_persona_get(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("worker".to_string()),
    )
    .await
    .into_response();
    let detail = response_json(get).await;
    assert!(detail["max_tool_iterations"].is_null());

    // The entry-less default persona reports inheritance (null), so a
    // full-field PUT round-trip never pins the global value as an override.
    let get = handle_api_persona_get(
        axum::extract::State(state),
        headers,
        axum::extract::Path("default".to_string()),
    )
    .await
    .into_response();
    let detail = response_json(get).await;
    assert!(detail["max_tool_iterations"].is_null());
}

#[tokio::test]
async fn persona_put_marks_empty_tools_as_explicit_none() {
    let (config, _temp_dir) = config_with_temp_save_path();
    let state = test_state(config);
    let headers = axum::http::HeaderMap::new();
    let body: PersonaPutBody = serde_json::from_value(serde_json::json!({
        "model": "gpt-4.1-mini",
        "allowed_tools": [],
    }))
    .unwrap();

    let put = handle_api_persona_put(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("empty".to_string()),
        axum::extract::Json(body),
    )
    .await
    .into_response();
    assert_eq!(put.status(), axum::http::StatusCode::OK);

    let saved = state
        .config
        .lock()
        .agents
        .get("empty")
        .cloned()
        .expect("saved persona");
    assert_eq!(
        saved.allowed_tools,
        vec![clawseed_config::schema::PERSONA_NO_TOOLS.to_string()]
    );

    // Clients see an empty list plus the explicit flag, never the sentinel.
    let detail = response_json(
        handle_api_persona_get(
            axum::extract::State(state),
            headers,
            axum::extract::Path("empty".to_string()),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(detail["tools_configured"], true);
    assert_eq!(detail["allowed_tools"], serde_json::json!([]));
}

#[tokio::test]
async fn persona_api_delete_removes_saved_entry() {
    let (mut config, _temp_dir) = config_with_temp_save_path();
    config.agents.insert(
        "temp".to_string(),
        clawseed_config::schema::AgentEntryConfig {
            system_prompt: Some("Temporary persona".to_string()),
            model: Some("gpt-4.1-mini".to_string()),
            ..Default::default()
        },
    );
    let state = test_state(config);
    let headers = axum::http::HeaderMap::new();

    let delete_response = handle_api_persona_delete(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("temp".to_string()),
    )
    .await
    .into_response();
    assert_eq!(delete_response.status(), axum::http::StatusCode::OK);

    let get_response = handle_api_persona_get(
        axum::extract::State(state),
        headers,
        axum::extract::Path("temp".to_string()),
    )
    .await
    .into_response();
    assert_eq!(get_response.status(), axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn persona_put_and_delete_manage_the_persona_workspace() {
    let (mut config, temp_dir) = config_with_temp_save_path();
    let anchor = temp_dir.path().join("ws");
    std::fs::create_dir_all(&anchor).unwrap();
    config.workspace_dir = anchor.clone();
    let state = test_state(config);
    state.workspaces.lock().set_anchor(&anchor).unwrap();
    let headers = axum::http::HeaderMap::new();
    let body: PersonaPutBody = serde_json::from_value(serde_json::json!({})).unwrap();

    let put = handle_api_persona_put(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("coder".to_string()),
        axum::extract::Json(body),
    )
    .await
    .into_response();
    assert_eq!(put.status(), axum::http::StatusCode::OK);

    let ws_path = state.workspaces.lock().persona_workspace_path("coder");
    assert!(ws_path.is_dir());
    let ws = state
        .workspaces
        .lock()
        .find_by_path(&ws_path.canonicalize().unwrap())
        .expect("persona workspace registered");
    assert_eq!(ws.title, "coder");

    // The default persona keeps the anchor workspace; no extra entry.
    let default_body: PersonaPutBody = serde_json::from_value(serde_json::json!({})).unwrap();
    let put_default = handle_api_persona_put(
        axum::extract::State(state.clone()),
        headers.clone(),
        axum::extract::Path("default".to_string()),
        axum::extract::Json(default_body),
    )
    .await
    .into_response();
    assert_eq!(put_default.status(), axum::http::StatusCode::OK);
    assert_eq!(state.workspaces.lock().list().len(), 2);

    // Deleting the persona unregisters its workspace but keeps the files.
    let file = ws_path.join("keep.txt");
    std::fs::write(&file, "x").unwrap();
    let delete = handle_api_persona_delete(
        axum::extract::State(state.clone()),
        headers,
        axum::extract::Path("coder".to_string()),
    )
    .await
    .into_response();
    assert_eq!(delete.status(), axum::http::StatusCode::OK);
    assert!(
        state
            .workspaces
            .lock()
            .find_by_path(&ws_path.canonicalize().unwrap())
            .is_none()
    );
    assert!(file.exists());
    assert!(state.workspaces.lock().default_workspace().is_some());
}
