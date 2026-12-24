//! Tool registry — convenience function for the binary to register all built-in tools.

use clawseed_api::tool::Tool;
use clawseed_config::schema::Config;
use std::path::PathBuf;
use std::sync::Arc;

fn is_deepseek_provider_name(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase();
    normalized == "deepseek"
        || normalized == "deepseek-search"
        || normalized == "deepseek_search"
        || normalized
            .strip_prefix("custom:")
            .and_then(|url| reqwest::Url::parse(url).ok())
            .and_then(|url| url.host_str().map(|host| host == "api.deepseek.com"))
            .unwrap_or(false)
}

fn is_deepseek_base_url(value: &str) -> bool {
    reqwest::Url::parse(value)
        .ok()
        .and_then(|url| url.host_str().map(|host| host == "api.deepseek.com"))
        .unwrap_or(false)
}

fn is_deepseek_model_provider(
    key: &str,
    profile: &clawseed_config::schema::ModelProviderConfig,
) -> bool {
    is_deepseek_provider_name(key)
        || profile
            .name
            .as_deref()
            .is_some_and(is_deepseek_provider_name)
        || profile
            .base_url
            .as_deref()
            .is_some_and(is_deepseek_base_url)
}

fn resolve_deepseek_search_key(config: &Config) -> Option<String> {
    if let Some(key) = config
        .web_search
        .deepseek_api_key
        .as_deref()
        .filter(|key| !key.trim().is_empty())
    {
        return Some(key.trim().to_owned());
    }

    if let Some(profile) = config.providers.fallback_provider()
        && (config
            .providers
            .fallback
            .as_deref()
            .is_some_and(is_deepseek_provider_name)
            || profile
                .name
                .as_deref()
                .is_some_and(is_deepseek_provider_name)
            || profile
                .base_url
                .as_deref()
                .is_some_and(is_deepseek_base_url))
        && let Some(key) = profile
            .api_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())
    {
        return Some(key.trim().to_owned());
    }

    // The Android settings UI stores the active LLM credential in a named
    // provider table such as `[providers.models.deepseek]`. It may not also
    // populate `providers.default_api_key`, so inspect all named providers.
    if let Some(key) = config.providers.models.iter().find_map(|(name, profile)| {
        is_deepseek_model_provider(name, profile)
            .then_some(profile.api_key.as_deref())
            .flatten()
            .filter(|key| !key.trim().is_empty())
            .map(|key| key.trim().to_owned())
    }) {
        return Some(key);
    }

    if config
        .providers
        .default
        .as_deref()
        .is_some_and(is_deepseek_provider_name)
        && let Some(key) = config
            .providers
            .default_api_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())
    {
        return Some(key.trim().to_owned());
    }

    std::env::var("DEEPSEEK_API_KEY")
        .ok()
        .filter(|key| !key.trim().is_empty())
        .map(|key| key.trim().to_owned())
}

use crate::ask_user::{AskUserHandler, AskUserTool, CliAskUserHandler};
use crate::background::{
    BackgroundCancelTool, BackgroundEventSink, BackgroundJobManager, BackgroundRunTool,
    BackgroundStatusTool,
};
use crate::backup_tool::BackupTool;
use crate::calculator::CalculatorTool;
use crate::content_search::ContentSearchTool;
use crate::csv_process::CsvProcessTool;
use crate::file_edit::FileEditTool;
use crate::file_read::FileReadTool;
use crate::file_write::FileWriteTool;
use crate::git_operations::GitOperationsTool;
use crate::glob_search::GlobSearchTool;
use crate::http_request::HttpRequestTool;
use crate::javascript::JavaScriptTool;
use crate::knowledge_tool::KnowledgeTool;
use crate::media_read::MediaReadTool;
use crate::memory_recall::MemoryRecallTool;
use crate::memory_tool::MemoryTool;
#[cfg(feature = "rag-pdf")]
use crate::pdf_read::PdfReadTool;
use crate::plugin_tool::PluginTool;
use crate::read_image::ReadImageTool;
use crate::shell::ShellTool;
use crate::skill_create::SkillCreateTool;
use crate::skill_tool::SkillTool;
use crate::todo_write::TodoWriteTool;
use crate::web_fetch::WebFetchTool;
use crate::web_search_tool::WebSearchTool;

