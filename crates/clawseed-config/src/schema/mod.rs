//! Configuration schema — the main `Config` struct and sub-configs.

mod acp;
mod agent;
mod filesystem;
mod gateway;
mod media;
mod providers;
mod shell;
mod storage;

pub use acp::*;
pub use agent::*;
pub use filesystem::*;
pub use gateway::*;
pub use media::*;
pub use providers::*;
pub use shell::*;
pub use storage::*;

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub use clawseed_api::memory_traits::{ConflictMode, MergeStrategy, SearchMode};

/// Multimodal (image) configuration for provider requests.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultimodalConfig {
    /// Maximum number of images allowed per conversation.
    #[serde(default = "default_max_images")]
    pub max_images: usize,

    /// Maximum image file size in megabytes.
    #[serde(default = "default_max_image_size_mb")]
    pub max_image_size_mb: usize,

    /// Whether remote image URLs may be fetched.
    #[serde(default)]
    pub allow_remote_fetch: bool,
}

fn default_max_images() -> usize {
    4
}
fn default_max_image_size_mb() -> usize {
    5
}

impl Default for MultimodalConfig {
    fn default() -> Self {
        Self {
            max_images: default_max_images(),
            max_image_size_mb: default_max_image_size_mb(),
            allow_remote_fetch: false,
        }
    }
}

impl MultimodalConfig {
    /// Return the effective `(max_images, max_image_size_mb)` limits.
    ///
    /// Guarantees at least 1 image and 1 MB so that zero-config
    /// doesn't silently disable multimodal entirely.
    pub fn effective_limits(&self) -> (usize, usize) {
        (self.max_images.max(1), self.max_image_size_mb.max(1))
    }
}

/// Build a `reqwest::Client` for a given label with sensible default timeouts.
///
/// Convenience wrapper around [`build_runtime_proxy_client_with_timeouts`]
/// using 30s request timeout and 10s connect timeout.
pub fn build_runtime_proxy_client(label: &str) -> reqwest::Client {
    build_runtime_proxy_client_with_timeouts(label, 30, 10)
}

/// Build a `reqwest::Client` with the given timeout settings.
///
/// Applies environment-driven proxy settings (see
/// [`apply_runtime_proxy_to_builder`]) on top of the timeouts.
pub fn build_runtime_proxy_client_with_timeouts(
    label: &str,
    timeout_secs: u64,
    connect_timeout_secs: u64,
) -> reqwest::Client {
    apply_runtime_proxy_to_builder(
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .connect_timeout(std::time::Duration::from_secs(connect_timeout_secs)),
        label,
    )
    .build()
    .unwrap_or_else(|_| reqwest::Client::new())
}

/// Build a `reqwest::Client` for long-lived streaming responses.
///
/// Uses a per-read idle timeout instead of a total request deadline so that a
/// stream can stay open beyond `read_timeout_secs` while still producing data
/// (for example a long model thinking phase). The idle timeout resets after
/// each successful read; `connect_timeout_secs` bounds connection setup.
pub fn build_runtime_proxy_streaming_client_with_timeouts(
    label: &str,
    read_timeout_secs: u64,
    connect_timeout_secs: u64,
) -> reqwest::Client {
    apply_runtime_proxy_to_builder(
        reqwest::Client::builder()
            .read_timeout(std::time::Duration::from_secs(read_timeout_secs))
            .connect_timeout(std::time::Duration::from_secs(connect_timeout_secs)),
        label,
    )
    .build()
    .unwrap_or_else(|_| reqwest::Client::new())
}

/// Apply runtime proxy settings to a reqwest client builder.
///
/// Reads the standard proxy environment variables (`HTTPS_PROXY`/`https_proxy`,
/// `HTTP_PROXY`/`http_proxy`, `ALL_PROXY`/`all_proxy`) and applies them
/// explicitly; `NO_PROXY`/`no_proxy` is honored as the bypass list.
/// Invalid proxy URLs are logged and skipped instead of failing the client.
pub fn apply_runtime_proxy_to_builder(
    builder: reqwest::ClientBuilder,
    label: &str,
) -> reqwest::ClientBuilder {
    let env_any = |upper: &str, lower: &str| {
        std::env::var(upper)
            .or_else(|_| std::env::var(lower))
            .ok()
            .filter(|v| !v.trim().is_empty())
    };
    apply_proxy_values_to_builder(
        builder,
        label,
        env_any("HTTPS_PROXY", "https_proxy").as_deref(),
        env_any("HTTP_PROXY", "http_proxy").as_deref(),
        env_any("ALL_PROXY", "all_proxy").as_deref(),
    )
}

/// Inner proxy application logic, separated from env access for testability.
fn apply_proxy_values_to_builder(
    mut builder: reqwest::ClientBuilder,
    label: &str,
    https_proxy: Option<&str>,
    http_proxy: Option<&str>,
    all_proxy: Option<&str>,
) -> reqwest::ClientBuilder {
    // NO_PROXY/no_proxy bypass list, applied to each explicit proxy.
    let no_proxy = reqwest::NoProxy::from_env();
    if let Some(url) = https_proxy {
        match reqwest::Proxy::https(url) {
            Ok(proxy) => builder = builder.proxy(proxy.no_proxy(no_proxy.clone())),
            Err(e) => tracing::warn!(client = label, "ignoring invalid HTTPS proxy URL: {e}"),
        }
    }
    if let Some(url) = http_proxy {
        match reqwest::Proxy::http(url) {
            Ok(proxy) => builder = builder.proxy(proxy.no_proxy(no_proxy.clone())),
            Err(e) => tracing::warn!(client = label, "ignoring invalid HTTP proxy URL: {e}"),
        }
    }
    if let Some(url) = all_proxy {
        match reqwest::Proxy::all(url) {
            Ok(proxy) => builder = builder.proxy(proxy.no_proxy(no_proxy)),
            Err(e) => tracing::warn!(client = label, "ignoring invalid ALL proxy URL: {e}"),
        }
    }
    builder
}

/// Top-level configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Path this config was loaded from (not serialized; set after loading).
    #[serde(skip)]
    pub config_path: PathBuf,

    #[serde(default)]
    pub workspace_dir: PathBuf,

    #[serde(default)]
    pub providers: ProvidersConfig,

    #[serde(default)]
    pub agent: AgentConfig,

    #[serde(default)]
    pub gateway: GatewayConfig,

    #[serde(default)]
    pub acp: AcpConfig,

    #[serde(default)]
    pub shell: ShellConfig,

    #[serde(default)]
    pub storage: StorageConfig,

    #[serde(default)]
    pub reliability: ReliabilityConfig,

    #[serde(default)]
    pub secrets: SecretsConfig,

    #[serde(default)]
    pub runtime: RuntimeConfig,

    #[serde(default)]
    pub memory: MemoryConfig,

    /// Structured user modeling configuration.
    #[serde(default)]
    pub user_model: UserModelConfig,

    #[serde(default)]
    pub autonomy: AutonomyConfig,

    #[serde(default)]
    pub cron: CronConfig,

    #[serde(default)]
    pub scheduler: SchedulerConfig,

    #[serde(default)]
    pub backup: BackupConfig,

    /// Composio integration configuration.
    #[serde(default)]
    pub composio: ComposioConfig,

    /// MCP (Model Context Protocol) configuration.
    #[serde(default)]
    pub mcp: McpConfig,

    /// Hooks configuration.
    #[serde(default)]
    pub hooks: HooksConfig,

    /// Tunnel configuration.
    #[serde(default)]
    pub tunnel: TunnelConfig,

    /// Nodes configuration.
    #[serde(default)]
    pub nodes: NodesConfig,

    /// Cost tracking configuration.
    #[serde(default)]
    pub cost: CostConfig,

    /// Channel configuration.
    #[serde(default)]
    pub channels: ChannelsConfig,

    /// Browser configuration.
    #[serde(default)]
    pub browser: BrowserConfig,

    /// HTTP request configuration.
    #[serde(default)]
    pub http_request: HttpRequestConfig,

    /// Web fetch configuration.
    #[serde(default)]
    pub web_fetch: WebFetchConfig,

    /// Transcription configuration.
    #[serde(default)]
    pub transcription: TranscriptionConfig,

    #[serde(default)]
    pub tts: TtsConfig,

    /// Web search configuration.
    #[serde(default)]
    pub web_search: WebSearchConfig,

    /// Agents map (named agent configs).
    #[serde(default)]
    pub agents: std::collections::HashMap<String, AgentEntryConfig>,

    /// Locale override (e.g. "en-US").
    #[serde(default)]
    pub locale: Option<String>,

    /// Identity / persona configuration.
    #[serde(default)]
    pub identity: IdentityConfig,

    /// Skill system configuration.
    #[serde(default)]
    pub skills: SkillsConfig,

    /// Local Linux runtime plugin configuration.
    #[serde(default)]
    pub plugins: PluginsConfig,

    /// Built-in tool exposure configuration.
    #[serde(default)]
    pub tools: ToolsConfig,

    /// Filesystem access policy for tool execution (external storage roots).
    #[serde(default)]
    pub filesystem: FilesystemConfig,

    /// Content-addressed media store limits and location.
    #[serde(default)]
    pub media: MediaConfig,
}

/// Secrets / encryption configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretsConfig {
    /// Whether to encrypt stored secrets at rest.
    #[serde(default = "default_true")]
    pub encrypt: bool,
}

fn default_true() -> bool {
    true
}

