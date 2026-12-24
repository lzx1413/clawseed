# 聊天输入排队、插话与打断开发计划

> 状态：已实施（2026-12-24）。  
> 参考 dsh-Go 的聊天页输入模式（`steer` / `queue` / `interrupt`），只借鉴协议与交互机制，不复制其代码。

## 背景

当前 ClawSeed 在运行中发送消息会被拒绝：

- Gateway `SessionActor::check_can_start()` 在 `status == "running"` 时返回 `SESSION_BUSY`。
- `SessionCommand::Abort` 只取消当前 turn 的 `CancellationToken`，没有队列续发语义。
- Agent `run_turn()` 一轮只接收一条初始 user message，只在迭代边界检查取消，没有中途注入通道。
- Android `ChatViewModel.sendMessage()` 在 `accumulator.isGenerating` 时直接返回 `false`，输入条只有发送/停止两个动作。

用户需要在 AI 生成期间继续输入，并能选择消息如何进入当前对话：

- 插话（`steer`）：不打断当前轮，Agent 在下一步看到；
- 排队（`queue`）：等当前轮结束后自动进入下一轮；
- 中断并发送（`interrupt`）：停止当前轮，优先处理这条消息；
- 等待中的消息可以立即发送、改为插话或撤回编辑。

## 已确认决策

| 决策 | 结论 |
|---|---|
| 运行中直接发送的默认模式 | `steer` |
| 队列持久化 | 首版不持久化，只保存在 `SessionActor` 内存；Gateway 重启后 pending 丢失可接受 |
| 点停止按钮时队列中的消息 | 自动继续下一条 |
| 当前轮出错时队列中的消息 | 暂停，保留 pending 供用户处理 |
| 客户端范围 | 只改 Android 客户端；不改 web/CLI 客户端，旧客户端协议保持兼容 |

> 说明：服务端 Gateway 与 Agent 必须修改才能提供真正的服务端队列和插话能力；“只改 Android”指客户端侧只实现 Android，不改 web/CLI。

## 非目标

- 不做队列跨 Gateway 重启的持久化、恢复与多副本同步。
- 不做运行中动态修改 system prompt、工具列表或工具定义。
- 不做插话中断模型流式输出；插话只在安全边界生效。
- 不做队列消息的富文本编辑，只支持撤回后回到输入框再改，或编辑纯文本内容（如后续需要）。
- 不改 web/CLI 客户端；不新增 REST 队列接口（WS 协议优先）。

## 语义约定

### 发送模式

```text
enum SendMode {
  now,        // 空闲时直接开始一轮；运行中由客户端降级为 steer
  steer,      // 插入当前轮下一步
  queue,      // 等当前轮结束后的下一轮
  interrupt,  // 停止当前轮，然后优先处理本条
}
```

- 空闲时任何模式都按 `now` 处理，直接启动 turn。
- 运行中 `now` 等价于 `steer`。
- `interrupt` 是原子的：先取消当前 turn，等其结束（`TurnFinished`）后优先启动该消息，再继续已有队列。
- 停止按钮：取消当前 turn；若 `next_turn` 非空，自动启动队首。若当前轮出错，队列暂停，不自动启动。

### Host 队列槽位

```text
next-step        当前轮下一步消费的插话（steer）
next-turn        当前轮结束后按顺序启动的排队消息（queue）
interrupt-prompt 中断后优先启动的消息（interrupt）
```

### 消息状态

客户端展示的 pending 状态由服务端 inbox 快照/事件驱动：

- `queued`：等待下一轮（`next-turn`）
- `steering`：等待当前轮下一步（`next-step`）
- `stopping`：中断发送已接受，等待旧轮结束
- `unsent`：无运行中的 turn 但仍在 inbox 中（例如 gateway 重启后保留场景，首版内存队列不会出现）
- `failed`：发送未送达，可编辑重发或撤回

## 总体架构

