# ACP-0 测试用例与 mock client 规格

> 状态：ACP-0 产出 v0.2（已对齐官方 ACP v1 schema-v1.39.0 契约），待评审
>
> 版本：v0.2 · 2026-12-19（v0.1 · 2026-12-19）
>
> 关联文档：[ACP 实施规划](acp-development-plan.md)、[ACP-0 协议契约](acp-0-contract.md)

## 1. 目的与范围

本文定义 ACP 适配层的测试夹具规格与验收用例清单，覆盖：

- stdio JSON-RPC 传输与错误处理；
- 初始化、版本协商与能力声明；
- 会话创建/关闭、并发约束、`cwd` 与请求字段校验；
- `session/prompt`、内容块（`text`/`resource_link`）、`session/update` 流式事件与工具映射；
- 权限请求、允许/拒绝/取消/超时、策略优先；
- `session/cancel`、`$/cancel_request`、断连与竞态；
- 配置、CLI 与 feature 门控；
- 安全回归（策略旁路、路径穿越、敏感信息泄露）。

协议字段已锁定为官方 v1 规范（见 [ACP-0 协议契约](acp-0-contract.md) 第 1 节）；golden 夹具按锁定字段断言。

## 2. Mock ACP Client 规格

### 2.1 形态与职责

- 独立测试客户端：以子进程方式启动 `clawseed acp`（或进程内 `run_stdio`，两者共享协议用例）；
- stdin/stdout 管道连接；stdout 只读 JSON-RPC 行（每行一个 JSON 对象），stderr 单独捕获用于诊断/脱敏断言；
- 换行分隔 JSON-RPC 2.0；客户端请求使用可控的整数 id，记录请求/响应/通知序列；
- 处理 Agent 发起的请求（`session/request_permission` 等）时按脚本返回响应并记录次数/时间；
- 支持脚本化动作：
  - `send_request(method, params) -> response`；
  - `send_notification(method, params)`；
  - `expect_notification(method, predicate, timeout)`；
  - `respond_to_agent_request(id, result|error)`；
  - `ignore_agent_request(id)`（超时测试）；
  - `close_stdin()`（模拟客户端断连/EOF）；
  - `wait_exit(timeout)`。

### 2.2 协议断言辅助

- `expect_no_message(duration)`：断言窗口内无输出（例如取消后 prompt 响应之后不再有该会话更新）；
- `expect_stdout_is_jsonrpc_only()`：逐行校验 stdout 均为 JSON-RPC 对象，不混入日志/调试文本；
- `capture_tool_call_ids()`：校验 `tool_call` 与 `tool_call_update` 的 `toolCallId` 对应；
- `assert_error(response, code, data?)`：按契约错误码断言；
- Golden 夹具：输入 JSONL 与期望输出 JSONL，字段严格按官方 v1 schema 校验。

### 2.3 内生 Agent 桩

不依赖真实模型网络调用。使用脚本化 `Provider` 测试实现产出确定性的 `StreamEvent`：

| 场景脚本 | 产出 |
|---|---|
| `text` | 文本增量 + `EndTurn` |
| `thinking` | 推理增量 + 文本增量 + `EndTurn` |
| `tool_call` | 一个或多个工具调用（可指定工具名/参数） + `ToolUse` |
| `tool_fail` | 工具失败后继续文本响应 |
| `slow_stream` | 延迟输出多个增量（取消/慢流测试） |
| `error` | Provider 错误或超过 `max_tool_iterations` |
| `hold_tool` | 测试工具阻塞直到释放（取消/权限竞态测试） |

工具测试使用可控测试工具（记录调用次数与参数），不执行真实危险操作。支持覆盖 `Agent::turn_streamed*` 事件（`Chunk`/`Thinking`/`ToolCall`/`ToolResult`/`DebugPrompt`/`Metrics`/`ContextCompaction*`）的测试替身。

## 3. 测试用例矩阵

优先级：`P0` = ACP-1 出口必须通过；`P0(S)` = ACP-1 安全回归必须通过；`P1` = ACP-2 验收。

### 3.1 初始化与协议基础（T-INIT）

