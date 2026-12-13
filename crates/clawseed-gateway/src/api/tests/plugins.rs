use super::*;
use axum::extract::State;
use std::fs;

#[tokio::test]
async fn lists_plugin_manifest_and_policy() {
    let root = tempfile::tempdir().expect("temp root");
    let plugin_dir = root.path().join(".clawseed/plugins/example.echo");
    fs::create_dir_all(&plugin_dir).expect("plugin directory");
    fs::write(plugin_dir.join("main.py"), "print('ok')\n").expect("entry");
    fs::write(
        plugin_dir.join("manifest.json"),
        serde_json::json!({
            "schema_version": 1,
            "plugin_id": "example.echo",
            "name": "Echo",
            "version": "1.0.0",
            "entry": "main.py",
            "protocol": {"versions": [2], "transport": "stdio"},
            "runtime": {"language": "python"}
        })
        .to_string(),
    )
    .expect("manifest");

    let mut config = clawseed_config::schema::Config {
        workspace_dir: root.path().to_path_buf(),
        ..Default::default()
    };
    config.plugins.enabled = true;
    let state = test_state(config);
    let response = crate::api::handle_api_plugins(State(state), axum::http::HeaderMap::new())
        .await
        .into_response();
    let body = response_json(response).await;
    assert_eq!(body["plugins"][0]["plugin_id"], "example.echo");
    assert_eq!(body["plugins"][0]["status"], "enabled");
}

#[tokio::test]
async fn plugin_config_patch_rejects_invalid_ids_and_updates_section() {
    let state = test_state(clawseed_config::schema::Config::default());
    let invalid = crate::api::handle_api_plugins_config(
        State(state.clone()),
        axum::http::HeaderMap::new(),
        axum::Json(crate::api::PluginConfigPatch {
            enabled: None,
            extra_roots: None,
            max_loaded: None,
            allowed: Some(vec!["Bad ID".into()]),
            denied: None,
        }),
    )
    .await
    .into_response();
    assert_eq!(invalid.status(), axum::http::StatusCode::BAD_REQUEST);

    let updated = crate::api::handle_api_plugins_config(
        State(state.clone()),
        axum::http::HeaderMap::new(),
        axum::Json(crate::api::PluginConfigPatch {
            enabled: Some(true),
            extra_roots: Some(vec!["/tmp/plugins".into()]),
            max_loaded: Some(8),
            allowed: Some(vec!["example.echo".into()]),
            denied: Some(Vec::new()),
        }),
    )
    .await
    .into_response();
    assert_eq!(updated.status(), axum::http::StatusCode::OK);
    assert!(state.config.lock().plugins.enabled);
    assert_eq!(state.config.lock().plugins.max_loaded, 8);
}

#[tokio::test]
async fn deletes_workspace_plugin_and_cleans_policy() {
    let root = tempfile::tempdir().expect("temp root");
    let plugin_dir = root.path().join(".clawseed/plugins/example.echo");
    std::fs::create_dir_all(&plugin_dir).expect("plugin directory");
    std::fs::write(plugin_dir.join("manifest.json"), "{}").expect("manifest");
    let mut config = clawseed_config::schema::Config {
        workspace_dir: root.path().to_path_buf(),
        ..Default::default()
    };
    config.plugins.enabled = true;
    config.plugins.allowed = vec!["example.echo".into()];
    config.plugins.denied = vec!["example.echo".into()];
    let state = test_state(config);
    let response = crate::api::handle_api_plugin_delete(
        State(state.clone()),
        axum::http::HeaderMap::new(),
        axum::extract::Path("example.echo".into()),
    )
    .await
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    assert!(!plugin_dir.exists());
    assert!(state.config.lock().plugins.allowed.is_empty());
    assert!(state.config.lock().plugins.denied.is_empty());
}

