//! Agent types, builder, and configuration-based runtime assembly.
//!
//! Conversation state, tool execution, and turn orchestration live in focused
//! child modules while the public `agent::Agent` path remains stable.

use crate::dispatcher::ToolDispatcher;
use crate::history::ContextCompaction;
use crate::hooks::HookRunner;
use crate::observer::Observer;
use crate::security::SecurityPolicy;
use crate::tool_registry::DefaultToolRegistry;
use anyhow::Result;
use clawseed_api::memory_traits::Memory;
use clawseed_api::provider::{ConversationMessage, Provider};
use clawseed_api::tool::Tool;
use clawseed_api::tool_registry::{ToolRegistry, ToolSource};
use clawseed_api::user_profile::{ProfileItem, UserContext, UserProfileStore};
use clawseed_config::schema::{AutonomyLevel, IdentityConfig};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

mod metrics;
mod state;
mod tool_execution;
mod turn;

/// Agent-level reason a turn finished. Maps to provider stop reasons plus
/// agent-enforced limits; ACP maps these to protocol `stopReason` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
}

/// Final result of a completed turn, including why it stopped.
#[derive(Debug, Clone)]
pub struct TurnOutcome {
    pub text: String,
    pub stop_reason: AgentStopReason,
}

/// Typed terminal limit error that transports can map to a normal stop
/// reason instead of a generic failure.
#[derive(Debug)]
pub struct TurnLimitError {
    stop_reason: AgentStopReason,
    message: String,
}

impl TurnLimitError {
    pub(crate) fn new(stop_reason: AgentStopReason, message: impl Into<String>) -> Self {
        Self {
            stop_reason,
            message: message.into(),
        }
    }

    pub fn stop_reason(&self) -> AgentStopReason {
        self.stop_reason
    }
}

impl std::fmt::Display for TurnLimitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TurnLimitError {}

/// Extract a terminal stop reason from a turn error, when it represents a
/// protocol-visible stop (max tokens / max turn requests / refusal) rather
/// than a transport or provider failure.
pub fn turn_limit_stop_reason(error: &anyhow::Error) -> Option<AgentStopReason> {
    error
        .chain()
        .find_map(|source| source.downcast_ref::<TurnLimitError>())
        .map(TurnLimitError::stop_reason)
}

/// Streaming events emitted during an agent turn.
#[derive(Debug, Clone)]
pub enum TurnEvent {
    Metrics(clawseed_api::provider::ResponseMetrics),
    Chunk {
        delta: String,
    },
    /// Clear provisional text accumulated during the current assistant
    /// segment (for example intermediate narration before a tool round).
    ChunkReset,
    Thinking {
        delta: String,
    },
    ToolCall {
        id: String,
        name: String,
        args: serde_json::Value,
    },
    ToolResult {
        id: String,
        name: String,
        output: String,
        success: Option<bool>,
        presentation: Option<clawseed_api::tool::ToolPresentation>,
        media: Vec<clawseed_api::media::MediaRef>,
    },
    /// Cumulative output snapshot from a still-running tool.
    ToolProgress {
        id: String,
        name: String,
        output: String,
    },
    DebugPrompt {
        messages_json: String,
        /// Estimated total input tokens for this provider request, including
        /// tool definitions when they are sent. After the request completes,
        /// this event is emitted again with the provider's exact input when
        /// available.
        estimated_tokens: usize,
        tools_json: Option<String>,
        /// Tool-definition portion of `estimated_tokens`, shown separately
        /// as a debug breakdown.
        estimated_tool_tokens: usize,
    },
    ContextCompactionStarted {
        before_tokens: usize,
        source_tokens: usize,
        total_chunks: usize,
    },
    ContextCompactionProgress {
        completed_chunks: usize,
        total_chunks: usize,
        stage: String,
    },
    ContextCompactionCompleted {
        before_tokens: usize,
        after_tokens: usize,
        summary_tokens: usize,
    },
    ContextCompactionFailed {
        before_tokens: usize,
        message: String,
    },
    /// The initial user message of a turn is fully enriched (timestamp,
    /// dynamic context, recalled memory) and ready to be persisted.
    UserMessagePrepared {
        content: String,
    },
    /// A steering prompt was appended to history as a user message at a safe
    /// step boundary. Carries the enriched message exactly as sent.
    SteerInjected {
        id: String,
        message: clawseed_api::provider::ChatMessage,
    },
}

/// A prompt queued to be injected into the running turn at its next step.
#[derive(Debug, Clone)]
pub struct SteerMessage {
    pub id: String,
    pub request_id: String,
    pub content: String,
    pub attachments: Vec<clawseed_api::provider::ImageAttachment>,
    pub media: Vec<clawseed_api::media::MediaRef>,
}

/// Shared inbox the gateway pushes steering prompts into and the turn drains
/// at safe boundaries. Unconsumed prompts remain for the gateway to requeue.
pub type SteerInbox = Arc<Mutex<VecDeque<SteerMessage>>>;

/// Per-section hashes of mutable context last injected into user history.
/// `None` means no marker has been observed for that section yet; `"-"` means
/// the section was empty when last injected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct InjectedTurnContext {
    profile: Option<String>,
    memory_refs: Option<String>,
    skills: Option<String>,
}

impl InjectedTurnContext {
    fn is_fully_known(&self) -> bool {
        self.profile.is_some() && self.memory_refs.is_some() && self.skills.is_some()
    }

    fn get(&self, key: &str) -> Option<&str> {
        match key {
            "profile" => self.profile.as_deref(),
            "memory_refs" => self.memory_refs.as_deref(),
            "skills" => self.skills.as_deref(),
            _ => None,
        }
    }

    fn set(&mut self, key: &str, value: String) {
        match key {
            "profile" => self.profile = Some(value),
            "memory_refs" => self.memory_refs = Some(value),
            "skills" => self.skills = Some(value),
            _ => {}
        }
    }
}

