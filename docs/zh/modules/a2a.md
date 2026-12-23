# clawseed-a2a — Agent2Agent (A2A) 客户端与服务端

## 概述

`clawseed-a2a` 实现了 ClawSeed 的 A2A v1 协议契约，并通过可选的
Agent2Agent 边界暴露 ClawSeed Agent。

A2A 属于 **Agent ↔ Agent** 层，与 ClawSeed 的其他协议相互独立：

| 边界 | 协议 |
|---|---|
| Agent ↔ Agent | **A2A v1**（HTTP 上的 JSON-RPC + SSE） |
| 编辑器/客户端 ↔ 编码 Agent | [ACP](https://agentclientprotocol.com/) |
| Agent ↔ 本地工具/系统 | CETP、MCP、内置工具 |

默认 workspace 构建不会编译 A2A 支持；它由 `a2a` Cargo feature 控制，并在配置中默认关闭：

```toml
[a2a]
enabled = false
```

相关文档：[架构](../architecture.md)、[Gateway](gateway.md)、[Tools](tools.md)、
[配置](config.md)、[编译与测试](../build-and-test.md)。

## Feature 与构建

| Crate | Feature | 默认 | 说明 |
|---|---|---|---|
| `clawseed` | `a2a` | 否 | 启用 `a2a-serve` 子命令及 A2A feature 链 |
| `clawseed-agent` | `a2a` | 否 | 将 `a2a` 传递给 `clawseed-tools` |
| `clawseed-gateway` | `a2a` | 否 | 启用 A2A Server 模块和 `clawseed-a2a` 依赖 |
| `clawseed-tools` | `a2a` | 否 | 在 `[a2a].enabled = true` 时注册 A2A 工具 |

常用检查与构建命令：

```bash
cargo check -p clawseed --locked --no-default-features --features a2a
cargo check -p clawseed --locked --no-default-features --features acp,a2a
cargo test -p clawseed-a2a --locked
cargo test -p clawseed-gateway --features a2a --test a2a_e2e --locked
```

Android 构建脚本默认使用 `android,local-embedding,a2a`；Windows 构建脚本和
Windows CI job 使用 `acp,a2a`。

## 配置（`[a2a]`）

```toml
[a2a]
enabled = true
default_timeout_secs = 60
max_concurrent_tasks = 2
max_delegation_depth = 1
max_artifact_bytes = 10485760
max_response_bytes = 2000000
allowed_domains = []                  # 空表示允许任意 http(s) 主机
# allow_private_hosts 仅为配置兼容保留，不再参与访问限制

[[a2a.agents]]
id = "windows-clawseed"
name = "Windows ClawSeed"
agent_card_url = "http://127.0.0.1:18080"
trust_level = "personal"              # personal | organization | public
allowed_skills = ["assistant"]        # 空列表拒绝全部；"*" 允许全部
auth_profile = "windows-bearer"
max_task_secs = 900

[a2a.auth_profiles.windows-bearer]
kind = "bearer"                       # bearer | api_key
token_env = "CLAWSEED_A2A_TOKEN"      # 仅引用密钥，不写明文
# header = "X-API-Key"                # kind = "api_key" 时可选

[a2a.server]
name = "ClawSeed Agent"
description = "Local ClawSeed agent runtime exposed over A2A"
# public_url = "https://win.example/a2a"  # 可选；CLI --public-url 优先
# token_env = "CLAWSEED_A2A_TOKEN"        # 可选；CLI --token-env 优先
max_concurrent_tasks = 2                  # 超出上限的新任务返回 -32000
max_task_secs = 900                       # 单任务执行超时
max_request_bytes = 2000000               # JSON-RPC 请求体上限（超出返回 413）
task_retention_days = 7                   # 启动时清理终态任务的保留天数

[[a2a.server.skills]]
id = "assistant"
name = "ClawSeed Agent"
description = "Run a task with the local ClawSeed agent."

[[a2a.server.skills]]
id = "code_edit"
name = "Code Editing"
description = "Edit files in the project workspace"
handler = "local_agent"             # 可选；目前仅支持 local_agent
persona = "coder"                   # 执行时解析 ClawSeed Persona
workspace = "projects/demo"         # 工作区相对目录（禁止绝对路径/..）
allowed_tools = ["file_read", "file_edit"]  # 可选工具白名单收窄
denied_tools = ["web_search"]               # 可选追加拒绝工具
```

- `agent_card_url` 可以是完整的 `.json` Agent Card 地址，也可以填写基础 URL，
  此时会解析为 `/.well-known/agent-card.json`。
- 密钥从 `token_env` 指定的环境变量读取，不写入日志或请求体。
- `allowed_skills` 是严格白名单：空列表拒绝全部远端 skill；`"*"` 允许 Agent Card
  中声明的全部 skill。
- `[a2a.server]` 配置 `a2a-serve` 发布的 Agent Card 和运行限制：`name`、
  `description`、可选 `public_url`/`token_env`、可选 `[[a2a.server.skills]]`，
  以及任务并发/超时/请求体限制（`max_concurrent_tasks`、`max_task_secs`、
  `max_request_bytes`）和 `task_retention_days`。skills 为空时
  发布默认 `assistant` skill；启动时会拒绝空 id/重复 id、不支持的 `handler`、不安全
  workspace 以及引用未知 Persona。
- Skill 执行画像：每个 A2A skill 可解析 ClawSeed `persona`、工作区相对的 `workspace`
  子目录，以及 `allowed_tools` / `denied_tools` 覆盖。服务端会把选中的 skill 归一化到
  `message.metadata.skill`（继续轮次继承原 skill），创建本地 Agent 前解析画像；Card
  未声明的 skill 返回 JSON-RPC `-32602`。skill `allowed_tools` 会收窄已有 persona/
  全局白名单，`denied_tools` 为追加拒绝。

## Agent Card

服务端发布 Agent Card 的路径：

```http
GET /.well-known/agent-card.json
```

Card 在运行时根据 `[a2a.server]` 和服务端状态生成：

- `supportedInterfaces`：指向配置的对外接口地址
  （`--public-url` > `[a2a.server].public_url` > 默认
  `http://<host>:<port>/a2a`）的 JSON-RPC `1.0` 接口；
- `capabilities`：`streaming = true`、`pushNotifications = false`；
- `skills`：配置的 `[[a2a.server.skills]]`，列表为空时使用默认 `assistant`
  skill；
- 配置了 Bearer token 时，`securitySchemes` 声明 `bearerAuth`
  （`httpAuthSecurityScheme`），`securityRequirements` 包含对应要求。

Agent Card 端点公开可读；`/a2a` RPC 端点可以通过 `--token-env` 或
`[a2a.server].token_env` 要求 Bearer 鉴权。如果消息 metadata 带 `skill` 字段，
服务端会用 `-32602 Invalid params` 拒绝未声明的 skill id。

客户端发现流程：

1. 解析 Card 地址并执行 URL 安全策略；
2. 拉取并校验必填字段、接口 URL、skill id 唯一性；
3. 在 `A2aClient` 内存中按配置的 agent id 缓存 Card；
4. 选择第一个 `protocolBinding` 为 `JSONRPC` 且 `protocolVersion` 与 `1.0`
   在 major/minor 上匹配的接口。

## A2A Server

服务端实现在 `clawseed-gateway`（`a2a_server`）中，通过 `a2a-serve` 子命令启动：

```bash
clawseed a2a-serve --config ~/.clawseed/clawseed.toml \
  --host 127.0.0.1 --port 18080 \
  --public-url http://127.0.0.1:18080/a2a \
  --token-env CLAWSEED_A2A_TOKEN
```

### Agent 管理 API（Gateway）

当 `clawseed gateway` 以 `a2a` feature 运行时，已认证客户端可以通过 Gateway
REST API 在运行时管理远端 Agent：

| 方法 | 路径 | 作用 |
|---|---|---|
| GET | `/api/a2a/agents` | 列出启用状态、Agent、鉴权档案名称和缓存的 Agent Card |
| POST | `/api/a2a/agents` | 拉取/校验远端 Card 并添加 Agent（`agent_card_url`，可选 `id`、`name`、`trust_level`、`allowed_skills`、`auth_profile`、`max_task_secs`） |
| PATCH | `/api/a2a/agents/{id}` | 更新名称、信任级别、允许的 skill、鉴权档案或最大任务时长 |
| POST | `/api/a2a/agents/{id}/refresh` | 刷新缓存的 Agent Card；失败时保留旧 Card 并记录 `last_error` |
| DELETE | `/api/a2a/agents/{id}` | 删除 Agent 及其缓存的 Agent Card |
| GET | `/api/a2a/tasks` | 列出持久化的本地委派任务；支持 `limit`、`offset`、`active`、`state`、`agent` 过滤，返回 `tasks`、`total`、`limit`、`offset` |
| GET | `/api/a2a/tasks/{id}` | 返回任务记录与事件日志（支持 `after_seq`） |
| POST | `/api/a2a/tasks/{id}/cancel` | 取消本地/远端任务 |
| POST | `/api/a2a/tasks/{id}/input` | 对 `input-required` 发送 `{message}`，对 `auth-required` 发送 `{auth_retry:true}` 重试 |
| POST | `/api/a2a/tasks/{id}/approve` | 批准处于 `needs_approval` 的任务并发送到远端；有审批记录时 body 为 `{nonce}` |
| POST | `/api/a2a/tasks/{id}/reject` | 拒绝处于 `needs_approval` 的任务（`{reason?, nonce?}`），不发送远端 |
| DELETE | `/api/a2a/tasks/{id}` | 删除一个终态本地任务及其事件（活跃任务 400，不存在 404） |
| POST | `/api/a2a/tasks` | 清理超过 N 天的终态本地任务（`{older_than_days?: number}`，默认 7） |

行为说明：

- 添加 Agent 时直接按配置的 URL 拉取 Agent Card，不再区分公网/私网主机；仅保留
  可选的 `allowed_domains` 过滤和云元数据地址拦截。
- Agent 配置保存到主 TOML 配置；缓存的 Agent Card 快照原子写入
  `<workspace>/gateway/a2a_cards.json`，服务重启后仍可读取。
- 每次变更都会根据新的 `[a2a]` 配置重建固定 A2A 工具，标记为
  `ToolSource::A2a`，替换共享工具包，递增 `tools_epoch`，并发布
  `a2a_tools_updated` 事件，使在线 WebSocket Agent 在下一个回合边界自动刷新。

### 路由

| 路由 | 方法 | 作用 |
|---|---|---|
| `/.well-known/agent-card.json` | GET | 公开 Agent Card |
| `/a2a` | POST | A2A JSON-RPC 2.0 端点 |

### JSON-RPC 方法

| 方法 | 作用 |
|---|---|
| `SendMessage` | 发送消息/任务并返回 Task |
| `SendStreamingMessage` | 同请求，返回 `text/event-stream` |
| `GetTask` | 查询任务，支持 `historyLength` |
| `ListTasks` | 按 `contextId`/`status` 过滤，`pageSize` 1..100 |
| `CancelTask` | 取消非终态任务 |
| `SubscribeToTask` | 订阅非终态任务的更新流 |

### 鉴权与绑定安全

- 如果 `--token-env` 指向非空环境变量，`/a2a` 要求
  `Authorization: Bearer <value>`；Agent Card 仍公开。
- 任意地址都可以无 token 绑定；绑定非回环地址且未配置 token 时仅记录警告。
  对外暴露时请使用防火墙/VPN ACL，或配置 `--token-env`。
- 将 `--host` 设置为客户端可达的 IP（如 `0.0.0.0`、局域网/VPN 地址），并可配置
  `--public-url` 让 Card 发布可达接口地址。

### 任务生命周期

`SendMessage` 创建任务（`SUBMITTED`），启动执行（`WORKING`），然后根据
`configuration.returnImmediately` 立即返回或在进入终态/中断态后返回。执行委托给
`A2aExecutor`；`LocalA2aExecutor` 使用服务端配置创建真实 ClawSeed `Agent`，并携带
任务取消令牌运行 `turn_streamed`。

- 成功时创建名为 `result` 的文本 artifact（如果执行器未返回 artifacts），并以
  `TASK_STATE_COMPLETED` 结束。
- 失败时以 `TASK_STATE_FAILED` 结束并返回安全的错误文本；详细 provider 错误只写入
  服务端日志。
- `CancelTask` 触发取消令牌并转为 `TASK_STATE_CANCELED`；之后执行器返回的结果不会
  覆盖终态。
- SSE 流发送 `task`、`statusUpdate`、`artifactUpdate` 类型的 JSON-RPC envelope，
  在终态状态更新后关闭。
- **持久化任务与幂等**：服务端任务保存到
  `<workspace>/gateway/a2a_server_tasks.db`。带相同
  `message.metadata.request_id`（或 `request.request_id`）的重复 `SendMessage`
  返回已有任务，不重复执行。服务重启后未完成任务会标记为
  `TASK_STATE_FAILED` 并附带重启说明；启动时清理超过 7 天的终态任务。
- **交互式继续**：`A2aExecutor` 可返回
  `A2aExecutionOutput.interrupted = Some(InputRequired | AuthRequired)` 暂停任务
  而不进入终态。后续携带相同 `message.task_id` 的 `SendMessage` 会沿用原
  `context_id` 恢复任务、追加历史并返回同一任务 id；对终态或仍在执行的任务
  继续发送会返回 `-32002`。
- **本地审批暂停**：带 `require_approval: true` 的 `a2a_call` 会创建
  `needs_approval` 状态的本地任务；任务附带 `ApprovalInfo` 审批记录（一次性
  `nonce`、可读 `action_summary`、15 分钟过期时间）。批准/拒绝必须匹配 nonce，并记录
  `decided_at_ms`/`decision`/`reason` 及追加事件；过期后转为 `expired`。批准按保存的
  原始消息与配置发送，拒绝不会联系远端。如果 Gateway 会话绑定了交互式审批器
  （WebSocket 聊天），`a2a_call` 会通过现有 `ask_user` confirm UI 询问用户：批准则
  在同一次工具调用内继续发送；拒绝则将任务标记为 rejected、返回 `policy_denied`
  且不联系远端；无法弹出交互时保持暂停，由任务卡片/API 审批流程处理。
- **任务结果回到聊天**：metadata 记录 `session_id`、`turn_id`、`tool_call_id`。
  后台任务（`return_immediately = true` 或 `require_approval = true`）在进入
  `waiting_input`、`needs_auth` 或终态时，会向关联会话注入一次、有界的 assistant
  通知和 v2 Markdown 卡片。注入通过 SQLite（`a2a_task_injections`）在观察器重试/重启
  间去重，以尾部 assistant 消息追加，不改写历史前缀，并只向该会话的 WebSocket 订阅者
  发布 `a2a_task_result`（以及 `a2a_task_update`）；Android 收到后刷新会话历史并渲染
  卡片。同步工具调用不会重复注入，因为工具结果已在同一轮返回给模型。
- **流式进度**：`A2aExecutor::execute_streaming` 接收
  `mpsc::Sender<A2aTaskProgress>`；`LocalA2aExecutor` 将 `TurnEvent` 文本增量
  节流为文本进度，并将工具调用/结果映射为结构化进度。服务端以
  `TaskStatusUpdateEvent.metadata.progress` 发送，任务保持 `WORKING`；最终状态和
  artifact 会被持久化。

### 服务端限制、分页、健康检查与优雅关闭

- `max_concurrent_tasks`：限制活跃（非终态）任务槽位；超限的新任务直接返回
  JSON-RPC `-32000`（server busy），不排队；任务进入终态后释放槽位。
- `max_task_secs`：执行超时后取消并标记 `TASK_STATE_FAILED`，附带超时说明。
- `max_request_bytes`：超大 JSON-RPC 请求体在解析前返回 HTTP 413。
- `ListTasks` 支持 `pageSize`（1..100）和 offset 风格
  `pageToken`/`nextPageToken` 分页，并返回准确 `totalSize`。
- `GET /health` 返回状态、活跃/总任务数、配置限制与关闭标志；
  `GET /metrics` 暴露 Prometheus 指标：请求数、RPC 错误数、总/活跃/终态任务数、
  最大并发限制和关闭标志。
- Ctrl-C/SIGTERM 触发优雅关闭：取消在途任务，把未完成任务标记为
  `TASK_STATE_FAILED`（`server shutting down`）并落盘，关闭 SSE 流并等待 HTTP
  优雅退出。
- `task_retention_days` 控制启动时终态任务的清理保留期。

## A2A Client

客户端位于 `clawseed-a2a` crate，由 `clawseed-tools` 中注册的工具使用。

### 协议行为

- 支持 `SendMessage`、`SendStreamingMessage`、`GetTask`、`ListTasks`、`CancelTask`、
  `SubscribeToTask`，使用 JSON-RPC 2.0 over HTTP + SSE。
- 请求携带 `A2A-Version: 1.0` 和 JSON-RPC 字段（`jsonrpc`、`id`、`method`、
  `params`）；如果选中的接口声明了 `tenant` 会自动注入。
- 流式响应解析 SSE `data:` 事件，支持多行 payload、注释行和跨 chunk 拼接；
  收到终态事件后关闭流。
- 错误映射为稳定类别（`auth`、`timeout`、`network`、`task_not_found`、
  `task_not_cancelable`、`version_unsupported`、`policy_denied`、`too_large`
  等）并带 `retryable` 标记。
- **本地持久化任务存储**：委派任务和追加式事件保存在
  `<workspace>/gateway/a2a_tasks.db`（`a2a_local_tasks`、
  `a2a_local_task_events`）。`a2a_call` 记录 `Draft -> Sending -> Running ->
  Completed/Failed/WaitingInput/NeedsAuth`，提供稳定 `request_id` 幂等键，并可通过
  远端 `task_id` 继续暂停的任务。每个任务保留最多 500 条事件；Gateway 启动时和清理
  API 会清理超过 7 天的终态任务；终态任务也可显式删除。工具上下文提供时，任务
  metadata 会记录 `session_id` / `turn_id`。
- **后台观察器**：非终态任务（例如 `return_immediately = true`）由按
  (store path, 本地 task id) 进程级去重的后台任务跟踪；优先使用
  `SubscribeToTask` SSE，失败/结束回退到 `GetTask` 轮询，持久化进度、artifact
  和终态；瞬时错误重试后仍失败才标记 failed。Gateway 观察器还会在事件通道广播
  `a2a_task_update`（`task` + `event`）；Android 客户端在 A2A 设置页轮询
  `/api/a2a/tasks` 显示任务卡片（进度、结果、错误、输入/鉴权/取消操作），并在
  后台为终态或需要用户操作的更新发送通知。

### 出站 URL 安全策略

每个目标 URL（Agent Card URL 与 RPC 接口 URL）都会校验：

- 只允许 `http`/`https`；不再区分公网/私网，任意配置主机都允许 HTTP；
- 始终拒绝云元数据主机；
- `allow_private_hosts` 已废弃，不再影响访问判断；
- `allowed_domains` 非空时可限制主机名（支持 `example.com`、`*.example.com`）；
- 限制重定向次数并按 `max_response_bytes` 限制响应大小；
- 网络可达范围与访问控制由部署方通过防火墙/网络策略和可选 Bearer 鉴权负责。

## 客户端注册的工具

当编译了 `a2a` feature、`[a2a].enabled = true` 且至少配置了一个 agent 时，
`clawseed-tools` 会按此顺序追加四个固定工具：

| 工具 | 说明 |
|---|---|
| `a2a_list_agents` | 列出已配置远端 Agent 的可用性、信任级别、允许的 skill 与 Card 摘要；可选 `agent` 查看详情、`refresh` 绕过 Card 缓存 |
| `a2a_call` | 按 `agent`/`skill`/`message` 委派任务；可选 `context_id`、`task_id`（继续）、`request_id`、`require_approval`、`return_immediately` |
| `a2a_task_status` | 按 `agent` + `task_id` 查询远端任务状态、消息与 artifacts |
| `a2a_task_cancel` | 请求取消远端任务 |

内置 `a2a-delegation` skill 会随其他内置 skill 一起播种，指导 Persona 何时委派、
如何查看 Agent/skill、如何写自包含的任务描述以及如何安全总结结果。

工具行为：

- `a2a_list_agents` 返回紧凑摘要而不是原始 Card JSON；不可达 Agent 会在列表中报告
  错误类别。
- `a2a_call` 发现/校验 Agent Card，执行 `allowed_skills` 白名单，注入 `skill` 和
  `request_id` metadata，并返回面向 LLM 的简洁任务摘要（状态、来源 Agent、skill、
  task/context id、不可信远端结果、artifacts）以及供 UI 渲染的 `presentation` v2
  Markdown block。
- 远端输出视为不可信数据；token 与完整 provider 错误不会出现在工具错误中。失败
  任务仍会在 `output` 中返回安全摘要，同时附带结构化错误载荷。
- 工具定义和顺序固定，不随远端 Agent Card 或 skill 变化，从而保持 provider 可见的
  工具前缀稳定，利于 prompt cache。启用 A2A 只增加这些固定工具定义到缓存前缀；
  每轮变更成本与 resume 成本均为 0，因为不会重写 system prompt 或历史消息。工具
  输出和 presentation 均受固定字符数上限约束。

## 测试

```bash
cargo test -p clawseed-a2a -p clawseed-config --locked
cargo test -p clawseed-gateway --features a2a --test a2a_e2e --locked
cargo test -p clawseed-tools --locked --features a2a \
  --lib registry::tests::a2a_tools_register_only_when_configured
./tools/ci-local.sh
```

`a2a_e2e` 覆盖真实 HTTP/SSE Client 对接 Axum Server、真实 `LocalA2aExecutor`
配合 mock OpenAI-compatible provider、任务管理、取消、订阅和 Bearer 鉴权。

跨端冒烟测试（Android 模拟器 ↔ Windows 桌面）：

1. 使用带 `a2a` feature 的 Android 内嵌库构建并安装 APK；
2. 运行 `clawseed.exe a2a-serve --config ... --host 127.0.0.1 --port 18080`；
3. 执行 `adb reverse tcp:18080 tcp:18080`；
4. Android 配置 `[a2a]` agent：
   `agent_card_url = "http://127.0.0.1:18080"`、`allowed_skills = ["assistant"]`；
5. 在聊天中（或通过内嵌 gateway）触发 `a2a_call`。

Windows Server 会执行真实 ClawSeed Agent，因此需要可用的 LLM provider 凭证
（或无鉴权的本地/mock provider）。没有有效凭证时 A2A 任务会返回
`TASK_STATE_FAILED`。

## 当前限制

M2 已收口：持久化任务存储、长任务跟踪、交互式继续、流式进度、绑定审批、任务结果回聊天、
Android 任务卡片与通知均已实现。剩余 M3 工作：

- 已支持按 skill 路由到 persona/workspace/工具画像（`local_agent`），以及服务端
  并发/超时/请求体限制、ListTasks 分页、health/metrics 和优雅关闭；额外 handler
  （插件/外部执行器）、按 skill 配额、排队型过载策略和 SSE 订阅连接上限仍属后续工作。
- `input-required` / `auth-required` 继续流程已通过协议、REST 与 Android UI 打通，
  但 `auth-required` 只用已有鉴权档案重试；尚未实现交互式 OAuth/凭证刷新。
- 服务端未声明 push notifications（`capabilities.pushNotifications = false`）；
  完成更新通过 SSE/subscription、Gateway 事件、注入会话历史、REST 轮询和 Android 本地
  通知传递。
- Gateway 交互式审批已通过会话 `ask_user` confirm UI 桥接；CLI/ACP 的
  `ToolApprovalGate` 仍是独立路径，硬件密钥审批绑定和防篡改审计日志仍属于 M3。
- 鉴权仅支持 Bearer/API Key，尚未支持 OAuth/mTLS/token exchange。
- Agent Card 签名尚未实现。
- 仅实现 JSON-RPC 绑定（REST/gRPC 为后续工作）。
- Gateway 管理的 Agent Card 快照持久化在 `gateway/a2a_cards.json`；工具使用的客户端
  仍为内存缓存，直到刷新。