struct ReloadMockTool(&'static str);

#[async_trait]
impl clawseed_api::tool::Tool for ReloadMockTool {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        "mock"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }
    async fn execute(
        &self,
        _args: serde_json::Value,
        _ctx: &dyn clawseed_api::tool_context::ToolContext,
    ) -> anyhow::Result<clawseed_api::tool::ToolResult> {
        Ok(clawseed_api::tool::ToolResult {
            media: Vec::new(),
            success: true,
            output: "ok".into(),
            error: None,
            presentation: None,
        })
    }
}

#[tokio::test]
async fn reload_requires_auth() {
    let mut state = test_state(clawseed_config::schema::Config::default());
    state.pairing = Arc::new(PairingGuard::new(true, &[]));
    let response =
        crate::api::handle_api_plugins_reload(State(state), axum::http::HeaderMap::new(), None)
            .await
            .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn reload_empty_workspace_bumps_epoch() {
    let root = tempfile::tempdir().expect("temp root");
    let config = clawseed_config::schema::Config {
        workspace_dir: root.path().to_path_buf(),
        ..Default::default()
    };
    let state = test_state(config);
    let before = state.tools_epoch.load(std::sync::atomic::Ordering::Acquire);
    let response = crate::api::handle_api_plugins_reload(
        State(state.clone()),
        axum::http::HeaderMap::new(),
        None,
    )
    .await
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["status"], "ok");
    assert_eq!(body["registered_tools"].as_array().unwrap().len(), 0);
    assert_eq!(body["reload_required"], false);
    assert!(state.tools_epoch.load(std::sync::atomic::Ordering::Acquire) > before);
}

#[tokio::test]
async fn reload_removes_stale_plugin_tools_and_keeps_builtins() {
    use clawseed_api::tool_registry::ToolSource;

    let root = tempfile::tempdir().expect("temp root");
    let config = clawseed_config::schema::Config {
        workspace_dir: root.path().to_path_buf(),
        ..Default::default()
    };
    let state = test_state(config);
    let registry = state
        .tool_registry
        .as_any()
        .downcast_ref::<clawseed_agent::tool_registry::DefaultToolRegistry>()
        .expect("default registry");
    registry.register_arc(Arc::new(ReloadMockTool("builtin_x")), ToolSource::BuiltIn);
    registry.register_arc(
        Arc::new(ReloadMockTool("p__one")),
        ToolSource::Plugin {
            plugin_id: "p".into(),
        },
    );
    *state.shared_builtin_tools.write() = vec![
        Arc::new(ReloadMockTool("builtin_x")) as Arc<dyn clawseed_api::tool::Tool>,
        Arc::new(ReloadMockTool("p__one")) as Arc<dyn clawseed_api::tool::Tool>,
    ]
    .into();
    state.shared_tool_sources.write().insert(
        "p__one".to_string(),
        ToolSource::Plugin {
            plugin_id: "p".into(),
        },
    );

    let response = crate::api::handle_api_plugins_reload(
        State(state.clone()),
        axum::http::HeaderMap::new(),
        None,
    )
    .await
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::OK);

    let mut names = state.tool_registry.all_tool_names();
    names.sort();
    assert_eq!(names, vec!["builtin_x"]);
    let bundle = state.shared_builtin_tools.read();
    let bundle_names: Vec<&str> = bundle.iter().map(|tool| tool.name()).collect();
    assert_eq!(bundle_names, vec!["builtin_x"]);
    assert!(state.shared_tool_sources.read().is_empty());
}

#[tokio::test]
async fn reload_rejects_unknown_persona_before_touching_state() {
    let state = test_state(clawseed_config::schema::Config::default());
    let before = state.tools_epoch.load(std::sync::atomic::Ordering::Acquire);
    let response = crate::api::handle_api_plugins_reload(
        State(state.clone()),
        axum::http::HeaderMap::new(),
        Some(axum::Json(crate::api::ReloadPluginsBody {
            admit_to: vec!["ghost".into()],
        })),
    )
    .await
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        state.tools_epoch.load(std::sync::atomic::Ordering::Acquire),
        before
    );
}