/// A successfully completed user/assistant exchange passed to post-turn learning.
pub struct CompletedTurn<'a> {
    pub user_text: &'a str,
    pub assistant_text: &'a str,
    pub session_id: Option<&'a str>,
    pub persona_id: Option<&'a str>,
    pub memory_namespace: &'a str,
}

/// Shared tool instances and their registry provenance for gateway agents.
pub struct SharedToolBundle {
    pub tools: Arc<[Arc<dyn Tool>]>,
    pub sources: std::collections::HashMap<String, ToolSource>,
}

/// The core Agent struct — a registry of tools, hooks, and context providers.
pub struct Agent {
    provider: Arc<dyn Provider>,
    tool_registry: Arc<dyn ToolRegistry>,
    memory: Arc<dyn Memory>,
    observer: Arc<dyn Observer>,
    tool_dispatcher: Box<dyn ToolDispatcher>,
    config: clawseed_config::schema::AgentConfig,
    model_name: String,
    /// Effective context window for the selected model/channel. Resolved from
    /// provider model overrides, channel config, then `[agent]` config.
    context_window_tokens: Option<usize>,
    learning_provider: Option<Arc<dyn Provider>>,
    memory_model: Option<String>,
    provider_extra: Option<serde_json::Value>,
    temperature: f64,
    workspace_dir: std::path::PathBuf,
    /// Session-bound tool working directory. When set, file/shell tools
    /// operate here while internal state stays in `workspace_dir` (anchor).
    tool_workspace_dir: Option<std::path::PathBuf>,
    /// Additional readable roots for file tools (canonical paths).
    tool_extra_roots: Vec<std::path::PathBuf>,
    /// Roots file tools may write outside the tool workspace.
    tool_writable_roots: Vec<std::path::PathBuf>,
    /// Bind mounts for the local Linux runtime.
    tool_bind_mounts: Vec<clawseed_api::tool_context::BindMount>,
    /// Platform facts injected into the system prompt.
    platform_info: crate::platform::PlatformInfo,
    autonomy_level: AutonomyLevel,
    identity_config: IdentityConfig,
    auto_save: bool,
    auto_recall: bool,
    auto_recall_limit: usize,
    memory_min_relevance_score: f64,
    memory_conflict_mode: clawseed_api::memory_traits::ConflictMode,
    memory_conflict_threshold: f64,
    memory_auto_save_min_importance: f64,
    memory_auto_save_max_items: usize,
    memory_auto_save_fact_max_chars: usize,
    memory_reference_date: Option<String>,
    legacy_memory_injection_order: bool,
    stable_memory_in_system_prompt: bool,
    memory_session_id: Option<String>,
    user_profile_store: Option<Arc<dyn UserProfileStore>>,
    user_context: Option<UserContext>,
    active_turn_id: Option<String>,
    current_turn_attachments: Vec<clawseed_api::provider::ImageAttachment>,
    /// Index in `history` of the user message added by `prepare_turn` for the
    /// active turn. Cleared at turn start so failed turns never report a
    /// previous turn's message as the current one.
    current_turn_user_index: Option<usize>,
    /// Session-bound media admission injected by the gateway, if persistence
    /// is available. Tools reach it through the ToolContext.
    media_admitter: Option<Arc<dyn clawseed_api::media::MediaAdmitter>>,
    plugin_reload_hook: Option<Arc<dyn clawseed_api::plugin_reload::PluginReloadHook>>,
    approval_gate: Option<Arc<dyn clawseed_api::hook::ToolApprovalGate>>,
    user_profile_version: Option<u64>,
    user_profile_items: Vec<ProfileItem>,
    max_profile_prompt_items: usize,
    user_model_config: clawseed_config::schema::UserModelConfig,
    explicitly_stored: Vec<String>,
    knowledge_coordinator: Arc<crate::knowledge_coordinator::KnowledgeCoordinator>,
    history: Vec<ConversationMessage>,
    hook_runner: Option<Arc<HookRunner>>,
    skill_index: Vec<crate::skills::SkillIndexEntry>,
    active_skills: Vec<crate::skills::ActiveSkill>,
    max_active_skills: usize,
    skills_extra_roots: Vec<String>,
    skills_enabled: bool,
    skills_excluded: Vec<String>,
    /// Tracks which Core memories are currently rendered in the system prompt.
    /// Maps key → content_hash for dedup against dynamic auto-recall.
    injected_core_state: std::collections::HashMap<String, String>,
    /// Cached Core memory entries for system prompt rendering.
    stable_core_memories: Vec<clawseed_api::memory_traits::MemoryEntry>,
    /// Cached stable portion of the system prompt. Mirrors the `stable_prefix`
    /// on the system ChatMessage in history. With DateTimeSection removed,
    /// this is always equal to the full system prompt content.
    stable_system_content: String,
    /// Per-section hashes of mutable context last injected into user history.
    /// Used so unchanged dynamic context neither rewrites history nor grows it.
    last_injected_turn_context: InjectedTurnContext,
    /// Request-only summary replacing an old conversation prefix when token
    /// aware compaction is enabled. The durable transcript remains external
    /// to the Agent (for example in the gateway session backend).
    context_compaction: Option<ContextCompaction>,
    /// Calibration from the last provider request. The raw prompt estimate is
    /// used only to project changes into the next request; the provider's
    /// reported input tokens provide the baseline.
    prompt_calibration: Option<metrics::PromptCalibration>,
}

fn replace_memory_tools(registry: &DefaultToolRegistry, memory: Arc<dyn Memory>) {
    registry.register_or_replace(
        Box::new(clawseed_tools::memory_tool::MemoryTool::new(memory.clone())),
        ToolSource::BuiltIn,
    );
    registry.register_or_replace(
        Box::new(clawseed_tools::memory_recall::MemoryRecallTool::new(memory)),
        ToolSource::BuiltIn,
    );
}

const PROFILE_TOOL_NAMES: [&str; 5] = [
    "user_profile_search",
    "user_profile_change_plan",
    "user_profile_apply_plan",
    "user_profile_delete",
    "user_profile_undo",
];