/// Return all built-in tools as boxed trait objects.
///
/// The binary calls this once during startup to populate the Agent's tool registry.
/// Tools that need runtime dependencies receive them via constructor injection.
///
/// `workspace_dir` is passed to tools that need it at construction time.
/// Other tools get workspace info from `ctx.workspace_dir()` at execution time.
///
/// Memory-dependent tools use the provided `memory` backend. Pass
/// `NoneMemory` in tests or when persistence is not needed.
///
/// Network tools (http_request, web_fetch, web_search) are included only
/// when their `enabled` flag is set in the config. When `allowed_domains`
/// is empty and the tool is enabled, all domains are permitted.
pub fn all_tools(
    workspace_dir: PathBuf,
    config: &Config,
    memory: Arc<dyn clawseed_api::memory_traits::Memory>,
) -> Vec<Box<dyn Tool>> {
    all_tools_with_runtime(workspace_dir, config, memory, None, None)
}

/// Return all built-in tools and optionally publish terminal background-job events.
pub fn all_tools_with_background_events(
    workspace_dir: PathBuf,
    config: &Config,
    memory: Arc<dyn clawseed_api::memory_traits::Memory>,
    background_event_sink: Option<BackgroundEventSink>,
) -> Vec<Box<dyn Tool>> {
    all_tools_with_runtime(workspace_dir, config, memory, background_event_sink, None)
}