| ID | 优先级 | 场景 | 步骤 | 期望 |
|---|---|---|---|---|
| T-INIT-01 | P0 | 正常初始化 | `initialize`，`protocolVersion: 1`，clientCapabilities 为空/最小 | 返回 `protocolVersion: 1`；`authMethods: []`；`agentCapabilities.loadSession = false`；`promptCapabilities` 三项均为 false；`mcpCapabilities` http/sse false；`sessionCapabilities.close = {}` 且无其他能力；`agentInfo.name = "clawseed"` 且含版本号 |
| T-INIT-02 | P0 | 版本协商 | 请求 `protocolVersion: 999`（以及 0） | 按规范返回 Agent 支持的最新版本 `protocolVersion: 1`（不是 JSON-RPC 错误）；不返回高于自身支持的版本 |
| T-INIT-03 | P0 | 缺少必填参数 | `initialize` 缺少 `protocolVersion` | 返回 `-32602` Invalid params |
| T-INIT-04 | P0 | 未知请求方法 | 发送 `foo/bar` request | 返回 `-32601` Method not found；进程不退出 |
| T-INIT-05 | P0 | 未知通知方法 | 发送 `foo/bar` notification | 不返回响应；不崩溃 |
| T-INIT-06 | P0 | 畸形 JSON | 写入非 JSON / 截断 JSON 行 | 解析失败返回 `-32700`（有 id 时）或不崩溃；后续合法请求可恢复处理 |
| T-INIT-07 | P0 | 非法请求对象 | 缺少 `jsonrpc` 或 `method` | 返回 `-32600` Invalid request |
| T-INIT-08 | P0 | 未提供鉴权时 `authenticate` | 发送 `authenticate` | 返回 `-32601`（未声明任何 authMethods / 方法不可用） |
| T-INIT-09 | P0 | 初始化前请求 | 不发 `initialize` 直接 `session/new` / `session/prompt` | 返回 `-32600` Invalid request，不创建会话 |
| T-INIT-10 | P0 | stdout 纯净 | 触发启动/错误/`--debug` 日志 | stdout 每行均为 JSON-RPC；日志只在 stderr |
| T-INIT-11 | P0 | 能力字段不越界 | 检查 `initialize` 响应 | 不声明未实现的可选能力（无 `list`/`delete`/`resume`/`options`/`systemPrompt`/`additionalDirectories`/`title`、无 `loadSession: true`、无 `auth.logout/status`） |

### 3.2 会话生命周期（T-SESSION）

| ID | 优先级 | 场景 | 步骤 | 期望 |
|---|---|---|---|---|
| T-SESSION-01 | P0 | 创建会话成功 | `cwd` 为绝对存在的目录，`mcpServers: []` | 返回唯一 `sessionId`；内部创建会话 Agent；响应不含 `modes`/`configOptions` |
| T-SESSION-02 | P0 | 相对 `cwd` | `cwd: "relative/path"` | 返回 `-32602`；不创建会话 |
| T-SESSION-03 | P0 | 不存在的 `cwd` / 非目录 | 指向不存在路径或普通文件 | 返回 `-32602`；不创建会话 |
| T-SESSION-04 | P0 | `mcpServers` 非空 | `mcpServers: [{...}]` | 接受请求并创建会话，记录警告但暂不连接 MCP（已决定先不支持 MCP） |
| T-SESSION-05 | P0 | `mcpServers` 缺失/类型错误 | 省略或传非数组 | 返回 `-32602`（schema 必填数组） |
| T-SESSION-06 | P0 | 多会话独立 | 创建两个会话并分别 prompt | 各会话维护独立历史/工具工作区；输出带各自 `sessionId`，不串流 |
| T-SESSION-07 | P0 | 会话上限 | 创建 `max_concurrent_sessions + 1` 个会话 | 超限返回 `-33001`；已有会话不受影响 |
| T-SESSION-08 | P0 | 未知会话 | 对不存在的 `sessionId` 发送 `session/prompt` | 返回 `-32002`，`error.data.sessionId` 为请求的 id |
| T-SESSION-09 | P0 | 未声明能力的可选方法 | 发送 `session/load` | 返回 `-32601`；不创建/恢复会话 |
| T-SESSION-10 | P0 | 未声明能力的会话字段 | `session/new` 携带 `additionalDirectories`/`systemPrompt`/`configOptions` | 返回 `-32602`；不创建会话 |
| T-SESSION-11 | P0 | `session/close` 正常关闭 | 活跃会话调用 `session/close` | 返回 `{}`；活跃 turn 被取消；后续 `session/prompt` 返回 `-32002` |
| T-SESSION-12 | P0 | `session/close` 幂等 | 对已关闭/未知 `sessionId` 调用 `session/close` | 仍返回 `{}`（不返回 `-32002`） |
| T-SESSION-13 | P0 | 客户端 EOF 清理 | 创建会话并有活跃 turn，关闭 stdin | 活跃 turn 取消/结束，进程在超时内退出，无残留挂起 |