fn replace_profile_tools(
    registry: &dyn ToolRegistry,
    store: Arc<dyn UserProfileStore>,
    config: &clawseed_config::schema::UserModelConfig,
) {
    registry.register_or_replace(
        Box::new(clawseed_tools::user_profile::UserProfileSearchTool::new(
            store.clone(),
        )),
        ToolSource::BuiltIn,
    );
    registry.register_or_replace(
        Box::new(
            clawseed_tools::user_profile::UserProfileChangePlanTool::new(
                store.clone(),
                config.change_plan_ttl_minutes,
            ),
        ),
        ToolSource::BuiltIn,
    );
    registry.register_or_replace(
        Box::new(clawseed_tools::user_profile::UserProfileApplyPlanTool::new(
            store.clone(),
        )),
        ToolSource::BuiltIn,
    );
    registry.register_or_replace(
        Box::new(clawseed_tools::user_profile::UserProfileDeleteTool::new(
            store,
        )),
        ToolSource::BuiltIn,
    );
}

/// Builder for constructing an Agent.
pub struct AgentBuilder {
    provider: Option<Arc<dyn Provider>>,
    tools: Option<Vec<Box<dyn Tool>>>,
    tool_registry: Option<Arc<dyn ToolRegistry>>,
    memory: Option<Arc<dyn Memory>>,
    observer: Option<Arc<dyn Observer>>,
    tool_dispatcher: Option<Box<dyn ToolDispatcher>>,
    config: Option<clawseed_config::schema::AgentConfig>,
    model_name: Option<String>,
    provider_extra: Option<serde_json::Value>,
    temperature: Option<f64>,
    workspace_dir: Option<std::path::PathBuf>,
    platform_info: Option<crate::platform::PlatformInfo>,
    autonomy_level: Option<AutonomyLevel>,
    identity_config: Option<IdentityConfig>,
    auto_save: Option<bool>,
    auto_recall: Option<bool>,
    auto_recall_limit: Option<usize>,
    memory_min_relevance_score: Option<f64>,
    memory_conflict_mode: Option<clawseed_api::memory_traits::ConflictMode>,
    memory_conflict_threshold: Option<f64>,
    memory_auto_save_min_importance: Option<f64>,
    memory_auto_save_max_items: Option<usize>,
    memory_auto_save_fact_max_chars: Option<usize>,
    memory_reference_date: Option<String>,
    legacy_memory_injection_order: Option<bool>,
    stable_memory_in_system_prompt: Option<bool>,
    memory_session_id: Option<String>,
    user_profile_store: Option<Arc<dyn UserProfileStore>>,
    user_context: Option<UserContext>,
    max_profile_prompt_items: Option<usize>,
    user_model_config: Option<clawseed_config::schema::UserModelConfig>,
    allowed_tools: Option<Vec<String>>,
    denied_tools: Option<Vec<String>>,
    mcp_tool_filters: Option<std::collections::HashMap<String, Vec<String>>>,
    hook_runner: Option<Arc<HookRunner>>,
    skill_index: Option<Vec<crate::skills::SkillIndexEntry>>,
    max_active_skills: Option<usize>,
    skills_extra_roots: Option<Vec<String>>,
    skills_enabled: Option<bool>,
    skills_excluded: Option<Vec<String>>,
    approval_gate: Option<Arc<dyn clawseed_api::hook::ToolApprovalGate>>,
}

impl Default for AgentBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentBuilder {
    pub fn new() -> Self {
        Self {
            provider: None,
            tools: None,
            tool_registry: None,
            memory: None,
            observer: None,
            tool_dispatcher: None,
            config: None,
            model_name: None,
            provider_extra: None,
            temperature: None,
            workspace_dir: None,
            platform_info: None,
            autonomy_level: None,
            identity_config: None,
            auto_save: None,
            auto_recall: None,
            auto_recall_limit: None,
            memory_min_relevance_score: None,
            memory_conflict_mode: None,
            memory_conflict_threshold: None,
            memory_auto_save_min_importance: None,
            memory_auto_save_max_items: None,
            memory_auto_save_fact_max_chars: None,
            memory_reference_date: None,
            legacy_memory_injection_order: None,
            stable_memory_in_system_prompt: None,
            memory_session_id: None,
            user_profile_store: None,
            user_context: None,
            max_profile_prompt_items: None,
            user_model_config: None,
            allowed_tools: None,
            denied_tools: None,
            mcp_tool_filters: None,
            hook_runner: None,
            skill_index: None,
            max_active_skills: None,
            skills_extra_roots: None,
            skills_enabled: None,
            skills_excluded: None,
            approval_gate: None,
        }
    }

    pub fn provider(mut self, provider: Box<dyn Provider>) -> Self {
        self.provider = Some(Arc::from(provider));
        self
    }

    pub fn shared_provider(mut self, provider: Arc<dyn Provider>) -> Self {
        self.provider = Some(provider);
        self
    }

    pub fn tools(mut self, tools: Vec<Box<dyn Tool>>) -> Self {
        self.tools = Some(tools);
        self
    }

    /// Provide a pre-built ToolRegistry. If set, `tools()` is ignored.
    pub fn tool_registry(mut self, registry: Arc<dyn ToolRegistry>) -> Self {
        self.tool_registry = Some(registry);
        self
    }

    pub fn memory(mut self, memory: Arc<dyn Memory>) -> Self {
        self.memory = Some(memory);
        self
    }

    pub fn observer(mut self, observer: Arc<dyn Observer>) -> Self {
        self.observer = Some(observer);
        self
    }

    pub fn tool_dispatcher(mut self, tool_dispatcher: Box<dyn ToolDispatcher>) -> Self {
        self.tool_dispatcher = Some(tool_dispatcher);
        self
    }

    pub fn config(mut self, config: clawseed_config::schema::AgentConfig) -> Self {
        self.config = Some(config);
        self
    }

