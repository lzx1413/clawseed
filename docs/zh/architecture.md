# ClawSeed 整体架构

## 概述

ClawSeed 是一个用 Rust 编写的 AI Agent 运行时。它连接 LLM 提供商（Anthropic、Gemini、Bedrock、OpenAI 兼容端点等），通过可插拔的工具（Tool）执行操作，并通过 HTTP/WebSocket 或面向桌面客户端的 ACP v1 stdio Agent 后端为客户端提供服务。

核心设计理念：**是运行时，不是应用**。ClawSeed 提供 crate 供应用组装——它不捆绑渠道、面板或集成。详见下文[运行时 vs 应用](#vs)。

更具体地说，ClawSeed 采用**静态可信内核 + 动态扩展执行层**：Rust 编译产物负责 Agent、分身、记忆、工具注册、Hook 和安全策略；可选的 Linux Runtime 负责承载 Python/Node.js 插件、脚本和 Linux 工具链。当前已实现动态插件和 Linux 执行边界；动态 Sub-Agent 编排尚未实现，不应视为当前功能。

## 运行时 vs 应用

一个 agent **运行时**应该只做三件事：接收消息、调用 LLM、执行工具。其他一切——消息从哪来、结果怎么展示、接入哪些集成——都属于应用层。

ClawSeed 是运行时。基于它构建的应用自己决定：

- 用户如何交互（CLI、手机 App、聊天机器人、Web 面板）
- 接入哪些渠道（Discord、Telegram、邮件——或者不接入）
- 暴露哪些工具（内置的、移动端远程的、自定义的）
- 如何处理安全和审批流程

```toml
# 一个 Discord 机器人应用
[dependencies]
clawseed-agent = "0.7"
clawseed-providers = "0.7"
serenity = "0.12"          # 应用自己选择 Discord SDK

# 一个 Android 应用
[dependencies]
clawseed-gateway = "0.7"
clawseed-agent = "0.7"

# 一个 CLI 工具
[dependencies]
clawseed-agent = "0.7"
clawseed-tools = "0.7"
```

这是 ClawSeed 与 ZeroClaw 最根本的架构分野。ZeroClaw 把 40+ 渠道适配器、硬件外设、TUI、Web 面板、SOP 引擎都塞进同一个二进制——这做的是应用，不是运行时。加一个新渠道要改运行时代码，加一个新集成要理解整个系统。

ClawSeed 的方式：**运行时提供稳定的 trait crate，应用自己组装。** 新需求来了，写一个新应用——不需要改运行时。

## 架构总览

```
┌──────────────────────────────────────────────────────────┐
│                  gateway (REST / WebSocket)               │
│                       ↓                                   │
│  ┌──────────────────────────────────────────────────┐    │
│  │              Agent (稳定核心)                      │    │
│  │     turn → LLM → dispatch → execute → loop       │    │
│  └──┬──────────┬──────────┬──────────┬─────────────┘    │
│     │          │          │          │                    │
│  provider    tools      memory    hooks                  │
│  (dyn)     (dyn)       (dyn)    (pipeline)               │
│     │          │          │          │                    │
│  Anthropic   25+        SQLite   security                │
│  Gemini      built-in   vector   audit                   │
│  Bedrock                search   approval                │
│  OpenAI*     + remote ──→ mobile client                  │
│  Ollama                                                  │
│  DeepSeek                                                │
│  Groq                                                    │
└──────────────────────────────────────────────────────────┘
   * 及任何 OpenAI 兼容端点
```

## 依赖关系

依赖流是单向的，形成清晰的分层架构：

```
clawseed-api（零依赖，仅 trait 定义）
    ↑
    ├← clawseed-config      （配置加载）
    ├← clawseed-providers   （LLM 提供商；另依赖 config）
    ├← clawseed-memory      （存储后端；另依赖 config）
    ├← clawseed-tools       （工具实现；另依赖 config、memory）
    ├← clawseed-agent       （Agent 核心 + 运行时装配；依赖 config/providers/memory/tools）
    ├← clawseed-gateway     （HTTP/WS 服务器 + 远程工具桥接；依赖上述全部六个 crate）
    ├← clawseed-acp         （面向 dsh-Go 桌面版的 ACP v1 stdio Agent 后端；依赖 api/agent/config/tools）
    └← clawseed             （二进制入口；依赖 gateway/agent/config/api；通过 feature "acp" 启用 ACP）
```

**关键规则**：`clawseed-api` 是唯一被广泛依赖的 crate，且它自身不依赖任何其他 crate。核心永远不导入扩展。

> **注意：** 上图箭头表示 crate 级别的导入方向。运行时，`Agent::from_config_with_registry()` 直接从各自 crate 实例化 provider、memory 和 tools——agent crate 不只是纯编排层，还承担运行时装配职责。网关使用 `Agent::from_config_with_shared_components()` 在各连接间复用共享的 `AppState` 组件（provider、memory、observer），而不是每连接新建。

## 核心抽象

ClawSeed 的所有扩展点都是 trait：

| Trait | 作用 | 扩展方式 |
|-------|------|---------|
| `Provider` | LLM 推理后端 | 在 `clawseed-providers` 中实现，或通过 `ProviderFactory` 注册自定义工厂 |
| `Tool` | Agent 可调用的能力 | 在 `clawseed-tools` 中实现，或通过 WebSocket 注册远程工具 |
| `ToolRegistry` | 统一工具注册与查找 | 在 `clawseed-agent` 中提供 `DefaultToolRegistry`，支持 BuiltIn / MCP / Remote / Plugin 来源。MCP 客户端工具以 `ToolSource::Mcp` 注册——见下方"MCP 状态" |
| `Hook` | 工具调用拦截器 | 实现 `before_tool_call` / `after_tool_call`，或通过 `HookFactory` 从配置声明式创建 |
| `Memory` | 对话记忆后端 | 在 `clawseed-memory` 中实现 |

## 动静结合的运行模型

### 静态可信内核

Rust 内核负责需要长期稳定和强约束的能力：Agent turn 循环、Provider/Tool/Memory trait、Persona 分身、会话持久化、Hook、审批和 `SecurityPolicy`。这些能力随主程序编译和测试，扩展代码不能绕过工具注册表和安全管道。

### 动态扩展执行层

Linux Runtime 和 CETP 将变化快、依赖复杂或属于其他应用的能力放在明确的扩展边界中：

- Python/Node.js CETP 插件通过 manifest 声明入口、协议、权限和资源限制；
- `linux_exec` 为脚本、Git、编译器和 Linux CLI 提供受约束的执行后端；
- Android 外部应用通过 CETP ContentProvider 暴露工具，远程客户端通过 WebSocket 注册工具；
- 本地插件通过 stdio/CETP 与 Rust 内核通信，插件退出或超时不会改变核心的类型和权限模型；
- Android 默认使用 tawcroot，启动失败回退 PRoot；两者只提供 Linux 用户态兼容性，不等价于内核级沙箱，网络、文件和高风险操作仍由 Rust/Android 策略控制。

因此，新工具可以来自 Linux 插件、其他 Android 应用或远程客户端，并动态加入而无需重新编译主 Agent；所有来源最终都进入统一的 `Tool`/`ToolSpec` 注册、Hook 和审批路径。核心能力保持可审计和可回归测试。Sub-Agent 的动态创建、调度和结果汇聚暂不属于当前实现范围。

## Agent 装配与循环

`Agent::from_config_with_registry()` 是主要构造函数。它执行运行时装配——直接实例化 provider（通过 `ProviderFactoryRegistry`）、memory（通过 `clawseed_memory::create_memory_with_storage_and_routes()`）和 tools（通过 `clawseed_tools::registry::all_tools()`），然后根据 `provider.supports_native_tools()` 选择调度器。tools 依赖 memory 先构造完成；调度器依赖 provider 能力。所有组件最终传入 `Agent::builder()` 完成构建。

`Agent::from_config_with_shared_components()` 是网关场景的构造函数。它从 `AppState` 接收预先构建的 `Arc<dyn Provider>`、`Arc<dyn Memory>`、`Arc<dyn Observer>`、模型名、温度与 `shared_builtin_tools: Arc<[Arc<dyn Tool>]>`——这些共享组件在所有 WebSocket/webhook 连接间复用。BuiltIn 工具不再按连接重复创建；共享的 `Arc<dyn Tool>` 实例通过 `register_all_arc()` 注册进每个 Agent 的连接级 `DefaultToolRegistry`。HookRunner 保持每连接独立（SecurityPolicy 速率限制和远程工具需要隔离）。provider 字段是 `Arc<dyn Provider>`（不是 `Box`）；`AgentBuilder.provider()` 内部做 `Box→Arc` 包装，`shared_provider()` 直接接受 `Arc`。网关的 WebSocket/webhook 连接实际调用保留工具来源元数据的 `from_config_with_shared_components_and_sources()` 变体。

Agent 的核心是一个 turn 循环，每次用户消息触发一次：

```
用户消息
  ↓
构建系统提示（prompt.rs）
  ↓
调用 LLM（Provider::chat()）
  ↓
解析响应（ToolDispatcher::parse_response()）
├── NativeToolDispatcher：直接从 provider 原生 tool_calls 提取
└── XmlToolDispatcher：先尝试 ◁▷ 格式，失败后 fallback 到多格式解析器（12+ 种格式）
    ├── 纯文本响应 → 返回给用户
    └── 包含工具调用 → 进入工具循环
        ↓
  对每个工具调用：
    1. before_hook 拦截（可取消/修改）
    2. Tool::execute() 执行
    3. after_hook 观察
        ↓
  将工具结果格式化，发送回 LLM
        ↓
  回到"解析响应"步骤，直到 LLM 返回纯文本
```

## 远程工具调用

移动客户端通过 WebSocket 注册工具，Gateway 将其包装为 `RemoteTool`（实现了 `Tool` trait）。远程工具注册是三步流程：

1. **注册到共享注册表** — `state.tool_registry.register_or_replace(tool, ToolSource::Remote { session })`，使 `/api/tools` 全局可见
2. **注入到当前连接的 Agent** — `agent.add_remote_tools(tools, session)`，在处理每条消息前注入，使 Agent 可实际调用
3. **断连清理** — `state.tool_registry.unregister_by_source(&ToolSource::Remote { session })`

Agent 无需区分本地和远程工具：

```
┌──────────────┐     register_tools       ┌──────────────┐
│   Mobile     │ ───────────────────────→ │   Gateway    │
│   Client     │                          │              │
│              │ ←── tool_call_request ── │   Agent      │
│  (设备端     │ ──── tool_result ──────→ │   无差别     │
│   执行)      │                          │   调用       │
│              │ ←── result_acknowledged─ │              │
└──────────────┘                          └──────────────┘
```

## 工具上下文

工具通过构造函数注入获取运行时依赖（Memory 等）。`ToolContext` trait 提供工作区目录用于文件操作：

```rust
// 构造函数注入 — 工具创建时接收依赖
let tool = MemoryStoreTool::new(Arc::clone(&memory));

// 从上下文获取工作区目录
let workspace = ctx.workspace_dir();
```

## 工具注册机制

Agent 通过 `ToolRegistry` trait（定义在 `clawseed-api`）统一管理所有来源的工具：

```rust
// 三种工具来源
pub enum ToolSource {
    BuiltIn,                        // 内置工具
    Mcp { server: String },         // MCP 服务器工具
    Remote { session: String },     // 远程客户端工具（如 Android）
}

// 注册与查找
registry.register(tool, ToolSource::BuiltIn);
registry.register_or_replace(tool, ToolSource::Remote { session });
let tool = registry.get_tool("shell");
let specs = registry.tool_specs();  // 带缓存的 ToolSpec 列表
```

`DefaultToolRegistry`（在 `clawseed-agent` 中）使用 `DashMap` 实现无锁并发访问，支持 glob 模式的工具过滤（`allowed_tools` / `denied_tools`）和按 MCP 服务器过滤。除了 `register()`/`register_all()`（接受 `Box<dyn Tool>`），还提供 `register_arc()`/`register_all_arc()`（接受 `Arc<dyn Tool>`），用于复用共享工具实例而无需重新构造。

## 双重工具注册表

运行时存在**两个独立的 `ToolRegistry` 实例**，作用域不同：

| 注册表 | 作用域 | 创建位置 | 用途 |
|---|---|---|---|
| `AppState.tool_registry` | 网关级（共享） | `clawseed-gateway/src/lib.rs` | `/api/tools` 端点可见性，全局工具列表 |
| `Agent.tool_registry` | 连接级（隔离） | `clawseed-agent/src/agent.rs`（`Agent::builder().build()`） | Agent turn 期间的实际工具调度 |

影响：
- `/api/tools` 可能显示（来自其他连接的）当前 Agent 无法实际调用的工具
- 远程工具必须在**两个**注册表中都注册，才能既可见又可执行
- 在单连接场景下（当前 Android Demo），两个注册表实际上保持同步

**共享组件**：`AppState` 持有 `Arc<dyn Provider>`、`Arc<dyn Memory>`、`Arc<dyn Observer>`、`model: String`、`temperature: f64` 和 `shared_builtin_tools: Arc<[Arc<dyn Tool>]>`。网关连接通过 `from_config_with_shared_components()` 复用这些组件，避免每连接重复创建 provider（HTTP 连接池）、memory（SQLite 连接）和 BuiltIn 工具。共享的 `Arc<dyn Tool>` 实例通过 `register_all_arc()` 注册到每个 Agent 的连接级 `DefaultToolRegistry`（带连接专属过滤器），因此每个 Agent 仍拥有自己的注册表和独立过滤，同时共享底层工具对象。HookRunner 保持每连接独立（SecurityPolicy 速率限制和远程工具需要隔离）。通过 `/api/config` 的配置更新**不会**重建共享组件——需重启网关才能使 provider/model/temperature/memory/BuiltIn 工具变更生效。

## MCP 状态 {#mcp-status}

MCP 以出站客户端形式实现于 `crates/clawseed-agent/src/mcp/`，通过 `[mcp]`（`McpServerConfig`）配置。支持 `stdio`（按行分隔 JSON-RPC 2.0，管理子进程生命周期）与 `streamable-http`（JSON 或 SSE 响应，透传 `Mcp-Session-Id`）两种 transport。客户端执行 `initialize` / `notifications/initialized` 握手，分页调用 `tools/list`，并转发 `tools/call`。

- 工具统一命名为 `mcp__<server>__<tool>`，以 `ToolSource::Mcp { server }` 注册，并经过现有 Hook、审批与 `SecurityPolicy`。
- `[agent].mcp_tool_filters` 同时匹配完整工具名与 server 内短工具名；前导 `!` 表示排除；`allowed_tools` / `denied_tools` 仍然生效，拒绝优先。
- Gateway 管理服务器状态（`connected` / `failed` / `disabled`）、工具数量与脱敏错误（`GET /api/mcp/servers`）；`env` / `headers` 中的凭据不会由 API 响应返回，`/api/config` 会对其脱敏。
- `fail_on_startup_error = true` 时连接失败会中止 Gateway 启动；否则记录失败状态并跳过该 server。
- 能力门控的合成工具：server 声明 `resources` 时暴露 `list_resources`、`read_resource`、`list_resource_templates`；声明 `prompts` 时暴露 `list_prompts`、`get_prompt`（均命名为 `mcp__<server>__*`）。
- `deferred_loading = true` 时 MCP 工具隐藏在每个 Agent 的 `tool_search` 之后；执行 `tool_search(query)` 会激活匹配工具，并在下一次模型调用时可用。
- 调用失败且 `reconnect.enabled = true` 时，按指数退避（`initial_delay_ms`..`max_delay_ms`）惰性重连并重试一次；`POST /api/mcp/servers/{name}/reconnect` 只重连该 server。请求期间收到的 `notifications/tools/list_changed` 会刷新该 server 的路由。
- MCP 工具定义属于静态工具列表前缀。配置变更与重连只影响新连接，已建立会话保留旧工具代际，除非模型主动激活 deferred 工具。
- Android 上的 stdio server 运行在已安装的 Linux 运行时内（`spawn_linux_mcp_stdio`，独立长驻通道，不占用 shell 的 2 并发队列）。运行时不可用时报告 `runtime-not-ready` 错误。
- ACP 会话在 `[acp].allow_client_mcp = true` 时复用同一份客户端实现（`crates/clawseed-acp/src/mcp.rs`）。

## ACP Agent 后端（dsh-Go 桌面版）

除了 HTTP/WebSocket Gateway，ClawSeed 还可以作为 stdio Agent Client Protocol v1
服务端（`clawseed acp`）运行，供 dsh-Go 等桌面客户端调用。`clawseed-acp` crate
通过 Cargo feature `acp` 编入二进制，启动时不会启动 Gateway；桌面客户端将
`clawseed acp` 作为子进程启动，并通过 stdin/stdout 交换 JSON-RPC 2.0 消息。

- `clawseed-acp` 复用 `Agent::from_config_with_registry()` 以及同一套 Provider、
  Memory、工具注册表、Hook 和 `SecurityPolicy`；每个 ACP 会话对应隔离的
  Agent/会话状态，结构化历史与媒体持久化在工作区 `acp/` 目录下。
- 启动时 dsh-Go 会将绑定的模型通道以 `OPENAI_*`、`ANTHROPIC_*` 或 `GEMINI_*`
  环境变量注入进程。ClawSeed 按 `CLAWSEED_* > dsh-Go 环境变量 > clawseed.toml`
  的优先级解析配置，并将 `deepseek-flash[1m]` 等 dsh-Go 上下文后缀规范化为 API
  模型名，同时保留隐含的上下文窗口。
- 适配器实现会话生命周期（`new`、`resume`、`load`、`list`、`delete`、
  `close`）、助手/工具流式更新、Shell 实时进度、带会话级记忆的权限请求、模型与
  `thought_level` 配置项、图片与 resource 提示、完整 `stopReason` 映射，以及
  结构化脱敏错误。结构化历史恢复会保持 Provider 可见的 prompt 前缀字节稳定，
  以维持 prompt cache 命中。
- 客户端文件系统/终端桥接和客户端提供的 stdio MCP server 通过
  `[acp].allow_client_fs`、`[acp].allow_client_terminal`、
  `[acp].allow_client_mcp` 显式开启（默认均为 false）。启用后通过 ACP
  server→client 请求路由，并继续受 Agent 安全策略与 Hook 约束。
- 在 Windows 上，`HostShellExecutor` 使用 `platform/windows.rs`：依次选择 Git
  Bash、`pwsh`、Windows PowerShell、`cmd.exe`，关闭 stdin、限制输出大小、流式
  上报累计进度，并将子进程加入设置了 `KILL_ON_JOB_CLOSE` 的 Job Object，使超时、
  取消或 ACP 进程退出时终止整个子进程树（失败时回退 `taskkill /T /F`）。

安装和客户端配置详见[面向 dsh-Go 桌面版的 ACP Agent](acp-agent.md)。

## 运行时初始化链路

从入口到运行中 Agent 的初始化流程：

```
CLI (clawseed/src/main.rs)
  └→ Gateway: run_gateway() (clawseed-gateway/src/lib.rs)
       ├─ 创建 AppState，包含共享 provider、memory、observer、model、temperature、shared_builtin_tools、tool_registry
       └─ 每个 WebSocket 连接 (clawseed-gateway/src/ws.rs):
            ├─ Agent::from_config_with_shared_components_and_sources() — 复用共享组件
            │    ├─ 复用 state.provider、state.mem、state.observer、state.model、state.temperature、state.shared_builtin_tools
            │    ├─ 创建连接级 hooks、dispatcher、skill index；BuiltIn 工具使用共享 Arc 实例
            │    └─ Agent::builder().build() — 创建 Agent 本地 tool_registry（共享工具对象、连接级过滤）
            ├─ 远程工具：注册到共享注册表 + 注入 Agent
            └─ 消息循环：agent.chat() / agent.run()

Webhook (clawseed-gateway/src/handlers.rs)
  └→ Agent::from_config_with_shared_components_and_sources() — 同一套共享组件，每请求独立 Agent

Chat 模式 (clawseed/src/main.rs)
  └→ 直接 Agent::from_config() — 创建自己的 provider/memory，无网关层
```

## Provider 工厂机制

Provider 通过 `ProviderFactory` trait + `ProviderFactoryRegistry` 注册：

```rust
// 自定义 Provider 工厂
impl ProviderFactory for MyFactory {
    fn name(&self) -> &str { "my-provider" }
    fn aliases(&self) -> &[&str] { &["my-alias"] }
    fn create(&self, name: &str, api_key: Option<&str>,
              base_url: Option<&str>, options: &ProviderRuntimeOptions
    ) -> Result<Box<dyn Provider>> { /* ... */ }
}

// 注册到 registry
let mut reg = ProviderFactoryRegistry::new();
reg.register(MyFactory);

// 使用自定义 registry 创建 Agent
Agent::from_config_with_registry(&config, Some(Arc::new(reg))).await?;
```

替代了原来 300+ 行的 match 链，Android/嵌入式场景可传入最小化的 provider 集合。

## 安全模型

- **自主等级**：`None`（无，全部需审批）/ `ReadOnly`（只读，写入需审批）/ `Full`（完全权限）
- **SecurityPolicy**：作为 Hook 注入，实现 `Hook` trait 在工具执行前全局拦截（检查自主等级、速率限制、命令白名单、路径守卫），始终作为管线的第一个 Hook
- **命令白名单**：`allowed_commands` 验证 shell 命令
- **路径守卫**：阻止访问敏感路径（`/etc/passwd`、`/root/.ssh` 等）
- **速率限制**：`max_actions_per_hour` 限制每会话操作数
- **Hook 管线**：`Hook::before_tool_call()` 可取消或修改任何工具调用；SecurityPolicy 始终作为管线的第一个 Hook
- **工具过滤**：`allowed_tools` / `denied_tools` glob 模式过滤，`mcp_tool_filters` 按 MCP 服务器过滤

## 会话历史管理

每次 agent turn 都会向对话历史（`Vec<ChatMessage>`）追加消息，并在每次请求时发送给 LLM。无限增长的历史会导致 token 溢出和成本失控，因此 agent 会自动裁剪：

- **`trim_history()`** — 旧版按消息数裁剪。没有 `max_history` 配置字段；上限为 `max_tool_iterations * 4`（默认 25 × 4 = 100 条）。超过上限时删除最早的非 system 消息，始终保留 system 消息，并避免让历史开头留下孤立的工具结果。当 `context_compaction_enabled`（默认 true）且配置了 `context_compaction_trigger_tokens` 或 `context_window_tokens` 时，这条按条数裁剪的路径被整体跳过，历史规模改由 token-aware compaction 管理
- **`prune_tool_result()`** — 在模型可见历史中按配置的头部/尾部 Unicode code point 保留量裁剪超大工具结果，插入 `[... N characters truncated ...]` 标记（默认阈值 8192、头部 4096、尾部 1024）；客户端仍可通过 turn 事件收到完整输出
- **`truncate_tool_result()`** — 按 Unicode code point 将文本截断到 `max_chars`，保留头部（2/3）和尾部（1/3），中间插入 `[... N characters truncated ...]` 标记
- **`estimate_history_tokens()`** — 按字符宽度估算 token（约 4 个 ASCII 字符或 1 个非 ASCII 字符为 1 token，每条消息再加 4），避免低估中文上下文
- **token-aware compaction（可选）** — 设置 `[agent]` 的 `context_compaction_enabled = true`，并配置 `context_window_tokens` 或 `context_compaction_trigger_tokens` 后，在达到阈值时把最早的对话按 chunk 做摘要，再保留最近消息原文。摘要以稳定的合成消息放在历史前缀中，避免每轮因为简单截断而让 provider cache 前缀整体失效。
- **map/reduce 摘要** — 超长历史先分块摘要，再按目标 token 数继续归并；摘要提示明确把历史当作数据，保留目标、决定、约束、事实、文件路径、工具结果和未解决问题。
- **请求态与持久化态分离** — 网关 SQLite 保留完整 `messages` transcript，另存 `session_compactions` 作为请求态摘要元数据；重连时恢复摘要和原始尾部，不破坏 UI 导出历史。

默认使用较保守的 128k token 回退上下文，并启用 compaction。Provider 渠道可配置 `context_window_tokens` 和按模型的 `model_context_windows`，有效窗口跟随当前选中的模型（包括会话中途切换模型）。对于明确支持更大窗口的模型，可以覆盖配置；例如 1M token 上下文：

```toml
[agent]
context_compaction_enabled = true
context_window_tokens = 1_000_000
context_compaction_threshold_percent = 80
context_compaction_target_tokens = 8_000
context_compaction_keep_recent_turns = 1
```

```
System prompt（始终保留）
  ↓
用户消息 ─→ LLM 响应 ─→ 工具结果 ─→ ...
  ↑                                      │
  └──── trim_history() 删除最早的消息 ───┘
```

这确保长时间运行的会话保持在 token 预算内，同时不丢失 system prompt。

## 记忆系统

历史（History）是发送给 LLM 的短期对话上下文；记忆（Memory）是跨会话持久化的长期知识存储。它们服务于不同目的：

| | 历史（History） | 记忆（Memory） |
|---|---------|--------|
| **范围** | 当前会话 | 跨会话，持久化 |
| **存储** | 内存 `Vec<ChatMessage>` | SQLite 数据库 |
| **生命周期** | 会话结束时清除 | 重启后依然存在 |
| **访问方式** | 自动（每轮发送给 LLM） | 显式（工具调用 `memory.recall()`） |
| **内容** | 完整对话文本 | 带元数据的结构化条目 |

记忆由 `clawseed-memory` 实现，遵循 `clawseed-api` 中的 `Memory` trait：

```
┌─────────────────────────────────────┐
│            Memory trait              │
│  store / recall / get / list /      │
│  forget / count / health_check      │
└─────────────┬───────────────────────┘
              │
     ┌────────┴────────┐
     │                  │
┌────┴─────┐     ┌─────┴──────┐
│SqliteMemory│    │ NoneMemory │
│  (默认)    │    │  (兜底)    │
└────┬──────┘    └────────────┘
     │
┌────┴──────────────────────────────┐
│            检索引擎                │
│  ┌──────────────┐ ┌─────────────┐ │
│  │  向量相似度   │ │  BM25 关键词│ │
│  │  (embedding) │ │    搜索     │ │
│  └──────┬───────┘ └──────┬──────┘ │
│         └────┬───────────┘        │
│              ↓                     │
│         混合排序 (Hybrid)          │
└────────────────────────────────────┘
```

核心特性：
- **混合检索**：向量相似度（语义）与 BM25（关键词）加权融合，由 `SearchMode` 枚举控制（`Hybrid` / `Embedding` / `Bm25`）
- **记忆分类**：`Core`（持久化知识）、`Daily`（临时信息）、`Conversation`（对话上下文）、`Custom(String)`（用户自定义）
- **整合**：每次 agent turn 后的启发式两阶段提取——自动创建带时间戳的 Daily 条目，将高重要性内容（≥ 0.8）晋升为 Core 记忆
- **卫生**：基于节奏控制的定期清理（12 小时周期），修剪过期的 Conversation/Daily 条目；Core 记忆永不被修剪
- **快照**：将 Core 记忆导出到 `MEMORY_SNAPSHOT.md`，冷启动时若 `brain.db` 缺失可自动水合恢复
- **冲突检测**：基于词重叠的 Jaccard 相似度检测矛盾的 Core 条目，将较旧条目标记为 `[SUPERSEDED by 'newer_key']`
- **命名空间隔离**：`recall_namespaced()` 按命名空间过滤，支持多租户或按用户隔离
- **导出**：`export()` 配合 `ExportFilter` 支持按命名空间、会话、分类和时间范围过滤
- **优雅降级**：SQLite 初始化失败时使用 `NoneMemory` 作为无操作兜底——依赖记忆的工具直接跳过该功能

## 设计原则

1. **显式优于隐式** — `all_tools()` 列出每个工具，能力集一目了然
2. **声明式优于命令式** — 配置驱动组合，而非代码修改
3. **trait 在边界** — 核心依赖抽象，实现在外部
4. **优雅降级** — 缺少能力 → 工具跳过功能；内存失败 → NoneMemory 兜底；提供者不稳定 → ReliableProvider 重试

## Crate 一览

| Crate | 职责 | 依赖 api | 依赖 agent |
|-------|------|:---------:|:----------:|
| `clawseed-api` | 仅 trait 定义 | — | — |
| `clawseed-agent` | Agent 循环、Hook、调度、解析、运行时装配 | yes | — |
| `clawseed-tools` | 25+ 内置工具 | yes | no |
| `clawseed-providers` | LLM 提供商实现 | yes | no |
| `clawseed-memory` | SQLite 存储 + 向量搜索 | yes | no |
| `clawseed-config` | TOML 配置加载 | yes | no |
| `clawseed-gateway` | Axum HTTP/WS 服务器 + 远程工具桥 | yes | yes |
| `clawseed` | 二进制（CLI）；依赖 gateway/agent/config/api | yes | yes |
