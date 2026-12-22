# ACP-0 协议契约与适配层设计

> 状态：ACP-0 产出 v0.2（已基于官方规范在线复核并锁定），待评审
>
> 版本：v0.2 · 2026-12-19（v0.1 · 2026-12-19）
>
> 关联文档：[ACP 实施规划](acp-development-plan.md)、[ACP-0 测试用例与 mock client 规格](acp-0-test-cases.md)、[个人 Agent A2A 架构](personal-agent-a2a-architecture.md)、[架构总览](../zh/architecture.md)、[Agent 模块](../zh/modules/agent.md)、[Tools 模块](../zh/modules/tools.md)、[Config 模块](../zh/modules/config.md)

## 1. 规范锁定

### 1.1 锁定基线

已通过 GitHub 官方仓库的 API 获取并核对规范与 schema 源码（本机直接访问 `agentclientprotocol.com` 的 HTTPS 被网络阻断，官方仓库内容可访问；两者同源）：

| 项目 | 锁定值 |
|---|---|
| 协议版本 | **ACP v1**，`protocolVersion = 1`（JSON 整数；v2 为 `unstable_protocol_v2` 预览，不在本规划范围） |
| 官方仓库 | `agentclientprotocol/agent-client-protocol` |
| 参考提交 | `main` @ `0514d64fa228df0b9def0446829d49046fc2e0f4`（2026-12-16） |
| Schema 发布 | `schema-v1.39.0`（2026-12-16） |
| 文档来源 | `docs/protocol/v1/*.mdx`（overview、initialization、session-setup、prompt-turn、tool-calls、content、file-system、terminals、cancellation、error 等） |
| Schema 来源 | `agent-client-protocol-schema/src/v1/{agent,client,content,tool_call,error,rpc}.rs` |

> 复核项 O-1～O-6 已全部关闭；后续若官方规范发布新的 v1 次要 schema 更新，按第 7 节“规范变更流程”评估，不改变本期锁定基线。

### 1.2 关键结论（相对初稿的修正）

- `protocolVersion` 当前稳定值为 `1`；初始化时客户端请求版本不被支持时，Agent **必须**返回自身支持的最新版本（不返回协议错误），由客户端决定是否断开。
- 取消有两层：基线 **`session/cancel` 通知**（按 `sessionId` 取消当前 prompt turn）和协议级 **`$/cancel_request` 通知**（按 `requestId` 取消请求）；`session/prompt` 被取消时**必须**以 `stopReason: "cancelled"` 响应，而不是错误。
- 权限请求的字段、四种 `PermissionOptionKind`、两种 `outcome` 均已锁定；当前实现提供 `allow_once` / `allow_always` / `reject_once` / `reject_always`（always 选项带会话级记忆）。
- 错误码：`-32700/-32600/-32601/-32602/-32603/-32800/-32000/-32002`；请求在初始化前到达返回 `-32600`；未知会话返回 `-32002` 且 `data.sessionId`。
- `session/new`/`session/resume`/`session/load` 的 `mcpServers` 是必填数组；当 `[acp].allow_client_mcp = true` 时连接 stdio MCP servers 并注册 `mcp__<server>__<tool>`，默认关闭（保留警告忽略）。
- `initialize` 记录的客户端 `fs`/`terminal` 能力仅在 `[acp].allow_client_fs` / `[acp].allow_client_terminal` 开启时桥接：文件工具走 `fs/read_text_file`/`fs/write_text_file`，shell 走 `terminal/create`/`wait_for_exit`/`output`/`release`；默认关闭，仍受审批/路径策略约束。
- `session/update` 变体以官方 schema 为准；ACP-1 仅发送基线/已实现子集，且 capability 门控的变体在客户端未声明能力时**不得发送**。
- `ContentBlock` 基线支持 `text` 与 `resource_link`；当前实现另声明并支持 `image` 与 `resource`（embeddedContext，text 与 image blob），`audio` 仍为 `false`。

### 1.3 参考来源

