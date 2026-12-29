# clawseed-config — Configuration Loading and Management

## Overview

`clawseed-config` handles TOML configuration file discovery, loading, and environment variable overrides.

## Config Discovery

Configuration file search order (highest to lowest priority):

1. `$CLAWSEED_CONFIG_DIR/clawseed.toml` (environment variable directory)
2. `~/.clawseed/clawseed.toml` (default config directory)
3. `./clawseed.toml` (current working directory)

The `~/.clawseed/` directory is auto-created on first run.

The Android client points `HOME`, `XDG_CONFIG_HOME` and `XDG_DATA_HOME` at the app `filesDir`, so the order above resolves to `<filesDir>/.clawseed/clawseed.toml` on device, with `<filesDir>/.clawseed/workspace` as the default anchor. The full on-disk layout beyond the config file and anchor is in the "Runtime filesystem layout" section of [Workspaces and path policy](workspaces.md).

## Default Paths

| Path | Function | Default |
|------|----------|---------|
| Config directory | `default_config_dir()` | `~/.clawseed/` |
| Workspace directory | `default_workspace_dir()` | `~/.clawseed/workspace/` |

## Configuration Schema

### Top-Level Config

```rust
pub struct Config {
    pub providers: ProvidersConfig,
    pub agent: AgentConfig,
    pub gateway: GatewayConfig,
    pub storage: StorageConfig,
    pub reliability: ReliabilityConfig,
    pub secrets: SecretsConfig,
    pub runtime: RuntimeConfig,
    pub memory: MemoryConfig,
    pub user_model: UserModelConfig,
    pub autonomy: AutonomyConfig,
    pub cron: CronConfig,
    pub scheduler: SchedulerConfig,
    pub backup: BackupConfig,
    pub composio: ComposioConfig,
    pub mcp: McpConfig,
    pub hooks: HooksConfig,
    pub tunnel: TunnelConfig,
    pub nodes: NodesConfig,
    pub cost: CostConfig,
    pub channels: ChannelsConfig,
    pub browser: BrowserConfig,
    pub http_request: HttpRequestConfig,
    pub web_fetch: WebFetchConfig,
    pub transcription: TranscriptionConfig,
    pub web_search: WebSearchConfig,
    pub agents: HashMap<String, AgentEntryConfig>,
    pub identity: IdentityConfig,
    pub tools: ToolsConfig,
    pub filesystem: FilesystemConfig,
    pub locale: Option<String>,
    // ...
}
```

`tools.extras` (default `false`) enables optional long-tail built-in tools: `csv_process`, `eval_javascript`, `backup`, and `knowledge`. Keep it off to minimize the provider-visible tool prefix.

### ProvidersConfig — Provider Configuration

```rust
pub struct ProvidersConfig {
    pub default: Option<String>,
    pub default_model: Option<String>,
    pub default_api_key: Option<String>,
    pub default_base_url: Option<String>,
    pub default_timeout_secs: Option<u64>,
    pub extra_headers: HashMap<String, String>,
    pub models: HashMap<String, ModelProviderConfig>,
    pub model_routes: Vec<ModelRouteConfig>,
    pub embedding_routes: Vec<EmbeddingRouteConfig>,
    pub fallback: Option<String>,
    pub reasoning_effort: Option<String>, // none/minimal/low/medium/high/xhigh
    pub reasoning_enabled: Option<bool>,
}

pub struct ModelProviderConfig {
    pub vision: VisionMode,        // auto (default) / enabled / disabled
    pub api_key: Option<String>,
    pub name: Option<String>,
    pub base_url: Option<String>,
    pub api_path: Option<String>,
    pub model: Option<String>,
    pub models: Vec<String>,       // Cached models discovered from the provider's /models endpoint
    pub temperature: Option<f64>,
    pub timeout_secs: Option<u64>,
    pub extra_headers: HashMap<String, String>,
    pub wire_api: Option<String>,
    pub max_tokens: Option<u32>,
    pub reasoning_effort: Option<String>, // none/minimal/low/medium/high/xhigh
    pub provider_extra: Option<serde_json::Value>,
    pub merge_system_into_user: bool,
}
```