```text
Android ChatScreen / ChatViewModel
        │  WS: message(mode, request_id) / queue_update / abort
        ▼
Gateway WebSocket (ws.rs)
        ▼
SessionActor (session_runtime.rs) ── 权威 inbox（next-step / next-turn / interrupt-prompt）
        │  启动 turn / 注入 steer / 取消 token
        ▼
Agent run_turn (clawseed-agent/src/agent/turn.rs)
        │  迭代边界消费 steer，追加 user 消息到 history 末尾
        ▼
Provider（保持 append-only prompt 前缀）
```

核心原则：

1. **队列以 Gateway `SessionActor` 为权威**，客户端只做乐观展示与对账。
2. **插话在 Agent 迭代边界注入**，不打断进行中的模型流或工具调用。
3. **所有新增队列状态不进入 system prompt**，只在协议和 UI 层可见。
4. **旧客户端不带 `mode` / `request_id` 的 `message` 帧保持现有行为**（运行中返回 `SESSION_BUSY`）。

## 协议设计

### 客户端 → Gateway

#### 发送消息

```json
{
  "type": "message",
  "request_id": "uuid-v4",
  "mode": "steer | queue | interrupt",
  "content": "文本",
  "media_ids": ["..."],
  "debug": false,
  "run_id": "可选"
}
```

- `request_id` 用于幂等：重试、断线重发、多端重复提交返回同一结果，不重复入队。
- 缺省 `request_id` 时服务端生成；缺省 `mode` 时沿用旧行为（运行中拒绝）。
- 附件/媒体沿用现有 `resolve_image_message` 校验与持久化路径。

#### 更新队列项

```json
{
  "type": "queue_update",
  "item_id": "queue-item-id",
  "action": { "kind": "remove" }
}
```

支持动作：

- `remove`：从 inbox 移除，客户端把文本/附件还回输入框；
- `steer`：把 `next-turn` 项移动到 `next-step`；
- `edit`（可选）：替换队列项文本（需要先确认是否保留附件）。

错误码：

- `QUEUE_ITEM_NOT_FOUND`：不存在或已被消费；
- `QUEUE_ITEM_CLAIMED`：已被当前轮认领，无法撤回/改插话；
- `SESSION_DELETING`：会话删除中。

### Gateway → 客户端

#### 发送确认

```json
{
  "type": "message_ack",
  "request_id": "uuid-v4",
  "item_id": "queue-item-id 或 null",
  "status": "started | queued | steered | stopping | failed",
  "error": "可选错误信息"
}
```

- 空闲直接启动：`started`；
- 入队：`queued` / `steered`；
- 中断发送已接受、等待旧轮退出：`stopping`；
- 失败：`failed`，客户端保留输入框/失败气泡。

#### 队列更新事件

```json
{
  "type": "queue_updated",
  "inbox": [
    {
      "id": "item-id",
      "request_id": "uuid-v4",
      "content": "文本",
      "mode": "steer | queue | interrupt",
      "slot": "next-step | next-turn",
      "created_at": "2026-12-24T12:00:00Z"
    }
  ]
}
```

- 每次入队、消费、移除、改插话、turn 启动后广播给该会话所有订阅连接。
- 首版发完整快照，客户端按 `id` 对齐；队列规模有上限，不需要增量协议。

#### 会话快照

`SessionRuntimeSnapshot::to_view_json()` 增加 `inbox` 字段（结构同 `queue_updated`），保证：

- 重连/新客户端看到当前等待中的消息；
- 多个 Android 设备看到同一队列；
- 与 `session_snapshot` 的既有 epoch/seq 同步机制一起工作。

## Gateway 实现

### 数据结构

在 `crates/clawseed-gateway/src/session_runtime.rs` 增加：