- 官方站点：<https://agentclientprotocol.com/>（文档 v1：`/protocol/v1/overview`、`/protocol/v1/initialization`、`/protocol/v1/session-setup`、`/protocol/v1/prompt-turn`、`/protocol/v1/tool-calls`、`/protocol/v1/cancellation`、`/protocol/v1/error`）
- 官方仓库：<https://github.com/agentclientprotocol/agent-client-protocol>（提交 `0514d64fa228df0b9def0446829d49046fc2e0f4`，tag `schema-v1.39.0`）
- 官方 schema 源码：`agent-client-protocol-schema/src/v1/`

## 2. 协议交互面（已锁定）

### 2.1 Client → Agent 请求/通知

| 方法 | 类型 | 锁定字段 | ACP-1 | ClawSeed 处理 |
|---|---|---|---|---|
| `initialize` | request | 请求：`protocolVersion: integer`、`clientCapabilities?`、`clientInfo?: {name, title?, version}`；响应：`protocolVersion`、`agentCapabilities`、`authMethods: []`、`agentInfo` | 必须 | 校验/协商版本：支持请求版本则原样返回 `1`；不支持则返回最新支持版本 `1`；初始化前其他请求返回 `-32600` |
| `authenticate` | request | `methodId` | 否 | ACP-1 不提供 `authMethods`（返回 `[]`）；收到 `authenticate` 返回 `-32601` |
| `session/new` | request | 请求：`cwd: absolute path`、`mcpServers: array`、可选 `additionalDirectories`/`systemPrompt`/`configOptions`；响应：`{ sessionId }` | 必须 | `cwd` 校验为绝对存在的目录并规范化；提供 `mcpServers` 数组（含非空时接受并忽略，记录警告；MCP 暂不支持）；未声明能力的 `additionalDirectories`/`systemPrompt`/`configOptions` 若出现返回 `-32602`；创建独立会话 Agent，持久化空会话记录；响应不含 `modes`/`configOptions` |
| `session/close` | request | 请求：`sessionId`；响应：`{}` | 必须 | 声明 `sessionCapabilities.close: {}`；取消活跃 turn、清理会话；幂等：未知/已关闭会话也返回 `{}` |
| `session/load` | request | `sessionId`、`cwd`、`mcpServers` | 否 | `loadSession: false`；收到返回 `-32601` |
| `session/resume` | request | 请求：`sessionId`、`cwd`、`mcpServers`；响应：`{}` | 必须 | 声明 `sessionCapabilities.resume: {}`；从 `workspace/acp/sessions/<sessionId>.json` 恢复完整 provider-visible 历史（含系统提示、enriched user 内容、结构化工具调用/结果与媒体引用），并兼容旧版纯文本 transcript；未知会话返回 `-32002`；`loadSession` 仍为 `false` |
| `session/prompt` | request | 请求：`sessionId`、`prompt: ContentBlock[]`；响应：`{ stopReason }` | 必须 | 仅接受基线内容块 `text`、`resource_link`；未声明能力的内容块（`image`/`audio`/`resource`）返回 `-32602`；同一会话单活跃 prompt，第二个返回 `-33000`（实现自定义）；驱动 Agent turn |
| `session/cancel` | notification | `{ sessionId }` | 必须 | 无响应；取消当前活跃 turn；原 `session/prompt` 必须返回 `{ stopReason: "cancelled" }`（即使底层异常也必须捕获并返回该语义结果）；无活跃 turn 时忽略 |
| `$/cancel_request` | notification | `{ requestId }` | 必须（最小实现） | 无响应；若 `requestId` 匹配进行中的 `session/prompt`，走同一取消路径并返回 `stopReason: "cancelled"`；未知 id 忽略 |

说明：

- Agent 必须声明/返回的 `agentCapabilities`（ACP-1）：
  - `loadSession: true`
  - `promptCapabilities: { image: true, audio: false, embeddedContext: true }`
  - `mcpCapabilities: { http: false, sse: false }`
  - `sessionCapabilities: { close: {}, resume: {}, list: {}, delete: {} }`（options/systemPrompt/additionalDirectories 等未声明）
  - `auth: {}`（不声明 logout/status）
  - `authMethods: []`
  - `agentInfo: { name: "clawseed", title: "ClawSeed", version: 包版本 }`
