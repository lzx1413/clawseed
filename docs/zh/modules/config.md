# clawseed-config — 配置加载与管理

## 概述

`clawseed-config` 负责 TOML 配置文件的发现、加载和环境变量覆盖。

## 配置发现

配置文件搜索顺序（优先级从高到低）：

1. `$CLAWSEED_CONFIG_DIR/clawseed.toml`（环境变量指定目录）
2. `~/.clawseed/clawseed.toml`（默认配置目录）
3. `./clawseed.toml`（当前工作目录）

首次运行时自动创建 `~/.clawseed/` 目录。

Android 客户端把 `HOME`、`XDG_CONFIG_HOME`、`XDG_DATA_HOME` 都指向应用 `filesDir`，因此上述顺序在设备上落到 `<filesDir>/.clawseed/clawseed.toml`，锚点默认为 `<filesDir>/.clawseed/workspace`。配置文件与锚点之外的完整落盘布局见[多 Workspace 与路径策略](workspaces.md)的「运行时文件系统布局」。

## 默认路径

| 路径 | 函数 | 默认值 |
|------|------|--------|
| 配置目录 | `default_config_dir()` | `~/.clawseed/` |
| 工作目录 | `default_workspace_dir()` | `~/.clawseed/workspace/` |

## 配置 Schema

### 顶层 Config

```rust
pub struct Config {
    pub providers: ProvidersConfig,
    pub agent: AgentConfig,
    pub a2a: A2aConfig,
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
    pub filesystem: FilesystemConfig,
    pub locale: Option<String>,
    // ...
}
```

### A2aConfig — A2A 客户端配置

`[a2a]` 默认关闭，用于控制出站 A2A 客户端工具注册和远端 Agent 配置。

```rust
pub struct A2aConfig {
    pub enabled: bool,                  // 默认 false
    pub default_timeout_secs: u64,      // 默认 60
    pub max_concurrent_tasks: usize,    // 默认 2
    pub max_delegation_depth: u32,      // 默认 1
    pub max_artifact_bytes: usize,      // 默认 10 MiB
    pub max_response_bytes: usize,      // 默认 2 MB
    pub allowed_domains: Vec<String>,   // 空表示允许任意公网主机
    pub allow_private_hosts: Vec<String>,
    pub agents: Vec<A2aAgentConfig>,
    pub auth_profiles: HashMap<String, A2aAuthProfileConfig>,
    pub server: A2aServerConfig,
}

pub struct A2aServerConfig {
    pub name: String,                   // 默认 "ClawSeed Agent"
    pub description: String,
    pub public_url: Option<String>,     // CLI --public-url 优先
    pub token_env: Option<String>,      // CLI --token-env 优先
    pub skills: Vec<A2aServerSkillConfig>, // 空列表使用默认 assistant
}

pub struct A2aServerSkillConfig {
    pub id: String,
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub examples: Vec<String>,
    pub input_modes: Vec<String>,
    pub output_modes: Vec<String>,
}

pub struct A2aAgentConfig {
    pub id: String,
    pub name: String,
    pub agent_card_url: String,
    pub trust_level: String,           // personal | organization | public
    pub allowed_skills: Vec<String>,   // 空列表拒绝全部；"*" 允许全部
    pub auth_profile: Option<String>,
    pub max_task_secs: u64,            // 默认 900
}

pub struct A2aAuthProfileConfig {
    pub kind: String,                  // bearer | api_key
    pub token_env: Option<String>,     // 仅引用环境变量
    pub header: Option<String>,        // api_key 的 header 名，默认 X-API-Key
}
```

示例：