/// Memory configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryConfig {
    /// Backend type: "sqlite", "none", etc.
    #[serde(default = "default_memory_backend")]
    pub backend: String,
    /// Configured provider for post-turn learning. None follows the chat provider.
    #[serde(default)]
    pub provider: Option<String>,
    /// Model used for post-turn learning.
    /// None uses the active chat model.
    #[serde(default)]
    pub model: Option<String>,
    /// Auto-save user messages to memory.
    #[serde(default)]
    pub auto_save: bool,
    /// Minimum importance (0.0–1.0) for an auto-summarized fact to be stored
    /// as Core. The summarizer rates facts high (0.9), medium (0.6), or low
    /// (0.3); facts below this bar are stored as Daily instead.
    #[serde(default = "default_auto_save_min_importance")]
    pub auto_save_min_importance: f64,
    /// Maximum facts accepted from one idle summarizer run.
    #[serde(default = "default_auto_save_max_items")]
    pub auto_save_max_items: usize,
    /// Maximum character length of one consolidated extracted fact.
    #[serde(default = "default_auto_save_fact_max_chars")]
    pub auto_save_fact_max_chars: usize,
    /// Additive ranking weight for exact entity matches (0.0 disables).
    #[serde(default = "default_entity_boost_weight")]
    pub entity_boost_weight: f32,
    /// Additive ranking weight for query-time/date matches (0.0 disables).
    #[serde(default = "default_temporal_boost_weight")]
    pub temporal_boost_weight: f32,
    /// Additive ranking weight for recency (0.0 disables).
    #[serde(default = "default_recency_boost_weight")]
    pub recency_boost_weight: f32,
    /// Run incremental memory maintenance inside the Gateway.
    #[serde(default)]
    pub auto_organize: bool,
    /// Days between maintenance runs, from 1 to 7.
    #[serde(default = "default_memory_organize_interval_days")]
    pub organize_interval_days: u8,
    /// Minimum relevance score for recall.
    #[serde(default = "default_min_relevance")]
    pub min_relevance_score: f64,
    /// Response cache enabled.
    #[serde(default)]
    pub response_cache_enabled: bool,
    /// Response cache TTL in minutes.
    #[serde(default = "default_cache_ttl")]
    pub response_cache_ttl_minutes: u64,
    /// Response cache max entries.
    #[serde(default = "default_cache_max")]
    pub response_cache_max_entries: usize,
    /// Response cache hot entries.
    #[serde(default = "default_cache_hot")]
    pub response_cache_hot_entries: usize,
    /// Memory namespace for isolation.
    #[serde(default)]
    pub namespace: Option<String>,
    /// Qdrant vector database configuration.
    #[serde(default)]
    pub qdrant: QdrantConfig,
    /// Run periodic hygiene pass to prune stale Conversation/Daily entries.
    #[serde(default = "default_hygiene_enabled")]
    pub hygiene_enabled: bool,
    /// Drop Conversation rows older than this many days. Core memories are never pruned.
    #[serde(default = "default_conversation_retention_days")]
    pub conversation_retention_days: u32,
    /// Enable periodic export of Core memories to MEMORY_SNAPSHOT.md.
    #[serde(default)]
    pub snapshot_enabled: bool,
    /// Auto-hydrate from MEMORY_SNAPSHOT.md when brain.db is missing.
    #[serde(default = "default_true_val")]
    pub auto_hydrate: bool,
    /// Jaccard similarity threshold for conflict detection (0.0–1.0).
    #[serde(default = "default_conflict_threshold")]
    pub conflict_threshold: f64,
    /// Conflict detection mode: Jaccard (word overlap only) or
    /// Combined (weighted Jaccard + cosine + BM25 overlap).
    /// None defaults to Combined { jaccard_w: 0.4, cosine_w: 0.4, bm25_w: 0.2 }.
    #[serde(default)]
    pub conflict_mode: Option<ConflictMode>,
    /// Auto-recall relevant memories at the start of each turn.
    #[serde(default = "default_true_val")]
    pub auto_recall: bool,
    /// Number of memories to auto-recall per turn.
    #[serde(default = "default_auto_recall_limit")]
    pub auto_recall_limit: usize,
    /// Embedding provider: "local" for on-device ONNX, "openai"/"openrouter"/"custom:URL" for remote API.
    /// None means no embedding (NoopEmbedding, BM25+LIKE only).
    #[serde(default)]
    pub embedding_provider: Option<String>,
    /// Embedding model name (e.g. "gte-multilingual-base" for local, "text-embedding-3-small" for OpenAI).
    #[serde(default)]
    pub embedding_model: Option<String>,
    /// Embedding dimensions override. None = default (128 for local gte-multilingual;
    /// other remote providers use their model default).
    #[serde(default)]
    pub embedding_dims: Option<usize>,
    /// Search mode: "hybrid" (vector+keyword), "embedding" (vector only), or "bm25" (keyword only).
    /// None defaults to Hybrid.
    #[serde(default)]
    pub search_mode: Option<SearchMode>,
    /// Weight for vector similarity in hybrid search (0.0–1.0). None defaults to 0.7.
    #[serde(default)]
    pub vector_weight: Option<f32>,
    /// Weight for BM25 keyword search in hybrid search (0.0–1.0). None defaults to 0.3.
    #[serde(default)]
    pub keyword_weight: Option<f32>,
    /// Merge strategy for combining vector and keyword search results.
    /// None defaults to RRF when neither `vector_weight` nor `keyword_weight`
    /// is explicitly set; otherwise defaults to Weighted (preserving user intent).
    #[serde(default)]
    pub merge_strategy: Option<MergeStrategy>,
    /// Maximum entries in the embedding cache. None defaults to 10_000.
    #[serde(default)]
    pub embedding_cache_max: Option<usize>,
    /// Batch-embed all memories with NULL embeddings at startup.
    #[serde(default)]
    pub backfill_on_startup: bool,
    /// Defer embedding computation to a background task after writing the row.
    /// None defaults to true when an embedding_provider is configured, false otherwise.
    #[serde(default)]
    pub defer_embedding: Option<bool>,
    /// Inject Core memories into the system prompt (cacheable) instead of
    /// the user message (dynamic). None defaults to true when auto_recall=true.
    #[serde(default)]
    pub stable_memory_in_system_prompt: Option<bool>,
    /// Global minimum retention floor for hygiene pruning.
    /// Any category is guaranteed to retain at least this many entries.
    /// None = no global floor (per-category floors may still apply).
    #[serde(default)]
    pub min_retention_floor: Option<usize>,
    /// Minimum retention floor specifically for Daily memories.
    /// Overrides `min_retention_floor` if set. None = use global floor.
    #[serde(default)]
    pub daily_retention_floor: Option<usize>,
    /// Minimum retention floor specifically for Conversation memories.
    /// Overrides `min_retention_floor` if set. None = use global floor.
    #[serde(default)]
    pub conversation_retention_floor: Option<usize>,
}

/// Structured user profile configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserModelConfig {
    /// Enable profile persistence and prompt injection.
    #[serde(default = "default_true_val")]
    pub enabled: bool,
    /// Maximum active profile items rendered into the system prompt.
    #[serde(default = "default_user_model_prompt_items")]
    pub max_prompt_items: usize,
    /// Infer durable profile items from completed conversations.
    #[serde(default)]
    pub auto_infer: bool,
    /// Minimum model confidence accepted for an inferred item.
    #[serde(default = "default_user_model_inference_confidence")]
    pub inference_min_confidence: f64,
    /// Maximum inferred items persisted from one completed turn.
    #[serde(default = "default_user_model_inference_items")]
    pub max_inferred_items_per_turn: usize,
    /// Maximum active profile items retained in each category.
    #[serde(default = "default_user_model_category_items")]
    pub max_active_items_per_category: usize,
    /// Independent sessions required before an implicit fact can become active.
    #[serde(default = "default_user_model_observations")]
    pub min_observations_for_implicit_fact: usize,
    /// Lifetime of a server-side profile change plan.
    #[serde(default = "default_user_model_plan_ttl")]
    pub change_plan_ttl_minutes: u64,
    /// Retention period for undo audit records.
    #[serde(default = "default_user_model_undo_retention")]
    pub undo_retention_hours: u64,
}

fn default_user_model_prompt_items() -> usize {
    20
}

fn default_user_model_inference_confidence() -> f64 {
    0.8
}

fn default_user_model_inference_items() -> usize {
    3
}

fn default_user_model_category_items() -> usize {
    20
}

fn default_user_model_observations() -> usize {
    2
}

fn default_user_model_plan_ttl() -> u64 {
    10
}

fn default_user_model_undo_retention() -> u64 {
    24
}

impl Default for UserModelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_prompt_items: default_user_model_prompt_items(),
            auto_infer: false,
            inference_min_confidence: default_user_model_inference_confidence(),
            max_inferred_items_per_turn: default_user_model_inference_items(),
            max_active_items_per_category: default_user_model_category_items(),
            min_observations_for_implicit_fact: default_user_model_observations(),
            change_plan_ttl_minutes: default_user_model_plan_ttl(),
            undo_retention_hours: default_user_model_undo_retention(),
        }
    }
}

fn default_memory_backend() -> String {
    "sqlite".into()
}

fn default_memory_organize_interval_days() -> u8 {
    7
}
fn default_min_relevance() -> f64 {
    0.3
}
fn default_cache_ttl() -> u64 {
    60
}
fn default_cache_max() -> usize {
    1000
}
fn default_cache_hot() -> usize {
    100
}
fn default_hygiene_enabled() -> bool {
    true
}
fn default_conversation_retention_days() -> u32 {
    30
}
fn default_true_val() -> bool {
    true
}
fn default_conflict_threshold() -> f64 {
    0.6
}
fn default_auto_recall_limit() -> usize {
    3
}
fn default_auto_save_min_importance() -> f64 {
    0.7
}
fn default_auto_save_max_items() -> usize {
    8
}
fn default_auto_save_fact_max_chars() -> usize {
    260
}
fn default_entity_boost_weight() -> f32 {
    0.15
}
fn default_temporal_boost_weight() -> f32 {
    0.15
}
fn default_recency_boost_weight() -> f32 {
    0.05
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            backend: default_memory_backend(),
            provider: None,
            model: None,
            auto_save: false,
            auto_save_min_importance: default_auto_save_min_importance(),
            auto_save_max_items: default_auto_save_max_items(),
            auto_save_fact_max_chars: default_auto_save_fact_max_chars(),
            entity_boost_weight: default_entity_boost_weight(),
            temporal_boost_weight: default_temporal_boost_weight(),
            recency_boost_weight: default_recency_boost_weight(),
            auto_organize: false,
            organize_interval_days: default_memory_organize_interval_days(),
            min_relevance_score: default_min_relevance(),
            response_cache_enabled: false,
            response_cache_ttl_minutes: default_cache_ttl(),
            response_cache_max_entries: default_cache_max(),
            response_cache_hot_entries: default_cache_hot(),
            namespace: None,
            qdrant: QdrantConfig::default(),
            hygiene_enabled: default_hygiene_enabled(),
            conversation_retention_days: default_conversation_retention_days(),
            snapshot_enabled: false,
            auto_hydrate: default_true_val(),
            conflict_threshold: default_conflict_threshold(),
            conflict_mode: None,
            auto_recall: default_true_val(),
            auto_recall_limit: default_auto_recall_limit(),
            embedding_provider: None,
            embedding_model: None,
            embedding_dims: None,
            search_mode: None,
            vector_weight: None,
            keyword_weight: None,
            merge_strategy: None,
            embedding_cache_max: None,
            backfill_on_startup: false,
            defer_embedding: None,
            stable_memory_in_system_prompt: None,
            min_retention_floor: None,
            daily_retention_floor: None,
            conversation_retention_floor: None,
        }
    }
}

impl MemoryConfig {
    /// Resolve the effective search mode (Hybrid when None).
    pub fn effective_search_mode(&self) -> SearchMode {
        self.search_mode.unwrap_or_default()
    }

    /// Resolve the effective per-run auto-save fact cap.
    pub fn effective_auto_save_max_items(&self) -> usize {
        self.auto_save_max_items.max(1)
    }

    /// Resolve the effective maximum length of one consolidated fact.
    pub fn effective_auto_save_fact_max_chars(&self) -> usize {
        self.auto_save_fact_max_chars.clamp(120, 1000)
    }

    /// Resolve clamping for ranking signal weights.
    pub fn effective_signal_weights(&self) -> (f32, f32, f32) {
        (
            self.entity_boost_weight.clamp(0.0, 1.0),
            self.temporal_boost_weight.clamp(0.0, 1.0),
            self.recency_boost_weight.clamp(0.0, 1.0),
        )
    }

    /// Resolve the effective vector weight (0.7 when None).
    pub fn effective_vector_weight(&self) -> f32 {
        self.vector_weight.unwrap_or(0.7)
    }