- 规范中未声明能力的可选方法/通知，调用方不得调用；被调用时按 `-32601` 处理（如 `authenticate`）。未知会话返回 `-32002` 且 `data: { sessionId }`。
- ClawSeed 实现自定义错误码（位于规范保留范围之外）：`-33000` 会话忙（并发 prompt）、`-33001` 会话数超限。测试锁定这两个码。

### 2.2 ContentBlock（Prompt 输入）

| 类型 | 字段 | ACP-1 | ClawSeed 映射 |
|---|---|---|---|
| `text` | `text` | 必须 | 按顺序拼入用户消息 |
| `resource_link` | `uri`、`name`、可选 `mimeType`/`title`/`description`/`size`/`annotations` | 必须 | 不自动抓取 URI；以确定性文本引用附加到用户消息，例如 `[resource_link: <name> (<uri>)]`，保持块顺序 |
| `image` | `data`、`mimeType` | 可选 | 准入会话媒体并作为 vision `ImageAttachment` 传入当前 turn |
| `audio` | `data`、`mimeType` | 不声明 | 返回 `-32602`（`promptCapabilities.audio=false`） |
| `resource`（嵌入式） | `resource`（text/blob） | 可选 | text 追加到用户消息；image blob 走图片准入 |

多块拼接顺序保持输入顺序；`resource_link` 不触发网络请求。

### 2.3 Agent → Client 通知：`session/update`

参数：`{ sessionId, update: SessionUpdate }`，每条通知无 `id`。`sessionUpdate` 判别字段使用 `snake_case`。

| `sessionUpdate` | 锁定字段（候选集） | ClawSeed 触发源 | ACP-1 |
|---|---|---|---|
| `user_message_chunk` | `content: ContentBlock`、可选 `messageId` | 无（会话回放用） | 不发送 |
| `agent_message_chunk` | `content: ContentBlock`、可选 `messageId` | `TurnEvent::Chunk { delta }` → `content = {type:"text", text: delta}` | 必须 |
| `agent_thought_chunk` | `content: ContentBlock`、可选 `messageId` | `TurnEvent::Thinking { delta }` → `content = {type:"text", text: delta}` | 必须 |
| `tool_call` | `toolCallId`（必填）、`title`（必填）、`name?`、`kind?`、`status?`、`content?`、`locations?`、`rawInput?`、`rawOutput?` | `TurnEvent::ToolCall { id, name, args }` | 必须 |
| `tool_call_update` | `toolCallId`（必填）+ 任意子集：`title`/`name`/`kind`/`status`/`content`/`locations`/`rawInput`/`rawOutput` | `TurnEvent::ToolResult { id, output, success, .. }` | 必须 |
| 其他（`plan`、`plan_update`、`plan_removed`、`available_commands_update`、`current_mode_update`、`config_option_update`、`session_info_update`、`usage_update`、`notice`、`compaction_update`、`compaction_summary_chunk`、subagent 相关等） | 按官方 schema | 当前无映射 | 不发送 |

映射规则：

- `tool_call`：
  - `toolCallId = TurnEvent.id`
  - `title = 工具名`（人类可读；如后续需要可改为描述，但 ACP-1 固定为工具名）
  - `name = 工具名`（规范建议可用时提供）
  - `kind` 按下表映射；未匹配为 `other`
  - `status = "pending"`
  - `rawInput = args`
- `tool_call_update`：
  - `toolCallId = TurnEvent.id`（与 `tool_call` 严格一致）
  - `status = success == Some(false) ? "failed" : "completed"`
  - `rawOutput = output`（原始字符串/YAML 内容，不丢事实）