    pub fn model_name(mut self, model_name: String) -> Self {
        self.model_name = Some(model_name);
        self
    }

    pub fn provider_extra(mut self, provider_extra: Option<serde_json::Value>) -> Self {
        self.provider_extra = provider_extra;
        self
    }

    pub fn temperature(mut self, temperature: f64) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn workspace_dir(mut self, workspace_dir: std::path::PathBuf) -> Self {
        self.workspace_dir = Some(workspace_dir);
        self
    }

    pub fn platform_info(mut self, platform_info: crate::platform::PlatformInfo) -> Self {
        self.platform_info = Some(platform_info);
        self
    }

    pub fn autonomy_level(mut self, level: AutonomyLevel) -> Self {
        self.autonomy_level = Some(level);
        self
    }

    pub fn identity_config(mut self, config: IdentityConfig) -> Self {
        self.identity_config = Some(config);
        self
    }

    pub fn auto_save(mut self, auto_save: bool) -> Self {
        self.auto_save = Some(auto_save);
        self
    }

    pub fn auto_recall(mut self, auto_recall: bool) -> Self {
        self.auto_recall = Some(auto_recall);
        self
    }

    pub fn auto_recall_limit(mut self, limit: usize) -> Self {
        self.auto_recall_limit = Some(limit);
        self
    }

    pub fn memory_min_relevance_score(mut self, score: f64) -> Self {
        self.memory_min_relevance_score = Some(score);
        self
    }

    pub fn memory_conflict_mode(mut self, mode: clawseed_api::memory_traits::ConflictMode) -> Self {
        self.memory_conflict_mode = Some(mode);
        self
    }

    pub fn memory_conflict_threshold(mut self, threshold: f64) -> Self {
        self.memory_conflict_threshold = Some(threshold);
        self
    }

    pub fn memory_auto_save_min_importance(mut self, importance: f64) -> Self {
        self.memory_auto_save_min_importance = Some(importance);
        self
    }

    /// Maximum facts accepted from one idle summarizer run.
    pub fn memory_auto_save_max_items(mut self, max_items: usize) -> Self {
        self.memory_auto_save_max_items = Some(max_items);
        self
    }

    /// Maximum length of one consolidated auto-saved fact.
    pub fn memory_auto_save_fact_max_chars(mut self, chars: usize) -> Self {
        self.memory_auto_save_fact_max_chars = Some(chars);
        self
    }

    /// Optional reference date (`YYYY-MM-DD`) for relative-time recall. Used by
    /// evaluation harnesses replaying historical conversations; production
    /// leaves this unset and uses the current date.
    pub fn memory_reference_date(mut self, reference_date: Option<String>) -> Self {
        self.memory_reference_date = reference_date;
        self
    }

    /// A/B only: restore the old timestamp/key tie-break for injected memory.
    pub fn legacy_memory_injection_order(mut self, legacy: bool) -> Self {
        self.legacy_memory_injection_order = Some(legacy);
        self
    }

    pub fn stable_memory_in_system_prompt(mut self, enabled: bool) -> Self {
        self.stable_memory_in_system_prompt = Some(enabled);
        self
    }

    pub fn memory_session_id(mut self, session_id: Option<String>) -> Self {
        self.memory_session_id = session_id;
        self
    }

    pub fn user_profile_store(mut self, store: Arc<dyn UserProfileStore>) -> Self {
        self.user_profile_store = Some(store);
        self
    }

    pub fn user_context(mut self, context: UserContext) -> Self {
        self.user_context = Some(context);
        self
    }

    pub fn max_profile_prompt_items(mut self, limit: usize) -> Self {
        self.max_profile_prompt_items = Some(limit);
        self
    }

    pub fn user_model_config(mut self, config: clawseed_config::schema::UserModelConfig) -> Self {
        self.user_model_config = Some(config);
        self
    }

    pub fn allowed_tools(mut self, allowed_tools: Option<Vec<String>>) -> Self {
        self.allowed_tools = allowed_tools;
        self
    }

    pub fn denied_tools(mut self, denied_tools: Option<Vec<String>>) -> Self {
        self.denied_tools = denied_tools;
        self
    }

    pub fn mcp_tool_filters(
        mut self,
        filters: Option<std::collections::HashMap<String, Vec<String>>>,
    ) -> Self {
        self.mcp_tool_filters = filters;
        self
    }

    pub fn hook_runner(mut self, runner: Option<Arc<HookRunner>>) -> Self {
        self.hook_runner = runner;
        self
    }

    pub fn skill_index(mut self, index: Vec<crate::skills::SkillIndexEntry>) -> Self {
        self.skill_index = Some(index);
        self
    }

    pub fn max_active_skills(mut self, max: usize) -> Self {
        self.max_active_skills = Some(max);
        self
    }

    pub fn skills_extra_roots(mut self, roots: Vec<String>) -> Self {
        self.skills_extra_roots = Some(roots);
        self
    }

    pub fn skills_enabled(mut self, enabled: bool) -> Self {
        self.skills_enabled = Some(enabled);
        self
    }

    pub fn skills_excluded(mut self, excluded: Vec<String>) -> Self {
        self.skills_excluded = Some(excluded);
        self
    }