    /// Resolve the effective keyword weight (0.3 when None).
    pub fn effective_keyword_weight(&self) -> f32 {
        self.keyword_weight.unwrap_or(0.3)
    }

    /// Resolve the effective embedding cache max (10_000 when None).
    pub fn effective_embedding_cache_max(&self) -> usize {
        self.embedding_cache_max.unwrap_or(10_000)
    }

    /// Resolve the effective merge strategy for hybrid search.
    ///
    /// - If `merge_strategy` is explicitly set → use it directly.
    /// - If `vector_weight` or `keyword_weight` is explicitly set → `Weighted`
    ///   (preserving user intent from old config).
    /// - Otherwise → `Rrf { k: 60 }` (new default, eliminates BM25 scale mismatch).
    pub fn effective_merge_strategy(&self) -> MergeStrategy {
        if let Some(ref strategy) = self.merge_strategy {
            return strategy.clone();
        }
        // If user explicitly set any weight → they intended Weighted mode.
        if self.vector_weight.is_some() || self.keyword_weight.is_some() {
            return MergeStrategy::Weighted {
                vector_weight: self.effective_vector_weight(),
                keyword_weight: self.effective_keyword_weight(),
            };
        }
        MergeStrategy::default() // Rrf { k: 60 }
    }

    /// Whether embedding is enabled (provider is set).
    pub fn embedding_enabled(&self) -> bool {
        self.embedding_provider.is_some()
    }

    /// Resolve whether embedding should be deferred.
    ///
    /// - Explicit `defer_embedding` → use it directly.
    /// - None → true when an embedding_provider is configured, false otherwise.
    pub fn effective_defer_embedding(&self) -> bool {
        self.defer_embedding.unwrap_or(self.embedding_enabled())
    }

    /// Resolve whether stable Core memories should be injected into
    /// the system prompt (cacheable) instead of the user message (dynamic).
    ///
    /// - Explicit `stable_memory_in_system_prompt` → use it directly.
    /// - None → true when `auto_recall` is enabled, false otherwise.
    pub fn effective_stable_memory_in_system_prompt(&self) -> bool {
        self.stable_memory_in_system_prompt
            .unwrap_or(self.auto_recall)
    }

    /// Resolve the effective conflict detection mode.
    ///
    /// - Explicit `conflict_mode` → use it directly.
    /// - None → Combined { jaccard_w: 0.4, cosine_w: 0.4, bm25_w: 0.2 }.
    pub fn effective_conflict_mode(&self) -> ConflictMode {
        self.conflict_mode.clone().unwrap_or_default()
    }

    /// Resolve the effective retention floor for a given category.
    ///
    /// - Per-category floor (e.g. `daily_retention_floor`) overrides global if set.
    /// - `min_retention_floor` serves as the global fallback.
    /// - None on both = no floor (0 = unlimited pruning).
    pub fn effective_retention_floor(&self, category: &str) -> usize {
        match category {
            "daily" => self
                .daily_retention_floor
                .or(self.min_retention_floor)
                .unwrap_or(0),
            "conversation" => self
                .conversation_retention_floor
                .or(self.min_retention_floor)
                .unwrap_or(0),
            _ => self.min_retention_floor.unwrap_or(0),
        }
    }
}

/// Qdrant vector database configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QdrantConfig {
    /// Qdrant API key.
    #[serde(default)]
    pub api_key: Option<String>,
}

/// Autonomy configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutonomyConfig {
    /// The autonomy level: "none", "readonly", or "full".
    /// Legacy `"supervised"` values deserialize as `"readonly"`.
    #[serde(default)]
    pub level: AutonomyLevel,
    /// Tools that never need approval.
    #[serde(default)]
    pub auto_approve: Vec<String>,
    /// Tools that always need approval.
    #[serde(default)]
    pub always_ask: Vec<String>,
    /// Allowed shell commands.
    #[serde(default)]
    pub allowed_commands: Vec<String>,
    /// Tools excluded from non-CLI channels.
    /// Deprecated: use `[agent].denied_tools` instead.
    #[serde(default)]
    pub non_cli_excluded_tools: Vec<String>,
    /// Maximum number of actions per hour (0 = rate-limited / no budget).
    #[serde(default = "default_max_actions_per_hour")]
    pub max_actions_per_hour: u32,
}

/// Autonomy level, ordered from least to most permissive.
///
/// - `None` ("无"): no tool call runs without interactive approval.
/// - `ReadOnly` ("只读"): read-only tools and read-only shell commands run
///   directly; mutating operations require interactive approval.
/// - `Full` ("完全权限"): every tool call runs without approval.
///
/// Legacy `"supervised"` configs deserialize as `ReadOnly`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutonomyLevel {
    None,
    #[default]
    #[serde(alias = "supervised")]
    ReadOnly,
    Full,
}

impl Default for AutonomyConfig {
    fn default() -> Self {
        Self {
            level: AutonomyLevel::default(),
            auto_approve: vec![
                "ask_user".into(),
                "calculator".into(),
                "content_search".into(),
                "file_read".into(),
                "glob_search".into(),
                "media_read".into(),
                "memory_recall".into(),
                "read_image".into(),
                "todo_write".into(),
                "web_fetch".into(),
                "web_search".into(),
                "web_search_tool".into(),
            ],
            always_ask: Vec::new(),
            allowed_commands: Vec::new(),
            non_cli_excluded_tools: Vec::new(),
            max_actions_per_hour: default_max_actions_per_hour(),
        }
    }
}

/// Cron configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CronConfig {
    /// Enable the cron subsystem.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Run all overdue jobs at startup.
    #[serde(default = "default_true")]
    pub catch_up_on_startup: bool,
    /// Maximum number of historical cron run records.
    #[serde(default = "default_max_run_history")]
    pub max_run_history: u32,
    /// Declarative cron job definitions.
    #[serde(default)]
    pub jobs: Vec<CronJobDecl>,
}

fn default_max_run_history() -> u32 {
    50
}

impl Default for CronConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            catch_up_on_startup: true,
            max_run_history: default_max_run_history(),
            jobs: Vec::new(),
        }
    }
}

/// A declarative cron job definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CronJobDecl {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "default_job_type_decl")]
    pub job_type: String,
    pub schedule: CronScheduleDecl,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub uses_memory: bool,
    #[serde(default)]
    pub session_target: Option<String>,
    #[serde(default)]
    pub delivery: Option<DeliveryConfigDecl>,
}

fn default_job_type_decl() -> String {
    "shell".into()
}

/// Schedule variant for declarative cron jobs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum CronScheduleDecl {
    Cron {
        expr: String,
        #[serde(default)]
        tz: Option<String>,
    },
    Every {
        every_ms: u64,
    },
    At {
        at: String,
    },
}

/// Delivery configuration for declarative cron jobs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryConfigDecl {
    #[serde(default = "default_delivery_mode")]
    pub mode: String,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default = "default_true")]
    pub best_effort: bool,
}

fn default_delivery_mode() -> String {
    "none".into()
}

impl Default for DeliveryConfigDecl {
    fn default() -> Self {
        Self {
            mode: default_delivery_mode(),
            channel: None,
            to: None,
            best_effort: true,
        }
    }
}

impl Default for SecretsConfig {
    fn default() -> Self {
        Self { encrypt: true }
    }
}

/// Runtime behavior configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeConfig {
    /// Enable reasoning/thinking mode.
    #[serde(default)]
    pub reasoning_enabled: Option<bool>,

    /// Reasoning effort level (none/minimal/low/medium/high/xhigh).
    #[serde(default)]
    pub reasoning_effort: Option<String>,
}

/// Scheduler configuration for cron engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerConfig {
    /// Maximum number of cron jobs to execute concurrently.
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: usize,
    /// Maximum number of due jobs to fetch per poll cycle.
    #[serde(default = "default_max_tasks")]
    pub max_tasks: usize,
}

fn default_max_concurrent() -> usize {
    4
}
fn default_max_tasks() -> usize {
    10
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            max_concurrent: default_max_concurrent(),
            max_tasks: default_max_tasks(),
        }
    }
}

/// Backup configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BackupConfig {
    /// Cron expression for scheduled backups (e.g. "0 2 * * *").
    #[serde(default)]
    pub schedule_cron: Option<String>,
    /// Timezone for the backup schedule.
    #[serde(default)]
    pub schedule_timezone: Option<String>,
}

/// Reliability / retry configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReliabilityConfig {
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,

    #[serde(default = "default_retry_delay_secs")]
    pub retry_delay_secs: u64,

    #[serde(default)]
    pub scheduler_poll_secs: u64,
    #[serde(default)]
    pub enable_fallback: bool,
    /// Number of retries for cron job execution.
    #[serde(default = "default_scheduler_retries")]
    pub scheduler_retries: u32,
    /// Initial backoff in milliseconds for provider retries.
    #[serde(default = "default_provider_backoff_ms")]
    pub provider_backoff_ms: u64,
    /// Additional API keys for round-robin rotation.
    #[serde(default)]
    pub api_keys: Vec<String>,
}

fn default_scheduler_retries() -> u32 {
    2
}
fn default_provider_backoff_ms() -> u64 {
    500
}
fn default_max_actions_per_hour() -> u32 {
    1000
}

fn default_scheduler_poll_secs() -> u64 {
    30
}
fn default_max_retries() -> u32 {
    3
}
fn default_retry_delay_secs() -> u64 {
    2
}

impl Default for ReliabilityConfig {
    fn default() -> Self {
        Self {
            max_retries: default_max_retries(),
            retry_delay_secs: default_retry_delay_secs(),
            scheduler_poll_secs: default_scheduler_poll_secs(),
            enable_fallback: false,
            scheduler_retries: default_scheduler_retries(),
            provider_backoff_ms: default_provider_backoff_ms(),
            api_keys: Vec::new(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_path: PathBuf::new(),
            workspace_dir: PathBuf::new(),
            providers: ProvidersConfig::default(),
            agent: AgentConfig::default(),
            gateway: GatewayConfig::default(),
            acp: AcpConfig::default(),
            shell: ShellConfig::default(),
            storage: StorageConfig::default(),
            reliability: ReliabilityConfig::default(),
            secrets: SecretsConfig::default(),
            runtime: RuntimeConfig::default(),
            memory: MemoryConfig::default(),
            user_model: UserModelConfig::default(),
            autonomy: AutonomyConfig::default(),
            cron: CronConfig::default(),
            scheduler: SchedulerConfig::default(),
            backup: BackupConfig::default(),
            composio: ComposioConfig::default(),
            mcp: McpConfig::default(),
            hooks: HooksConfig::default(),
            tunnel: TunnelConfig::default(),
            nodes: NodesConfig::default(),
            cost: CostConfig::default(),
            channels: ChannelsConfig::default(),
            browser: BrowserConfig::default(),
            http_request: HttpRequestConfig::default(),
            web_fetch: WebFetchConfig::default(),
            transcription: TranscriptionConfig::default(),
            tts: TtsConfig::default(),
            web_search: WebSearchConfig::default(),
            agents: std::collections::HashMap::new(),
            locale: None,
            identity: IdentityConfig::default(),
            skills: SkillsConfig::default(),
            plugins: PluginsConfig::default(),
            tools: ToolsConfig::default(),
            filesystem: FilesystemConfig::default(),
            media: MediaConfig::default(),
        }
    }
}

impl Config {
    /// Load from a TOML file, then apply environment variable overrides.
    pub fn from_file(path: &std::path::Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read config file: {}", path.display()))?;
        let mut config: Config = toml::from_str(&content)
            .with_context(|| format!("Failed to parse config file: {}", path.display()))?;
        config.config_path = path.to_path_buf();
        Ok(Self::with_env_overrides(config))
    }

