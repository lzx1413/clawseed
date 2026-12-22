# ClawSeed MCP（Model Context Protocol）支持开发计划

> 状态：P1（核心运行时 + Gateway）与 P2 Android 管理 UI 已实现；Android stdio 长驻进程通道与 P3 待实施
> 日期：2026-12-22
> 范围：`clawseed-config`、`clawseed-agent`、`clawseed-acp`、`clawseed-gateway`、Android 客户端
> 参考项目：本地 `work_dirs/dsh-Go`（DeepSeek Harness 手机应用）
> 许可说明：dsh-Go 仓库为 AGPL-3.0。本计划只提炼其设计思路与交互契约，不复制其代码、配置文本或素材。
> 关联文档：[架构总览](../en/architecture.md)、[Agent 模块](../en/modules/agent.md)、[Tools 模块](../en/modules/tools.md)、[Config 模块](../en/modules/config.md)、[Gateway 模块](../en/modules/gateway.md)、[Android Demo](../en/android-demo.md)

## 1. 背景

### 1.1 现状

- `ToolSource::Mcp { server }` 枚举、`McpConfig` 配置结构、`mcp_tool_filters` 过滤能力已经存在。
- `crates/clawseed-agent/src/tools.rs` 中的 `McpRegistry`、`DeferredMcpToolSet`、`McpToolWrapper`、`ToolSearchTool` 全部是 stub：`McpRegistry::connect_all()` 直接返回 `"MCP support is not implemented in this build"`，gateway 捕获后记录日志并跳过注册。
- `crates/clawseed-acp/src/mcp.rs` 已有一个最小可用的 stdio MCP 客户端（握手、`tools/list`、`tools/call`），仅在 ACP 模式下由 `[acp].allow_client_mcp = true` 开启，用于连接 ACP 客户端传入的 `mcpServers`。
- `McpConfig.servers` 当前类型为 `Vec<Config>`（`crates/clawseed-config/src/schema/mod.rs`），递归引用完整配置，无法表达 MCP server 字段，需要替换为专用结构。
- Android 端已有独立的跨应用工具通道（CETP ContentProvider）与 WebSocket remote tools，不需要通过 MCP 反向暴露设备工具。

### 1.2 参考 dsh-Go 的做法

| 层 | dsh-Go 的做法 | 对 ClawSeed 的启示 |
|---|---|---|
| 核心运行时 | 引擎插件 `@deepseek-ai/dsh-mcp-client` 实现 MCP 客户端，支持 `stdio` 与 `streamable-http`；每个 server 一条配置（`serverName`、`command/args/env/cwd` 或 `url/headers`、`toolCallTimeoutMs`、`failOnStartupError`、`reconnect`）；工具命名为 `mcp__<server>__<tool>` 并挂到根作用域；`dsh-mcp-resources` 提供 `list_mcp_resources` / `read_mcp_resource` 并按 agent scope 隔离 | ClawSeed 是 Rust 单体运行时，直接把协议客户端内置到核心，不需要插件配置层；沿用 `mcp__<server>__<tool>` 命名；复用 ACP 已有实现 |
| Gateway / 桥 | `dsh-go-bridge` 的 `/dsh-go/v1/plugin-config` 包装 `ConfigEditor`：目录、按条目读 schema、带 `revision` 写入并落盘 profile YAML、失败回滚、稳定错误码；密钥不落 YAML，走独立 `credentials/*` 接口 | ClawSeed 的 gateway 提供 MCP server 管理 API；写入配置后刷新连接；密钥只写不读；返回稳定错误码 |
| Android App | 手机工具由 App 侧 Kotlin 实现为 MCP server，通过 `relay.cjs` + abstract unix socket / loopback TCP 接入引擎，启动时用 `--patch` 挂 `serverName=phone`；stdio MCP 运行在 PRoot Linux rootfs 内；鸿蒙无法 spawn 时明确报 `ERR_OHOS_NO_SPAWN` 并提示改用 streamable-http；UI 对 `mcp__*` 工具用通用工具行；审批、任务绑定、取消由原生安全闸门负责；凭据只在主机配置中，不进模型上下文 | ClawSeed Android 已有 CETP/remote tools，只需作为 MCP client 连接外部 server；HTTP transport 可直接用；stdio 子进程依赖 tawcroot/PRoot Linux 运行时，运行时就绪时通过长驻进程通道启动，否则明确报错并提示 HTTP |

