//! LLM provider implementations for ClawSeed.
//!
//! Supports multiple API protocols:
//! - OpenAI-compatible (generic)
//! - Anthropic (native protocol)
//! - Google Gemini
//! - AWS Bedrock

pub mod aliases;
pub mod anthropic;
pub mod auth;
pub mod balance;
pub mod bedrock;
pub mod compatible;
pub mod factory;
pub mod gemini;
pub mod models_dev;
pub mod multimodal;
pub mod options;
pub mod registry;
pub mod reliable;
mod responses;
pub mod traits;

// Re-export utility functions so that submodules can reference them as
// `crate::sanitize_api_error`, `super::api_error`, etc.
pub use aliases::MAX_API_ERROR_CHARS;
pub use options::{
    ProviderRuntimeOptions, REASONING_EFFORT_LEVELS, api_error, normalize_reasoning_effort,
    provider_runtime_options_from_config, resolve_provider_credential, sanitize_api_error,
};

/// Create a resilient provider using a specific factory registry.
///
/// This is the core implementation. The public `create_resilient_provider_with_options`
/// delegates here with the default registry.
pub fn create_resilient_provider_with_registry(
    registry: &factory::ProviderFactoryRegistry,
    provider_name: &str,
    api_key: Option<&str>,
    base_url: Option<&str>,
    reliability: &clawseed_config::schema::ReliabilityConfig,
    options: &ProviderRuntimeOptions,
) -> anyhow::Result<Box<dyn clawseed_api::provider::Provider>> {
    use crate::compatible::{AuthStyle, OpenAiCompatibleProvider};
    use crate::reliable::ReliableProvider;

    let resolved_key = resolve_provider_credential(provider_name, api_key);
    let key_ref = resolved_key.as_deref();

    let explicit_protocol = options.wire_api.as_deref();
    let factory = registry.get(provider_name).or_else(|| {
        base_url
            .and_then(factory::provider_hint_from_base_url)
            .and_then(|hint| registry.get(hint))
    });
    let provider: Box<dyn clawseed_api::provider::Provider> = if provider_name
        == auth::chatgpt_plan::PROFILE
    {
        Box::new(responses::ResponsesProvider::subscription(options)?)
    } else if explicit_protocol == Some("responses") {
        Box::new(responses::ResponsesProvider::new(
            base_url, api_key, options,
        )?)
    } else if explicit_protocol == Some("anthropic") {
        let url = base_url.map(|url| url.trim_end_matches('/').trim_end_matches("/v1"));
        let provider = anthropic::AnthropicProvider::with_base_url(api_key, url)
            .with_reasoning_effort(options.reasoning_effort.clone());
        Box::new(
            provider.with_max_tokens(
                options
                    .provider_max_tokens
                    .unwrap_or(clawseed_api::provider::BASELINE_MAX_TOKENS),
            ),
        )
    } else if explicit_protocol == Some("chat_completions") {
        // Prefer a known factory so provider-specific transport requirements
        // (for example OpenCode Go's session and User-Agent headers) survive
        // an explicit `wire_api = "chat_completions"`.
        if let Some(f) = factory.as_ref() {
            f.create(provider_name, key_ref, base_url, options)?
        } else {
            let url =
                base_url.ok_or_else(|| anyhow::anyhow!("Chat Completions requires a base URL"))?;
            Box::new(
                OpenAiCompatibleProvider::new(provider_name, url, api_key, AuthStyle::Bearer)
                    .with_runtime_options(options),
            )
        }
    } else if let Some(f) = factory.as_ref() {
        f.create(provider_name, key_ref, base_url, options)?
    } else {
        // Fallback: treat as OpenAI-compatible
        let url = match base_url {
            Some(u) => u.to_string(),
            None => {
                if provider_name.starts_with("http://") || provider_name.starts_with("https://") {
                    provider_name.to_string()
                } else {
                    anyhow::bail!(
                        "Unknown provider '{}'. Set base_url to use it as an OpenAI-compatible endpoint, \
                         or choose a known provider name.",
                        provider_name
                    );
                }
            }
        };
        let mut p = OpenAiCompatibleProvider::new(provider_name, &url, key_ref, AuthStyle::Bearer);
        if let Some(extra) = options.provider_extra.clone() {
            p = p.with_provider_extra(extra);
        }
        Box::new(p.with_runtime_options(options))
    };

    // Wrap in ReliableProvider with retry/backoff and extra API keys.
    let reliable = ReliableProvider::new(
        vec![(provider_name.to_string(), provider)],
        reliability.max_retries,
        reliability.provider_backoff_ms,
    )
    .with_api_keys(reliability.api_keys.clone());

    Ok(Box::new(reliable))
}

/// Create a resilient provider with fallback and retry.
///
/// Uses the default provider factory registry to look up the provider by name (or alias),
/// then wraps it in `ReliableProvider` with the given reliability config.
pub fn create_resilient_provider_with_options(
    provider_name: &str,
    api_key: Option<&str>,
    base_url: Option<&str>,
    reliability: &clawseed_config::schema::ReliabilityConfig,
    options: &ProviderRuntimeOptions,
) -> anyhow::Result<Box<dyn clawseed_api::provider::Provider>> {
    static REGISTRY: std::sync::LazyLock<factory::ProviderFactoryRegistry> =
        std::sync::LazyLock::new(factory::default_provider_factory_registry);
    create_resilient_provider_with_registry(
        &REGISTRY,
        provider_name,
        api_key,
        base_url,
        reliability,
        options,
    )
}

/// Create a resilient provider with fallback and retry using default runtime options.
pub fn create_resilient_provider(
    provider_name: &str,
    api_key: Option<&str>,
    base_url: Option<&str>,
    reliability: &clawseed_config::schema::ReliabilityConfig,
) -> anyhow::Result<Box<dyn clawseed_api::provider::Provider>> {
    create_resilient_provider_with_options(
        provider_name,
        api_key,
        base_url,
        reliability,
        &ProviderRuntimeOptions::default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_api::provider::{ChatMessage, ChatRequest};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn explicit_chat_completions_keeps_opencode_go_headers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 2048];
            loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert_ne!(n, 0);
                request.extend_from_slice(&chunk[..n]);
                if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    let content_length: usize = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    if request.len() >= end + 4 + content_length {
                        assert!(
                            headers.contains("x-opencode-session: ses_conv_001"),
                            "missing session header: {headers}"
                        );
                        assert!(
                            headers.contains("user-agent: clawseed/"),
                            "missing clawseed user-agent: {headers}"
                        );
                        break;
                    }
                }
            }
            let body = r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#;
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let options = ProviderRuntimeOptions {
            wire_api: Some("chat_completions".to_string()),
            ..ProviderRuntimeOptions::default()
        };
        let provider = create_resilient_provider_with_options(
            "opencode-go",
            Some("test-key"),
            Some(&format!("http://{addr}/v1")),
            &clawseed_config::schema::ReliabilityConfig::default(),
            &options,
        )
        .unwrap();
        let messages = [ChatMessage::user("hello")];
        provider
            .chat(
                ChatRequest {
                    messages: &messages,
                    tools: None,
                    provider_extra: None,
                    session_id: Some("conv_001"),
                },
                "deepseek-v4.1-flash",
                None,
            )
            .await
            .unwrap();
        server.await.unwrap();
    }
}