    /// Return the default TOML config string written on first run.
    pub fn default_toml() -> String {
        r#"# ClawSeed default configuration
# Auto-generated on first run. Edit as needed.

[gateway]
host = "127.0.0.1"
port = 42617
require_pairing = false
session_persistence = true

[providers]
fallback = "custom:https://api.deepseek.com"

[providers.models."custom:https://api.deepseek.com"]
model = "deepseek-chat"
base_url = "https://api.deepseek.com"

[providers.models."custom:https://coding.dashscope.aliyuncs.com/apps/anthropic"]
base_url = "https://coding.dashscope.aliyuncs.com/apps/anthropic"
model = "glm-5"
name = "claude-sonnet-4-5"

[agent]
max_tool_iterations = 10
# Token-aware history compaction is enabled by default for a conservative 128k
# context. Override context_window_tokens (or a provider/model override) or use
# context_compaction_trigger_tokens for a model with a different context limit.
context_compaction_enabled = true
context_window_tokens = 128000
# context_compaction_trigger_tokens = 100000
context_compaction_threshold_percent = 80
context_compaction_target_tokens = 2048
context_compaction_keep_recent_turns = 1

[autonomy]
level = "readonly"
auto_approve = ["ask_user", "calculator", "content_search", "file_read", "glob_search", "media_read", "memory_recall", "read_image", "todo_write", "web_fetch", "web_search", "web_search_tool"]

[memory]
backend = "sqlite"
auto_save = true
auto_recall_limit = 3

[user_model]
enabled = true
max_prompt_items = 20
auto_infer = false
inference_min_confidence = 0.8
max_inferred_items_per_turn = 3

[reliability]
max_retries = 2
provider_backoff_ms = 500

[plugins]
enabled = false
max_loaded = 16

[secrets]
encrypt = true

[tools]
# Optional long-tail built-in tools: csv_process, eval_javascript, backup,
# knowledge.
extras = false
"#.to_string()
    }

    /// Validate configuration values, reporting all problems found.
    ///
    /// Checks range/structural constraints and rejects memory backends that
    /// are declared in metadata but not implemented in this build, so invalid
    /// configs fail at the API boundary instead of degrading silently at runtime.
    pub fn validate(&self) -> Result<()> {
        let mut problems: Vec<String> = Vec::new();

        if self.gateway.port == 0 {
            problems.push("gateway.port must be greater than 0".into());
        }
        if self.gateway.timeout_secs == 0 {
            problems.push("gateway.timeout_secs must be greater than 0".into());
        }
        if let Some(t) = self.agent.temperature
            && !(0.0..=2.0).contains(&t)
        {
            problems.push(format!(
                "agent.temperature must be within 0.0..=2.0, got {t}"
            ));
        }
        if self.agent.max_tool_iterations == 0 {
            problems.push("agent.max_tool_iterations must be greater than 0".into());
        }
        for (name, entry) in &self.agents {
            if entry.max_tool_iterations == Some(0) {
                problems.push(format!(
                    "agents.{name}.max_tool_iterations must be greater than 0"
                ));
            }
        }
        match self.memory.backend.as_str() {
            "sqlite" | "none" | "" => {}
            other => problems.push(format!(
                "memory.backend '{other}' is not implemented in this build; use 'sqlite' or 'none'"
            )),
        }
        if let Some(w) = self.memory.vector_weight
            && !(0.0..=1.0).contains(&w)
        {
            problems.push(format!(
                "memory.vector_weight must be within 0.0..=1.0, got {w}"
            ));
        }
        if let Some(w) = self.memory.keyword_weight
            && !(0.0..=1.0).contains(&w)
        {
            problems.push(format!(
                "memory.keyword_weight must be within 0.0..=1.0, got {w}"
            ));
        }
        self.mcp.collect_validation_problems(&mut problems);

        if problems.is_empty() {
            Ok(())
        } else {
            anyhow::bail!("{}", problems.join("; "))
        }
    }

    /// Save configuration back to the file it was loaded from.
    pub fn save(&self) -> Result<()> {
        if self.config_path.as_os_str().is_empty() {
            return Ok(());
        }
        let toml_str =
            toml::to_string_pretty(self).context("Failed to serialize config to TOML")?;
        std::fs::write(&self.config_path, &toml_str)
            .with_context(|| format!("Failed to write config: {}", self.config_path.display()))?;
        Ok(())
    }