```rust
struct InboxState {
    next_step: VecDeque<PendingPrompt>,
    next_turn: VecDeque<PendingPrompt>,
    interrupt_prompt: Option<PendingPrompt>,
    seen_request_ids: HashMap<String, String>, // request_id -> item_id / started
}

struct PendingPrompt {
    id: String,
    request_id: String,
    content: String,
    attachments: Vec<ImageAttachment>,
    media: Vec<MediaRef>,
    mode: SendMode,
    created_at: DateTime<Utc>,
    source_connection_id: Option<ConnectionId>,
}
```

约束：

- 队列最大深度可配置（默认 16），超出返回 `QUEUE_FULL`。
- `seen_request_ids` 保留最近 N 条（或随 item 生命周期清理），防止重复提交。
- `PendingPrompt` 进入 inbox 前完成与现有 `start_message` 相同的模型路由、图片/媒体校验；校验失败不入队。
- `SessionCommand` 增加 `QueueUpdate { item_id, action, reply }`；`SendMessage` 的 `frame` 携带 `mode/request_id`。

### 消息处理流程

`start_message` 改为按状态分流：

1. 校验并解析用户消息（内容/附件/媒体/模型路由）。
2. `request_id` 命中已接受记录：返回对应 ack，不重复处理。
3. 会话空闲：
   - 立即持久化 user 消息并 `launch_turn()`；
   - 返回 `started`。
4. 会话运行中：
   - `steer`：压入 `next_step`，返回 `steered`；通过 Agent steering 通道交给当前 turn。
   - `queue`：压入 `next_turn`，返回 `queued`。
   - `interrupt`：
     - 记录 `interrupt_prompt`；
     - 取消当前 `cancel_token`，清理 pending question/approval（沿用现有 Abort 逻辑）；
     - 返回 `stopping`；
     - `handle_turn_finished`（cancelled）时优先启动 `interrupt_prompt`，再启动 `next_turn`。
   - 无 `mode`（旧客户端）：保持 `SESSION_BUSY`。

### Turn 结束调度

修改 `handle_turn_finished()`：

| 结束原因 | 行为 |
|---|---|
| 正常完成 | 若 `next_turn` 非空，弹出队首并启动下一轮 |
| 用户 abort | 若 `next_turn` 非空，弹出队首并启动下一轮（停止按钮自动续发） |
| 错误 | 暂停队列，不自动启动；保留 pending，等待用户重试/撤回/发送 |
| 删除/关闭 | 清空 inbox，取消所有 pending |

启动下一轮前必须完成当前 turn 的状态落盘与 `agent_end` 事件发布，避免重叠写入历史。

### 队列操作

- `remove`：仅允许移除仍在 `next_step` / `next_turn` 的项；成功后广播 `queue_updated`；若已进入执行则返回 `QUEUE_ITEM_CLAIMED`。
- `steer`：把 `next_turn` 项移动到 `next_step` 尾部；对 `next_step` 项幂等返回成功；广播更新。
- 撤回后客户端将内容还原到输入框；服务端不再保留该条内容。
- 服务端移除/消费后，`seen_request_ids` 仍保留一段时间，避免同 request_id 的迟到重试重新入队；如果客户端显式重新发送，应生成新 request_id。

### 中断与停止细节

- `Abort` 命令（停止按钮）与 `mode=interrupt` 共用取消逻辑，但 `interrupt_prompt` 只由 `mode=interrupt` 设置。
- `abort` 时若存在 `interrupt_prompt`（理论上不会，因为 interrupt 自身已取消），优先保留该消息。
- `Abort` 返回 `aborted` / `no_active_response` 保持不变；停止续发由 actor 在 `TurnFinished` 内完成，不依赖客户端再发一次消息。
- 删除会话时沿用现有 tombstone + cancel + 等待 actor 队列流程，同时清空 inbox，拒绝新的入队请求。

### 多端与重连