dsh-Go 把手机工具做成 MCP server 是因为其引擎只有 MCP 这个工具扩展入口；ClawSeed 已有 CETP 与 WebSocket remote tools，**不做反向 MCP server**，避免重复通道。

## 2. 目标与非目标

### 2.1 目标

1. 核心运行时支持连接外部 MCP server，发现并调用 tools，工具进入现有 `ToolRegistry`、Hooks、审批与 `SecurityPolicy` 流程。
2. 支持两种 transport：
   - `stdio`：按行分隔 JSON-RPC 2.0，管理子进程生命周期；
   - `streamable-http`：HTTP POST JSON-RPC，处理 `Mcp-Session-Id`，按 `Accept` 解析 JSON 或 SSE 响应。
3. 工具统一命名为 `mcp__<server>__<tool>`，与 ACP 现有实现、dsh-Go 一致。
4. Gateway 暴露带鉴权的 MCP server 管理 API；`/api/tools` 正确展示 MCP 工具；每个连接创建的 Agent 都能实际调用 MCP 工具。
5. Android App 设置页可以管理 MCP server（列表、开关、增删改、测试连接、查看工具与错误），密钥只写不读。
6. ACP 与核心运行时共用同一份 MCP 客户端实现，删除重复代码。
7. 不破坏提示词缓存不变量与上下文预算约束。

### 2.2 非目标（首期）

- 不实现 ClawSeed 作为 MCP server 对外暴露工具。
- 不支持 MCP `prompts`；`resources` 作为后续阶段（P3）。
- 不做 WebSocket/SSE 服务端推送的完整实现（`notifications/tools/list_changed` 可记录并提示重连，不中途改变当前会话工具集）。
- 不做 MCP OAuth 授权流程；首期只支持静态 `headers` / `env` 及外部环境变量。
- 不实现插件市场或远程 MCP server 目录。

## 3. 架构与关键决策

### 3.1 模块边界

- MCP 协议客户端放在 `crates/clawseed-agent/src/mcp/`，依赖 `clawseed-api` 与 `clawseed-config`，不反向依赖 gateway/acp。
- `clawseed-acp` 已依赖 `clawseed-agent`，改为调用公共实现，保留 `[acp].allow_client_mcp` 开关与 ACP 会话级生命周期语义。
- Gateway 通过 `AppState` 持有共享 `McpManager`；每个 WebSocket 连接创建的 Agent 复用共享的 `Arc<dyn Tool>` wrapper，与 BuiltIn 工具共享方式一致。
- 保持单向依赖：`clawseed-api <- agent <- tools/providers/memory <- gateway <- binary`。

### 3.2 配置结构（`clawseed-config`）

将 `McpConfig.servers` 从 `Vec<Config>` 改为 `Vec<McpServerConfig>`：

```toml
[mcp]
enabled = true
deferred_loading = false

[[mcp.servers]]
name = "github"
enabled = true
transport = "stdio"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]
cwd = "/path/to/workspace"          # 可选
tool_call_timeout_ms = 60000        # 可选，默认 60000
fail_on_startup_error = false       # 可选，默认 false（可选 server 失败不影响启动）
env = { GITHUB_TOKEN = "..." }      # 密钥字段，只写不读

[[mcp.servers]]
name = "docs"
enabled = true
transport = "streamable-http"
url = "https://example.com/mcp"
headers = { Authorization = "Bearer ..." }

[mcp.servers.reconnect]
enabled = true
initial_delay_ms = 1000
max_delay_ms = 30000
```

字段约束：

- `name`：非空，仅允许 `[A-Za-z0-9_-]`，用于工具名前缀；重名拒绝。
- `transport` 必填，值 `stdio` 或 `streamable-http`；按 transport 校验必填字段。
- 保留现有 `mcp_tool_filters` 按 server 过滤传给模型的工具；`allowed_tools` / `denied_tools` 仍作为最终过滤器。
- 兼容旧的 `[mcp]` 配置：解析失败时给出明确错误，不做静默忽略。

### 3.3 核心运行时（`clawseed-agent/src/mcp/`）

#### 3.3.1 客户端

- `client.rs`：JSON-RPC 2.0 请求/响应与通知。
  - 请求 id 递增，支持多个 in-flight 请求；reader 任务按 id 分发响应，处理服务端 ping/notification。
  - 错误分类：连接失败、超时、协议错误、MCP 工具错误（`result.isError = true`）、服务端关闭。