    /// Apply `CLAWSEED_*` environment variable overrides, then dsh-Go's
    /// injected model-channel variables when no explicit provider is set.
    ///
    /// Precedence: explicit `CLAWSEED_*` > dsh-Go channel env > config file.
    pub fn with_env_overrides(mut self) -> Self {
        let explicit_provider = std::env::var("CLAWSEED_PROVIDER").ok();
        if let Some(v) = &explicit_provider {
            self.providers.default = Some(v.clone());
        }
        let explicit_model = std::env::var("CLAWSEED_MODEL").ok();
        if let Some(v) = &explicit_model {
            self.providers.default_model = Some(v.clone());
        }
        let explicit_key = std::env::var("CLAWSEED_API_KEY").ok();
        if let Some(v) = &explicit_key {
            self.providers.default_api_key = Some(v.clone());
        }
        let explicit_url = std::env::var("CLAWSEED_PROVIDER_URL").ok();
        if let Some(v) = &explicit_url {
            self.providers.default_base_url = Some(v.clone());
        }
        if let Ok(v) = std::env::var("CLAWSEED_PROVIDER_TIMEOUT_SECS")
            && let Ok(secs) = v.parse::<u64>()
        {
            self.providers.default_timeout_secs = Some(secs);
        }
        if let Ok(v) = std::env::var("CLAWSEED_GATEWAY_HOST") {
            self.gateway.host = v;
        }
        if let Ok(v) = std::env::var("CLAWSEED_GATEWAY_PORT")
            && let Ok(port) = v.parse::<u16>()
        {
            self.gateway.port = port;
        }
        if let Ok(v) = std::env::var("CLAWSEED_WORKSPACE") {
            self.workspace_dir = PathBuf::from(v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_EXTRA_HEADERS") {
            self.providers.extra_headers = parse_extra_headers(&v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_TEMPERATURE")
            && let Ok(t) = v.parse::<f64>()
        {
            self.agent.temperature = Some(t);
        }
        if let Ok(v) = std::env::var("CLAWSEED_STORAGE_DB_URL") {
            self.storage.db_url = Some(v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_WEB_SEARCH_ENABLED") {
            let enabled = v.parse().unwrap_or(false);
            self.agent.web_search_enabled = enabled;
            self.web_search.enabled = enabled;
        }
        if let Ok(v) = std::env::var("CLAWSEED_WEB_SEARCH_PROVIDER") {
            self.agent.web_search_provider = Some(v.clone());
            self.web_search.provider = Some(v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_WEB_SEARCH_TAVILY_API_KEY") {
            self.web_search.tavily_api_key = Some(v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_WEB_SEARCH_DEEPSEEK_API_KEY") {
            self.web_search.deepseek_api_key = Some(v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_EMBEDDING_PROVIDER") {
            self.memory.embedding_provider = Some(v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_EMBEDDING_MODEL") {
            self.memory.embedding_model = Some(v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_EMBEDDING_API_KEY")
            && let Some(route) = self.providers.embedding_routes.first_mut()
        {
            route.api_key = Some(v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_EMBEDDING_DIMENSIONS")
            && let Ok(dims) = v.parse::<usize>()
        {
            self.memory.embedding_dims = Some(dims);
        }
        if let Ok(v) = std::env::var("CLAWSEED_GATEWAY_WORKSPACE_ROOTS") {
            self.gateway.workspace_roots = parse_path_list(&v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_FS_EXTRA_ROOTS") {
            self.filesystem.extra_roots = parse_path_list(&v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_FS_WRITABLE_ROOTS") {
            self.filesystem.writable_roots = parse_path_list(&v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_MEDIA_BLOB_DIR")
            && !v.trim().is_empty()
        {
            self.media.blob_dir = PathBuf::from(v);
        }
        if let Ok(v) = std::env::var("CLAWSEED_MEDIA_MAX_TOTAL_BYTES")
            && let Ok(bytes) = v.parse::<u64>()
        {
            self.media.max_total_bytes = bytes;
        }
        self.apply_dsh_go_env_overrides(
            &|name| std::env::var(name).ok(),
            explicit_provider.as_deref(),
            explicit_model.as_deref(),
            explicit_key.as_deref(),
            explicit_url.as_deref(),
        );
        self.apply_explicit_provider_overrides(
            explicit_provider.as_deref(),
            explicit_model.as_deref(),
            explicit_key.as_deref(),
            explicit_url.as_deref(),
        );
        self.apply_deepseek_env_key(&|name| std::env::var(name).ok(), explicit_key.as_deref());
        self
    }

    /// Fallback API-key injection from `DEEPSEEK_API_KEY` for the active
    /// DeepSeek profile when neither CLAWSEED_* nor dsh-Go channel env supplied
    /// a credential.
    fn apply_deepseek_env_key(
        &mut self,
        lookup: &dyn Fn(&str) -> Option<String>,
        explicit_key: Option<&str>,
    ) {
        if explicit_key.is_some() {
            return;
        }
        let Some(key) = lookup("DEEPSEEK_API_KEY")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        if self
            .providers
            .fallback
            .as_deref()
            .is_some_and(|id| matches!(id, "openai" | "anthropic" | "gemini"))
        {
            return;
        }
        let is_deepseek = self
            .providers
            .fallback
            .as_deref()
            .is_some_and(|id| id.to_ascii_lowercase().contains("deepseek"))
            || self
                .providers
                .fallback_provider()
                .and_then(|profile| profile.base_url.as_deref())
                .and_then(|url| reqwest::Url::parse(url).ok())
                .and_then(|url| url.host_str().map(|host| host == "api.deepseek.com"))
                .unwrap_or(false);
        if !is_deepseek {
            return;
        }
        if let Some(fallback) = self.providers.fallback.clone() {
            let profile = self.providers.models.entry(fallback).or_default();
            profile.api_key = Some(key.clone());
        }
        self.providers.default_api_key = Some(key);
    }

    /// Apply explicit `CLAWSEED_*` provider overrides to the active profile so
    /// they take precedence over both dsh-Go env and the config file.
    fn apply_explicit_provider_overrides(
        &mut self,
        explicit_provider: Option<&str>,
        explicit_model: Option<&str>,
        explicit_key: Option<&str>,
        explicit_url: Option<&str>,
    ) {
        if let Some(provider) = explicit_provider.map(str::trim).filter(|v| !v.is_empty()) {
            self.providers.fallback = Some(provider.to_string());
        }
        let Some(fallback) = self.providers.fallback.clone() else {
            return;
        };
        if explicit_model.is_none()
            && explicit_key.is_none()
            && explicit_url.is_none()
            && explicit_provider.is_none()
        {
            return;
        }
        let profile = self.providers.models.entry(fallback).or_default();
        if let Some(model) = explicit_model.map(str::trim).filter(|v| !v.is_empty()) {
            profile.model = Some(model.to_string());
        }
        if let Some(key) = explicit_key.map(str::trim).filter(|v| !v.is_empty()) {
            profile.api_key = Some(key.to_string());
        }
        if let Some(url) = explicit_url.map(str::trim).filter(|v| !v.is_empty()) {
            profile.base_url = Some(url.to_string());
        }
    }

    /// Map dsh-Go model-channel variables injected into ACP child processes to
    /// the active provider profile. Explicit `CLAWSEED_*` values take
    /// precedence; channel variables take precedence over the config file.
    fn apply_dsh_go_env_overrides(
        &mut self,
        lookup: &dyn Fn(&str) -> Option<String>,
        explicit_provider: Option<&str>,
        explicit_model: Option<&str>,
        explicit_key: Option<&str>,
        explicit_url: Option<&str>,
    ) {
        if explicit_provider.is_some() {
            return;
        }
        let get = |name: &str| {
            lookup(name)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let openai_key = get("OPENAI_API_KEY");
        let anthropic_key = get("ANTHROPIC_API_KEY").or_else(|| get("ANTHROPIC_AUTH_TOKEN"));
        let gemini_key = get("GEMINI_API_KEY");

        // Gateway channels inject all families; prefer OpenAI-compatible first.
        let selected = if openai_key.is_some() {
            Some((
                "openai",
                explicit_model
                    .map(ToOwned::to_owned)
                    .or_else(|| get("OPENAI_MODEL")),
                explicit_key.map(ToOwned::to_owned).or(openai_key),
                explicit_url
                    .map(ToOwned::to_owned)
                    .or_else(|| get("OPENAI_BASE_URL")),
            ))
        } else if anthropic_key.is_some() {
            Some((
                "anthropic",
                explicit_model
                    .map(ToOwned::to_owned)
                    .or_else(|| get("ANTHROPIC_MODEL")),
                explicit_key.map(ToOwned::to_owned).or(anthropic_key),
                explicit_url
                    .map(ToOwned::to_owned)
                    .or_else(|| get("ANTHROPIC_BASE_URL")),
            ))
        } else if gemini_key.is_some() {
            Some((
                "gemini",
                explicit_model
                    .map(ToOwned::to_owned)
                    .or_else(|| get("GEMINI_MODEL")),
                explicit_key.map(ToOwned::to_owned).or(gemini_key),
                explicit_url
                    .map(ToOwned::to_owned)
                    .or_else(|| get("GOOGLE_GEMINI_BASE_URL")),
            ))
        } else {
            None
        };
        let Some((provider, model, api_key, base_url)) = selected else {
            return;
        };
        let (model, context_suffix) = match model {
            Some(raw) => {
                let (normalized, context) = parse_dsh_model_variant(&raw);
                (Some(normalized), context)
            }
            None => (None, None),
        };
        let (model, api_key, base_url) = {
            let profile = self
                .providers
                .models
                .entry(provider.to_string())
                .or_default();
            if let Some(model) = model {
                profile.model = Some(model);
            }
            if let Some(api_key) = api_key {
                profile.api_key = Some(api_key);
            }
            if let Some(base_url) = base_url {
                profile.base_url = Some(base_url);
            }
            if let Some(context) = context_suffix {
                profile.context_window_tokens = Some(context);
                if let Some(model) = profile.model.clone() {
                    profile.model_context_windows.insert(model, context);
                }
            }
            (
                profile.model.clone(),
                profile.api_key.clone(),
                profile.base_url.clone(),
            )
        };
        self.providers.fallback = Some(provider.to_string());
        self.providers.default = Some(provider.to_string());
        self.providers.default_model = model;
        self.providers.default_api_key = api_key;
        self.providers.default_base_url = base_url;
    }

    /// Resolve the active provider name.
    pub fn resolve_provider(&self) -> Option<&str> {
        self.providers.default.as_deref()
    }

    /// Resolve the active model name.
    pub fn resolve_model(&self) -> Option<&str> {
        self.providers.default_model.as_deref()
    }
}

/// Strip a trailing dsh-Go context variant such as `deepseek-flash[1m]` and
/// return the API model id plus the implied context window in tokens.
fn parse_dsh_model_variant(raw: &str) -> (String, Option<usize>) {
    let trimmed = raw.trim();
    let Some(open) = trimmed.rfind('[') else {
        return (trimmed.to_string(), None);
    };
    if !trimmed.ends_with(']') || open + 1 >= trimmed.len() - 1 {
        return (trimmed.to_string(), None);
    }
    let model = trimmed[..open].trim();
    let spec = trimmed[open + 1..trimmed.len() - 1]
        .trim()
        .to_ascii_lowercase();
    let (digits, multiplier) = if let Some(digits) = spec.strip_suffix('m') {
        (digits, 1024usize * 1024)
    } else if let Some(digits) = spec.strip_suffix('k') {
        (digits, 1024usize)
    } else {
        return (trimmed.to_string(), None);
    };
    let Ok(value) = digits.parse::<usize>() else {
        return (trimmed.to_string(), None);
    };
    if model.is_empty() || value == 0 {
        return (trimmed.to_string(), None);
    }
    (model.to_string(), value.checked_mul(multiplier))
}

/// Parse a `:`-separated list of paths from an environment variable.
fn parse_path_list(input: &str) -> Vec<PathBuf> {
    input
        .split(':')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// Parse comma-separated `key=value` headers.
fn parse_extra_headers(input: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for pair in input.split(',') {
        if let Some((k, v)) = pair.trim().split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrip() {
        let config = Config::default();
        let toml_str = toml::to_string(&config).unwrap();
        let parsed: Config = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed.gateway.port, config.gateway.port);
        assert_eq!(
            parsed.agent.max_tool_iterations,
            config.agent.max_tool_iterations
        );
        assert!(parsed.agent.context_compaction_enabled);
        assert_eq!(parsed.agent.context_window_tokens, Some(128_000));
        assert_eq!(parsed.agent.context_compaction_threshold_percent, 80);
        assert_eq!(parsed.agent.context_compaction_target_tokens, 2_048);
        assert_eq!(parsed.agent.context_compaction_keep_recent_messages, 1);
    }

    #[test]
    fn env_overrides_provider() {
        // SAFETY: test-only, single-threaded test
        unsafe { std::env::set_var("CLAWSEED_PROVIDER", "anthropic") };
        let config = Config::default().with_env_overrides();
        assert_eq!(config.providers.default.as_deref(), Some("anthropic"));
        unsafe { std::env::remove_var("CLAWSEED_PROVIDER") };
    }

    #[test]
    fn env_overrides_gateway_port() {
        unsafe { std::env::set_var("CLAWSEED_GATEWAY_PORT", "9999") };
        let config = Config::default().with_env_overrides();
        assert_eq!(config.gateway.port, 9999);
        unsafe { std::env::remove_var("CLAWSEED_GATEWAY_PORT") };
    }

    #[test]
    fn env_overrides_temperature() {
        unsafe { std::env::set_var("CLAWSEED_TEMPERATURE", "0.5") };
        let config = Config::default().with_env_overrides();
        assert_eq!(config.agent.temperature, Some(0.5));
        unsafe { std::env::remove_var("CLAWSEED_TEMPERATURE") };
    }

    #[test]
    fn autonomy_level_serializes_three_modes_and_maps_legacy_supervised() {
        let parse = |value: &str| -> AutonomyLevel {
            toml::from_str::<AutonomyConfig>(&format!("level = \"{value}\""))
                .unwrap()
                .level
        };
        assert_eq!(parse("none"), AutonomyLevel::None);
        assert_eq!(parse("readonly"), AutonomyLevel::ReadOnly);
        assert_eq!(parse("full"), AutonomyLevel::Full);
        assert_eq!(parse("supervised"), AutonomyLevel::ReadOnly);

        let none = toml::to_string(&AutonomyConfig {
            level: AutonomyLevel::None,
            ..Default::default()
        })
        .unwrap();
        assert!(none.contains("level = \"none\""));
    }

    #[test]
    fn default_toml_parses_successfully() {
        let toml_str = Config::default_toml();
        let config: Config = toml::from_str(&toml_str).expect("default_toml should parse");
        assert_eq!(config.gateway.port, 42617);
        assert_eq!(
            config.providers.fallback.as_deref(),
            Some("custom:https://api.deepseek.com")
        );
        assert_eq!(config.agent.max_tool_iterations, 10);
        assert!(config.agent.context_compaction_enabled);
        assert_eq!(config.agent.context_window_tokens, Some(128_000));
        assert_eq!(config.agent.context_compaction_threshold_percent, 80);
        assert!(config.memory.auto_save);
        assert_eq!(config.memory.backend, "sqlite");
    }

    #[test]
    fn default_port_is_42617() {
        assert_eq!(GatewayConfig::default().port, 42617);
    }

    #[test]
    fn user_model_config_defaults_and_overrides() {
        let defaults: Config = toml::from_str("").unwrap();
        assert!(defaults.user_model.enabled);
        assert_eq!(defaults.user_model.max_prompt_items, 20);
        assert!(!defaults.user_model.auto_infer);
        assert_eq!(defaults.user_model.inference_min_confidence, 0.8);
        assert_eq!(defaults.user_model.max_inferred_items_per_turn, 3);

        let configured: Config = toml::from_str(
            "[user_model]\nenabled = false\nmax_prompt_items = 7\nauto_infer = true\ninference_min_confidence = 0.9\nmax_inferred_items_per_turn = 2\n",
        )
        .unwrap();
        assert!(!configured.user_model.enabled);
        assert_eq!(configured.user_model.max_prompt_items, 7);
        assert!(configured.user_model.auto_infer);
        assert_eq!(configured.user_model.inference_min_confidence, 0.9);
        assert_eq!(configured.user_model.max_inferred_items_per_turn, 2);
    }

    #[test]
    fn parse_extra_headers_basic() {
        let map = parse_extra_headers("X-Api-Key=abc, X-Request-Id=123");
        assert_eq!(map.get("X-Api-Key").unwrap(), "abc");
        assert_eq!(map.get("X-Request-Id").unwrap(), "123");
    }

    #[test]
    fn parse_extra_headers_empty() {
        let map = parse_extra_headers("");
        assert!(map.is_empty());
    }

    #[test]
    fn from_toml_string() {
        let toml_str = r#"
[providers]
default = "openai"
default_model = "gpt-4"

[agent]
max_tool_iterations = 20

[gateway]
port = 8080
"#;
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(config.providers.default.as_deref(), Some("openai"));
        assert_eq!(config.providers.default_model.as_deref(), Some("gpt-4"));
        assert_eq!(config.agent.max_tool_iterations, 20);
        assert_eq!(config.gateway.port, 8080);
    }

    fn dsh_env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let entries: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name: &str| entries.get(name).cloned()
    }

    #[test]
    fn explicit_clawseed_overrides_update_active_profile() {
        let mut config = Config::default();
        config.providers.fallback = Some("custom:keep".into());
        config
            .providers
            .models
            .insert("custom:keep".into(), ModelProviderConfig::default());
        config.apply_explicit_provider_overrides(
            None,
            Some("explicit-model"),
            Some("explicit-key"),
            Some("https://explicit.example/v1"),
        );
        let profile = &config.providers.models["custom:keep"];
        assert_eq!(profile.model.as_deref(), Some("explicit-model"));
        assert_eq!(profile.api_key.as_deref(), Some("explicit-key"));
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://explicit.example/v1")
        );

        config.apply_explicit_provider_overrides(Some("openai"), None, None, None);
        assert_eq!(config.providers.fallback.as_deref(), Some("openai"));
    }

    #[test]
    fn deepseek_api_key_env_overrides_deepseek_profile() {
        let mut config = Config::default();
        config.providers.fallback = Some("custom:https://api.deepseek.com".into());
        config.providers.models.insert(
            "custom:https://api.deepseek.com".into(),
            ModelProviderConfig {
                model: Some("deepseek-chat".into()),
                base_url: Some("https://api.deepseek.com".into()),
                ..Default::default()
            },
        );
        let lookup = dsh_env(&[("DEEPSEEK_API_KEY", "env-key")]);
        config.apply_deepseek_env_key(&lookup, None);
        assert_eq!(
            config.providers.models["custom:https://api.deepseek.com"]
                .api_key
                .as_deref(),
            Some("env-key")
        );

        let mut openai = Config::default();
        openai.providers.fallback = Some("openai".into());
        let lookup = dsh_env(&[("DEEPSEEK_API_KEY", "env-key")]);
        openai.apply_deepseek_env_key(&lookup, None);
        assert!(!openai.providers.models.contains_key("openai"));
    }

    #[test]
    fn dsh_go_context_suffix_model_is_normalized() {
        let mut config = Config::default();
        let lookup = dsh_env(&[
            ("OPENAI_BASE_URL", "http://127.0.0.1:47115/v1"),
            ("OPENAI_API_KEY", "gateway-token"),
            ("OPENAI_MODEL", "deepseek-flash[1m]"),
        ]);
        config.apply_dsh_go_env_overrides(&lookup, None, None, None, None);
        let profile = &config.providers.models["openai"];
        assert_eq!(profile.model.as_deref(), Some("deepseek-flash"));
        assert_eq!(profile.context_window_tokens, Some(1024 * 1024));
        assert_eq!(
            profile.context_window_for("deepseek-flash"),
            Some(1024 * 1024)
        );
    }

    #[test]
    fn parse_dsh_model_variant_keeps_plain_models() {
        assert_eq!(
            parse_dsh_model_variant("deepseek-v4-pro"),
            ("deepseek-v4-pro".to_string(), None)
        );
        assert_eq!(
            parse_dsh_model_variant("deepseek-flash[1m]"),
            ("deepseek-flash".to_string(), Some(1024 * 1024))
        );
        assert_eq!(
            parse_dsh_model_variant("model[128k]"),
            ("model".to_string(), Some(128 * 1024))
        );
    }

    #[test]
    fn dsh_go_openai_env_overrides_active_profile() {
        let mut config = Config::default();
        config.providers.fallback = Some("custom:https://api.deepseek.com".into());
        let lookup = dsh_env(&[
            ("OPENAI_BASE_URL", "http://127.0.0.1:47115/v1"),
            ("OPENAI_API_KEY", "gateway-token"),
            ("OPENAI_MODEL", "deepseek-chat"),
        ]);
        config.apply_dsh_go_env_overrides(&lookup, None, None, None, None);
        assert_eq!(config.providers.fallback.as_deref(), Some("openai"));
        let profile = &config.providers.models["openai"];
        assert_eq!(profile.model.as_deref(), Some("deepseek-chat"));
        assert_eq!(profile.api_key.as_deref(), Some("gateway-token"));
        assert_eq!(
            profile.base_url.as_deref(),
            Some("http://127.0.0.1:47115/v1")
        );
    }

    #[test]
    fn dsh_go_anthropic_and_gemini_env_are_supported() {
        let mut config = Config::default();
        let lookup = dsh_env(&[
            ("ANTHROPIC_AUTH_TOKEN", "anthropic-token"),
            ("ANTHROPIC_BASE_URL", "https://gateway.example/anthropic"),
            ("ANTHROPIC_MODEL", "claude-sonnet"),
        ]);
        config.apply_dsh_go_env_overrides(&lookup, None, None, None, None);
        assert_eq!(config.providers.fallback.as_deref(), Some("anthropic"));
        let profile = &config.providers.models["anthropic"];
        assert_eq!(profile.api_key.as_deref(), Some("anthropic-token"));
        assert_eq!(profile.model.as_deref(), Some("claude-sonnet"));

        let mut config = Config::default();
        let lookup = dsh_env(&[
            ("GEMINI_API_KEY", "gemini-token"),
            ("GEMINI_MODEL", "gemini-2.5-pro"),
            ("GOOGLE_GEMINI_BASE_URL", "https://gateway.example"),
        ]);
        config.apply_dsh_go_env_overrides(&lookup, None, None, None, None);
        assert_eq!(config.providers.fallback.as_deref(), Some("gemini"));
        let profile = &config.providers.models["gemini"];
        assert_eq!(profile.api_key.as_deref(), Some("gemini-token"));
        assert_eq!(profile.model.as_deref(), Some("gemini-2.5-pro"));
    }

    #[test]
    fn explicit_clawseed_env_beats_dsh_go_channel() {
        let mut config = Config::default();
        let lookup = dsh_env(&[
            ("OPENAI_BASE_URL", "http://gateway/v1"),
            ("OPENAI_API_KEY", "gateway-token"),
            ("OPENAI_MODEL", "env-model"),
        ]);
        config.apply_dsh_go_env_overrides(
            &lookup,
            None,
            Some("explicit-model"),
            Some("explicit-key"),
            Some("https://explicit.example/v1"),
        );
        let profile = &config.providers.models["openai"];
        assert_eq!(profile.model.as_deref(), Some("explicit-model"));
        assert_eq!(profile.api_key.as_deref(), Some("explicit-key"));
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://explicit.example/v1")
        );

        let mut config = Config::default();
        config.providers.fallback = Some("custom:keep".into());
        config.apply_dsh_go_env_overrides(&lookup, Some("deepseek"), None, None, None);
        assert_eq!(config.providers.fallback.as_deref(), Some("custom:keep"));
    }

    #[test]
    fn dsh_go_base_url_without_key_does_not_trigger_mapping() {
        let mut config = Config::default();
        config.providers.fallback = Some("custom:keep".into());
        let lookup = dsh_env(&[("ANTHROPIC_BASE_URL", "https://example.invalid")]);
        config.apply_dsh_go_env_overrides(&lookup, None, None, None, None);
        assert_eq!(config.providers.fallback.as_deref(), Some("custom:keep"));
    }
}

// ── Stub config types for gateway compatibility ──────────────────

/// Composio integration configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposioConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default = "default_entity_id")]
    pub entity_id: String,
}

fn default_entity_id() -> String {
    "default".into()
}

impl Default for ComposioConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key: None,
            entity_id: default_entity_id(),
        }
    }
}

/// MCP (Model Context Protocol) configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub servers: Vec<McpServerConfig>,
    #[serde(default)]
    pub deferred_loading: bool,
}

impl McpConfig {
    fn collect_validation_problems(&self, problems: &mut Vec<String>) {
        let mut seen = std::collections::HashSet::new();
        for (index, server) in self.servers.iter().enumerate() {
            let label = if server.name.trim().is_empty() {
                format!("mcp.servers[{index}]")
            } else {
                format!("mcp.servers.{}", server.name)
            };
            if !is_valid_mcp_server_name(&server.name) {
                problems.push(format!(
                    "{label}.name must be 1..=64 characters of ASCII letters, digits, '_' or '-'"
                ));
            } else if !seen.insert(server.name.as_str()) {
                problems.push(format!("{label}.name is duplicated"));
            }
            if server.tool_call_timeout_ms == 0 {
                problems.push(format!(
                    "{label}.tool_call_timeout_ms must be greater than 0"
                ));
            }
            if server.reconnect.max_delay_ms < server.reconnect.initial_delay_ms {
                problems.push(format!(
                    "{label}.reconnect.max_delay_ms must be >= initial_delay_ms"
                ));
            }
            if server.env.keys().any(|key| key.trim().is_empty()) {
                problems.push(format!("{label}.env contains an empty variable name"));
            }
            if server.headers.keys().any(|key| key.trim().is_empty()) {
                problems.push(format!("{label}.headers contains an empty header name"));
            }
            match server.transport {
                McpTransport::Stdio => {
                    if server
                        .command
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        problems.push(format!(
                            "{label}.command is required when transport = \"stdio\""
                        ));
                    }
                }
                McpTransport::StreamableHttp => {
                    let url = server.url.as_deref().map(str::trim).unwrap_or("");
                    if url.is_empty()
                        || !(url.starts_with("http://") || url.starts_with("https://"))
                    {
                        problems.push(format!(
                            "{label}.url must be an http:// or https:// URL when transport = \"streamable-http\""
                        ));
                    }
                }
            }
        }
    }
}

fn is_valid_mcp_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Transport used by one MCP server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum McpTransport {
    #[default]
    Stdio,
    StreamableHttp,
}

/// Reconnect policy for one MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpReconnectConfig {
    #[serde(default = "default_mcp_reconnect_enabled")]
    pub enabled: bool,
    #[serde(default = "default_mcp_reconnect_initial_ms")]
    pub initial_delay_ms: u64,
    #[serde(default = "default_mcp_reconnect_max_ms")]
    pub max_delay_ms: u64,
}

fn default_mcp_reconnect_enabled() -> bool {
    true
}

fn default_mcp_reconnect_initial_ms() -> u64 {
    1_000
}

fn default_mcp_reconnect_max_ms() -> u64 {
    30_000
}

impl Default for McpReconnectConfig {
    fn default() -> Self {
        Self {
            enabled: default_mcp_reconnect_enabled(),
            initial_delay_ms: default_mcp_reconnect_initial_ms(),
            max_delay_ms: default_mcp_reconnect_max_ms(),
        }
    }
}

fn default_mcp_tool_timeout_ms() -> u64 {
    60_000
}

/// Configuration for one external MCP server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub transport: McpTransport,
    /// Command to spawn for `stdio` transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    /// Working directory for `stdio` transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Endpoint URL for `streamable-http` transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_mcp_tool_timeout_ms")]
    pub tool_call_timeout_ms: u64,
    /// When true, a connection failure aborts startup; otherwise the server is
    /// recorded as failed and skipped.
    #[serde(default)]
    pub fail_on_startup_error: bool,
    #[serde(default)]
    pub reconnect: McpReconnectConfig,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            transport: McpTransport::Stdio,
            command: None,
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            cwd: None,
            url: None,
            headers: std::collections::BTreeMap::new(),
            tool_call_timeout_ms: default_mcp_tool_timeout_ms(),
            fail_on_startup_error: false,
            reconnect: McpReconnectConfig::default(),
        }
    }
}

/// Hooks configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HooksConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Ordered list of hook declarations. Hooks are run in declaration order.
    #[serde(default)]
    pub chain: Vec<HookDecl>,
}

/// A declarative hook entry in config.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookDecl {
    /// Hook type identifier. Built-in types: "security_policy", "audit_log".
    #[serde(rename = "type")]
    pub hook_type: String,
    /// Hook-specific configuration.
    #[serde(default)]
    pub config: serde_json::Value,
}

/// Tunnel configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TunnelConfig {
    #[serde(default = "default_tunnel_provider")]
    pub provider: String,
    /// Ngrok tunnel configuration.
    #[serde(default)]
    pub ngrok: Option<NgrokTunnelConfig>,
    /// Cloudflare tunnel configuration.
    #[serde(default)]
    pub cloudflare: Option<CloudflareTunnelConfig>,
}

/// Ngrok tunnel configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NgrokTunnelConfig {
    #[serde(default)]
    pub auth_token: String,
}

/// Cloudflare tunnel configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CloudflareTunnelConfig {
    #[serde(default)]
    pub token: String,
}

fn default_tunnel_provider() -> String {
    "none".into()
}

/// Nodes configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodesConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_max_nodes")]
    pub max_nodes: usize,
}