    pub fn build(self) -> Result<Agent> {
        // Build the tool registry: prefer pre-built registry, otherwise create from tools
        let registry: Arc<dyn ToolRegistry> = if let Some(reg) = self.tool_registry {
            reg
        } else {
            let tools = self
                .tools
                .ok_or_else(|| anyhow::anyhow!("tools are required"))?;

            let allowed = self.allowed_tools.unwrap_or_default();
            let denied = self.denied_tools.unwrap_or_default();
            let mcp_filters = self.mcp_tool_filters.unwrap_or_default();
            let reg = DefaultToolRegistry::with_filters(allowed, denied, mcp_filters);
            for tool in tools {
                reg.register(tool, ToolSource::BuiltIn);
            }
            Arc::new(reg)
        };

        let user_model_config = self.user_model_config.unwrap_or_default();
        if let Some(store) = self.user_profile_store.as_ref() {
            replace_profile_tools(registry.as_ref(), store.clone(), &user_model_config);
        }

        let config = self.config.unwrap_or_default();
        let context_window_tokens = config.context_window_tokens.filter(|tokens| *tokens > 0);
        Ok(Agent {
            provider: self
                .provider
                .ok_or_else(|| anyhow::anyhow!("provider is required"))?,
            tool_registry: registry,
            memory: self
                .memory
                .ok_or_else(|| anyhow::anyhow!("memory is required"))?,
            observer: self
                .observer
                .ok_or_else(|| anyhow::anyhow!("observer is required"))?,
            tool_dispatcher: self
                .tool_dispatcher
                .ok_or_else(|| anyhow::anyhow!("tool_dispatcher is required"))?,
            config,
            model_name: self.model_name.unwrap_or_else(|| "<unconfigured>".into()),
            context_window_tokens,
            learning_provider: None,
            memory_model: None,
            provider_extra: self.provider_extra,
            temperature: self.temperature.unwrap_or(0.7),
            workspace_dir: self
                .workspace_dir
                .unwrap_or_else(|| std::path::PathBuf::from(".")),
            tool_workspace_dir: None,
            tool_extra_roots: Vec::new(),
            tool_writable_roots: Vec::new(),
            tool_bind_mounts: Vec::new(),
            platform_info: self.platform_info.unwrap_or_default(),
            // Builder callers that omit an explicit level are embedding the
            // agent without an interactive approval gate (tests, scripts);
            // keep their historical unrestricted behavior. Config-driven
            // constructors always pass `config.autonomy.level`.
            autonomy_level: self.autonomy_level.unwrap_or(AutonomyLevel::Full),
            identity_config: self.identity_config.unwrap_or_default(),
            auto_save: self.auto_save.unwrap_or(false),
            auto_recall: self.auto_recall.unwrap_or(true),
            auto_recall_limit: self.auto_recall_limit.unwrap_or(3),
            memory_min_relevance_score: self.memory_min_relevance_score.unwrap_or(0.4),
            memory_conflict_mode: self.memory_conflict_mode.unwrap_or_default(),
            memory_conflict_threshold: self.memory_conflict_threshold.unwrap_or(0.82),
            memory_auto_save_min_importance: self.memory_auto_save_min_importance.unwrap_or(0.7),
            memory_auto_save_max_items: self.memory_auto_save_max_items.unwrap_or(8).max(1),
            memory_auto_save_fact_max_chars: self
                .memory_auto_save_fact_max_chars
                .unwrap_or(260)
                .clamp(120, 1000),
            memory_reference_date: self.memory_reference_date,
            legacy_memory_injection_order: self.legacy_memory_injection_order.unwrap_or(false),
            stable_memory_in_system_prompt: self.stable_memory_in_system_prompt.unwrap_or(true),
            memory_session_id: self.memory_session_id,
            user_profile_store: self.user_profile_store,
            user_context: self.user_context,
            active_turn_id: None,
            current_turn_attachments: Vec::new(),
            current_turn_user_index: None,
            media_admitter: None,
            plugin_reload_hook: None,
            approval_gate: self.approval_gate,
            user_profile_version: None,
            user_profile_items: Vec::new(),
            max_profile_prompt_items: self.max_profile_prompt_items.unwrap_or(20),
            user_model_config,
            explicitly_stored: Vec::new(),
            knowledge_coordinator: Arc::new(
                crate::knowledge_coordinator::KnowledgeCoordinator::default(),
            ),
            history: Vec::new(),
            hook_runner: self.hook_runner,
            skill_index: self.skill_index.unwrap_or_default(),
            active_skills: Vec::new(),
            max_active_skills: self.max_active_skills.unwrap_or(5),
            skills_extra_roots: self.skills_extra_roots.unwrap_or_default(),
            skills_enabled: self.skills_enabled.unwrap_or(true),
            skills_excluded: self.skills_excluded.unwrap_or_default(),
            injected_core_state: std::collections::HashMap::new(),
            stable_core_memories: Vec::new(),
            stable_system_content: String::new(),
            last_injected_turn_context: InjectedTurnContext::default(),
            context_compaction: None,
            prompt_calibration: None,
        })
    }
}

fn resolve_context_window(config: &clawseed_config::schema::Config, model: &str) -> Option<usize> {
    config
        .providers
        .fallback_provider()
        .and_then(|profile| profile.context_window_for(model))
        .or_else(|| {
            config
                .agent
                .context_window_tokens
                .filter(|tokens| *tokens > 0)
        })
}

impl Agent {
    pub fn builder() -> AgentBuilder {
        AgentBuilder::new()
    }

    /// Effective context window for the currently selected model.
    pub fn context_window_tokens(&self) -> Option<usize> {
        self.context_window_tokens
    }

    /// Provider currently used for chat requests (updated by model routing).
    pub fn chat_provider(&self) -> Arc<dyn Provider> {
        Arc::clone(&self.provider)
    }

    /// Model currently used for chat requests (updated by model routing).
    pub fn chat_model(&self) -> &str {
        &self.model_name
    }

    /// Bind the tool working directory for this session. Internal state
    /// (memory, skills, SOUL.md) keeps using the anchor `workspace_dir`.
    pub fn set_tool_workspace_dir(&mut self, dir: std::path::PathBuf) {
        self.tool_workspace_dir = Some(dir);
    }

    /// Remove a tool from this agent's registry (used by ACP for tools that
    /// require a local interactive TTY).
    pub fn unregister_tool(&mut self, name: &str) -> bool {
        self.tool_registry.unregister(name)
    }

    /// Bind session-scoped media admission for tools. The gateway injects it
    /// when session persistence is available; without it tools report that
    /// media admission is unavailable instead of exposing local paths.
    pub fn set_media_admitter(&mut self, admitter: Arc<dyn clawseed_api::media::MediaAdmitter>) {
        self.media_admitter = Some(admitter);
    }