- `transport/stdio.rs`：
  - 从 `McpServerSpec` 启动子进程；stdin/stdout 按行分帧；stderr 有界采集用于诊断。
  - 子进程随连接 drop 终止（kill + wait），避免孤儿进程。
  - Android 上由 gateway 传入的启动器（Linux 运行时长驻进程通道）执行，不直接 `Command::new` 宿主环境。
- `transport/http.rs`：
  - 使用现有 workspace `reqwest`（`json`、`rustls-tls`、`stream`）。
  - `initialize` 后记录 `Mcp-Session-Id` 并在后续请求回传；`Mcp-Protocol-Version` 头按协议版本发送。
  - `Accept: application/json, text/event-stream`；响应为 SSE 时解析 `data:` 事件直到匹配 id 的响应。
  - 超时、连接错误、非 2xx 状态属于可诊断失败；`headers` 不进入日志。
- 握手与工具发现：
  - `initialize`（协议版本 2024-11-05 或服务端协商版本，读取 `capabilities.tools`）→ `notifications/initialized` → `tools/list` 分页收集 → 建立 `McpServerInfo`。
  - 无 tools 能力的 server 连接成功但不注册工具，状态可查询。
- 工具调用：
  - 由 `McpToolWrapper` 转发 `tools/call`，参数透传 JSON schema。
  - 结果映射：`content` 中 text 拼接为 `ToolResult.output`；image 通过会话 `MediaAdmitter` 入库为 `MediaRef`（无媒体存储时返回明确错误，不把 base64 塞进 `output`）；`isError = true` 映射为 `success = false` 与 `error`；文本总量有上限（如 256 KiB），超出截断并标注。
  - 工具调用取消/超时：超时返回稳定错误；连接断开时 in-flight 请求全部失败，不静默挂起。

#### 3.3.2 注册表与命名

- `McpRegistry::connect_all`：按配置并发连接各 server，记录每个 server 的状态（`connected` / `failed` / `disabled`）与 `last_error`。
- 工具名：`mcp__{server}__{tool}`；对超长或非法字符进行规范化并在冲突时报错。
- `McpRegistry` 提供 `tool_names()`、`get_tool_def()`、`call_tool()`、`server_statuses()`、`server_count()`。
- `McpToolWrapper::new` 持有 server/原始工具名/连接句柄，`Tool::spec()` 返回完整命名与描述，`execute()` 走连接调用。
- 过滤：
  - 连接成功后在注册阶段应用 `mcp_tool_filters`（支持 glob），被过滤工具不注册也不出现在 `/api/tools`。
  - 与现有 `allowed_tools` / `denied_tools` 叠加，拒绝优先。
- `DeferredMcpToolSet` / `ToolSearchTool`：首期实现基本可用版（工具定义按需激活，未激活时只暴露 `tool_search`），若时间不足可在 P1 保留为可选并关闭 `deferred_loading` 默认值，不暴露半成品行为。

#### 3.3.3 接入 Agent 与 Gateway 共享

- `Agent::from_config_with_shared_components*` 路径增加 MCP 工具注入，使用共享 `Arc<dyn Tool>` 注册进每个连接的 Agent registry，`ToolSource::Mcp { server }`。
- Gateway `/api/tools` 从共享 registry 读取，确保与 per-connection Agent 看到的工具一致；修复当前“MCP 只进共享 registry、Agent 无法调用”的问题。
- 所有 MCP 工具调用继续经过现有 HookRunner、审批（`AskUser`/权限 gate）与 `SecurityPolicy`，不新增旁路。
- MCP 工具与内置工具、插件工具重名时按现有 registry 规则处理（拒绝覆盖或按既有源优先级），并在启动日志中明确说明。

#### 3.3.4 ACP 复用

- `clawseed-acp/src/mcp.rs` 的 stdio 连接、握手、`tools/call` 改为调用 `clawseed-agent::mcp` 公共客户端。
- 保持现有行为：`allow_client_mcp` 默认 `false`；连接在会话生命周期内有效，会话结束/drop 时终止子进程；MCP 工具仍走 ACP 审批 gate。

### 3.4 Gateway（`clawseed-gateway`）

#### 3.4.1 共享状态