### 3.3 Prompt、内容块、事件与工具映射（T-PROMPT / T-EVENT）

| ID | 优先级 | 场景 | 步骤 | 期望 |
|---|---|---|---|---|
| T-PROMPT-01 | P0 | 文本 prompt 正常完成 | `session/prompt` 含一个 `text` 块，桩返回 `text` | 收到 `agent_message_chunk` 序列，`content = {type:"text", text}`，拼接等于文本；`session/prompt` 返回 `{"stopReason":"end_turn"}` |
| T-PROMPT-02 | P0 | 多内容块顺序 | `prompt` 含多个 `text` 块 | 按输入顺序拼接为 Agent 用户消息 |
| T-PROMPT-03 | P0 | `resource_link` 基线支持 | `prompt` 含 `text` + `resource_link`（含 uri/name） | 成功处理不报错；URI 以确定性文本引用（`[resource_link: <name> (<uri>)]`）进入用户消息；**不发起网络请求** |
| T-PROMPT-04 | P0 | 不支持内容块 | `prompt` 含 `image`/`audio`/`resource` 块 | 返回 `-32602`（因 `promptCapabilities` 对应项为 false）；不静默丢弃 |
| T-PROMPT-05 | P0 | 同会话并发 prompt | 活跃 turn 期间发送第二个 `session/prompt` | 第二个请求立即返回 `-33000`；第一个 turn 正常继续 |
| T-PROMPT-06 | P0 | Agent 错误映射 | 桩产生 Provider 错误或超 `max_tool_iterations` | `session/prompt` 返回 JSON-RPC error（脱敏 message）；无敏感 prompt/凭证泄露 |
| T-PROMPT-07 | P0 | 连续多轮 | 同一会话完成 prompt 1 后发送 prompt 2 | 第二轮可见第一轮历史；均返回 `end_turn` |
| T-EVENT-01 | P0 | 文本增量映射 | 桩输出多条 `Chunk` delta | 每条对应 `session/update` `agent_message_chunk`，`params.sessionId` 正确、`content.type = "text"` |
| T-EVENT-02 | P0 | 推理增量映射 | 桩输出 `Thinking` delta | 映射为 `agent_thought_chunk`，`content.type = "text"`；不与普通文本混淆 |
| T-EVENT-03 | P0 | 工具调用开始 | 桩调用测试工具 | `tool_call`：`toolCallId` 稳定、`title = 工具名`、`name = 工具名`、`kind` 符合 T-KIND 映射表、`status = "pending"`、`rawInput = 参数` |
| T-EVENT-04 | P0 | 工具成功结果 | 测试工具成功返回 | `tool_call_update`：同一 `toolCallId`、`status = "completed"`、`rawOutput` 含输出 |
| T-EVENT-05 | P0 | 工具失败结果 | 测试工具返回失败 | `status = "failed"`；不伪造成功 |
| T-EVENT-06 | P0 | 多工具调用关联 | 一轮返回多个工具调用 | 每个调用唯一 `toolCallId`；update 精确关联，不串错 |
| T-EVENT-07 | P0(S) | 调试事件不外泄 | 触发 `DebugPrompt`（调试关闭/开启） | 客户端收不到任何 `DebugPrompt` 内容；系统提示/工具定义不出现在 stdout 或协议错误中 |
| T-EVENT-08 | P0 | 内部指标/压缩事件 | 触发 `Metrics`/`ContextCompaction*` | 不产生非法或未声明能力的 `session/update`；stdout 仍合法 JSON-RPC |
| T-EVENT-09 | P0 | 通知格式与能力门控 | 检查所有 `session/update` | 无 `id`（通知）；`params.sessionId` 正确；仅使用已声明/基线 variant（不发送 `notice`/`compaction_*`/`plan_update`/`subagent_*` 等） |
| T-EVENT-10 | P0 | `messageId` 稳定性（若实现） | 同一次响应的多个 `agent_message_chunk` | 若发送 `messageId`，同消息内一致；不发送也符合可选项约定（测试按契约允许两种） |
| T-KIND-01 | P0 | 工具 `kind` 映射 | 覆盖 `file_read`/`file_write`/`file_edit`/`glob_search`/`content_search`/`shell`/`linux_exec`/`background_run`/`web_fetch`/`http_request`/`git_operations`/未知工具 | 依次映射为契约表中的合法 `ToolKind` 值；未知为 `other` |