### AgentConfig — Agent Configuration

```rust
pub struct AgentConfig {
    pub max_tool_iterations: usize,           // Max tool loop iterations (default 25); overridable per persona via agents.<name>.max_tool_iterations
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub context_compaction_enabled: bool,     // Token-aware history compaction (default true)
    pub context_window_tokens: Option<usize>, // Fallback context window (default 128000); provider/model overrides win
    pub context_compaction_trigger_tokens: Option<usize>, // Explicit trigger (takes precedence)
    pub context_compaction_threshold_percent: u8, // Window trigger percentage (default 80)
    pub context_compaction_target_tokens: usize, // Summary target (default 2048)
    pub context_compaction_keep_recent_turns: Option<usize>, // Raw tail conversation turns (default 1)
    pub tool_result_prune_enabled: bool,      // Prune oversized tool results in model history (default true)
    pub tool_result_prune_threshold_chars: usize, // Code-point threshold (default 8192)
    pub tool_result_prune_head_chars: usize,  // Retained prefix code points (default 4096)
    pub tool_result_prune_tail_chars: usize,  // Retained suffix code points (default 1024)
    pub web_search_enabled: bool,
    pub web_search_provider: Option<String>,
    pub system_prompt: Option<String>,
    pub memory_namespace: Option<String>,
    pub daily_budget_usd: Option<f64>,
    pub turn_budget_usd: Option<f64>,
    pub allowed_tools: Vec<String>,           // Glob pattern tool allowlist (empty = allow all)
    pub denied_tools: Vec<String>,            // Glob pattern tool denylist (takes precedence)
    pub mcp_tool_filters: HashMap<String, Vec<String>>,  // Per-MCP-server tool filtering
}
```

Context-window resolution prefers `model_context_windows.<model>` on the active provider channel, then that channel's `context_window_tokens`, then `[agent].context_window_tokens`. Example:

```toml
[providers.models.deepseek]
context_window_tokens = 128000
model_context_windows = { "deepseek-v4-pro" = 1000000 }
```

`max_tool_iterations` can be overridden per persona (`max_tool_iterations` under `[agents.<name>]`): unset or `null` inherits the global value, and `0` is rejected by config validation. The override applies to newly established connections; existing connections keep the old limit until they reconnect (same semantics as persona model/provider overrides).

Each persona also stores `permission_mode` (`readonly` by default, `none`, or `full`) for new sessions bound to it; legacy `supervised` values deserialize as `readonly`. Permission modes are ordered from least to most permissive: `none` requires approval for every tool call, `readonly` runs read-only tools and read-only shell commands directly and requests approval for mutating or unknown calls, and `full` runs every call without approval. Persona tool admission follows a different rule from the global list: a non-empty `[agents.<name>].allowed_tools` replaces the global allowlist, while an **empty** list is a legacy entry (written before persona-only admission) and inherits the global list. An explicit "no tools" selection is stored internally as the `__persona_no_tools__` sentinel; the persona API hides it and reports `tools_configured` instead, so clients can distinguish "never configured" from "configured none". The Android client saves a selection covering every live tool as `["*"]`, so tools added by later releases stay enabled; partial selections remain explicit lists. Gateway chat sessions use the bound persona's `permission_mode` (default `readonly`) as the autonomy level. `always_ask` forces approval even for read-only calls, explicit `auto_approve` entries can skip `readonly` prompts except in `none`, and "allow for this conversation" skips later prompts for the session. The global `[autonomy].level` remains for non-persona runtimes.

### McpConfig — MCP Server Configuration

```rust
pub struct McpConfig {
    pub enabled: bool,
    pub servers: Vec<McpServerConfig>,
    pub deferred_loading: bool, // hide MCP tools behind tool_search until activated
}

pub struct McpServerConfig {
    pub name: String,                    // [A-Za-z0-9_-], unique, used in tool prefix
    pub enabled: bool,                   // default true
    pub transport: McpTransport,         // "stdio" (default) | "streamable-http"
    pub command: Option<String>,         // stdio: executable
    pub args: Vec<String>,               // stdio arguments
    pub env: BTreeMap<String, String>,   // stdio environment (masked by /api/config)
    pub cwd: Option<String>,             // stdio working directory
    pub url: Option<String>,             // streamable-http endpoint
    pub headers: BTreeMap<String, String>, // streamable-http headers (masked by /api/config)
    pub tool_call_timeout_ms: u64,       // default 60000
    pub fail_on_startup_error: bool,     // default false: failed optional server is skipped
    pub reconnect: McpReconnectConfig,   // lazy reconnect with exponential backoff
}
```