- `AppState` 新增 `mcp_manager: Arc<McpManager>`：持有各 server 连接、状态、当前工具定义与配置快照。
- 启动时按 `config.mcp` 初始化；`fail_on_startup_error = false` 的 server 失败只记录状态，不影响 gateway 启动；`fail_on_startup_error = true` 的记录致命状态。
- 工具集按 generation 管理：配置变更/重连成功后 bump generation；新连接/新会话使用最新工具集，已建立会话不中途改写工具前缀。

#### 3.4.2 REST API

带鉴权（复用 `require_auth`），风格对齐现有 `/api/plugins`、`/api/providers`：

| 路由 | 说明 |
|---|---|
| `GET /api/mcp/servers` | 列出 server：`name`、`enabled`、`transport`、`status`、`tool_count`、`last_error`；`env`/`headers` 仅返回 `configured: true/false`，不回显值 |
| `POST /api/mcp/servers` | 新增并校验配置，写入配置文件，尝试连接；返回状态与工具列表摘要 |
| `PUT /api/mcp/servers/{name}` | 修改配置，写入并重建该 server 连接；写入失败保持旧配置 |
| `DELETE /api/mcp/servers/{name}` | 删除配置并断开连接、注销该 server 工具 |
| `POST /api/mcp/servers/{name}/reconnect` | 断开并重连单个 server |
| `POST /api/mcp/reload` | 重新读取配置并刷新所有 server |

错误响应使用稳定 code，例如 `invalid-config`、`connect-failed`、`duplicate-name`、`not-found`、`write-failed`；错误信息不包含密钥值。

`/api/tools` 中 MCP 工具显示 `source_type = "mcp"`、`source = <server>`（沿用 `api/providers.rs` 现有 `ToolSource` 映射）。

#### 3.4.3 提示词缓存与上下文成本

- MCP 工具定义属于静态工具列表前缀：连接/配置变更只作用于新连接和新会话，不在回合中修改工具集，不重建系统提示词、不重写历史。
- 稳态成本：每个启用工具的定义只在 tools 列表中出现一次（位于可缓存前缀）；每次工具调用新增的结果只在历史尾部追加。
- 变更成本：新增/删除/重连 server 导致工具列表变化，属于有意的前缀失效事件，仅影响之后的新请求/新会话，需在实现报告中给出 token 估算。
- `deferred_loading` 用于工具较多时减少上下文占用（先加载搜索工具，按需激活）。
- 回归测试沿用现有 `system_sha` 不变、历史前缀一致、`cache_hit_ratio` / `cached_input_tokens` 检查。

### 3.5 Android App

#### 3.5.1 设置界面

- 设置页新增「MCP 服务器」入口（放在工具/扩展相关分组），列表显示名称、transport、连接状态、工具数量、错误摘要。
- 新增/编辑表单按 transport 切换字段：
  - stdio：`command`、`args`、`cwd`、`env`；
  - streamable-http：`url`、`headers`；
  - 通用：`name`、`enabled`、`tool_call_timeout_ms`、`fail_on_startup_error`。
- 支持「测试连接」、启停、删除、重连；工具列表按 server 展开，工具名显示 `mcp__server__tool`（可同时展示去掉前缀的简短名）。
- 密钥字段只写不读：已配置显示「已设置」，编辑时不回显明文；接口返回不含值。
- 文案同步更新中英文资源；遵循现有 Compose 页面与 `GatewayClient` REST 调用模式。

#### 3.5.2 transport 差异

- **streamable-http**：P2 首期直接支持，gateway 进程具备网络权限。
- **stdio**：
  - 桌面/CLI：直接由宿主启动子进程。
  - Android：MCP server 可执行文件通常只存在于 tawcroot/PRoot Linux 运行时内。需要为 Linux 运行时增加长驻进程通道（独立于现有 shell 的 2 并发队列与超时取消逻辑），在运行时就绪时通过该通道启动并维持 stdio 管道。
  - 在长驻通道完成前，Android 上配置 stdio server 必须返回明确错误（如 `runtime-not-ready` / `stdio-unsupported`），并提示改用 streamable-http，不静默失败、不假装连接成功（参考 dsh-Go 的 `ERR_OHOS_NO_SPAWN` 策略）。

#### 3.5.3 工具展示与安全