- 任何队列变化都广播 `queue_updated`，连接重连后通过 `session_snapshot` 的 `inbox` 恢复。
- 其他设备发出的消息同样显示为 pending；首版是否允许其他设备撤回/改插话需要按来源权限判断，至少允许查看，操作按 `item_id` 统一处理。
- 客户端发送时携带 `request_id`，服务端回显的 `user/message` 事件需带同一 `request_id`，供客户端消去乐观气泡。现有 WS 事件中若没有该字段，需要在 user message 事件/持久化消息中补充；否则客户端以 `message_ack.item_id` 与队列快照对账。

## Agent 实现：steer 注入

### Steering 通道

在 `Agent` 或 turn 参数中增加 steering 接收端：

```rust
pub struct SteerMessage {
    pub id: String,
    pub content: String,
    pub attachments: Vec<ImageAttachment>,
    pub media: Vec<MediaRef>,
}
```

Gateway 在 `launch_turn()` 时把当前 turn 的 `next_step` 通道交给 Agent；Agent 在 `run_turn()` 内轮询/接收。

实现可用：

- `Arc<Mutex<VecDeque<SteerMessage>>>`（actor 侧 push，Agent 侧在安全边界 drain）；
- 或 `tokio::sync::mpsc::UnboundedReceiver<SteerMessage>`。

首版推荐共享队列 + 在边界 drain，便于 gateway 在 turn 结束时取回未消费消息。

### 消费边界

只在以下安全点消费 steer，保证工具调用与结果配对完整：

1. **每个 `for iteration` 循环开头**（`crates/clawseed-agent/src/agent/turn.rs` 的 `run_turn`），在 `maybe_compact_context_with_cancel()` 和构造 provider messages 之前；
2. **工具调用批次全部结束后**，下一轮模型请求之前；
3. 不在模型流式输出中途、不在 `tool_call` 与 `tool_result` 之间插入。

消费动作：

- 按到达顺序逐条取出 steer；
- 对每条消息执行与普通用户消息一致的富化流程：`prepare_turn` 的等价逻辑、`inject_turn_context()`（按 section delta）、`inject_recalled_memory()`；
- 作为普通 `ChatMessage::user(enriched)` 追加到 `history` 末尾；
- 更新 `current_turn_user_index` 为最新 user 消息；如需精确持久化本轮多条 user 消息，改为记录本轮 user 消息索引列表或使用消息 id。

### Turn 结束时未消费的 steer

- 如果当前轮在没有下一步的情况下结束（最终回答、无工具调用），把未消费的 steer 返回给 Gateway，放入 `next_turn` 队首，按顺序启动下一轮。
- 如果当前轮被用户 abort，未消费的 steer 同样返回 Gateway，由队列续发逻辑决定（用户 abort 后自动继续队首）。
- 若 steer 已注入并写入历史，则属于当前轮，不返回。

### 持久化与 resume

现有 `AssistantTurnCommit` 假设一轮只有一条 user 消息，`enriched_user_content` 更新最后一条 user 记录。支持 steer 后需要调整：

1. **注入时立即持久化**：每条 steer 作为 user 消息通过 `backend.append()` 写入对应 session，写入的是最终发送给 provider 的 enriched content；
2. **提交 assistant 时只更新对应消息**：
   - `AssistantTurnCommit` 增加 `turn_id` 范围或 `enriched_user_message_ids`，避免 `UPDATE messages ... ORDER BY id DESC LIMIT 1` 覆盖错误的 user 行；
   - 或者把 steer 消息与初始 user 消息都关联到同一个 `turn_id`，提交时按 `turn_id` 更新各自 enriched 内容；
3. **resume 字节一致**：加载历史后恢复的 provider messages 必须与 live turn 请求逐字节一致；steer 追加位置、富化内容和工具消息序列都要一致；
4. **regenerate 兼容**：`remove_last_assistant_turn` 需要能处理一轮含多条 user 消息的情况，明确删除范围（最后一条 assistant 及其之前本轮所有 user 消息，还是只删 assistant）。首版建议：若本轮存在 steer，则 regenerate 删除本轮全部 user+assistant 后重发初始 user（或禁用 regenerate，需在实现前确认）。