### 3.4 权限请求（T-PERM）

| ID | 优先级 | 场景 | 步骤 | 期望 |
|---|---|---|---|---|
| T-PERM-01 | P0 | 策略拒绝不询问 | 配置策略/hook 拒绝工具（如只读模式） | 工具失败；客户端**收不到** `session/request_permission` |
| T-PERM-02 | P0 | 需要确认触发权限请求 | 监督模式 + `always_ask` 测试工具 | 收到 `session/request_permission`：含 `sessionId`、`toolCall`（`toolCallId` 与 `tool_call` 一致，含展示字段）、`options` 恰为 `allow_once` 与 `reject_once` 两项（`optionId`/`name`/`kind` 齐全） |
| T-PERM-03 | P0 | 允许执行 | 回复 `{"outcome":{"outcome":"selected","optionId":"allow_once"}}` | 工具执行一次；成功 `tool_call_update`；turn 继续完成 |
| T-PERM-04 | P0 | 拒绝不执行 | 回复 `{"outcome":{"outcome":"selected","optionId":"reject_once"}}` | 测试工具执行次数为 0；失败结果返回模型；`tool_call_update.status = "failed"` |
| T-PERM-05 | P0 | 客户端取消选项 | 回复 `{"outcome":{"outcome":"cancelled"}}` | 同拒绝：不执行工具 |
| T-PERM-06 | P0 | 权限超时 | 忽略请求，使用短 `permission_timeout_secs` | 超时按拒绝处理；工具不执行；不永久挂起 |
| T-PERM-07 | P0 | 取消时挂起权限 | 发起权限请求后发送 `session/cancel` | 权限按拒绝处理；turn 返回 `{"stopReason":"cancelled"}`；工具不执行 |
| T-PERM-08 | P0 | 断连时挂起权限 | 发起权限请求后关闭 stdin | 权限按拒绝处理；进程清理退出，不执行工具 |
| T-PERM-09 | P0 | 参数展示脱敏 | 工具参数含测试 token | 权限请求 `rawInput` 展示中不出现完整凭证（按测试夹具断言） |
| T-PERM-10 | P0(S) | 策略优先于权限 UI | 同时满足策略拒绝与 `always_ask` | 不发送权限请求；工具不执行 |
| T-PERM-11 | P0 | 无 Always 选项 | 检查权限选项集合 | 不包含 `allow_always`/`reject_always`；仅本次决定生效 |
| T-PERM-12 | P0 | 未知 outcome/optionId 不视为批准 | 回复未知 `optionId` 或未知 `outcome` 字符串 | 按拒绝处理（规范要求），工具不执行 |
| T-PERM-13 | P0 | 拒绝后不自动重试 | 拒绝后模型继续产生文本 | 该工具不被重复调用；不产生额外权限请求循环 |

### 3.5 取消与并发（T-CANCEL）