- 工具列表/聊天工具行对 `mcp__*` 使用通用工具样式与插件类图标，按 server 分组。
- 审批弹窗展示完整工具名（含 server）与参数；交互/停止/取消与现有会话取消机制绑定，取消时终止 in-flight MCP 调用。
- MCP 工具调用与内置工具一样经过安全策略与审批；不在模型上下文中注入 token 等密钥。
- 不新增反向 MCP server：Android 设备侧工具继续通过 CETP / WebSocket remote tools 提供。

## 4. 分阶段实施

### P1：核心运行时 + Gateway 基础

1. `clawseed-config`：新增 `McpServerConfig`、`McpTransport`、`ReconnectPolicy`，替换 `McpConfig.servers` 类型，补序列化/校验单测。
2. `clawseed-agent/src/mcp/`：实现 stdio 与 streamable-http 客户端、握手、工具发现、调用、结果映射、错误分类。
3. 实现 `McpRegistry`、`McpToolWrapper`、`DeferredMcpToolSet` / `ToolSearchTool`（按优先级）；替换 `tools.rs` stub。
4. Agent 与 gateway 接入：共享 registry 与 per-connection Agent 均注册 MCP 工具 `ToolSource::Mcp`，应用 `mcp_tool_filters`。
5. ACP 复用公共客户端，保持现有行为与测试。
6. Gateway MCP API（列表、增删改、重连、reload）与 `/api/tools` source 展示。
7. 测试：
   - 单测：HTTP JSON 与 SSE 响应、stdio 分帧、超时、进程退出、结果映射、命名与过滤、配置校验。
   - 集成测试：mock stdio MCP server + mock HTTP MCP server（含工具调用、错误、取消）。
   - 缓存/上下文回归：MCP 工具存在时 `system_sha` 跨回合/恢复不变、历史前缀一致、稳态无额外注入、工具结果只追加。
   - 认证/脱敏测试：管理 API 不回显密钥，无鉴权拒绝。
8. 文档更新：架构、agent/tools/config/gateway 模块文档的 MCP 状态说明。

### P2：Android App 与运行时

1. Android 设置页 MCP server 管理（HTTP 首期，stdio 按运行时能力开放）+ 测试。
2. 为 tawcroot/PRoot 运行时增加长驻进程通道并接入 stdio MCP 启动（若本阶段不做，则明确禁用并提示 HTTP）。
3. Android 工具展示、审批与取消联动。
4. 真机/模拟器验证清单：HTTP 连接、stdio（运行时就绪/未就绪）、错误状态展示、密钥不回显、会话取消、缓存命中指标。

### P3：扩展能力

- MCP `resources`（`resources/list`、`resources/read`、模板）与对应工具。
- 连接健康检查、`notifications/tools/list_changed` 处理策略。
- 按 server/工具的权限配置 UI（复用 `mcp_tool_filters`）。
- deferred loading 的搜索体验优化与工具数量上限策略。

## 5. 测试与验证计划

| 维度 | 验证项 |
|---|---|
| 协议 | stdio JSON-RPC 按行分帧；streamable-http JSON 与 SSE 响应；`initialize`/`tools/list` 分页/`tools/call`/错误与超时 |
| 生命周期 | 子进程 drop/kill；重连；启动失败按 `fail_on_startup_error` 处理；会话取消终止 in-flight 调用 |
| 安全 | 工具调用走 hooks/审批/`SecurityPolicy`；API 鉴权；密钥脱敏；日志不输出 headers/env |
| 缓存 | `system_sha` 跨回合与 resume 不变；MCP 工具配置变更仅影响新会话；上下文增量只追加工具结果 |
| Gateway | CRUD 持久化、校验失败不落盘、`/api/tools` 与 Agent 工具一致、`mcp_tool_filters` 生效 |
| Android | 设置页增删改/测试连接/状态展示；中英文文案；HTTP 可用；stdio 在运行时就绪/未就绪时行为明确；任务取消与审批 |

## 6. 待确认事项

1. 实施顺序是否按 P1 → P2 → P3，先完成核心运行时与 Gateway，再做 Android UI？
2. Android 的 stdio MCP 是否本期一起做（需要给 Linux 运行时增加长驻进程通道），还是首期只支持 streamable-http，桌面端支持 stdio，Android 阶段再补？
3. `resources` / `prompts` 是否本期需要，还是首期只做 tools？
4. 是否确认不做反向能力（ClawSeed 作为 MCP server 对外暴露工具）？
5. `fail_on_startup_error` 的默认值是否按 dsh-Go 默认非致命（false），以及 MCP 工具与内置工具重名时的处理策略。