```toml
[mcp]
enabled = true

[[mcp.servers]]
name = "github"
transport = "stdio"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]
env = { GITHUB_TOKEN = "..." }

[[mcp.servers]]
name = "docs"
transport = "streamable-http"
url = "https://example.com/mcp"
headers = { Authorization = "Bearer ..." }
```

Tools are exposed as `mcp__<server>__<tool>`. `[agent.mcp_tool_filters]` restricts per-server tools and matches both the full name and the server-local tool name; a leading `!` pattern excludes matching tools (for example `["!delete_repo"]`).

### GatewayConfig — Gateway Configuration

```rust
pub struct GatewayConfig {
    pub host: String,
    pub port: u16,
    pub timeout_secs: u64,
    pub path_prefix: Option<String>,
    pub session_persistence: bool,
    pub session_ttl_hours: u32,
    pub session_auto_archive_hours: u32,  // Hours of inactivity before auto-archive; 0 = disabled
    pub tls: Option<GatewayTlsConfig>,
    pub enable_cors: bool,
    pub require_pairing: bool,
    pub paired_tokens: Vec<String>,
    pub allow_public_bind: bool,
    pub pair_rate_limit_per_minute: u32,
    pub webhook_rate_limit_per_minute: u32,
    pub rate_limit_max_keys: usize,
    pub idempotency_ttl_secs: u64,
    pub idempotency_max_keys: usize,
    pub trust_forwarded_headers: bool,
    pub web_dist_dir: Option<String>,
    pub pairing_dashboard: PairingDashboardConfig,
    pub workspace_roots: Vec<PathBuf>,   // Roots clients may register/select; empty = anchor only
}
```

`workspace_roots` constrains `POST /api/workspaces`, the session `?cwd=` parameter and `GET /api/directories`. The effective roots always include the anchor `workspace_dir` (deduplicated, non-existent configured roots skipped), so an empty allowlist means "anchor only". Internal state directories (`gateway/`, `memory/`, `user_model/`, `cron/`) cannot be registered even when inside a root. See [Workspaces and path policy](workspaces.md).

### FilesystemConfig — External Roots for File Tools

```rust
pub struct FilesystemConfig {
    pub extra_roots: Vec<PathBuf>,   // Additional readable roots, read-only by default
    pub writable_roots: Vec<PathBuf>,// Subset of extra_roots where file tools may write
    #[serde(flatten)]
    pub platform: toml::Table,       // Platform adapter settings (Android: phone_access)
}
```

The whole `[filesystem]` section is optional and defaults to empty. These settings widen **file tool** access only; they are not a sandbox for shell commands. Platform-specific keys such as Android's `phone_access` are preserved in `FilesystemConfig.platform` and consumed only by the active `FilesystemAccessAdapter` (see [Platform adapters](platform.md)). `filesystem_policy()` is the single computation entry shared by the agent and the gateway, returning `(extra_roots, writable_roots, mounts)` merged from configured roots and adapter additions; Android shared storage mounts as `/sdcard` and the app-private external directory as `/external`. See [Workspaces and path policy](workspaces.md).

### MemoryConfig — Memory Configuration

