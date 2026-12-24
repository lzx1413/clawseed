# clawseed-agent — Agent 核心运行时

## 概述

`clawseed-agent` 是 Agent 的核心 crate，负责工具调度、Hook 执行、安全策略、定时任务等。它是连接 Provider、Tool、Memory、Hook 的枢纽。

> **注意：** 除了编排，此 crate 还承担**运行时装配**职责。`Agent::from_config_with_registry()` 直接实例化 provider（通过 `ProviderFactoryRegistry`）、memory（通过 `clawseed_memory::create_memory_with_storage_and_routes()`）和 tools（通过 `clawseed_tools::registry::all_tools()`），然后根据 `provider.supports_native_tools()` 选择调度器。tools 依赖 memory 先构造完成；调度器依赖 provider 能力。

## 核心结构

### Agent — Agent 注册中心

```rust
pub struct Agent {
    provider: Arc<dyn Provider>,
    tool_registry: Arc<dyn ToolRegistry>,
    memory: Arc<dyn Memory>,
    observer: Arc<dyn Observer>,
    tool_dispatcher: Box<dyn ToolDispatcher>,
    workspace_dir: PathBuf,
    tool_workspace_dir: Option<PathBuf>,
    // ...
}
```

Agent 是一个**注册中心**，通过 `ToolRegistry` trait 统一管理所有来源的工具（内置、MCP、远程），通过 `HookRunner` 管理 Hook 管线。核心代码不感知具体工具实现，扩展只需向注册表中添加条目。

**双 workspace 字段**：`workspace_dir` 是内部数据锚点（memory、skills、SOUL.md、identity、会话 DB），`tool_workspace_dir` 是本会话的工具工作目录。`set_tool_workspace_dir()` 由网关在会话绑定成功后调用，`effective_tool_workspace()` 返回生效目录（未设置时回落锚点）。工具执行上下文用生效目录构造，而 skills / knowledge / 人格 / 记忆的读取路径不变。详见[多 Workspace 与路径策略](workspaces.md)。