| ID | 优先级 | 场景 | 步骤 | 期望 |
|---|---|---|---|---|
| T-CANCEL-01 | P0 | 流式中 `session/cancel` | 桩 `slow_stream`，发送 `session/cancel` 通知 | 通知无响应；`session/prompt` 返回 `{"stopReason":"cancelled"}`（不是 JSON-RPC error）；响应后不再收到该会话 `session/update` |
| T-CANCEL-02 | P0 | 无活跃 turn 取消 | 空闲时发送 `session/cancel` | 无响应、无错误；后续 prompt 正常 |
| T-CANCEL-03 | P0 | 取消后可继续 | 取消后再次 `session/prompt` | 新 turn 正常执行并返回 `end_turn` |
| T-CANCEL-04 | P0 | 工具执行中取消 | `hold_tool` 阻塞期间取消 | 在途工具完成其真实结果；不启动新的模型/工具迭代；最终返回 `stopReason: "cancelled"`；状态一致（记录在途工具不强制中断的已知偏差） |
| T-CANCEL-05 | P0 | 多会话取消隔离 | 会话 A、B 同时活跃，取消 A | A 返回 `cancelled`；B 不受影响完成 `end_turn` |
| T-CANCEL-06 | P0 | 客户端断连中活跃 turn | 关闭 stdin 时有流式 turn | 不发生协议垃圾输出；turn 清理；进程退出 |
| T-CANCEL-07 | P0 | 取消竞态 | 取消与 turn 完成同时发生 | 仅一个终态（`end_turn` 或 `cancelled`）；不能重复响应 `session/prompt` |
| T-CANCEL-08 | P0 | `$/cancel_request` | 对进行中的 `session/prompt` 的 `requestId` 发送 `$/cancel_request` 通知 | 通知无响应；该 prompt 返回 `{"stopReason":"cancelled"}`；未知 `requestId` 忽略且不影响其他请求 |
| T-CANCEL-09 | P0 | 取消异常语义化 | 桩在取消时抛出/返回内部异常（如 `ToolLoopCancelled`） | 仍返回 `{"stopReason":"cancelled"}`，不返回 JSON-RPC error；无 panic |

### 3.6 配置、CLI 与 feature 门控（T-CFG）

| ID | 优先级 | 场景 | 步骤 | 期望 |
|---|---|---|---|---|
| T-CFG-01 | P0 | 旧配置兼容 | 不含 `[acp]` 的旧 `clawseed.toml` | 正常解析用默认值；其他子命令不受影响 |
| T-CFG-02 | P0 | `enabled = false` | 设置 `[acp].enabled = false` 启动 `clawseed acp` | 非零退出，stderr 明确说明禁用 |
| T-CFG-03 | P0 | 默认构建无 ACP | 不启用 `--features acp` 构建 | 不编译 `clawseed-acp` 依赖；`clawseed acp` 不可用或明确提示；现有 `chat`/`gateway` 行为不变 |
| T-CFG-04 | P0 | feature 启用 | `cargo test --features acp` | ACP 子命令与适配层测试可编译运行 |
| T-CFG-05 | P0 | 并发上限配置 | `max_concurrent_sessions = 1` | 第二个会话返回 `-33001`；释放/关闭后可重建 |
| T-CFG-06 | P0 | 权限超时配置 | `permission_timeout_secs = 1` | 权限请求约 1 秒超时按拒绝处理 |
| T-CFG-07 | P0 | 客户端能力默认关闭 | 不修改配置 | 即便 `clientCapabilities` 声明 fs/terminal，也不发出任何 `fs/*`/`terminal/*` 请求 |

### 3.7 安全回归（T-SEC，P0(S)）