```toml
[a2a]
enabled = true
allow_private_hosts = ["127.0.0.1"]

[[a2a.agents]]
id = "windows-clawseed"
name = "Windows ClawSeed"
agent_card_url = "http://127.0.0.1:18080"
trust_level = "personal"
allowed_skills = ["assistant"]
auth_profile = "windows-bearer"
max_task_secs = 900

[a2a.auth_profiles.windows-bearer]
kind = "bearer"
token_env = "CLAWSEED_A2A_TOKEN"

[a2a.server]
name = "Windows ClawSeed"
max_concurrent_tasks = 2
max_task_secs = 900
max_request_bytes = 2000000
task_retention_days = 7
description = "Windows workstation agent"
# public_url = "https://win.example/a2a"
# token_env = "CLAWSEED_A2A_TOKEN"

[[a2a.server.skills]]
id = "assistant"
name = "ClawSeed Agent"
description = "Run tasks on the Windows workstation"

[[a2a.server.skills]]
id = "code_edit"
description = "Edit project files"
persona = "coder"
workspace = "projects/demo"
allowed_tools = ["file_read", "file_edit"]
denied_tools = ["web_search"]
```

A2A Server 子命令通过 CLI 参数配置监听地址，并可用 CLI 覆盖
`--public-url`/`--token-env`：`clawseed a2a-serve --host --port --public-url --token-env`。
详见 [A2A 客户端与服务端](a2a.md)。

### ProvidersConfig — 提供商配置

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
    pub vision: VisionMode,        // auto（默认）/ enabled / disabled
    pub api_key: Option<String>,
    pub name: Option<String>,
    pub base_url: Option<String>,
    pub api_path: Option<String>,
    pub model: Option<String>,
    pub models: Vec<String>,       // 从提供商 /models 端点发现的模型缓存列表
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

### AgentConfig — Agent 配置

```rust
pub struct AgentConfig {
    pub max_tool_iterations: usize,           // 最大工具循环次数（默认 25）；可被 agents.<name>.max_tool_iterations 按 persona 覆盖
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub context_compaction_enabled: bool,     // 启用 token-aware 历史压缩（默认 true）
    pub context_window_tokens: Option<usize>, // 回退上下文窗口（默认 128000）；provider/model 覆盖优先
    pub context_compaction_trigger_tokens: Option<usize>, // 显式触发阈值（优先）
    pub context_compaction_threshold_percent: u8, // 上下文窗口触发百分比（默认 80）
    pub context_compaction_target_tokens: usize, // 摘要目标大小（默认 2048）
    pub context_compaction_keep_recent_turns: Option<usize>, // 原文保留会话轮数（默认 1）
    pub tool_result_prune_enabled: bool,      // 在模型历史中裁剪超大工具结果（默认 true）
    pub tool_result_prune_threshold_chars: usize, // Unicode code point 阈值（默认 8192）
    pub tool_result_prune_head_chars: usize,  // 保留头部字符数（默认 4096）
    pub tool_result_prune_tail_chars: usize,  // 保留尾部字符数（默认 1024）
    pub web_search_enabled: bool,
    pub web_search_provider: Option<String>,
    pub system_prompt: Option<String>,
    pub memory_namespace: Option<String>,
    pub daily_budget_usd: Option<f64>,
    pub turn_budget_usd: Option<f64>,
    pub allowed_tools: Vec<String>,           // glob 模式工具白名单（空 = 允许全部）
    pub denied_tools: Vec<String>,            // glob 模式工具黑名单（优先于白名单）
    pub mcp_tool_filters: HashMap<String, Vec<String>>,  // MCP 服务器级工具过滤
}
```

上下文窗口解析优先级：当前 provider 渠道的 `model_context_windows.<model>` → 渠道的 `context_window_tokens` → `[agent].context_window_tokens`。例如：

```toml
[providers.models.deepseek]
context_window_tokens = 128000
model_context_windows = { "deepseek-v4-pro" = 1000000 }
```

`max_tool_iterations` 支持按 persona 单独覆盖（`[agents.<name>]` 下的 `max_tool_iterations`）：未设置或 `null` 时继承全局值；`0` 会被配置校验拒绝。覆盖对新建立的连接生效，已建立的连接保持旧上限直到重连（与 persona 的 model/provider 覆盖语义一致）。

Persona 的工具准入与全局列表规则不同：`[agents.<name>].allowed_tools` 非空时替换全局白名单；**空列表**是 persona-only 准入之前写入的旧配置，继续继承全局白名单。显式的“不启用任何工具”在内部以 `__persona_no_tools__` 哨兵保存；persona API 不会暴露该哨兵，而是返回 `tools_configured`，让客户端区分“从未配置”和“显式关闭”。

