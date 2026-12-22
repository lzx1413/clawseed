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
allowed_domains = []                  # 空表示允许任意公网主机
allow_private_hosts = ["127.0.0.1"]   # 显式信任的本机/私网主机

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

[[a2a.server.skills]]
id = "assistant"
name = "ClawSeed Agent"
description = "Run a task with the local ClawSeed agent."
```

- `agent_card_url` 可以是完整的 `.json` Agent Card 地址，也可以填写基础 URL，
  此时会解析为 `/.well-known/agent-card.json`。
- 密钥从 `token_env` 指定的环境变量读取，不写入日志或请求体。
- `allowed_skills` 是严格白名单：空列表拒绝全部远端 skill；`"*"` 允许 Agent Card
  中声明的全部 skill。
- `[a2a.server]` 配置 `a2a-serve` 发布的 Agent Card：`name`、`description`、可选
  `public_url`/`token_env`，以及可选的 `[[a2a.server.skills]]` 列表。skills 为空时
  发布默认 `assistant` skill；启动时会拒绝空 id 或重复 id。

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

行为说明：

- 添加 Agent 时如果私有/回环 Agent Card 主机被策略拦截，会在显式添加操作中
  将该主机追加到 `[a2a].allow_private_hosts` 后重试一次；公网 HTTPS 与域名
  白名单规则保持不变。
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
- 绑定非回环地址且未配置 `--token-env` 时，服务端拒绝启动。
- 模拟器/设备测试推荐使用回环地址配合 `adb reverse`，或者配置 token 并将
  `--public-url` 设置为客户端可达地址。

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

### 出站 URL 安全策略

每个目标 URL（Agent Card URL 与 RPC 接口 URL）都会校验：

- 只允许 `http`/`https`；
- 始终拒绝云元数据主机；
- 回环/私网地址必须在 `allow_private_hosts` 中；
- `allowed_domains` 非空时限制主机名（支持 `example.com`、`*.example.com`）；
- 公网主机强制 HTTPS；限制重定向次数并按 `max_response_bytes` 限制响应大小。

## 客户端注册的工具

当编译了 `a2a` feature、`[a2a].enabled = true` 且至少配置了一个 agent 时，
`clawseed-tools` 会按此顺序追加四个固定工具：

| 工具 | 说明 |
|---|---|
| `a2a_list_agents` | 列出已配置远端 Agent 的可用性、信任级别、允许的 skill 与 Card 摘要；可选 `agent` 查看详情、`refresh` 绕过 Card 缓存 |
| `a2a_call` | 按 `agent`/`skill`/`message` 委派任务；可选 `context_id`、`task_id`、`return_immediately` |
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

当前版本是最小 A2A 基础实现：

- 服务端任务表保存在内存中，重启会丢失任务；Gateway 管理的 Agent Card 快照持久化到
  `gateway/a2a_cards.json`；工具使用的客户端仍为内存缓存，在 Agent 配置变更或
  `refresh: true` 时刷新；
- 可在 `[a2a.server].skills` 配置多个 skill，但都路由到同一个本地 Agent 执行器，
  尚无按 skill 分派不同 handler 的能力；
- 尚未支持 `input-required`/`auth-required` 交互流程、push notifications 以及
  持久化幂等去重；
- 鉴权仅支持 Bearer/API Key，尚未支持 OAuth/mTLS/token exchange；
- Agent Card 签名尚未实现；
- 仅实现 JSON-RPC 绑定（REST/gRPC 为后续工作）；
- `a2a_call` 默认阻塞，除非设置 `return_immediately = true`；长任务的后台 UI
  和 SSE 驱动的聊天更新在后续里程碑实现；
- 客户端 TaskStore 持久化、长任务跟踪和 Android 任务卡片计划在 M2.2 实现。