```rust
pub struct MemoryConfig {
    pub backend: String,           // "sqlite" / "none"
    pub provider: Option<String>,  // Post-turn learning provider; None follows the chat provider
    pub model: Option<String>,     // Post-turn learning model; None uses the active chat model
    pub auto_save: bool,
    pub auto_save_min_importance: f64, // Min importance for summarized facts to become Core (default 0.7)
    pub auto_save_max_items: usize, // Max facts per idle summarizer run (default 8)
    pub auto_save_fact_max_chars: usize, // Max chars per consolidated fact (default 260)
    pub entity_boost_weight: f32, // Entity-match ranking boost, 0 disables (default 0.15)
    pub temporal_boost_weight: f32, // Query-time/date ranking boost, 0 disables (default 0.15)
    pub recency_boost_weight: f32, // Recency ranking boost, 0 disables (default 0.05)
    pub auto_organize: bool,       // Incremental memory maintenance inside the gateway (default false)
    pub organize_interval_days: u8, // Days between maintenance runs, 1–7 (default 7)
    pub min_relevance_score: f64,
    pub response_cache_enabled: bool,
    pub response_cache_ttl_minutes: u64,
    pub response_cache_max_entries: usize,
    pub response_cache_hot_entries: usize,
    pub namespace: Option<String>,
    pub qdrant: QdrantConfig,
    pub hygiene_enabled: bool,
    pub conversation_retention_days: u32,
    pub snapshot_enabled: bool,
    pub auto_hydrate: bool,
    pub conflict_threshold: f64,
    pub conflict_mode: Option<ConflictMode>,
    pub auto_recall: bool,
    pub auto_recall_limit: usize,
    pub embedding_provider: Option<String>,
    pub embedding_model: Option<String>,
    pub embedding_dims: Option<usize>, // None = 128 for local GTE (128-768), remote model default
    pub search_mode: Option<SearchMode>,
    pub vector_weight: Option<f32>,
    pub keyword_weight: Option<f32>,
    pub merge_strategy: Option<MergeStrategy>,
    pub embedding_cache_max: Option<usize>,
    pub backfill_on_startup: bool, // Lazy backfill on first semantic recall; stale/version-mismatched vectors also arm backfill
    pub defer_embedding: Option<bool>,
    pub stable_memory_in_system_prompt: Option<bool>,
    pub min_retention_floor: Option<usize>,
    pub daily_retention_floor: Option<usize>,
    pub conversation_retention_floor: Option<usize>,
}
```

### AutonomyConfig — Autonomy Level Configuration

```rust
pub struct AutonomyConfig {
    pub level: AutonomyLevel,      // None / ReadOnly / Full
    pub auto_approve: Vec<String>,
    pub always_ask: Vec<String>,
    pub allowed_commands: Vec<String>,
    pub non_cli_excluded_tools: Vec<String>,
    pub max_actions_per_hour: u32,
}
```

### ReliabilityConfig — Reliability Configuration

```rust
pub struct ReliabilityConfig {
    pub max_retries: u32,
    pub retry_delay_secs: u64,
    pub scheduler_poll_secs: u64,
    pub enable_fallback: bool,
    pub scheduler_retries: u32,
    pub provider_backoff_ms: u64,
    pub api_keys: Vec<String>,
}
```

## Environment Variable Overrides

Environment variables take precedence over the config file:

| Variable | Config Field |
|----------|-------------|
| `CLAWSEED_PROVIDER` | Default provider |
| `CLAWSEED_MODEL` | Default model |
| `CLAWSEED_API_KEY` | API key |
| `CLAWSEED_PROVIDER_URL` | Provider URL |
| `CLAWSEED_PROVIDER_TIMEOUT_SECS` | Provider timeout |
| `CLAWSEED_GATEWAY_HOST` | Gateway listen address |
| `CLAWSEED_GATEWAY_PORT` | Gateway listen port |
| `CLAWSEED_WORKSPACE` | Workspace directory |
| `CLAWSEED_EXTRA_HEADERS` | Extra HTTP headers (comma-separated key=value) |
| `CLAWSEED_TEMPERATURE` | Sampling temperature |
| `CLAWSEED_STORAGE_DB_URL` | Storage DB URL |
| `CLAWSEED_WEB_SEARCH_ENABLED` | Enable web search |
| `CLAWSEED_WEB_SEARCH_PROVIDER` | Web search provider |
| `CLAWSEED_WEB_SEARCH_TAVILY_API_KEY` | Tavily API key |
| `CLAWSEED_WEB_SEARCH_DEEPSEEK_API_KEY` | Optional DeepSeek Search key override; the active DeepSeek LLM key is reused by default |
| `CLAWSEED_EMBEDDING_PROVIDER` | Memory embedding provider |
| `CLAWSEED_EMBEDDING_MODEL` | Memory embedding model |
| `CLAWSEED_EMBEDDING_API_KEY` | First embedding route API key |
| `CLAWSEED_EMBEDDING_DIMENSIONS` | Memory embedding dimensions |
| `CLAWSEED_GATEWAY_WORKSPACE_ROOTS` | Workspace root allowlist (`:`-separated path list) |
| `CLAWSEED_FS_EXTRA_ROOTS` | Extra readable roots for file tools (`:`-separated) |
| `CLAWSEED_FS_WRITABLE_ROOTS` | Writable roots for file tools (`:`-separated) |
| `CLAWSEED_FS_PHONE_ACCESS` | `1`/`true` enables Android shared-storage access |
| `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` | Android app-private external dir, mounted as `/external` (set by the embedded gateway) |