### GatewayConfig — 网关配置

```rust
pub struct GatewayConfig {
    pub host: String,
    pub port: u16,
    pub timeout_secs: u64,
    pub path_prefix: Option<String>,
    pub session_persistence: bool,
    pub session_ttl_hours: u32,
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
    pub workspace_roots: Vec<PathBuf>,   // 允许注册/选择的 workspace 根；空 = 只允许锚点
}
```

`workspace_roots` 约束 `POST /api/workspaces`、会话 `?cwd=` 与 `GET /api/directories`。有效根始终包含锚点 `workspace_dir`（去重、跳过不存在的配置根），因此空白名单等价于“只允许锚点”。内部状态目录（`gateway/`、`memory/`、`user_model/`、`cron/`）即使位于根内也不可注册。详见[多 Workspace 与路径策略](workspaces.md)。

### FilesystemConfig — 文件工具外部根

```rust
pub struct FilesystemConfig {
    pub extra_roots: Vec<PathBuf>,   // 额外可见根，默认只读
    pub writable_roots: Vec<PathBuf>,// extra_roots 的子集，允许文件工具写入
    #[serde(flatten)]
    pub platform: toml::Table,       // 平台适配器设置（Android：phone_access）
}
```

整个 `[filesystem]` 节可缺省，默认全为空。这些设置只扩大**文件工具**的访问范围，不是 shell 命令的沙箱。`phone_access` 等平台私有键保存在 `FilesystemConfig.platform`，仅由当前生效的 `FilesystemAccessAdapter` 读取（见[平台适配层](platform.md)）。`filesystem_policy()` 是 agent 与 gateway 共用的计算入口，返回配置根与适配器追加项合并后的 `(extra_roots, writable_roots, mounts)`；Android 共享存储挂为 `/sdcard`，应用私有外部目录挂为 `/external`。详见[多 Workspace 与路径策略](workspaces.md)。

### MemoryConfig — 记忆配置

```rust
pub struct MemoryConfig {
    pub backend: String,           // "sqlite" / "none"
    pub provider: Option<String>,  // 后台学习提供商；None 跟随当前对话提供商
    pub model: Option<String>,     // 后台学习模型；None 使用当前对话模型
    pub auto_save: bool,
    pub auto_save_min_importance: f64, // 摘要事实进入 Core 的最低重要性（默认 0.7）
    pub auto_organize: bool,       // 在 Gateway 内运行增量记忆维护（默认 false）
    pub organize_interval_days: u8, // 维护间隔天数，1–7（默认 7）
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
    pub embedding_dims: Option<usize>,
    pub search_mode: Option<SearchMode>,
    pub vector_weight: Option<f32>,
    pub keyword_weight: Option<f32>,
    pub merge_strategy: Option<MergeStrategy>,
    pub embedding_cache_max: Option<usize>,
    pub backfill_on_startup: bool,
    pub defer_embedding: Option<bool>,
    pub stable_memory_in_system_prompt: Option<bool>,
    pub min_retention_floor: Option<usize>,
    pub daily_retention_floor: Option<usize>,
    pub conversation_retention_floor: Option<usize>,
}
```

### AutonomyConfig — 自主等级配置

```rust
pub struct AutonomyConfig {
    pub level: AutonomyLevel,      // ReadOnly / Supervised / Full
    pub auto_approve: Vec<String>,
    pub always_ask: Vec<String>,
    pub allowed_commands: Vec<String>,
    pub non_cli_excluded_tools: Vec<String>,
    pub max_actions_per_hour: u32,
}
```

### ReliabilityConfig — 可靠性配置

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

## 环境变量覆盖

环境变量优先级高于配置文件：