    /// Bind session-scoped plugin hot reload for tools. The gateway injects it
    /// so `plugin_create` can load and admit a new plugin without a restart;
    /// without it tools document the restart path instead.
    pub fn set_plugin_reload_hook(
        &mut self,
        hook: Arc<dyn clawseed_api::plugin_reload::PluginReloadHook>,
    ) {
        self.plugin_reload_hook = Some(hook);
    }

    /// Bind an asynchronous tool approval gate for this session.
    pub fn set_approval_gate(&mut self, gate: Arc<dyn clawseed_api::hook::ToolApprovalGate>) {
        self.approval_gate = Some(gate);
    }

    /// Effective working directory for file/shell tools.
    pub fn effective_tool_workspace(&self) -> &std::path::Path {
        self.tool_workspace_dir
            .as_deref()
            .unwrap_or(&self.workspace_dir)
    }

    fn configured_provider(
        config: &clawseed_config::schema::Config,
        registry: Option<&clawseed_providers::factory::ProviderFactoryRegistry>,
    ) -> anyhow::Result<Arc<dyn Provider>> {
        let fallback = config.providers.fallback_provider();
        let provider: Arc<dyn Provider> = if let Some(registry) = registry {
            clawseed_providers::create_resilient_provider_with_registry(
                registry,
                config.providers.fallback.as_deref().unwrap_or("openrouter"),
                fallback.and_then(|e| e.api_key.as_deref()),
                fallback.and_then(|e| e.base_url.as_deref()),
                &config.reliability,
                &clawseed_providers::provider_runtime_options_from_config(config),
            )?
            .into()
        } else {
            clawseed_providers::create_resilient_provider_with_options(
                config.providers.fallback.as_deref().unwrap_or("openrouter"),
                fallback.and_then(|e| e.api_key.as_deref()),
                fallback.and_then(|e| e.base_url.as_deref()),
                &config.reliability,
                &clawseed_providers::provider_runtime_options_from_config(config),
            )?
            .into()
        };
        Ok(provider)
    }

    /// Select a configured profile for this connection while preserving its conversation and tools.
    pub fn select_chat_model(
        &mut self,
        config: &clawseed_config::schema::Config,
        id: &str,
        model: &str,
    ) -> anyhow::Result<()> {
        let mut selected = config.clone();
        let profile = selected
            .providers
            .models
            .get_mut(id)
            .ok_or_else(|| anyhow::anyhow!("Unknown model channel"))?;
        anyhow::ensure!(
            profile.model.as_deref() == Some(model) || profile.models.iter().any(|m| m == model),
            "Model is not configured for this channel"
        );
        let temperature = profile.temperature;
        let extra = profile.provider_extra.clone();
        let context_window = profile.context_window_for(model).or_else(|| {
            selected
                .agent
                .context_window_tokens
                .filter(|tokens| *tokens > 0)
        });
        profile.model = Some(model.to_owned());
        selected.providers.fallback = Some(id.to_owned());
        let provider = Self::configured_provider(&selected, None)?;
        self.tool_dispatcher = if provider.supports_native_tools() {
            Box::new(crate::dispatcher::NativeToolDispatcher)
        } else {
            Box::new(crate::dispatcher::XmlToolDispatcher)
        };
        self.temperature = temperature.unwrap_or(provider.default_temperature());
        self.provider_extra = extra;
        self.provider = provider;
        self.model_name = model.to_owned();
        self.context_window_tokens = context_window;
        Ok(())
    }

    /// Select a reasoning-effort level for the active profile/model without
    /// changing conversation history or tool definitions.
    pub fn set_reasoning_effort(
        &mut self,
        config: &clawseed_config::schema::Config,
        id: &str,
        model: &str,
        effort: Option<&str>,
    ) -> anyhow::Result<()> {
        let mut selected = config.clone();
        let profile = selected
            .providers
            .models
            .get_mut(id)
            .ok_or_else(|| anyhow::anyhow!("Unknown model channel"))?;
        profile.reasoning_effort = effort.map(str::to_owned);
        self.select_chat_model(&selected, id, model)
    }

    /// Build an agent from the full config.
    pub async fn from_config(config: &clawseed_config::schema::Config) -> anyhow::Result<Self> {
        Self::from_config_with_registry(config, None).await
    }

    /// Build an agent from the full config with an optional provider factory registry.
    ///
    /// When a custom registry is provided, it is used instead of the default
    /// built-in registry for provider construction. Useful for Android/embedded
    /// use cases with minimal provider sets.
    pub async fn from_config_with_registry(
        config: &clawseed_config::schema::Config,
        provider_factory_registry: Option<
            Arc<clawseed_providers::factory::ProviderFactoryRegistry>,
        >,
    ) -> anyhow::Result<Self> {
        // Normalize the workspace directory so programmatically-built configs
        // (e.g. Android/embedded) resolve the same workspace as file-loaded
        // configs. Without this, an empty `workspace_dir` makes memory and
        // tool data land in the process current directory.
        let mut config = config.clone();
        config.workspace_dir = clawseed_config::resolve_workspace_dir(&config);
        let config = &config;

        let fallback = config.providers.fallback_provider();

        // Provider — use custom registry if available
        let provider = Self::configured_provider(config, provider_factory_registry.as_deref())?;

        // Memory
        let mem = clawseed_memory::create_memory_with_storage_and_routes(
            &config.memory,
            &config.providers,
            Some(&config.storage),
            &config.workspace_dir,
            fallback.and_then(|e| e.api_key.as_deref()),
        )
        .await?;

        // Observer
        let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);

        // Model and temperature from fallback provider config
        let model_name = fallback
            .and_then(|e| e.model.clone())
            .unwrap_or_else(|| "anthropic/claude-sonnet-4".into());
        let temperature = fallback.and_then(|e| e.temperature).unwrap_or(0.7);