## Configuration Example

```toml
workspace_dir = "/home/user/workspace"

[providers]
fallback = "anthropic"

[providers.models.anthropic]
model = "claude-sonnet-4-20250514"
api_key = "${ANTHROPIC_API_KEY}"

[providers.models.groq]
model = "llama-3.1-8b"
api_key = "${GROQ_API_KEY}"

[agent]
max_tokens = 4096
max_tool_iterations = 25
allowed_tools = ["file_*", "memory_*", "shell"]
denied_tools = ["dangerous_tool"]

[agent.mcp_tool_filters]
my_mcp_server = ["search_*", "read_*"]

[gateway]
host = "0.0.0.0"
port = 3000

[memory]
backend = "sqlite"
auto_save = true

[user_model]
enabled = true
max_prompt_items = 20
auto_infer = false
inference_min_confidence = 0.8
max_inferred_items_per_turn = 3
max_active_items_per_category = 20
min_observations_for_implicit_fact = 2
change_plan_ttl_minutes = 10
undo_retention_hours = 24

[autonomy]
level = "readonly"
allowed_commands = ["ls", "cat", "grep", "find", "git"]
max_actions_per_hour = 100

[reliability]
max_retries = 2
provider_backoff_ms = 500

[identity]
format = "openclaw"
# format = "aieos"
# aieos_path = "identity.json"

[secrets]
encrypt = true

[hooks]
enabled = true

[[hooks.chain]]
type = "security_policy"

[[hooks.chain]]
type = "audit_log"
config = { level = "info" }
```

`user_model.enabled` controls structured local-user profiles. Profile data is stored in
`<workspace>/user_model/profiles.db`; `max_prompt_items` limits the active, unexpired
items injected into the current turn's dynamic context (not the system prompt). `auto_infer` is an opt-in switch that runs
low-temperature profile extraction after successful turns without delaying the response.
Only non-sensitive items meeting `inference_min_confidence` are accepted, with at most
`max_inferred_items_per_turn` writes per turn. Explicit, imported, and rejected items are
never overwritten by inference. `max_active_items_per_category` bounds label growth;
`min_observations_for_implicit_fact` requires independent sessions before an implicit fact
becomes active. Change plans expire after `change_plan_ttl_minutes`, and undo audit records
are retained for `undo_retention_hours`.

### IdentityConfig — Identity Configuration

```rust
pub struct IdentityConfig {
    pub format: String,               // "openclaw" (default) or "aieos"
    pub aieos_path: Option<String>,   // Path to AIEOS JSON file (relative to workspace)
    pub aieos_inline: Option<String>, // Inline AIEOS JSON string
    pub personality_dir: Option<String>, // Directory for openclaw personality files (relative to workspace); None loads from the workspace root, only used when format = "openclaw"
}
```

OpenClaw mode (default) uses markdown files in the workspace directory (`SOUL.md`, `IDENTITY.md`, etc.). AIEOS mode uses structured JSON identity. See [Personality & Identity Tutorial](../tutorials/personality-and-identity.md) for details.

## Secret Management

- `secrets.rs` — Secret encryption/decryption
- API keys in config files support `${ENV_VAR}` syntax for referencing environment variables, avoiding plaintext storage