| 环境变量 | 对应配置项 |
|----------|-----------|
| `CLAWSEED_PROVIDER` | 默认提供商 |
| `CLAWSEED_MODEL` | 默认模型 |
| `CLAWSEED_API_KEY` | API 密钥 |
| `CLAWSEED_PROVIDER_URL` | 提供商 URL |
| `CLAWSEED_PROVIDER_TIMEOUT_SECS` | 提供商超时 |
| `CLAWSEED_GATEWAY_HOST` | 网关监听地址 |
| `CLAWSEED_GATEWAY_PORT` | 网关监听端口 |
| `CLAWSEED_WORKSPACE` | 工作目录 |
| `CLAWSEED_EXTRA_HEADERS` | 额外 HTTP 头（逗号分隔 key=value） |
| `CLAWSEED_TEMPERATURE` | 采样温度 |
| `CLAWSEED_STORAGE_DB_URL` | 存储 DB URL |
| `CLAWSEED_WEB_SEARCH_ENABLED` | 启用网页搜索 |
| `CLAWSEED_WEB_SEARCH_PROVIDER` | 网页搜索提供商 |
| `CLAWSEED_WEB_SEARCH_TAVILY_API_KEY` | Tavily API 密钥 |
| `CLAWSEED_WEB_SEARCH_DEEPSEEK_API_KEY` | 可选的 DeepSeek 搜索密钥覆盖值；默认复用当前 DeepSeek LLM 密钥 |
| `CLAWSEED_EMBEDDING_PROVIDER` | 记忆嵌入提供商 |
| `CLAWSEED_EMBEDDING_MODEL` | 记忆嵌入模型 |
| `CLAWSEED_EMBEDDING_API_KEY` | 第一条 embedding route 的 API 密钥 |
| `CLAWSEED_EMBEDDING_DIMENSIONS` | 记忆嵌入维度 |
| `CLAWSEED_GATEWAY_WORKSPACE_ROOTS` | workspace 根白名单（`:` 分隔路径列表） |
| `CLAWSEED_FS_EXTRA_ROOTS` | 文件工具额外可见根（`:` 分隔） |
| `CLAWSEED_FS_WRITABLE_ROOTS` | 文件工具可写根（`:` 分隔） |
| `CLAWSEED_FS_PHONE_ACCESS` | `1`/`true` 开启 Android 共享存储访问 |
| `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` | Android 应用私有外部目录，挂为 `/external`（由嵌入式 Gateway 设置） |

## 配置示例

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
level = "supervised"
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

`user_model.enabled` 控制结构化本地用户画像。画像数据存储在
`<workspace>/user_model/profiles.db`；`max_prompt_items` 限制注入 Agent 系统提示中
处于 active 且未过期的条目数量。`auto_infer` 是默认关闭的选择加入开关；开启后，
Agent 会在成功回合结束后以后台低温模型调用提取画像，不延迟主回复。系统只接受达到
`inference_min_confidence` 的非敏感条目，每轮最多写入
`max_inferred_items_per_turn` 条，且不会覆盖 explicit、imported 或 rejected 条目。
`max_active_items_per_category` 限制每类标签增长；`min_observations_for_implicit_fact`
要求隐式事实先在独立会话中重复出现。变更计划在 `change_plan_ttl_minutes` 后过期，
撤销审计记录保留 `undo_retention_hours`。

### IdentityConfig — 身份配置

```rust
pub struct IdentityConfig {
    pub format: String,               // "openclaw"（默认）或 "aieos"
    pub aieos_path: Option<String>,   // AIEOS JSON 文件路径（相对于工作区）
    pub aieos_inline: Option<String>, // 内联 AIEOS JSON 字符串
    pub personality_dir: Option<String>, // openclaw 人格文件目录（相对于工作区）；None 从工作区根目录加载，仅 format = "openclaw" 时生效
}
```

OpenClaw 模式（默认）使用工作区目录中的 Markdown 文件（`SOUL.md`、`IDENTITY.md` 等）。AIEOS 模式使用结构化 JSON 身份。详见[人格与身份教程](../tutorials/personality-and-identity.md)。

## 密钥管理

- `secrets.rs` — 密钥加密/解密
- 配置文件中的 API 密钥支持 `${ENV_VAR}` 语法引用环境变量，避免明文存储