### 上下文压缩

- steer 注入后按现有逻辑参与上下文压缩，压缩边界保持确定性；
- 推荐在迭代边界先消费 steer，再执行 `maybe_compact_context_with_cancel()`，避免刚注入的消息在当轮被压缩摘要吞掉；
- 压缩摘要请求的 view 在 resume 时保持一致。

## Prompt Cache 与 Context 成本

| 场景 | 稳态成本 | 单次变化成本 | Resume 成本 | 前缀影响 |
|---|---|---|---|---|
| 排队（`queue`） | 0 token | 启动下一轮时增加该 user 消息 token | 不重复注入 | 追加在末尾，旧前缀不变 |
| 插话（`steer`） | 0 token | 增加该 user 消息 token（一次） | 0 额外 token（持久化 enriched 字节） | 追加在末尾，旧前缀不变 |
| 中断发送（`interrupt`） | 0 token | 沿用已有 `[interrupted by user]` 部分 assistant + 新 user 消息 | 不重复注入 | 取消后的历史前缀稳定 |
| 队列 UI 状态 | 0 token | 0 token | 0 token | 不进入 prompt |

约束：

- 系统提示保持字节稳定，不因队列/插话重建；
- 不把队列快照、待发数量、steering 提示注入 system prompt 或额外 user block；
- steer 的富化使用现有 `[Context]` / `[Context update]` 增量与 section 标记，避免重复注入未变化 section；
- 持久化 steer 时必须保存实际发送的 enriched content，确保 resume 与 live 请求字节一致。

## Android 实现

### SDK 与协议层

涉及：

- `clients/android/sdk/core/src/main/kotlin/dev/clawseed/sdk/core/ClawSeedSession.kt`
- `clients/android/sdk/core/src/main/kotlin/dev/clawseed/sdk/core/DefaultClawSeedSession.kt`
- `clients/android/sdk/core/src/main/kotlin/dev/clawseed/sdk/core/client/ChatClient.kt`
- `clients/android/sdk/core/src/main/kotlin/dev/clawseed/sdk/core/model/`（事件模型）

改动：

- `sendMessage` 增加重载/参数：`mode: SendMode`、`requestId: String?`、`mediaIds`；保留旧签名兼容现有调用；
- 新增 `sendQueueUpdate(itemId, action)`；
- 解析并分发 `message_ack`、`queue_updated`、`session_snapshot.inbox`；
- `ChatEvent` 增加队列快照/队列更新事件；
- 重连后根据 snapshot 中的 inbox 恢复 pending 展示；
- 断线重发沿用同一 `request_id`，依赖服务端幂等。

### 状态与对账

涉及 `clients/android/app/src/main/kotlin/dev/clawseed/demo/ui/chat/ChatViewModel.kt`、`ChatSessionStore.kt`、`ChatModels.kt`：

- `ChatUiState` 增加 `pendingPrompts: List<PendingPrompt>`；
- `PendingPrompt` 字段：`requestId`、`itemId?`、`content`、`mode`、`slot?`、`status`（queued/steering/stopping/failed）、`attachments`、`createdAt`；
- 发送流程：
  1. 立即插入乐观 pending（避免重复点击）；
  2. 发送带 `request_id` + `mode` 的 `message` 帧；
  3. 收到 `message_ack` / `queue_updated` / user 消息回显后对账；
  4. 失败标记 `failed`，可编辑重发或撤回；
- 去掉 `ChatViewModel.sendMessage()` 中 `accumulator.isGenerating` 的拒绝逻辑；
- 运行中直接发送默认 `steer`；空闲发送为 `now`；
- 停止按钮调用 `abortGeneration()`；队列续发由 gateway 推送，客户端只处理事件；
- 撤回成功把内容还回输入框/草稿（若用户已在输入新内容，不覆盖新输入，可回到对应草稿存储）。