fn default_max_nodes() -> usize {
    16
}

/// Cost tracking configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CostConfig {}

/// Channels configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelsConfig {
    #[serde(default)]
    pub webhook: Option<WebhookChannelConfig>,
    #[serde(default)]
    pub telegram: Option<TelegramChannelConfig>,
    #[serde(default)]
    pub discord: Option<DiscordChannelConfig>,
    #[serde(default)]
    pub slack: Option<SlackChannelConfig>,
    #[serde(default)]
    pub mattermost: Option<MattermostChannelConfig>,
    #[serde(default)]
    pub matrix: Option<MatrixChannelConfig>,
    #[serde(default)]
    pub whatsapp: Option<WhatsAppChannelConfig>,
    #[serde(default)]
    pub linq: Option<LinqChannelConfig>,
    #[serde(default)]
    pub nextcloud_talk: Option<NextcloudTalkChannelConfig>,
    #[serde(default)]
    pub wati: Option<WatiChannelConfig>,
    #[serde(default)]
    pub irc: Option<IrcChannelConfig>,
    #[serde(default)]
    pub lark: Option<LarkChannelConfig>,
    #[serde(default)]
    pub feishu: Option<FeishuChannelConfig>,
    #[serde(default)]
    pub dingtalk: Option<DingtalkChannelConfig>,
    #[serde(default)]
    pub qq: Option<QqChannelConfig>,
    #[serde(default)]
    pub nostr: Option<NostrChannelConfig>,
    #[serde(default)]
    pub clawdtalk: Option<ClawdTalkChannelConfig>,
    #[serde(default)]
    pub email: Option<EmailChannelConfig>,
    #[serde(default)]
    pub voice_duplex: Option<serde_json::Value>,
}