/// Return all built-ins with transport-specific runtime handlers.
pub fn all_tools_with_runtime(
    workspace_dir: PathBuf,
    config: &Config,
    memory: Arc<dyn clawseed_api::memory_traits::Memory>,
    background_event_sink: Option<BackgroundEventSink>,
    ask_user_handler: Option<Arc<dyn AskUserHandler>>,
) -> Vec<Box<dyn Tool>> {
    let configured_shell = {
        let backend = config.shell.backend.trim();
        if backend.is_empty() || backend.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(backend.to_string())
        }
    };
    let command_runtime = crate::command::CommandRuntime::standard_with_shell(configured_shell);
    let background_manager = if config.config_path.as_os_str().is_empty() {
        BackgroundJobManager::new_with_runtime(background_event_sink, command_runtime.clone())
    } else {
        BackgroundJobManager::persistent_with_runtime(
            config.config_path.with_extension("background-jobs"),
            background_event_sink,
            command_runtime.clone(),
        )
    };
    let mut tools: Vec<Box<dyn Tool>> = vec![
        Box::new(AskUserTool::new(
            ask_user_handler.unwrap_or_else(|| Arc::new(CliAskUserHandler)),
        )),
        Box::new(BackgroundCancelTool::new(background_manager.clone())),
        Box::new(BackgroundStatusTool::new(background_manager.clone())),
        Box::new(CalculatorTool::new()),
        Box::new(FileEditTool::new()),
        Box::new(FileReadTool::new()),
        Box::new(FileWriteTool::new()),
        Box::new(GlobSearchTool::new()),
        Box::new(TodoWriteTool::new()),
    ];
    if command_runtime.has_backend("host") {
        tools.push(Box::new(BackgroundRunTool::new(background_manager.clone())));
    }
    if ContentSearchTool::is_available() {
        tools.push(Box::new(ContentSearchTool::new()));
    }

    if config.tools.extras {
        tools.push(Box::new(CsvProcessTool::new()));
        tools.push(Box::new(JavaScriptTool::new()));
        tools.push(Box::new(BackupTool::new(
            workspace_dir.clone(),
            Vec::new(),
            10,
        )));
    }
    if GitOperationsTool::is_available() {
        tools.push(Box::new(GitOperationsTool::new(workspace_dir.clone())));
    }

    // http_request: only include when enabled
    if config.http_request.enabled {
        let domains = if config.http_request.allowed_domains.is_empty() {
            vec!["*".to_string()]
        } else {
            config.http_request.allowed_domains.clone()
        };
        tools.push(Box::new(HttpRequestTool::new(
            domains, 1_048_576, // max_response_size: 1 MB
            30,        // timeout_secs
            false,     // allow_private_hosts
        )));
    }

    if config.tools.extras {
        tools.push(Box::new(KnowledgeTool::new(Arc::new(
            clawseed_memory::knowledge::SqliteKnowledgeStore::new(&workspace_dir),
        ))));
    }
    // NOTE: LlmTaskTool and ModelRoutingConfigTool are intentionally NOT
    // registered: their execute() paths are stubs that always fail. Register
    // them here once real implementations land, so the model never sees
    // capabilities it cannot use.
    tools.push(Box::new(MemoryRecallTool::new(memory.clone())));
    tools.push(Box::new(MemoryTool::new(memory)));
    tools.push(Box::new(MediaReadTool::new()));
    #[cfg(feature = "rag-pdf")]
    tools.push(Box::new(PdfReadTool::new()));
    tools.push(Box::new(ReadImageTool::new()));
    if command_runtime.has_backend("host") {
        tools.push(Box::new(ShellTool::with_runtime(command_runtime.clone())));
    }
    tools.extend(crate::platform::supplemental_tools());
    if config.tools.extras {
        tools.push(Box::new(PluginTool::new(
            workspace_dir.clone(),
            config.plugins.clone(),
        )));
    }

    // Skill tool: only include when skill system is enabled
    if config.skills.enabled {
        tools.push(Box::new(SkillTool::new()));
        if config.tools.extras {
            tools.push(Box::new(SkillCreateTool::new()));
        }
    }

    // web_fetch: only include when enabled
    if config.web_fetch.enabled {
        let domains = if config.web_fetch.allowed_domains.is_empty() {
            vec!["*".to_string()]
        } else {
            config.web_fetch.allowed_domains.clone()
        };
        tools.push(Box::new(WebFetchTool::new(
            domains,
            Vec::new(), // blocked_domains
            1_048_576,  // max_response_size: 1 MB
            30,         // timeout_secs
            Vec::new(), // allowed_private_hosts
        )));
    }

    // web_search: only include when enabled and the selected provider is configured.
    if config.web_search.enabled {
        let provider = config.web_search.provider.clone().unwrap_or_default();
        let search_tool = WebSearchTool::new_with_config(
            provider.clone(),
            config.web_search.brave_api_key.clone(),
            config.web_search.searxng_instance_url.clone(),
            config.web_search.tavily_api_key.clone(),
            5,  // max_results
            15, // timeout_secs
        );
        let search_tool = match &config.web_search.deepseek_provider {
            Some(id) => search_tool.with_deepseek_channel(config.providers.channel_credentials(id)),
            None => search_tool.with_deepseek_api_key(resolve_deepseek_search_key(config)),
        };
        let route =
            crate::web_search_provider_routing::resolve_web_search_provider(&provider).route;
        let configured = match route {
            crate::web_search_provider_routing::WebSearchProviderRoute::DuckDuckGo
            | crate::web_search_provider_routing::WebSearchProviderRoute::Bing => true,
            crate::web_search_provider_routing::WebSearchProviderRoute::Brave => config
                .web_search
                .brave_api_key
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            crate::web_search_provider_routing::WebSearchProviderRoute::Tavily => config
                .web_search
                .tavily_api_key
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            crate::web_search_provider_routing::WebSearchProviderRoute::SearXNG => config
                .web_search
                .searxng_instance_url
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            crate::web_search_provider_routing::WebSearchProviderRoute::DeepSeek => {
                config
                    .web_search
                    .deepseek_provider
                    .as_ref()
                    .is_some_and(|id| config.providers.channel_credentials(id).is_ok())
                    || resolve_deepseek_search_key(config).is_some()
            }
        };
        if configured {
            tools.push(Box::new(search_tool));
        } else {
            tracing::warn!(
                provider = %provider,
                "web_search is enabled but the selected provider is not configured; tool not registered"
            );
        }
    }

    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepseek_search_key_prefers_explicit_override() {
        let mut config = Config::default();
        config.web_search.deepseek_api_key = Some("search-key".into());
        config.providers.default = Some("deepseek".into());
        config.providers.default_api_key = Some("llm-key".into());

        assert_eq!(
            resolve_deepseek_search_key(&config).as_deref(),
            Some("search-key")
        );
    }

    #[test]
    fn deepseek_search_key_reuses_default_provider_key() {
        let mut config = Config::default();
        config.providers.default = Some("deepseek".into());
        config.providers.default_api_key = Some("llm-key".into());

        assert_eq!(
            resolve_deepseek_search_key(&config).as_deref(),
            Some("llm-key")
        );
    }

    #[test]
    fn deepseek_search_key_reuses_named_provider_key() {
        let mut config = Config::default();
        config.providers.models.insert(
            "deepseek".into(),
            clawseed_config::schema::ModelProviderConfig {
                api_key: Some("llm-key".into()),
                base_url: Some("https://api.deepseek.com/v1".into()),
                ..Default::default()
            },
        );

        assert_eq!(
            resolve_deepseek_search_key(&config).as_deref(),
            Some("llm-key")
        );
    }
}