### UI

涉及 `ChatScreen.kt`、`components/ChatBottomBar.kt`、`components/MessageBubble.kt`、字符串资源：

- 输入条：
  - 空闲且输入非空：发送键；
  - 运行中且输入为空：停止键；
  - 运行中且输入非空：发送键（默认插话），长按弹出 `插话 / 中断并发送 / 排队` 模式菜单；
  - 菜单选择绑定打开时的草稿、会话和连接代际，防止切换会话后误发；
- 对话底部渲染 pending 气泡，状态文案：
  - 「插话 · 下一步生效」
  - 「排队中 · 本轮结束后发送」
  - 「正在停止本轮」
  - 「未发送」/「发送失败」
- pending 气泡操作：
  - 「立即发送」：若运行中，发送 `interrupt` 新请求或把该 item 改插话/移到队首（实现前确定协议；首版可复用 `interrupt` 发送同一内容，成功后移除原 item）；
  - 「改为插话」：`queue_update action=steer`；
  - 「撤回」：`queue_update action=remove`，内容回到输入框；
  - 失败气泡：「编辑后重发」；
- 生成中提示（输入框占位/提示文案）说明可直接插话；
- 所有新增文案同步 `values/strings.xml` 与 `values-zh-rCN/strings.xml`。

## 竞态与边界情况

1. **interrupt 与 turn 结束竞态**：actor 单线程处理命令，取消后若 turn 已自然完成，`TurnFinished` 仍会按结果调度 `interrupt_prompt` 优先启动。
2. **abort 后立即 send**：新客户端使用 `mode=interrupt` 原子处理；旧客户端 abort 后立刻发送若撞上 `SESSION_BUSY`，仍按旧行为返回错误，客户端可重试。
3. **steer 到达时 turn 正在结束**：未消费 steer 返回 gateway 入 `next_turn` 队首，不丢消息。
4. **steer 与工具调用配对**：只在工具批次完成后注入，禁止插在 `tool_call` 与 `tool_result` 中间。
5. **多端重复提交**：同一 `request_id` 幂等；不同 `request_id` 相同文本视为两条消息。
6. **撤回与认领竞态**：item 已被当前轮认领时 `queue_update` 返回 `QUEUE_ITEM_CLAIMED`，客户端提示太晚。
7. **连接切换/重连**：`request_id` 重试幂等；重连 snapshot 恢复 inbox；客户端按当前连接代际忽略旧响应。
8. **Gateway 重启**：首版内存队列丢失；已持久化的 running 会话由 `recover_interrupted_sessions()` 标记为 interrupted。客户端重连后 pending 列表为空，不自动重发。
9. **会话删除/关闭**：清空 inbox，取消 turn，拒绝新消息。
10. **错误结束**：队列暂停，pending 保持可见，用户可撤回/改插话/手动重发；不自动无限重试。

## 改动范围

### Rust — Gateway

| 文件 | 改动 |
|---|---|
| `crates/clawseed-gateway/src/session_runtime.rs` | `InboxState` / `PendingPrompt`、`SendMode`、队列深度、`SessionCommand::QueueUpdate`、`start_message` 分流、`handle_turn_finished` 调度、interrupt/abort 逻辑、snapshot `inbox`、`queue_updated` 广播 |
| `crates/clawseed-gateway/src/ws.rs` | 解析 `message` 的 `request_id/mode`，处理 `queue_update`，发送 `message_ack`，`user` 消息事件补充 `request_id`（按需） |
| `crates/clawseed-gateway/src/session_backend.rs` / `session_sqlite.rs` | 支持一轮多条 user 消息的持久化/resume 修正（`AssistantTurnCommit` / 更新 enriched user 的方式） |
| 配置 schema（如需队列深度） | `GatewayConfig` 增加队列上限配置（默认 16） |