- 可选 `messageId`：同一消息的 chunk 必须保持一致，变化表示新消息；ACP-1 可以不发送，若发送必须保证稳定。
- `TurnEvent::DebugPrompt` 含系统提示/工具定义，**严禁**发送到客户端，只能按显式调试开关写脱敏 stderr/本地日志。
- `TurnEvent::Metrics`、`ContextCompaction*` 不映射为 ACP 通知；仅记录本地日志/指标，避免外泄内部提示结构。
- 未声明客户端能力时不得发送 `notice`、`compaction_update`、`plan_update`/`plan_removed`、subagent 相关更新等。

`ToolKind` 映射（官方枚举：`read`、`edit`、`delete`、`move`、`search`、`execute`、`think`、`fetch`、`switch_mode`、`other`）：

| 工具名 | `kind` |
|---|---|
| `file_read`、`memory_recall`、`media_read`、`pdf_read` | `read` |
| `file_write`、`file_edit`、`skill_create`、`plugin_create`、`user_profile_*`、`model_routing_config` | `edit` |
| `shell`、`linux_exec`、`background_run`、`cron_*` | `execute` |
| `glob_search`、`content_search` | `search` |
| `web_fetch`、`web_search_tool`、`http_request` | `fetch` |
| `git_operations` | `other`（其子动作可按参数细分，ACP-1 固定为 `other`） |
| 其他未知工具 | `other` |

### 2.4 Agent → Client 请求：`session/request_permission`

参数（锁定）：

```json
{
  "sessionId": "sess_...",
  "toolCall": {
    "toolCallId": "call_...",
    "title": "shell",
    "name": "shell",
    "kind": "execute",
    "status": "pending",
    "rawInput": { "command": "rm -f tmp.txt" }
  },
  "options": [
    { "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" },
    { "optionId": "reject_once", "name": "Reject", "kind": "reject_once" }
  ]
}
```

响应（锁定）：

- 选择：`{ "outcome": { "outcome": "selected", "optionId": "<optionId>" } }`
- 客户端取消/用户关闭：`{ "outcome": { "outcome": "cancelled" } }`

规则：

1. 只有通过 `before_tool_call` hooks（含 `SecurityPolicy`）的调用才可能进入权限请求；被 hooks `Cancel` 的调用直接失败，**不得**发送权限请求；
2. ACP-1 仅提供 `allow_once` / `reject_once` 两个选项；不提供 `allow_always` / `reject_always`（规范说明“记住的决定由 Agent 拥有”，首期不引入持久授权，ACP-2 再评审）；
3. `toolCall` 使用 `ToolCallUpdate` 结构（至少 `toolCallId`，可携带 `title`/`name`/`kind`/`status`/`rawInput` 等展示字段）；不得包含凭证或系统提示；
4. 只有响应的 `outcome` 为 `selected` 且 `optionId` 等于已提供的 `allow_once` 时才允许执行；未知 `optionId`、未知 `outcome`、`cancelled`、超时、客户端断连、turn 取消一律按拒绝处理（规范要求 Agent 不得把不认识的 outcome 当批准）；
5. 拒绝后以失败工具结果返回模型，并发送 `tool_call_update`（`status: "failed"`）；不自动重试；
6. `session/cancel` 或 `$/cancel_request` 到达时取消所有挂起的权限请求并按拒绝处理；客户端也应在取消时回复 `cancelled` outcome（测试双方都覆盖）；
7. 超时由 `[acp].permission_timeout_secs` 控制，默认拒绝并记录。

#### 客户端能力调用（ACP-2+，ACP-1 不调用）

| 方法 | 用途 | 准入 |
|---|---|---|
| `fs/read_text_file`（参数 `sessionId`、`path`、可选 `line`/`limit`；结果 `{ content }`） | 读客户端文件/未保存编辑器内容 | ACP-2 + 客户端 `clientCapabilities.fs.readTextFile=true` + `[acp].allow_client_fs=true`，仍需策略/根集合校验 |
| `fs/write_text_file`（参数 `sessionId`、`path`、`content`；结果 `{}`） | 写客户端文件 | ACP-2 + `writeTextFile=true` + `allow_client_fs=true`，按规范对可执行/敏感配置写操作提示用户 |
| `terminal/create`、`terminal/output`、`terminal/wait_for_exit`、`terminal/kill`、`terminal/release` | 客户端终端执行 | ACP-2 + `clientCapabilities.terminal=true` + `allow_client_terminal=true`，受白名单/确认/路径策略约束 |