/// Telegram channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramChannelConfig {
    #[serde(default)]
    pub bot_token: String,
}

/// Discord channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscordChannelConfig {
    #[serde(default)]
    pub bot_token: String,
}

/// Slack channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlackChannelConfig {
    #[serde(default)]
    pub bot_token: String,
    #[serde(default)]
    pub app_token: Option<String>,
}

/// Mattermost channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MattermostChannelConfig {
    #[serde(default)]
    pub bot_token: String,
}

/// Matrix channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixChannelConfig {
    #[serde(default)]
    pub access_token: String,
}

/// WhatsApp channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WhatsAppChannelConfig {
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub app_secret: Option<String>,
    #[serde(default)]
    pub verify_token: Option<String>,
}

/// Linq channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinqChannelConfig {
    #[serde(default)]
    pub api_token: String,
    #[serde(default)]
    pub signing_secret: Option<String>,
}

/// Nextcloud Talk channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NextcloudTalkChannelConfig {
    #[serde(default)]
    pub app_token: String,
    #[serde(default)]
    pub webhook_secret: Option<String>,
}

/// Wati channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatiChannelConfig {
    #[serde(default)]
    pub api_token: String,
}

/// IRC channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrcChannelConfig {
    #[serde(default)]
    pub server_password: Option<String>,
    #[serde(default)]
    pub nickserv_password: Option<String>,
    #[serde(default)]
    pub sasl_password: Option<String>,
}

/// Lark channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkChannelConfig {
    #[serde(default)]
    pub app_secret: String,
    #[serde(default)]
    pub encrypt_key: Option<String>,
    #[serde(default)]
    pub verification_token: Option<String>,
}

/// Feishu channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeishuChannelConfig {
    #[serde(default)]
    pub app_secret: String,
    #[serde(default)]
    pub encrypt_key: Option<String>,
    #[serde(default)]
    pub verification_token: Option<String>,
}

/// Dingtalk channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DingtalkChannelConfig {
    #[serde(default)]
    pub client_secret: String,
}

/// QQ channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QqChannelConfig {
    #[serde(default)]
    pub app_secret: String,
}

/// Nostr channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NostrChannelConfig {
    #[serde(default)]
    pub private_key: String,
}

/// ClawdTalk channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClawdTalkChannelConfig {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub webhook_secret: Option<String>,
}

/// Email channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailChannelConfig {
    #[serde(default)]
    pub password: String,
}

impl ChannelsConfig {
    /// Iterate over configured channels with their presence status.
    pub fn channels(&self) -> Vec<(ChannelInfo, bool)> {
        let mut result = Vec::new();
        if self.webhook.is_some() {
            result.push((ChannelInfo { name: "webhook" }, true));
        }
        if self.telegram.is_some() {
            result.push((ChannelInfo { name: "telegram" }, true));
        }
        if self.discord.is_some() {
            result.push((ChannelInfo { name: "discord" }, true));
        }
        if self.slack.is_some() {
            result.push((ChannelInfo { name: "slack" }, true));
        }
        if self.mattermost.is_some() {
            result.push((ChannelInfo { name: "mattermost" }, true));
        }
        if self.matrix.is_some() {
            result.push((ChannelInfo { name: "matrix" }, true));
        }
        if self.whatsapp.is_some() {
            result.push((ChannelInfo { name: "whatsapp" }, true));
        }
        if self.linq.is_some() {
            result.push((ChannelInfo { name: "linq" }, true));
        }
        if self.nextcloud_talk.is_some() {
            result.push((
                ChannelInfo {
                    name: "nextcloud_talk",
                },
                true,
            ));
        }
        if self.wati.is_some() {
            result.push((ChannelInfo { name: "wati" }, true));
        }
        if self.irc.is_some() {
            result.push((ChannelInfo { name: "irc" }, true));
        }
        if self.lark.is_some() {
            result.push((ChannelInfo { name: "lark" }, true));
        }
        if self.feishu.is_some() {
            result.push((ChannelInfo { name: "feishu" }, true));
        }
        if self.dingtalk.is_some() {
            result.push((ChannelInfo { name: "dingtalk" }, true));
        }
        if self.qq.is_some() {
            result.push((ChannelInfo { name: "qq" }, true));
        }
        if self.clawdtalk.is_some() {
            result.push((ChannelInfo { name: "clawdtalk" }, true));
        }
        if self.email.is_some() {
            result.push((ChannelInfo { name: "email" }, true));
        }
        result
    }
}

/// Channel info (minimal).
#[derive(Debug, Clone)]
pub struct ChannelInfo {
    name: &'static str,
}

impl ChannelInfo {
    pub fn name(&self) -> &str {
        self.name
    }
}

/// Webhook channel configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookChannelConfig {
    #[serde(default)]
    pub secret: Option<String>,
}

/// Browser configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BrowserConfig {
    #[serde(default)]
    pub computer_use: ComputerUseConfig,
}

/// Computer use configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ComputerUseConfig {
    #[serde(default)]
    pub api_key: Option<String>,
}

/// HTTP request configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HttpRequestConfig {
    /// Whether the HTTP request tool is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Allowed domains (empty = allow all when enabled).
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}

/// Web fetch configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebFetchConfig {
    /// Whether the web fetch tool is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Allowed domains (empty = allow all when enabled).
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}

/// Transcription configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TranscriptionConfig {
    #[serde(default)]
    pub api_key: Option<String>,
}

/// Text-to-speech provider selection.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TtsConfig {
    pub mimo_provider: Option<String>,
}

/// Web search configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebSearchConfig {
    /// Whether the web search tool is enabled.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub brave_api_key: Option<String>,
    #[serde(default)]
    pub searxng_instance_url: Option<String>,
    #[serde(default)]
    pub tavily_api_key: Option<String>,
    /// Named provider used for DeepSeek Search.
    pub deepseek_provider: Option<String>,
    /// Legacy DeepSeek Search API key override. When omitted, the active
    /// DeepSeek provider credential or `DEEPSEEK_API_KEY` is reused.
    #[serde(default)]
    pub deepseek_api_key: Option<String>,
}

/// Agent entry configuration (for named agents in the config).
///
/// Sentinel stored in a persona's `allowed_tools` to record an explicit
/// "no tools" selection. It never matches a tool name, so the runtime filter
/// disables every tool, while a legacy empty list keeps meaning "inherit the
/// global allow list".
pub const PERSONA_NO_TOOLS: &str = "__persona_no_tools__";