### Rust — Agent

| 文件 | 改动 |
|---|---|
| `crates/clawseed-agent/src/agent/turn.rs` | steering 通道参数、迭代边界消费、steer 富化与追加、未消费消息返还、压缩顺序 |
| `crates/clawseed-agent/src/agent/state.rs` | `current_turn_user_index` 支持多条 user 消息、恢复逻辑、`record_interrupted_assistant` 兼容 |
| `crates/clawseed-agent/src/agent.rs` | Agent 持有/构建 steering 通道，或 turn API 增加参数（保持旧调用兼容） |

### Android

| 文件 | 改动 |
|---|---|
| `clients/android/sdk/core/.../ClawSeedSession.kt` | `SendMode`、`sendMessage(mode, requestId)`、`queueUpdate`、队列事件/快照接口 |
| `clients/android/sdk/core/.../DefaultClawSeedSession.kt` | 透传新参数，维护队列状态或暴露事件 |
| `clients/android/sdk/core/.../client/ChatClient.kt` | 发送 `request_id/mode`、`queue_update`；解析 `message_ack` / `queue_updated` / snapshot inbox |
| `clients/android/sdk/core/.../model/` | 新增事件模型与 `PendingPrompt` 数据模型 |
| `clients/android/sdk/android/.../ChatSessionStore.kt` | 事件对账、pending 状态、abort 与队列续发事件处理 |
| `clients/android/app/.../ui/chat/ChatViewModel.kt` | 去掉运行中发送拦截、乐观 pending、模式默认 steer、失败/撤回处理 |
| `clients/android/app/.../ui/chat/ChatScreen.kt` | 长按发送模式菜单、pending 气泡操作、输入条行为 |
| `clients/android/app/.../ui/chat/components/ChatBottomBar.kt` | 运行中可发送、停止键与发送键切换、长按入口 |
| `clients/android/app/.../ui/chat/components/MessageBubble.kt`（或新组件） | pending 气泡与状态标签/操作 |
| `clients/android/app/src/main/res/values*/strings.xml` | 中英文文案 |

### 文档

- 本开发计划；
- 实现完成后更新 `docs/en/modules/gateway.md` / `docs/zh/modules/gateway.md` 的 WS 协议说明；
- 更新 `docs/en/android-demo.md` / `docs/zh/android-demo.md` 的聊天输入行为；
- 若影响 Agent turn 流程，更新 `docs/en/modules/agent.md` / `docs/zh/modules/agent.md`。

## 测试与验证

### Gateway 测试

- 空闲发送立即启动；
- 运行中 `queue` 入队、turn 完成后自动启动队首；
- 运行中 `steer` 进入 `next_step`，Agent 在下一步消费；
- `interrupt` 取消当前轮并在 `TurnFinished` 后优先启动；
- 停止按钮（abort）后队列自动续发；
- 错误结束暂停队列，不自动启动；
- `queue_update` remove / steer 生效，已认领返回 `QUEUE_ITEM_CLAIMED`；
- 同一 `request_id` 重复提交幂等；
- 重连 snapshot 包含 inbox；多订阅连接收到 `queue_updated`；
- 删除/关闭会话清空队列并拒绝新消息。

### Agent 测试

- steer 只在迭代边界/工具批次完成后注入；
- 一轮多条 user 消息时 history 结构完整，不破坏 tool_call/tool_result 配对；
- turn 结束时未消费 steer 返还；
- resume 后 provider messages 与 live turn 逐字节一致；
- 系统提示跨轮 + resume 字节稳定（`system_sha` 不变）；
- 未变化轮次无额外注入；steer 只增加自身消息 token；
- 上下文压缩边界确定性。

### Android 测试