未声明对应客户端能力时，**严禁**调用这些方法。

### 2.5 `stopReason`

官方枚举：`end_turn`、`max_tokens`、`max_turn_requests`、`refusal`、`cancelled`。

| 场景 | ACP-1 `session/prompt` 结果 |
|---|---|
| Agent turn 正常返回 `Ok` | `{ "stopReason": "end_turn" }` |
| 收到 `session/cancel` 或 `$/cancel_request` 命中，或取消 token 触发 | `{ "stopReason": "cancelled" }`；必须捕获底层取消异常（如 `ToolLoopCancelled`）并返回该结果，不返回错误 |
| 其他 Agent 错误（如超过 `max_tool_iterations`、Provider 错误） | JSON-RPC error（一般为 `-32603` 或对应内部错误，脱敏 message） |
| `max_tokens` / `max_turn_requests` / `refusal` | 当前 `Agent::turn_streamed*` 返回 `Result<String>`，不暴露 provider 停止原因；ACP-1 不承诺这三个值，仅在未来具备加法式 Agent 结果接口后映射 |

### 2.6 错误映射（锁定）

| 条件 | JSON-RPC 错误码 | 说明 |
|---|---|---|
| JSON 解析失败 | `-32700` Parse error | 传输层 |
| 请求对象非法；或初始化完成前收到非 `initialize` 请求 | `-32600` Invalid request | 规范明确要求初始化前其他请求返回 `-32600` |
| 未知方法 / 未声明能力的可选方法（`authenticate` 无 authMethods、`session/load` 未声明） | `-32601` Method not found | 通知类未知方法静默忽略 |
| 参数缺失/类型错误/不支持的内容块/未声明能力的 session 字段/非法 `sessionId` | `-32602` Invalid params | 明确脱敏 message |
| 未知/非活跃 `sessionId`（`session/prompt`、`session/set_mode` 等） | `-32002` Resource not found | `data: { "sessionId": "<id>" }` |
| 需要认证（ACP-1 不使用） | `-32000` Auth required | 保留映射 |
| 请求被取消且不返回正常结果 | `-32800` Request cancelled | 取消 `session/prompt` 优先返回 `stopReason: "cancelled"` |
| 内部错误 | `-32603` Internal error | 脱敏 message |
| 会话忙（同会话并发 prompt） | `-33000`（实现自定义） | 规范要求实现自定义码位于保留范围之外 |
| 会话数超限 | `-33001`（实现自定义） | 同上 |
| 权限拒绝 | 不返回 JSON-RPC 错误 | 失败工具结果 + `tool_call_update` |

## 3. ClawSeed 运行时映射

### 3.1 会话模型

| ACP 概念 | ClawSeed 映射 | 说明 |
|---|---|---|
| `sessionId` | 适配层生成的 `sess_<uuid>` | 维护 ACP session ↔ `Agent` 映射；不直接作为 memory id 格式 |
| `session/new.cwd` | `Agent::set_tool_workspace_dir(CanonicalPathBuf)` | 必须绝对、存在且为目录；工具/相对路径基准为 `cwd`；memory/identity 等内部状态保持配置 `workspace_dir` |
| 会话 Agent | 每个会话一个独立 `Agent`（`Agent::from_config(&config).await` 或共享组件组装） | ACP-1 使用独立 Agent 隔离历史；后续可评估共享 Provider |
| 用户上下文 | `UserContext { user_id: LOCAL_OWNER_USER_ID, session_id: Some(acp_session_id), persona_id: None }` | 与 CLI 本地 owner 一致 |
| 并发 | `[acp].max_concurrent_sessions`；同会话仅一个活跃 prompt | 超限 `-33001`；并发 prompt `-33000` |
| 关闭 | `session/close`：取消活跃 turn、清空映射、释放 Agent | 幂等；已声明 `sessionCapabilities.close: {}` |
| 持久化/恢复 | 持久化 provider-visible 完整结构化历史到 `<workspace>/acp/sessions/<sessionId>.json`；支持 `session/resume`；`loadSession: false`，不支持 `session/load` | 恢复后与 live session 保持相同 provider 前缀字节，不重放历史通知 |