/// Historically this only carried a named `api_key`. It now also serves as a
/// **persona** definition: a named bundle of soul (identity / system prompt),
/// memory namespace, and tool-filter overrides that can be selected per
/// connection. Fields default to empty/None, so legacy configs that only set
/// `api_key` keep working unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentEntryConfig {
    /// Provider profile selected by this persona. Optional only for legacy configs.
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,

    /// Soul override: an `IdentityConfig` (openclaw directory or AIEOS
    /// inline/path). When set, this persona uses its own identity instead of
    /// the global `[identity]` block.
    #[serde(default)]
    pub identity: Option<IdentityConfig>,

    /// Memory isolation namespace. When set, the persona's memory operations
    /// are scoped to this namespace within the shared memory backend (see
    /// `NamespacedMemory`). `None` = share the global memory space.
    #[serde(default)]
    pub memory_namespace: Option<String>,

    /// Glob patterns for tool names this persona is allowed to use. A non-empty
    /// list replaces the global `[agent].allowed_tools`. An empty list is a
    /// legacy entry (written before persona-only admission) and inherits the
    /// global list; an explicit "no tools" selection stores [PERSONA_NO_TOOLS].
    #[serde(default)]
    pub allowed_tools: Vec<String>,

    /// Glob patterns for tool names this persona is denied (takes precedence
    /// over allowed). Overrides the global `[agent].denied_tools` when non-empty.
    #[serde(default)]
    pub denied_tools: Vec<String>,

    /// Skill names disabled for this persona. Merged into `[skills].excluded`
    /// when the persona is resolved.
    #[serde(default)]
    pub denied_skills: Vec<String>,

    /// Optional model override for this persona. When set, it replaces the
    /// current fallback provider's model while keeping provider credentials
    /// and transport settings from the global provider profile.
    #[serde(default)]
    pub model: Option<String>,

    /// Vision mode for this persona. Optional only for legacy configs.
    #[serde(default)]
    pub vision: Option<VisionMode>,

    /// Thinking/reasoning toggle for this persona. `None` is accepted for
    /// legacy configs; `Some(true/false)` writes
    /// `provider_extra.thinking.type = enabled/disabled` for this persona's
    /// resolved config.
    #[serde(default)]
    pub thinking_enabled: Option<bool>,
    /// Detailed reasoning effort for providers that support effort levels.
    #[serde(default)]
    pub reasoning_effort: Option<String>,

    /// Per-persona cap on tool-loop iterations. `None` inherits the global
    /// `[agent].max_tool_iterations` (default 25); `Some(n)` overrides it for
    /// this persona only. Must be greater than 0 when set.
    #[serde(default)]
    pub max_tool_iterations: Option<usize>,

    /// Optional short avatar label for UI clients, typically an emoji or one
    /// to two display characters. Runtime resolution ignores this field.
    #[serde(default)]
    pub avatar: Option<String>,

    /// Optional UI accent color in `#RRGGBB` format. Runtime resolution ignores
    /// this field.
    #[serde(default)]
    pub color: Option<String>,

    /// Direct system-prompt override — the simplest soul form, bypassing both
    /// AIEOS and workspace personality files. When set, takes precedence over
    /// the global `[identity]` for this persona.
    #[serde(default)]
    pub system_prompt: Option<String>,

    /// Per-persona permission mode. Missing values use `ReadOnly` ("只读"),
    /// the safe default for every persona regardless of the global
    /// `[autonomy]` level.
    #[serde(default)]
    pub permission_mode: Option<AutonomyLevel>,
}

impl AgentEntryConfig {
    /// True if any persona-specific override is set (i.e. this entry is more
    /// than just a named API key). Used to decide whether resolving a persona
    /// should produce overrides at all.
    pub fn has_persona_overrides(&self) -> bool {
        self.provider.is_some()
            || self.identity.is_some()
            || self.memory_namespace.is_some()
            || !self.allowed_tools.is_empty()
            || !self.denied_tools.is_empty()
            || !self.denied_skills.is_empty()
            || self.model.is_some()
            || self.thinking_enabled.is_some()
            || self.reasoning_effort.is_some()
            || self.max_tool_iterations.is_some()
            || self.vision.is_some()
            || self.avatar.is_some()
            || self.color.is_some()
            || self.system_prompt.is_some()
            || self.permission_mode.is_some()
    }
}

/// Built-in tool exposure configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolsConfig {
    /// Expose optional long-tail built-in tools (`csv_process`,
    /// `eval_javascript`, `backup`, `knowledge`).
    /// Disabled by default so the provider-visible tool prefix stays small;
    /// enable per deployment, then narrow per persona with `allowed_tools`.
    #[serde(default)]
    pub extras: bool,
}

/// Skill system configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillsConfig {
    /// Enable the skill system.
    #[serde(default = "default_true")]
    pub enabled: bool,

    /// Additional skill root directories (appended after defaults).
    #[serde(default)]
    pub extra_roots: Vec<String>,

    /// Maximum number of active skills simultaneously.
    #[serde(default = "default_max_active_skills")]
    pub max_active: usize,

    /// Skill names to exclude from the index.
    #[serde(default)]
    pub excluded: Vec<String>,
}

fn default_max_active_skills() -> usize {
    5
}

impl Default for SkillsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            extra_roots: Vec::new(),
            max_active: default_max_active_skills(),
            excluded: Vec::new(),
        }
    }
}

/// Local CETP plugin configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginsConfig {
    /// Retained for configuration compatibility. Installed plugins always
    /// load; per-persona tool admission decides which persona can use them.
    #[serde(default)]
    pub enabled: bool,

    /// Additional plugin roots.
    #[serde(default)]
    pub extra_roots: Vec<String>,

    /// Maximum number of plugin manifests loaded into one Agent.
    #[serde(default = "default_max_plugins")]
    pub max_loaded: usize,

    /// Optional plugin ID allowlist. Empty means all discovered plugins.
    #[serde(default)]
    pub allowed: Vec<String>,

    /// Plugin IDs excluded even when they are allowed.
    #[serde(default)]
    pub denied: Vec<String>,
}

fn default_max_plugins() -> usize {
    16
}

impl Default for PluginsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            extra_roots: Vec::new(),
            max_loaded: default_max_plugins(),
            allowed: Vec::new(),
            denied: Vec::new(),
        }
    }
}

/// Identity / persona configuration.
///
/// Supports two formats:
/// - `"openclaw"` (default): loads markdown files (SOUL.md, IDENTITY.md, etc.)
///   from the workspace directory.
/// - `"aieos"`: loads an AIEOS v1.1 JSON identity from a file or inline string.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentityConfig {
    /// Identity format: `"openclaw"` (default) or `"aieos"`.
    #[serde(default = "default_identity_format")]
    pub format: String,
    /// Path to AIEOS JSON file (relative to workspace directory).
    #[serde(default)]
    pub aieos_path: Option<String>,
    /// Inline AIEOS JSON (alternative to file path).
    #[serde(default)]
    pub aieos_inline: Option<String>,
    /// Directory (relative to workspace_dir) from which to load openclaw
    /// personality files (SOUL.md, IDENTITY.md, ...). `None` = load from the
    /// workspace root. Only consulted when `format == "openclaw"`.
    #[serde(default)]
    pub personality_dir: Option<String>,
}

fn default_identity_format() -> String {
    "openclaw".into()
}

impl Default for IdentityConfig {
    fn default() -> Self {
        Self {
            format: default_identity_format(),
            aieos_path: None,
            aieos_inline: None,
            personality_dir: None,
        }
    }
}

#[cfg(test)]
mod validate_and_proxy_tests {
    use super::*;

    #[test]
    fn default_config_validates() {
        assert!(Config::default().validate().is_ok());
    }

    #[test]
    fn validate_rejects_zero_port_and_timeout() {
        let mut config = Config::default();
        config.gateway.port = 0;
        config.gateway.timeout_secs = 0;
        let err = config.validate().unwrap_err().to_string();
        assert!(err.contains("gateway.port"), "{err}");
        assert!(err.contains("gateway.timeout_secs"), "{err}");
    }

    #[test]
    fn validate_rejects_out_of_range_temperature() {
        let mut config = Config::default();
        config.agent.temperature = Some(3.0);
        let err = config.validate().unwrap_err().to_string();
        assert!(err.contains("agent.temperature"), "{err}");
    }

    #[test]
    fn validate_rejects_unimplemented_memory_backend() {
        for backend in ["postgres", "qdrant", "lucid", "markdown"] {
            let mut config = Config::default();
            config.memory.backend = backend.into();
            let err = config.validate().unwrap_err().to_string();
            assert!(err.contains("not implemented"), "{backend}: {err}");
        }
    }

    #[test]
    fn validate_rejects_zero_iterations_and_bad_weights() {
        let mut config = Config::default();
        config.agent.max_tool_iterations = 0;
        config.memory.vector_weight = Some(1.5);
        let err = config.validate().unwrap_err().to_string();
        assert!(err.contains("max_tool_iterations"), "{err}");
        assert!(err.contains("vector_weight"), "{err}");
    }

    #[test]
    fn validate_rejects_zero_persona_iterations_and_entry_defaults_to_inherit() {
        let entry: AgentEntryConfig = toml::from_str("").expect("empty entry");
        assert_eq!(entry.max_tool_iterations, None);
        let mut config = Config::default();
        config.agents.insert(
            "worker".into(),
            AgentEntryConfig {
                max_tool_iterations: Some(0),
                ..Default::default()
            },
        );
        let err = config.validate().unwrap_err().to_string();
        assert!(err.contains("agents.worker.max_tool_iterations"), "{err}");
    }

    #[test]
    fn proxy_values_build_valid_client() {
        let client = apply_proxy_values_to_builder(
            reqwest::Client::builder(),
            "test",
            Some("http://127.0.0.1:8888"),
            Some("http://127.0.0.1:8888"),
            None,
        )
        .build();
        assert!(client.is_ok());
    }

    #[test]
    fn mcp_servers_parse_and_validate() {
        let toml_str = r#"
[mcp]
enabled = true

[[mcp.servers]]
name = "docs"
transport = "stdio"
command = "npx"
args = ["-y", "server-docs"]
env = { API_TOKEN = "secret" }
tool_call_timeout_ms = 30000

[[mcp.servers]]
name = "remote"
transport = "streamable-http"
url = "https://example.com/mcp"
headers = { Authorization = "Bearer token" }
fail_on_startup_error = true
"#;
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(config.mcp.servers.len(), 2);
        assert_eq!(config.mcp.servers[0].transport, McpTransport::Stdio);
        assert_eq!(config.mcp.servers[0].args, vec!["-y", "server-docs"]);
        assert_eq!(config.mcp.servers[0].tool_call_timeout_ms, 30000);
        assert_eq!(
            config.mcp.servers[1].transport,
            McpTransport::StreamableHttp
        );
        assert!(config.mcp.servers[1].fail_on_startup_error);
        assert_eq!(config.mcp.servers[1].tool_call_timeout_ms, 60_000);
        config.validate().unwrap();

        let mut bad = Config::default();
        bad.mcp.servers.push(McpServerConfig {
            name: "missing command".into(),
            ..Default::default()
        });
        let err = bad.validate().unwrap_err().to_string();
        assert!(err.contains("name must be"), "{err}");
        assert!(err.contains("command is required"), "{err}");

        let mut duplicate = Config::default();
        duplicate.mcp.servers = vec![
            McpServerConfig {
                name: "same".into(),
                command: Some("one".into()),
                ..Default::default()
            },
            McpServerConfig {
                name: "same".into(),
                command: Some("two".into()),
                ..Default::default()
            },
        ];
        let err = duplicate.validate().unwrap_err().to_string();
        assert!(err.contains("duplicated"), "{err}");

        let mut bad_url = Config::default();
        bad_url.mcp.servers.push(McpServerConfig {
            name: "web".into(),
            transport: McpTransport::StreamableHttp,
            url: Some("ftp://example.com".into()),
            tool_call_timeout_ms: 0,
            ..Default::default()
        });
        let err = bad_url.validate().unwrap_err().to_string();
        assert!(err.contains("http:// or https://"), "{err}");
        assert!(err.contains("tool_call_timeout_ms"), "{err}");
    }

    #[test]
    fn invalid_proxy_url_is_skipped_not_fatal() {
        let client = apply_proxy_values_to_builder(
            reqwest::Client::builder(),
            "test",
            Some("not a valid proxy url"),
            None,
            None,
        )
        .build();
        assert!(client.is_ok());
    }
}