- 运行中发送默认 `steer`，长按菜单可选三种模式；
- 乐观 pending 气泡随 ack/queue_updated/回显正确更新；
- 撤回后内容回到输入框且不覆盖新输入；
- 失败气泡可编辑重发；
- 停止按钮与队列自动续发的 UI 状态；
- 重连/快照恢复 pending；
- 旧签名调用兼容。

### 验证命令

```bash
cargo check
cargo test -p clawseed-gateway
cargo test -p clawseed-agent
cargo test --test agent_integration
./tools/ci-local.sh
```

Android：

```bash
cd clients/android && ./gradlew test
```

若涉及真机 UI 交互，补充 Android 真机验证；同时按 Prompt Cache 要求检查 `system_sha`、`cache_hit_ratio` / `cached_input_tokens` 与 `common_prefix_messages`。

## 分阶段实施

1. **Phase 1 — Gateway 队列与中断**
   - `SessionActor` inbox、`request_id`、`message_ack`、`queue_updated`、snapshot `inbox`；
   - `queue` / `interrupt` / `abort` 续发、错误暂停、`queue_update remove`；
   - 协议向后兼容。
2. **Phase 2 — Agent steer 注入与持久化**
   - steering 通道与安全边界消费；
   - 多 user 消息持久化 / resume / regenerate 处理；
   - `steer` 模式、`queue_update steer`、Android「改为插话」；
   - prompt cache / resume 回归测试。
3. **Phase 3 — Android 完整体验**
   - 长按发送模式菜单、pending 气泡操作、撤回/失败恢复、多端同步展示；
   - 文案与无障碍、真机验证。

## 待实现前确认的小项

- 「立即发送」对排队消息的具体协议：复用 `interrupt` 发送同内容并移除原 item，还是新增 `queue_update action=send_now`。
- 撤回/编辑排队消息时附件与媒体的处理：首版是否只允许撤回纯文本，带附件的消息仅支持「改为插话」。
- 多端是否允许非发送方撤回/改插话（首版可先按 item 全局可操作，或记录来源连接限制）。
- regenerate 在含 steer 的一轮上的行为（删除整轮还是禁用）。


## 实现备注（2026-12-24）

- Gateway：`SessionActor` 内存 inbox 已实现（`next-step` / `next-turn` / `interrupt-prompt`），协议新增 `message_ack`、`queue_updated`、`queue_update_ack`、`user_message_injected` 与 snapshot `inbox`；当前轮完成或用户 abort 后自动启动队首，错误暂停队列。
- Agent：`steer` 在迭代边界/工具批次结束后追加为普通 user 消息；新增 `TurnEvent::UserMessagePrepared` 与 `SteerInjected`，初始用户消息的富化内容通过不递增 `history_version` 的 `update_last_user_content()` 持久化。
- Android：`ChatSessionStore` 维护 pending 气泡并对账 `message_ack` / `queue_updated` / `user_message_injected`；运行中发送默认 `steer`，长按发送选择模式；支持立即发送、改为插话、撤回、失败重试。
- 真机/模拟器验证中发现并修复两处竞态：停止按钮改用带 `turn_id` 的 WS `abort`（仅在 WS 不可用时回退 REST），避免重复 abort 取消刚被队列自动续起的下一轮；`user_message_injected` 在历史已持久化该用户消息时不再重复追加气泡。
- 首版限制：「立即发送」通过撤回原队列项再发 `interrupt`（或空闲时直接发送）实现；「撤回」只恢复文本，附件/图片草稿不在 pending 模型内保留；带图片的消息走现有 `sendImageDraft` 路径，按默认 `steer` 处理。
- 验证：`cargo fmt --check`、`cargo clippy -p clawseed-gateway -p clawseed-agent -p clawseed-config --tests`、`cargo test -p clawseed-agent`、`cargo test -p clawseed-config -p clawseed-gateway`、`./gradlew :sdk:core:test :sdk:android:testDebugUnitTest :app:compileDebugKotlin --offline` 均通过。