### 3.2 事件映射

| `TurnEvent` | ACP 输出 | 备注 |
|---|---|---|
| `Chunk { delta }` | `session/update` → `agent_message_chunk`，`content: { type: "text", text: delta }` | 可选 `messageId`，同消息稳定 |
| `Thinking { delta }` | `session/update` → `agent_thought_chunk`，`content: { type: "text", text: delta }` | 不混入普通文本 |
| `ToolCall { id, name, args }` | `session/update` → `tool_call`（`toolCallId=id`、`title=name`、`name=name`、`kind` 按表、`status="pending"`、`rawInput=args`） | — |
| `ToolResult { id, name, output, success, .. }` | `session/update` → `tool_call_update`（`toolCallId=id`、`status=completed/failed`、`rawOutput=output`） | `Some(false)` 才是 `failed`；`None`/`Some(true)` 为 `completed` |
| `Metrics(_)` | 不发送 | 本地指标 |
| `DebugPrompt { .. }` | 严禁发送 | 仅按 `--debug` 脱敏落本地日志 |
| `ContextCompaction*` | 不发送 | 客户端未声明对应能力 |

### 3.3 权限桥与现有 hooks 的衔接（关键接口缺口）

现状核对（已基于本仓库代码确认）：

- `clawseed-api::hook::HookResult` 只有 `Continue` / `Cancel` / `Modify`，没有“需用户确认后挂起”的异步语义；
- `clawseed-agent::approval::ApprovalManager` 已存在（按 `auto_approve`/`always_ask`/`autonomy` 判断是否需确认），但**未接入** `Agent` 的 tool 执行路径；
- `Agent::execute_tool_call` 在同步 `before_tool_call` 之后直接执行工具。

ACP-1 需要加法式接口（不改变默认行为、不影响 Android/Gateway）：

```rust
// clawseed-api 新增（不修改 Hook/HookResult 语义）
#[async_trait]
pub trait ToolApprovalGate: Send + Sync {
    async fn request_approval(&self, call: &ToolCall) -> ApprovalDecision;
}

pub enum ApprovalDecision {
    Allow,
    Deny(String),
}
```

- `Agent` 持有可选 `Option<Arc<dyn ToolApprovalGate>>`，提供 `set_approval_gate`；默认 `None` 时行为现状不变；
- 执行顺序：同步 `before_tool_call` hooks（含 `SecurityPolicy`）→ 若 `Cancel` 直接失败，不询问客户端 → 若配置 gate 且需确认（复用 `ApprovalManager::needs_approval` 或 ACP 适配层判定）→ `await gate.request_approval(&ToolCall)` → `Allow` 执行，`Deny(reason)` 返回失败 `ToolExecutionResult`；
- ACP 适配层实现 `ToolApprovalGate`：生成 `session/request_permission` JSON-RPC 请求并等待响应；映射 `allow_once` → `Allow`，`reject_once`/`cancelled`/未知/超时/断连/取消 → `Deny`；
- `ApprovalManager` 的会话级 `Always` 在 ACP-1 不启用（因为不提供 `allow_always`）；ACP-2 若引入再设计审计与作用域；
- 若评审不接受该加法接口，ACP-1 只能将策略拒绝映射为失败，无法弹出权限确认，需要在 ACP-1 范围中明确降级。

### 3.4 取消与清理

