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

`tools.extras`（默认 `false`）用于开启可选的长尾内置工具：`csv_process`、`eval_javascript`、`backup`、`knowledge`。默认关闭以减少 provider 可见的工具前缀。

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

每个分身还可保存 `permission_mode`（默认 `readonly`，也可为 `none` 或 `full`），作用于绑定该分身的新会话；旧的 `supervised` 值按 `readonly` 解析。权限模式按权限从小到大排列：`none`（无）要求每次工具调用都经过审批，`readonly`（只读）直接执行只读工具和只读 shell 命令、对写入或未知调用弹出审批，`full`（完全权限）全部直接放行。Persona 的工具准入与全局列表规则不同：`[agents.<name>].allowed_tools` 非空时替换全局白名单；**空列表**是 persona-only 准入之前写入的旧配置，继续继承全局白名单。显式的“不启用任何工具”在内部以 `__persona_no_tools__` 哨兵保存；persona API 不会暴露该哨兵，而是返回 `tools_configured`，让客户端区分“从未配置”和“显式关闭”。Android 客户端在选中的工具覆盖全部实时工具时保存为 `["*"]`，这样后续版本新增的工具继续自动启用；只选择部分工具时仍保存显式名单。Gateway 聊天会话按所绑定分身的 `permission_mode`（默认 `readonly`）决定自主等级。`always_ask` 对只读调用也会强制询问；显式 `auto_approve` 可在 `readonly` 下跳过确认（`none` 下不生效）；“本对话都允许”会跳过本会话后续确认。全局 `[autonomy].level` 仅用于非分身运行时。

### McpConfig — MCP 服务器配置

```rust
pub struct McpConfig {
    pub enabled: bool,
    pub servers: Vec<McpServerConfig>,
    pub deferred_loading: bool, // 隐藏 MCP 工具，经 tool_search 激活后再暴露
}

pub struct McpServerConfig {
    pub name: String,                    // [A-Za-z0-9_-]，唯一，用作工具前缀
    pub enabled: bool,                   // 默认 true
    pub transport: McpTransport,         // "stdio"（默认）| "streamable-http"
    pub command: Option<String>,         // stdio 可执行文件
    pub args: Vec<String>,               // stdio 参数
    pub env: BTreeMap<String, String>,   // stdio 环境变量（/api/config 脱敏）
    pub cwd: Option<String>,             // stdio 工作目录
    pub url: Option<String>,             // streamable-http 地址
    pub headers: BTreeMap<String, String>, // streamable-http 请求头（/api/config 脱敏）
    pub tool_call_timeout_ms: u64,       // 默认 60000
    pub fail_on_startup_error: bool,     // 默认 false：可选 server 失败时跳过
    pub reconnect: McpReconnectConfig,   // 失败后按指数退避惰性重连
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

工具以 `mcp__<server>__<tool>` 暴露。`[agent.mcp_tool_filters]` 按 server 限制工具，同时匹配完整工具名与 server 内短工具名；前导 `!` 的模式表示排除（例如 `["!delete_repo"]`）。

### GatewayConfig — 网关配置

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
    pub auto_save_max_items: usize, // 单次空闲摘要最多写入事实数（默认 8）
    pub auto_save_fact_max_chars: usize, // 单条合并事实最大字符数（默认 260）
    pub entity_boost_weight: f32, // 实体匹配排序权重，0 关闭（默认 0.15）
    pub temporal_boost_weight: f32, // 时间表达/日期匹配排序权重，0 关闭（默认 0.15）
    pub recency_boost_weight: f32, // 时效排序权重，0 关闭（默认 0.05）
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
    pub embedding_dims: Option<usize>, // None 时本地 GTE 默认 128（128-768），远程使用模型默认维度
    pub search_mode: Option<SearchMode>,
    pub vector_weight: Option<f32>,
    pub keyword_weight: Option<f32>,
    pub merge_strategy: Option<MergeStrategy>,
    pub embedding_cache_max: Option<usize>,
    pub backfill_on_startup: bool, // 首次语义召回时懒回填；版本/维度不匹配向量也会自动 arm 回填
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
    pub level: AutonomyLevel,      // None / ReadOnly / Full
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

`user_model.enabled` 控制结构化本地用户画像。画像数据存储在
`<workspace>/user_model/profiles.db`；`max_prompt_items` 限制注入本轮动态上下文中
（不在系统提示中）处于 active 且未过期的条目数量。`auto_infer` 是默认关闭的选择加入开关；开启后，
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
