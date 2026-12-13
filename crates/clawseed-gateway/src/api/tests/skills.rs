use super::*;
use axum::extract::State;
use std::fs;

fn write_skill(root: &std::path::Path, name: &str) -> std::path::PathBuf {
    let dir = root.join(".clawseed/skills").join(name);
    fs::create_dir_all(&dir).expect("skill dir");
    fs::write(
        dir.join("manifest.toml"),
        format!("[skill]\nname = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"test skill\"\n"),
    )
    .expect("manifest");
    fs::write(dir.join("SKILL.md"), "# test\n\nbody\n").expect("skill md");
    dir
}

fn workspace_config(root: &std::path::Path) -> clawseed_config::schema::Config {
    let mut config = clawseed_config::schema::Config {
        workspace_dir: root.to_path_buf(),
        ..Default::default()
    };
    config.skills.enabled = true;
    config
}

async fn delete(name: &str, state: AppState) -> axum::response::Response {
    crate::api::handle_api_skill_delete(
        State(state),
        axum::http::HeaderMap::new(),
        axum::extract::Path(name.to_string()),
    )
    .await
    .into_response()
}

#[tokio::test]
async fn deletes_workspace_skill_and_refreshes_index() {
    let root = tempfile::tempdir().expect("temp root");
    let dir = write_skill(root.path(), "my-skill");
    let state = test_state(workspace_config(root.path()));
    *state.skill_index.write() =
        clawseed_agent::skills::load_skill_index_with_roots(root.path(), &[]);
    assert_eq!(state.skill_index.read().len(), 1);

    let response = delete("my-skill", state.clone()).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    assert!(!dir.exists());
    assert!(state.skill_index.read().is_empty());
}

#[tokio::test]
async fn refuses_to_delete_builtin_skill() {
    let root = tempfile::tempdir().expect("temp root");
    // Seed the real built-in skills so the directory exists on disk.
    clawseed_agent::skills::builtin::ensure_builtin_skills(root.path());
    let state = test_state(workspace_config(root.path()));
    let dir = root.path().join(".clawseed/skills/plugin-authoring");
    assert!(dir.exists());

    let response = delete("plugin-authoring", state).await;
    assert_eq!(response.status(), axum::http::StatusCode::FORBIDDEN);
    assert!(dir.exists(), "built-in skill must survive a delete request");
}

#[tokio::test]
async fn unknown_skill_is_not_found() {
    let root = tempfile::tempdir().expect("temp root");
    let state = test_state(workspace_config(root.path()));
    let response = delete("does-not-exist", state).await;
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn rejects_path_traversal_in_skill_name() {
    let root = tempfile::tempdir().expect("temp root");
    let state = test_state(workspace_config(root.path()));
    for name in ["../secrets", "a/b", "a\\b", "..", ""] {
        let response = delete(name, state.clone()).await;
        assert_eq!(
            response.status(),
            axum::http::StatusCode::BAD_REQUEST,
            "name {name:?} must be rejected"
        );
    }
}

#[tokio::test]
async fn list_marks_builtin_skills() {
    let root = tempfile::tempdir().expect("temp root");
    clawseed_agent::skills::builtin::ensure_builtin_skills(root.path());
    write_skill(root.path(), "my-skill");
    let state = test_state(workspace_config(root.path()));
    *state.skill_index.write() =
        clawseed_agent::skills::load_skill_index_with_roots(root.path(), &[]);

    let response = crate::api::handle_api_skills(State(state), axum::http::HeaderMap::new())
        .await
        .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = response_json(response).await;
    let skills = body["skills"].as_array().expect("skills array");
    let builtin = skills
        .iter()
        .find(|s| s["name"] == "plugin-authoring")
        .expect("built-in skill listed");
    assert_eq!(builtin["builtin"], serde_json::json!(true));
    let custom = skills
        .iter()
        .find(|s| s["name"] == "my-skill")
        .expect("custom skill listed");
    assert_eq!(custom["builtin"], serde_json::json!(false));
}

#[tokio::test]
async fn refuses_skill_outside_the_workspace_skills_root() {
    let root = tempfile::tempdir().expect("temp root");
    let external = tempfile::tempdir().expect("external root");
    let dir = external.path().join("outside-skill");
    fs::create_dir_all(&dir).expect("external skill dir");
    fs::write(
        dir.join("manifest.toml"),
        "[skill]\nname = \"outside-skill\"\nversion = \"0.1.0\"\ndescription = \"external\"\n",
    )
    .expect("manifest");
    fs::write(dir.join("SKILL.md"), "# external\n").expect("skill md");

    let mut config = workspace_config(root.path());
    config.skills.extra_roots = vec![external.path().display().to_string()];
    let state = test_state(config);

    let response = delete("outside-skill", state).await;
    assert_eq!(response.status(), axum::http::StatusCode::FORBIDDEN);
    assert!(dir.exists(), "externally managed skill must not be deleted");
}
