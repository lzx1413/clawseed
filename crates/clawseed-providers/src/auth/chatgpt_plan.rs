//! Credentials issued to the mobile application's own ChatGPT registration.
use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const PROFILE: &str = "chatgpt-subscription";
pub const API: &str = "https://api.openai.com/v1";
const TOKEN_URL: &str = "https://auth.openai.com/api/accounts/oauth/token";
static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Serialize, Deserialize)]
struct Session {
    client_id: String,
    access_token: String,
    refresh_token: String,
    expires_at: i64,
}

#[derive(Deserialize)]
struct Renewal {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: i64,
    scope: Option<String>,
}

pub async fn access_token(config_dir: &Path) -> anyhow::Result<String> {
    let _guard = REFRESH.lock().await;
    let dir = config_dir.join("chatgpt");
    let active = tokio::fs::read_to_string(dir.join("active"))
        .await
        .context("Sign in with ChatGPT on this device")?;
    let id = uuid::Uuid::parse_str(active.trim())?;
    let path = dir.join(id.to_string());
    let mut session: Session = serde_json::from_slice(&tokio::fs::read(&path).await?)?;
    let now = chrono::Utc::now().timestamp();
    if now + 60 >= session.expires_at {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(20))
            .build()?;
        let token: Renewal = client
            .post(TOKEN_URL)
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", session.refresh_token.as_str()),
                ("client_id", session.client_id.as_str()),
                ("resource", API),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        ensure!(
            token.scope.as_deref().is_none_or(|scope| scope
                .split_whitespace()
                .any(|s| s == "chatgpt.tokens.use.direct")),
            "ChatGPT plan permission is required"
        );
        session.access_token = token.access_token;
        if let Some(refresh) = token.refresh_token {
            session.refresh_token = refresh;
        }
        session.expires_at = now + token.expires_in;
        let temp = dir.join(uuid::Uuid::new_v4().to_string());
        let mut opts = tokio::fs::OpenOptions::new();
        opts.create_new(true).write(true);
        crate::platform::fs::apply_private_file_mode(&mut opts);
        let mut file = opts.open(&temp).await?;
        tokio::io::AsyncWriteExt::write_all(&mut file, &serde_json::to_vec(&session)?).await?;
        file.sync_all().await?;
        tokio::fs::rename(temp, &path).await?;
    }
    Ok(session.access_token)
}

pub async fn models(dir: &Path) -> anyhow::Result<Vec<String>> {
    let token = access_token(dir).await?;
    let response: serde_json::Value = reqwest::Client::new()
        .get(format!("{API}/models"))
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let list = response["models"]
        .as_array()
        .context("Missing ChatGPT model catalog")?;
    Ok(list
        .iter()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| m["slug"].as_str().map(String::from))
        .collect())
}