> **MCP 说明：** MCP 客户端支持位于 `crates/clawseed-agent/src/mcp/`（`McpRegistry`、`McpClient`、`McpToolWrapper`）。配置的 server 通过 `stdio` 或 `streamable-http` 连接，工具以 `mcp__<server>__<tool>` 注册并标记 `ToolSource::Mcp { server }`。每次调用仍经过 Agent 注册表、Hook、审批与 `SecurityPolicy`。详见[架构概览：MCP 状态](../architecture.md#mcp-status)。

> **provider 字段说明：** `provider` 字段是 `Arc<dyn Provider>` 而非 `Box`。这使网关连接可以跨所有 WebSocket/webhook 会话共享同一个 provider 实例（及其 HTTP 连接池）。`AgentBuilder.provider()` 接受 `Box<dyn Provider>` 并包装为 `Arc`；`shared_provider()` 直接接受 `Arc<dyn Provider>`，供网关使用。

### AgentBuilder — 构建器

```rust
let agent = Agent::builder()
    .provider(provider)              // Box<dyn Provider> → 包装为 Arc
    .shared_provider(arc_provider)   // Arc<dyn Provider> 直传（网关场景）
    .tools(tools)                    // 方式一：传入工具列表，自动构建 DefaultToolRegistry
    .tool_registry(registry)         // 方式二：传入预构建的 ToolRegistry（优先级更高）
    .memory(memory)
    .observer(observer)
    .tool_dispatcher(dispatcher)
    .workspace_dir(path)
    .allowed_tools(Some(vec!["file_*".into()]))   // glob 模式工具白名单
    .denied_tools(Some(vec!["shell".into()]))      // glob 模式工具黑名单
    .mcp_tool_filters(Some(filters))               // 按 MCP 服务器过滤
    .hook_runner(Some(Arc::new(hook_runner)))       // Hook 管线
    .build()?;

// 从配置文件构建（可选传入自定义 ProviderFactoryRegistry）
let agent = Agent::from_config(&config).await?;
let agent = Agent::from_config_with_registry(&config, Some(provider_factory_registry)).await?;
```

## 模块架构

### agent.rs — 类型定义与运行时装配

定义 `Agent`、`AgentBuilder`、`TurnEvent` 和基于配置的构造方法。运行时行为拆分到职责明确的子模块，同时保持公共路径 `clawseed_agent::agent::Agent` 不变。

### agent/state.rs — 会话状态与提示上下文

负责会话历史、记忆和用户画像刷新、技能激活、动态回合上下文组装、远程工具注册以及历史裁剪。启用 `AgentConfig.context_compaction_enabled` 后，还会按 token 阈值执行分块摘要，保留稳定摘要前缀和最近原文尾部。

### agent/tool_execution.rs — Hook 与工具执行

- 在调度前依次解析 before-hook
- 通过 `tool_registry.get_tool(name)` 查找工具
- 并行执行相互独立的工具调用
- 记录 Observer 事件并触发 after-hook

### agent/turn.rs — Agent Turn 编排

实现普通和流式 Turn：

1. 准备用户消息和系统提示
2. 将会话历史及工具描述发送给 Provider
3. 通过选定的 Dispatcher 解析文本和工具调用
4. 执行工具并将结果写入历史
5. 重复上述过程，直到 Provider 返回最终响应

`agent_loop.rs` 和 `tool_loop.rs` 是为旧 Gateway 集成保留的兼容 shim，不包含当前生效的 Turn 实现。

### dispatcher.rs — 工具调度器

两种实现：

| 调度器 | 适用场景 | 工作方式 |
|--------|---------|---------|
| `NativeToolDispatcher` | 支持原生工具调用的 Provider | 直接从响应中提取 `tool_calls` |
| `XmlToolDispatcher` | 不支持原生工具调用的 Provider | 先尝试 ◁▷ 格式，失败后 fallback 到多格式解析器 |

### parser.rs — 工具调用解析器

多格式工具调用解析，支持 12+ 种 LLM 输出格式：

- OpenAI 原生 JSON `tool_calls` 数组
- XML 标签：`<tool_call>`、`<toolcall>`、`<tool-call>`、`<invoke>`
- MiniMax `<invoke>` 格式
- Markdown 代码块（` ```tool_call `）
- Anthropic `<FunctionCall>` 标签
- GLM 缩短格式
- Perl/哈希引用风格
- xAI grok ` ```tool <name> ` 格式

`XmlToolDispatcher::parse_response()` 先尝试 ◁▷ 格式（prompt 引导的确定性解析），失败后调用 `parser::parse_tool_calls()` 作为 fallback，用原始响应文本尝试多格式解析。

**安全设计**：不提取无显式包裹的原始 JSON，防止提示注入攻击。

### context.rs — 工具上下文

```rust
pub struct AgentToolContext {
    workspace_dir: PathBuf,
    home_dir: Option<PathBuf>,
    allowed_roots: Vec<PathBuf>,
    writable_roots: Vec<PathBuf>,
    bind_mounts: Vec<BindMount>,
    knowledge_namespace: String,
    image_attachments: Vec<ImageAttachment>,
    media_admitter: Option<Arc<dyn MediaAdmitter>>,
    user_context: Option<UserContext>,
    turn_id: Option<String>,
    tool_call_id: Option<String>,
}

impl ToolContext for AgentToolContext {
    fn workspace_dir(&self) -> &Path { &self.workspace_dir }
    fn home_dir(&self) -> &Path { self.home_dir.as_deref().unwrap_or(&self.workspace_dir) }
    fn allowed_roots(&self) -> &[PathBuf] { &self.allowed_roots }
    fn writable_roots(&self) -> &[PathBuf] { &self.writable_roots }
    fn bind_mounts(&self) -> &[BindMount] { &self.bind_mounts }
    fn user_context(&self) -> Option<&UserContext> { self.user_context.as_ref() }
    fn knowledge_namespace(&self) -> &str { &self.knowledge_namespace }
    fn turn_id(&self) -> Option<&str> { self.turn_id.as_deref() }
    fn tool_call_id(&self) -> Option<&str> { self.tool_call_id.as_deref() }
    fn image_attachments(&self) -> &[ImageAttachment] { &self.image_attachments }
    fn media_admitter(&self) -> Option<Arc<dyn MediaAdmitter>> { self.media_admitter.clone() }
}
```

`AgentToolContext` 以显式字段持有工具执行上下文，没有 `capabilities` 映射。[ToolContext trait](https://github.com/lzx1413/clawseed/blob/main/crates/clawseed-api/src/tool_context.rs) 也没有泛型 `get<T>()` 能力查找：除 `workspace_dir()` 为必需方法外，`home_dir()`、`allowed_roots()`、`writable_roots()`、`bind_mounts()`、`user_context()`、`knowledge_namespace()`、`turn_id()`、`tool_call_id()`、`image_attachments()` 和 `media_admitter()` 均带默认实现，由 `AgentToolContext` 逐一覆写。

`media_admitter()` 返回本会话绑定的 `MediaAdmitter`，供 `media_read`、`read_image` 与插件宿主准入字节、快照 workspace 文件、分页读取文档。Gateway 或 ACP 运行时在回合开始前通过 `Agent::set_media_admitter()` 注入，工具执行时经 `with_media_admitter()` 绑定到上下文；未启用媒体持久化的运行时保持 `None`，相关工具返回明确错误而不是去碰服务端本地路径。`image_attachments()` 仍是视觉内部载体。详见[媒体（media v2）](media.md)。

`new()` 保持五参签名不变；锚点与路径策略通过 `with_home_dir()` / `with_path_policy()` 注入。`home_dir()` 未设置时回落 `workspace_dir()`，供 `skill_create` / `plugin` 的 `create` 动作 写入内部锚点；`allowed_roots` / `writable_roots` / `bind_mounts` 来自 `clawseed_config::workspace::filesystem_policy()`。

### hooks.rs — Hook 运行器

```rust
pub struct HookRunner {
    hooks: Vec<Box<dyn Hook>>,
}
```

执行流程：
1. `run_before_tool_call()` — 按顺序遍历 Hook
   - 第一个返回 `Cancel` 的 Hook 停止管线
   - `Modify` 修改后的调用传递给下一个 Hook
2. `fire_after_tool_call()` — 通知所有 Hook，仅观察，不修改

**声明式 Hook 链**：通过配置文件中的 `[hooks]` 段声明 Hook 链，`HookFactoryRegistry` 根据 `hook_type` 创建 Hook 实例。`from_config()` 中 `SecurityPolicy` 始终作为管线的第一个 Hook 自动注册。

```rust
pub trait HookFactory: Send + Sync {
    fn hook_type(&self) -> &str;
    fn create(&self, config: &serde_json::Value) -> Option<Box<dyn Hook>>;
}
```

### tool_registry.rs — 工具注册表实现

`DefaultToolRegistry` 是 `ToolRegistry` trait 的默认实现：

- 使用 `DashMap` 实现无锁并发访问，在 async 上下文中安全使用
- `ToolSpec` 缓存 + 写时失效，避免重复计算
- 支持 glob 模式的三层过滤：denied 优先 → allowed 白名单 → MCP 服务器级过滤
- `register_all()` 批量注册、`register_all_arc()` 使用共享 `Arc<dyn Tool>` 实例批量注册（避免网关场景下重复构造）、`unregister_by_source()` 按来源批量移除

> **双重注册表注意：** 运行时存在两个独立的 `ToolRegistry` 实例。网关级 `AppState.tool_registry` 用于 `/api/tools` 端点可见性；每个 Agent 的 `tool_registry` 用于实际工具调度。远程工具必须在两者中都注册。详见[架构概览](../architecture.md)中的"双重工具注册表"一节。

### security/ — 安全策略

- `mod.rs` — `SecurityPolicy` 结构体
  - 自主等级（None / ReadOnly / Full）
  - 命令白名单
  - 中等风险命令列表（touch, rm, cp, mv, mkdir, chmod, chown, kill）
  - 路径限制（`/etc/passwd`, `/etc/shadow`, `/etc/ssh`, `/root/.ssh`）
  - 操作速率限制（`max_actions_per_hour`）
  - **实现 `Hook` trait**：`before_tool_call()` 检查自主等级、速率限制、命令白名单和路径守卫；`after_tool_call()` 记录操作计数。SecurityPolicy 始终作为 Hook 管线的第一个 Hook 注册，不再作为 Capability 注入
- `pairing.rs` — `PairingGuard`，设备配对验证，使用常量时间比较
- `secrets.rs` — `SecretStore` 凭证管理，`WebAuthnManager` 支持

### cron/ — 定时任务

- `scheduler.rs` — 任务执行引擎，跟踪任务和运行历史
- `store.rs` — 持久化存储
  - `add_agent_job()` / `add_shell_job()` — 创建定时任务
  - `update_job()` / `remove_job()` — 修改/删除
  - `list_jobs()` / `due_jobs()` — 查询
  - `record_run()` / `list_runs()` — 运行历史
  - `sync_declarative_jobs()` — 从配置文件同步
- `types.rs` — `CronJob`、`Schedule`、`SessionTarget`、`DeliveryConfig`
- `mod.rs` — 安全集成
  - `validate_shell_command()` — 安全策略检查
  - `add_shell_job_with_approval()` — 审批后持久化

### prompt.rs — 模块化系统提示构建器

系统提示通过可插拔的 `PromptSection` 实现由 `SystemPromptBuilder` 组装：

```
SystemPromptBuilder::with_defaults()
  ├── IdentitySection       — AIEOS 身份 + 人格 Markdown 文件
  ├── PlatformSection       — 平台和环境信息
  ├── WorkspaceSection      — 工作目录路径（会话 cwd，未绑定时为锚点）
  ├── ToolsSection          — 可用工具描述
  ├── MemorySection         — 记忆系统指令
  ├── SafetySection         — 安全规则（感知自主等级）
  └── ToolHonestySection    — 工具诚实性约束
```

**可变上下文不属于系统提示**：画像条目、稳定记忆查询键和 Skill 索引由 `render_turn_context_sections()` 渲染，并在各自 section 哈希变化时由 `inject_turn_context()` 以 `[Context]` / `[Context update]` 增量追加到最新用户消息。激活的 Skill 指令放在 `Skill` 工具结果中，进入追加式历史。这样系统提示在跨回合和 resume 时保持字节稳定。当前时间仍通过每条用户消息的 `[YYYY-MM-DD HH:MM:SS TZ]` 前缀提供。详见 [Prompt 缓存优化](../prompt-cache-optimization.md)。

### personality.rs — 人格文件加载器

从工作区目录加载预定义的 Markdown 文件：

| 文件 | 用途 |
|------|------|
| `SOUL.md` | 核心人格和行为准则 |
| `IDENTITY.md` | 名称、角色、背景 |
| `USER.md` | 用户偏好和上下文 |
| `AGENTS.md` | 多 Agent 协调规则 |
| `TOOLS.md` | 工具使用指南 |
| `HEARTBEAT.md` | 定期自检指令 |
| `BOOTSTRAP.md` | 首次运行初始化指令 |
| `MEMORY.md` | 记忆管理指南 |

每个文件在 20K 字符处截断。首次运行时自动生成默认的 `SOUL.md`。

### identity.rs — AIEOS 身份系统

支持 AIEOS v1.1（AI Entity Object Specification）— 一种用于可移植 AI 身份的结构化 JSON 格式。涵盖身份、心理学、语言学、动机、能力、外貌、历史和兴趣。

- `load_aieos_identity()` — 从文件或内联 JSON 加载
- `aieos_to_system_prompt()` — 将 AIEOS 身份渲染为 Markdown
- 通过归一化处理官方生成器输出和简化 JSON 格式

详细文档参见[人格与身份教程](../tutorials/personality-and-identity.md)。

### 其他模块

| 模块 | 职责 |
|------|------|
| `cost.rs` | 令牌计费追踪 |
| `observer.rs` | 事件发射（默认 NoopObserver，定义在 clawseed-agent 本地） |
| `observability.rs` | 重新导出 Observer 类型供外部消费者使用 |
| `approval.rs` | 危险操作的审批工作流 |
| `history.rs` | 对话历史管理 |
| `parser.rs` | 多格式工具调用解析（12+ 种 LLM 输出格式） |
| `health.rs` | 健康检查存根 |

## 回合后学习与上下文组装

`turn` 与 `turn_streamed` 开始时调用 `begin_learning_turn()` 递增学习代数并取消上一轮空闲计时，只在最终回复成功后调用 `complete_turn()`，把本轮交换（`Exchange`）与学习任务（`LearningJob`）提交给会话级 `KnowledgeCoordinator::submit()`。失败、取消和截断续写的中间结果不会触发学习。Coordinator 维护待处理交换队列，并启动会话级空闲计时 worker（默认静默 180 秒后总结）；新回合会取消旧计时，关闭时 `shutdown_and_drain()` 排空已接收任务。Gateway 传输层不再进行第二次记忆写入。

`KnowledgeRouter` 确定性地将用户文本分配给画像、记忆或丢弃。画像推断只接收用户文本，默认关闭，过滤敏感类别，并且不能覆盖 explicit、imported 或 rejected 值。画像 key 注册表规范化内置 key，并在保留恢复快照后迁移别名。

`ContextAssembler` 将 active 且未过期的画像值视为用户属性权威来源，按类别优先级、来源、置信度、更新时间和类别配额选择。稳定 Core 与动态 Core 都排除和画像 key 相同或值完全相同的条目。稳定区索引与动态召回不做互斥去重：注入的 `memory_refs` 节只包含查询键而非记录正文，因此动态召回传入空的 `exclude_ids`/`exclude_keys`，索引中的条目仍可按相关性召回。