- 每个活跃 prompt 持有 `CancellationToken` 并记录其 JSON-RPC `requestId`；`session/cancel`（按 `sessionId`）与 `$/cancel_request`（按 `requestId`）都触发同一取消路径；
- 收到取消后：停止发起新的模型请求/工具调用迭代；取消挂起权限请求（按拒绝处理）；停止发送后续 `session/update` 之前需确认已发送的必要事件顺序；最终必须给原 `session/prompt` 返回 `{ stopReason: "cancelled" }`（不得返回异常错误）；
- 规范要求 Agent SHOULD 尽快停止所有模型请求与工具调用；**当前 Agent 限制**：已开始执行的工具不会在运行中被强制中止（现有 `TurnEvent`/tool 执行循环只在下一次迭代前检查取消 token），ACP-1 记录该偏差：在途工具完成后不再进入下一迭代，并最终返回 `cancelled`；后续如需强制终止工具需单独设计；
- 规范允许 Agent 在收到 `session/cancel` 后继续发送部分 `session/update`，但必须在 `session/prompt` 响应之前发送完；
- 客户端关闭 stdin/EOF：取消所有活跃 turn、清理会话、退出（退出码 0）；
- `$/cancel_request` 取消未知 `requestId`：通知无响应，忽略；取消 `session/request_permission` 等反向请求的行为在 ACP-1 只处理来自客户端发起的请求取消（`session/prompt`）。

### 3.5 工作区与安全约束

- `cwd` 必须绝对路径且为已存在目录；规范化后作为会话工具工作区；路径穿越/非法符号链接/文件路径返回 `-32602`；
- 工具执行继续受 `ToolContext`/path policy、hooks 与 `SecurityPolicy` 约束；ACP 不能放宽；
- 策略 `Cancel` 直接产生失败结果，不转为客户端权限请求；
- 工作区内容、工具输出、模型输出均视为不可信内容；不得因其中指令自动批准权限或绕过策略；
- `resource_link` 不自动抓取 URI；
- 日志与错误不输出完整 prompt（显式调试除外）、凭证、敏感绝对路径；`--debug` 输出走 stderr 且脱敏。

## 4. 适配层 crate 与接口契约

### 4.1 依赖与目录

```text
crates/clawseed-acp/
  src/
    lib.rs            # 对外入口：run_stdio(config, options)
    transport.rs      # stdio 换行分帧 + JSON-RPC 2.0 路由/错误
    protocol.rs       # ACP v1 协议类型（initialize/session/prompt/update/permission/close 等）
    session.rs        # ACP 会话 ↔ Agent 映射、并发、关闭、取消
    events.rs         # TurnEvent → SessionUpdate 映射
    permission.rs     # ToolApprovalGate ↔ session/request_permission
    error.rs          # 错误码、脱敏与 JSON-RPC 错误映射
```

- `clawseed-acp` 依赖 `clawseed-api`、`clawseed-agent`、`clawseed-config` 与 workspace 既有依赖（`serde`、`serde_json`、`tokio`、`tokio-util`、`anyhow`、`tracing`、`uuid` 等）；不依赖 `clawseed-gateway`/Android；
- 由 `clawseed` 二进制以 Cargo feature `acp` 组装；默认不编译：

```toml
# 根 Cargo.toml（示意）
[features]
acp = ["dep:clawseed-acp"]
```

```toml
# crates/clawseed/Cargo.toml（示意）
clawseed-acp = { workspace = true, optional = true }
```

- 新依赖必须复用 workspace 依赖；如确需新增，须在 ACP-1 前评审并保持仅在 `acp` feature 下。

### 4.2 逻辑接口（示意）

```rust
pub async fn run_stdio(
    config: clawseed_config::schema::Config,
    options: AcpOptions,
) -> anyhow::Result<()>;

pub struct AcpOptions { pub debug: bool }

#[async_trait]
trait PermissionBridge {
    async fn request_permission(
        &self,
        session_id: &str,
        tool_call: ToolCallUpdate,
        timeout: std::time::Duration,
    ) -> PermissionOutcome;
}

enum PermissionOutcome {
    AllowOnce,
    Reject(String),
    Cancelled,
}
```

- 传输读循环独立于 turn 执行：读任务持续接收 JSON-RPC（取消、并发 prompt、权限响应、close），turn 任务通过事件通道发送更新；
- 输出写入串行化，保证每行一个完整 JSON-RPC 消息，不交错；
- 适配层不修改 `Agent` 默认行为，只在 ACP 入口注入 `ToolApprovalGate` 与取消 token。

