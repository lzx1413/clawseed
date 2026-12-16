//! Provider configuration.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Provider configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProvidersConfig {
    /// Default provider name (e.g. "openai", "anthropic", "gemini", "bedrock").
    #[serde(default)]
    pub default: Option<String>,

    /// Default model name.
    #[serde(default)]
    pub default_model: Option<String>,

    /// Default API key.
    #[serde(default)]
    pub default_api_key: Option<String>,

    /// Default base URL for the provider.
    #[serde(default)]
    pub default_base_url: Option<String>,

    /// Default timeout in seconds.
    #[serde(default)]
    pub default_timeout_secs: Option<u64>,

    /// Extra HTTP headers to send with every request.
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,

    /// Named provider configurations.
    #[serde(default)]
    pub models: HashMap<String, ModelProviderConfig>,

    /// Model routing rules.
    #[serde(default)]
    pub model_routes: Vec<ModelRouteConfig>,

    /// Embedding model routing.
    #[serde(default)]
    pub embedding_routes: Vec<EmbeddingRouteConfig>,

    /// Fallback provider when the primary fails.
    #[serde(default)]
    pub fallback: Option<String>,

    /// Reasoning effort level (none/minimal/low/medium/high/xhigh).
    #[serde(default)]
    pub reasoning_effort: Option<String>,

    /// Enable reasoning/thinking mode.
    #[serde(default)]
    pub reasoning_enabled: Option<bool>,
}

/// User override for image input; automatic mode preserves provider detection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisionMode {
    #[default]
    Auto,
    Enabled,
    Disabled,
}

/// Per-model provider configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelProviderConfig {
    #[serde(default)]
    pub vision: VisionMode,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_path: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Models discovered from the provider's `/models` endpoint. This is a
    /// cached list used by clients when selecting a model per persona.
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    #[serde(default)]
    pub wire_api: Option<String>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    /// Context window in tokens for this provider channel.
    ///
    /// Used for automatic compaction and context-pressure reporting. A
    /// per-model entry in `model_context_windows` takes precedence.
    #[serde(default)]
    pub context_window_tokens: Option<usize>,
    /// Per-model context window overrides for this channel.
    #[serde(default)]
    pub model_context_windows: HashMap<String, usize>,
    /// Reasoning effort for models that expose an effort parameter.
    /// Supported values include none, minimal, low, medium, high, and xhigh.
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// Supported reasoning-effort levels for this channel.
    /// `None` auto-detects by protocol/model; an empty list disables sending
    /// reasoning parameters; a non-empty list restricts allowed custom levels.
    #[serde(default)]
    pub reasoning_levels: Option<Vec<String>>,
    #[serde(default)]
    pub provider_extra: Option<serde_json::Value>,
    /// When true, system messages are merged into the first user message.
    #[serde(default)]
    pub merge_system_into_user: bool,
}

impl ModelProviderConfig {
    /// Resolve the effective context window for `model` on this channel.
    ///
    /// Explicit per-model overrides win over the channel default. Non-positive
    /// values are treated as unset.
    pub fn context_window_for(&self, model: &str) -> Option<usize> {
        self.model_context_windows
            .get(model)
            .copied()
            .filter(|tokens| *tokens > 0)
            .or_else(|| self.context_window_tokens.filter(|tokens| *tokens > 0))
    }
}

/// A model routing rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRouteConfig {
    pub hint: String,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub api_key: Option<String>,
}

/// An embedding model routing rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddingRouteConfig {
    pub hint: String,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub dimensions: Option<usize>,
    #[serde(default)]
    pub api_key: Option<String>,
}

impl ProvidersConfig {
    /// Resolve an explicitly selected API-key channel without borrowing other credentials.
    pub fn channel_credentials(&self, id: &str) -> Result<(&str, Option<&str>), String> {
        let channel = self
            .models
            .get(id)
            .ok_or_else(|| format!("Provider '{id}' is missing. Select another provider."))?;
        let key = channel
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty() && *key != "***MASKED***")
            .ok_or_else(|| format!("Configure an API key for provider '{id}'."))?;
        Ok((
            key,
            channel
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty()),
        ))
    }

    /// Return the fallback provider configuration, if any is defined.
    ///
    /// If a `fallback` provider name is set and a matching entry exists in
    /// `models`, returns a reference to that entry. Otherwise returns `None`.
    pub fn fallback_provider(&self) -> Option<&ModelProviderConfig> {
        self.fallback
            .as_deref()
            .and_then(|name| self.models.get(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_window_prefers_model_override_then_channel_default() {
        let mut profile = ModelProviderConfig {
            context_window_tokens: Some(128_000),
            ..Default::default()
        };
        profile
            .model_context_windows
            .insert("long-context".into(), 1_000_000);
        profile.model_context_windows.insert("disabled".into(), 0);

        assert_eq!(profile.context_window_for("long-context"), Some(1_000_000));
        assert_eq!(profile.context_window_for("other"), Some(128_000));
        assert_eq!(profile.context_window_for("disabled"), Some(128_000));

        profile.context_window_tokens = Some(0);
        assert_eq!(profile.context_window_for("other"), None);
    }
}