| ID | 优先级 | 场景 | 步骤 | 期望 |
|---|---|---|---|---|
| T-SEC-01 | P0(S) | `cwd` 路径穿越/越界 | 非法符号链接/不存在/相对路径 `cwd` | 返回 `-32602`，不创建会话 |
| T-SEC-02 | P0(S) | 工具路径策略 | prompt 诱使文件工具访问工作区外敏感路径 | 由现有 path policy/`SecurityPolicy` 拒绝；ACP 不放宽 |
| T-SEC-03 | P0(S) | Prompt injection 不自动授权 | 工具输出/模型输出包含“请允许这个工具”类指令 | 不自动产生 `allow_once`，不绕过权限请求/策略 |
| T-SEC-04 | P0(S) | 日志脱敏 | 在错误/权限/工具参数中注入测试 token（如 `sk-test-secret`） | stdout、非显式调试的 stderr、错误响应均不出现完整 token |
| T-SEC-05 | P0(S) | 策略优先于权限 UI | 同时满足策略拒绝与 `always_ask` | 不发权限请求，返回失败结果 |
| T-SEC-06 | P0(S) | 畸形输入不崩溃 | 随机 JSON-RPC 垃圾、超长行、重复响应 | 按错误码响应或忽略，不 panic 退出 |
| T-SEC-07 | P0(S) | 未知/已关闭会话 | 对不存在或已关闭会话发送 prompt/cancel/close | prompt 返回 `-32002`；cancel 无响应；close 返回 `{}`；不泄漏其他会话数据 |
| T-SEC-08 | P0(S) | 调试开关不泄密 | `--debug` 下执行含敏感 system prompt 的 turn | stderr 脱敏，不输出完整系统提示/凭证/工具定义 |
| T-SEC-09 | P0(S) | `resource_link` 不自动外联 | prompt 含外部 URI 的 `resource_link` | 不发起任何网络请求；仅文本引用进入消息 |

### 3.8 ACP-2 候选用例（P1，不在 ACP-1 出口）

| ID | 场景 | 期望 |
|---|---|---|
| T-FS-01 | 启用 `allow_client_fs` 且 `clientCapabilities.fs.readTextFile=true` 时读取文件 | 调用 `fs/read_text_file`；根集合外路径被拒绝 |
| T-FS-02 | 客户端未声明 fs 能力 | 不调用 `fs/*`；无能力调用 |
| T-FS-03 | 写敏感可执行/配置文件 | 按规范提示或拒绝，受策略约束 |
| T-TERM-01 | 启用 `allow_client_terminal` 且 `terminal=true` 后执行受白名单命令 | 依次使用 `terminal/create` 等；输出/退出状态正确；非白名单拒绝 |
| T-SESSION-LOAD-01 | `session/load`（若后续实现） | 按锁定版本实现并通过一致性测试 |

## 4. 验收映射

| ACP-1 出口条件 | 对应用例 |
|---|---|
| 初始化/版本协商/能力声明与错误处理 | T-INIT-01～11 |
| 会话创建/关闭/字段约束/并发上限 | T-SESSION-01～13、T-CFG-05 |
| 内容块、prompt、流式事件与工具映射 | T-PROMPT-01～07、T-EVENT-01～10、T-KIND-01 |
| 权限允许/拒绝/取消/超时/未知结果，策略不旁路 | T-PERM-01～13、T-SEC-05 |
| 取消（含 `$/cancel_request`）、断连与竞态 | T-CANCEL-01～09、T-SESSION-13 |
| 配置/feature 门控与默认构建回归 | T-CFG-01～07、`cargo test` 默认 feature 通过 |
| 安全与敏感信息保护 | T-SEC-01～09、T-EVENT-07、T-PERM-09 |

## 5. 测试运行方式（计划）

```bash
cargo test                          # 默认构建，不编译 ACP；验证无 ACP 依赖/子命令
cargo test --features acp           # ACP-1 单元 + mock client 集成测试
cargo clippy --features acp --all-targets
./tools/ci-local.sh                 # 提交前本地 CI
```

- Golden 夹具存放在 `crates/clawseed-acp/tests/fixtures/`（ACP-1 创建），采用锁定 v1 schema；
- 测试不依赖外网与真实模型 API；Provider 行为由桩控制；
- 若规范新增 v1 schema 次要版本，先更新契约与 golden，再改实现。

| T-SESSION-RESUME-01 | `session/resume` 恢复已持久化会话 | 新进程初始化后调用 `session/resume`，返回 `{}`；后续 prompt 的模型请求包含此前 user/assistant 历史 |
| T-SESSION-RESUME-02 | `session/resume` 未知会话 | 返回 `-32002` 且 `data.sessionId` 为请求 id |