        let mut agent = Self::build_from_config(
            config,
            provider,
            mem,
            observer,
            model_name,
            temperature,
            None,
            provider_factory_registry.as_deref(),
        )
        .await?;
        if config.user_model.enabled {
            let store = clawseed_memory::user_profile::SqliteUserProfileStore::with_governance(
                &config.workspace_dir,
                config.user_model.max_active_items_per_category,
                config.user_model.min_observations_for_implicit_fact,
                config.user_model.undo_retention_hours,
            )?;
            agent.set_user_profile_store(Some(Arc::new(store)), config.user_model.max_prompt_items);
        }
        agent.set_user_context(Some(UserContext {
            user_id: clawseed_api::knowledge::LOCAL_OWNER_USER_ID.into(),
            session_id: None,
            persona_id: None,
        }));
        Ok(agent)
    }

    /// Build an agent from config, reusing externally-provided shared components.
    ///
    /// Unlike `from_config()` which creates its own provider/memory/observer,
    /// this method accepts pre-built instances — typically shared across
    /// gateway WebSocket connections.
    ///
    /// model_name and temperature are also taken from the shared bundle
    /// (state.model / state.temperature), not re-read from config, to avoid
    /// provider-config skew (e.g., old provider + new model after a config update).
    pub async fn from_config_with_shared_components(
        config: &clawseed_config::schema::Config,
        provider: Arc<dyn Provider>,
        memory: Arc<dyn Memory>,
        observer: Arc<dyn Observer>,
        model_name: String,
        temperature: f64,
        shared_builtin_tools: Option<Arc<[Arc<dyn clawseed_api::tool::Tool>]>>,
    ) -> anyhow::Result<Self> {
        Self::build_from_config(
            config,
            provider,
            memory,
            observer,
            model_name,
            temperature,
            shared_builtin_tools.map(|tools| SharedToolBundle {
                tools,
                sources: std::collections::HashMap::new(),
            }),
            None,
        )
        .await
    }

    /// Build an agent from shared tools while preserving each tool's source metadata.
    pub async fn from_config_with_shared_components_and_sources(
        config: &clawseed_config::schema::Config,
        provider: Arc<dyn Provider>,
        memory: Arc<dyn Memory>,
        observer: Arc<dyn Observer>,
        model_name: String,
        temperature: f64,
        shared_tools: SharedToolBundle,
    ) -> anyhow::Result<Self> {
        Self::build_from_config(
            config,
            provider,
            memory,
            observer,
            model_name,
            temperature,
            Some(shared_tools),
            None,
        )
        .await
    }

    /// Private: shared assembly logic for both public constructors.
    #[allow(clippy::too_many_arguments)]
    async fn build_from_config(
        config: &clawseed_config::schema::Config,
        provider: Arc<dyn Provider>,
        memory: Arc<dyn Memory>,
        observer: Arc<dyn Observer>,
        model_name: String,
        temperature: f64,
        shared_tools: Option<SharedToolBundle>,
        provider_registry: Option<&clawseed_providers::factory::ProviderFactoryRegistry>,
    ) -> anyhow::Result<Self> {
        // A global memory namespace is a storage isolation boundary, not a
        // session identifier. Persona paths already pass a namespaced wrapper.
        let memory = if config.agent.memory_namespace.is_none() {
            config
                .memory
                .namespace
                .as_ref()
                .map(|namespace| {
                    Arc::new(clawseed_memory::namespaced::NamespacedMemory::new(
                        memory.clone(),
                        namespace.clone(),
                    )) as Arc<dyn Memory>
                })
                .unwrap_or(memory)
        } else {
            memory
        };

        // Dispatcher: native if provider supports it, otherwise XML
        let dispatcher: Box<dyn ToolDispatcher> = if provider.supports_native_tools() {
            Box::new(crate::dispatcher::NativeToolDispatcher)
        } else {
            Box::new(crate::dispatcher::XmlToolDispatcher)
        };

        // Hook runner: SecurityPolicy is always the first hook
        let mut hook_runner = HookRunner::new();
        hook_runner.register(Box::new(SecurityPolicy::from_config(
            &config.autonomy,
            &config.workspace_dir,
        )));

        // Process declarative hook chain from config
        if config.hooks.enabled || !config.hooks.chain.is_empty() {
            let mut factory_reg = crate::hooks::HookFactoryRegistry::new();
            factory_reg.register(Box::new(crate::hooks::SecurityPolicyHookFactory));
            for decl in &config.hooks.chain {
                if let Some(hook) = factory_reg.create_hook(&decl.hook_type, &decl.config) {
                    hook_runner.register(hook);
                } else {
                    tracing::warn!(hook_type = %decl.hook_type, "Unknown hook type in config, skipping");
                }
            }
        }

        // Determine tool filtering from agent config
        let allowed = if config.agent.allowed_tools.is_empty() {
            None
        } else {
            Some(config.agent.allowed_tools.clone())
        };
        let denied = if config.agent.denied_tools.is_empty() {
            None
        } else {
            Some(config.agent.denied_tools.clone())
        };
        let mcp_filters = if config.agent.mcp_tool_filters.is_empty() {
            None
        } else {
            Some(config.agent.mcp_tool_filters.clone())
        };

        // Build the tool registry — reuse shared Arc instances when available
        let registry: Arc<dyn ToolRegistry> = if let Some(shared) = shared_tools.as_ref() {
            let reg = DefaultToolRegistry::with_filters(
                allowed.unwrap_or_default(),
                denied.unwrap_or_default(),
                mcp_filters.unwrap_or_default(),
            );
            for tool in shared.tools.iter() {
                let source = shared
                    .sources
                    .get(tool.name())
                    .cloned()
                    .unwrap_or(ToolSource::BuiltIn);
                reg.register_arc(Arc::clone(tool), source);
            }
            if config.agent.memory_namespace.is_some() || config.memory.namespace.is_some() {
                replace_memory_tools(&reg, memory.clone());
            }
            Arc::new(reg)
        } else {
            let tools = clawseed_tools::registry::all_tools(
                config.workspace_dir.clone(),
                config,
                memory.clone(),
            );
            let reg = DefaultToolRegistry::with_filters(
                allowed.unwrap_or_default(),
                denied.unwrap_or_default(),
                mcp_filters.unwrap_or_default(),
            );
            for tool in tools {
                reg.register(tool, ToolSource::BuiltIn);
            }
            Arc::new(reg)
        };

        // File-tool path policy and Linux mounts, shared with plugin loading.
        let (fs_extra_roots, fs_writable_roots, fs_mounts) =
            clawseed_config::workspace::filesystem_policy(config);

        if shared_tools.is_none() {
            for registration in clawseed_tools::plugins::load_plugin_tools_with_mounts(
                &config.workspace_dir,
                &config.plugins,
                &fs_mounts,
            )
            .await
            {
                if !registry.register(registration.tool, registration.source.clone()) {
                    tracing::warn!(
                        source = ?registration.source,
                        "plugin tool name conflicts with an existing tool"
                    );
                }
            }
        }

        // Deferred MCP loading: hide MCP tools behind a per-agent tool_search
        // gate so large tool catalogs do not consume the prompt prefix until
        // the model asks for them.
        if config.mcp.deferred_loading
            && let Some(default_reg) = registry
                .as_any()
                .downcast_ref::<crate::tool_registry::DefaultToolRegistry>()
        {
            let mut specs = Vec::new();
            for name in default_reg.all_tool_names() {
                if let Some(entry) = default_reg.get_entry(&name)
                    && matches!(entry.source, ToolSource::Mcp { .. })
                    && let Some(tool) = default_reg.get_tool_unfiltered(&name)
                {
                    specs.push(tool.spec());
                }
            }
            if !specs.is_empty() {
                let activated = std::sync::Arc::new(crate::mcp::ActivatedToolSet::new());
                default_reg.set_deferred_mcp_gate(activated.clone());
                let deferred = crate::mcp::DeferredMcpToolSet::from_specs(specs);
                if !registry.register(
                    Box::new(crate::mcp::ToolSearchTool::new(deferred, activated)),
                    ToolSource::BuiltIn,
                ) {
                    tracing::warn!("tool_search name conflicts with an existing tool");
                }
            }
        }

        // Seed built-in skills before loading the index
        crate::skills::builtin::ensure_builtin_skills(&config.workspace_dir);

        // Load skill index
        let extra_roots: Vec<String> = config.skills.extra_roots.clone();
        let skill_index = if config.skills.enabled {
            crate::skills::load_skill_index_with_roots(&config.workspace_dir, &extra_roots)
                .into_iter()
                .filter(|e| !config.skills.excluded.contains(&e.name))
                .collect()
        } else {
            Vec::new()
        };

        let builder = Agent::builder()
            .shared_provider(provider)
            .tool_registry(registry)
            .memory(memory)
            .observer(observer)
            .tool_dispatcher(dispatcher)
            .config(config.agent.clone())
            .model_name(model_name)
            .provider_extra(
                config
                    .providers
                    .fallback_provider()
                    .and_then(|entry| entry.provider_extra.clone()),
            )
            .temperature(temperature)
            .workspace_dir(config.workspace_dir.clone())
            .autonomy_level(config.autonomy.level)
            .identity_config(config.identity.clone())
            .auto_save(config.memory.auto_save)
            .auto_recall(config.memory.auto_recall)
            .auto_recall_limit(config.memory.auto_recall_limit)
            .memory_min_relevance_score(config.memory.min_relevance_score)
            .memory_conflict_mode(config.memory.effective_conflict_mode())
            .memory_conflict_threshold(config.memory.conflict_threshold)
            .memory_auto_save_min_importance(config.memory.auto_save_min_importance)
            .memory_auto_save_max_items(config.memory.effective_auto_save_max_items())
            .memory_auto_save_fact_max_chars(config.memory.effective_auto_save_fact_max_chars())
            .stable_memory_in_system_prompt(
                config.memory.effective_stable_memory_in_system_prompt(),
            )
            .user_model_config(config.user_model.clone())
            .hook_runner(Some(Arc::new(hook_runner)))
            .skill_index(skill_index)
            .max_active_skills(config.skills.max_active)
            .skills_extra_roots(extra_roots)
            .skills_enabled(config.skills.enabled)
            .skills_excluded(config.skills.excluded.clone());

        let mut agent = builder.build()?;
        agent.context_window_tokens = resolve_context_window(config, &agent.model_name);
        // File-tool path policy: external storage roots and Linux runtime
        // mounts. The tool workspace defaults to the anchor; gateway
        // connections bind a session workspace via set_tool_workspace_dir.
        agent.tool_extra_roots = fs_extra_roots;
        agent.tool_writable_roots = fs_writable_roots;
        agent.tool_bind_mounts = fs_mounts;
        agent.memory_model = config
            .memory
            .model
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        if let Some(id) = config
            .memory
            .provider
            .as_deref()
            .filter(|id| !id.is_empty())
        {
            let mut learning_config = config.clone();
            learning_config.providers.fallback = Some(id.to_owned());
            let learning_provider = learning_config
                .providers
                .models
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("Unknown memory provider: {id}"))
                .and_then(|profile| {
                    if agent.memory_model.is_none() {
                        agent.memory_model = profile.model.clone();
                    }
                    Self::configured_provider(&learning_config, provider_registry)
                });
            match learning_provider {
                Ok(provider) => {
                    if config.providers.fallback.as_deref() != Some(id) {
                        agent.learning_provider = Some(provider);
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "Profile inference disabled for unavailable memory provider");
                    agent.user_model_config.auto_infer = false;
                    agent.auto_save = false;
                }
            }
        }
        Ok(agent)
    }
}

#[cfg(test)]
mod tests;