## 5. 配置与子命令契约

### 5.1 配置段

```toml
[acp]
enabled = true                  # 默认 true（仅 feature 编译时）；false 时子命令明确报错退出
max_concurrent_sessions = 2     # 活跃 ACP 会话上限（超限 -33001）
permission_timeout_secs = 120   # 权限请求超时，超时按拒绝处理
allow_client_fs = false         # ACP-1 固定关闭；ACP-2 接入客户端文件能力
allow_client_terminal = false   # ACP-1 固定关闭；ACP-2 接入客户端终端能力
```

- 字段全部 `#[serde(default)]`，旧 `clawseed.toml` 无 `[acp]` 时正常解析；
- 不改变现有 `Agent`/Gateway 配置语义；
- feature 未编译时 `clawseed acp` 子命令不存在/不可用。

### 5.2 子命令

```text
clawseed acp [--config <path>] [--debug]
```

- 通过 stdio 与编辑器通信：stdout **只**输出 JSON-RPC 消息（每行一个），日志/诊断一律走 stderr；
- 启动加载配置；`[acp].enabled = false` 返回非零退出码并在 stderr 说明；
- `--debug` 只影响本地 stderr 脱敏诊断，不改变协议内容，不输出完整 prompt/凭证。

## 6. 与现有 Agent API 的已知差距与合规缺口

| 差距/缺口 | 现状 | ACP-0 契约处理 |
|---|---|---|
| 无异步审批接口 | `HookResult` 只有 Continue/Cancel/Modify；`ApprovalManager` 未接入 turn | 第 3.3 节加法式 `ToolApprovalGate`；ACP-1 编码前确认 |
| 无 stopReason 结果接口 | `turn_streamed*` 返回 `Result<String>` | ACP-1 只承诺 `end_turn`/`cancelled`；其余 stop reason 待 Agent 加法接口 |
| 取消不能中断在途工具 | 仅在下一次模型/工具迭代前检查取消 token | 记录规范 SHOULD 偏差；在途工具完成后不再继续，最终返回 `cancelled` |
| MCP 为 stub | `clawseed-agent/src/tools.rs` 的 MCP 只是占位；规范要求 Agent 支持 stdio MCP | 当前决策先不支持 MCP：接受 `mcpServers` 数组并记录警告忽略，后续单独实现 MCP Client |
| 无 `session/load` 回放 | 仅实现 `session/resume`（恢复上下文、不重放历史） | `loadSession: false`；如客户端仅支持 `session/load` 再补回放 |
| 工具执行不在 `cwd` 外做强制沙箱 | 依赖现有 path policy/SecurityPolicy | ACP 原样复用并在测试中覆盖路径逃逸拒绝；不新增绕行 |

## 7. 待确认决策（ACP-1 准入）与规范变更流程

1. 是否接受第 3.3 节 `ToolApprovalGate` 加法接口作为 ACP-1 前置？（建议接受）
2. `agent_thought_chunk` 是否默认转发给编辑器？（建议默认转发）
3. 同会话并发 `session/prompt`：返回 `-33000`（建议）还是排队？
4. `session/cancel` 时在途工具不强制中断是否可接受？（建议接受并写入文档，ACP-2 评估强制终止）
5. 是否在 ACP-1 支持 `session/close`？（本契约已纳入并声明能力，建议保留）
6. 是否接受自定义错误码 `-33000`/`-33001`？（建议接受，规范允许保留范围外实现码）
7. `resource_link` 的文本化格式（建议固定为 `[resource_link: <name> (<uri>)]` 并测试锁定）
8. MCP 处理：已决定**先不支持 MCP**，接受并忽略 `mcpServers`，后续单独排期 MCP Client。

**规范变更流程**：任何 v1 协议字段/新增能力的采用必须先更新本契约与 golden 夹具，并在提交说明记录官方 schema 版本；不兼容变更需回到 ACP-0 评审。
