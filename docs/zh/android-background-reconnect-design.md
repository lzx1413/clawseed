# Android 后台持续运行与前端重连设计

> 状态：已修订，待评审
>
> 目标版本：Android 客户端与 `clawseed-gateway`
>
> 关联文档：[Android 后台长程任务开发计划](android-background-long-running-tasks-plan.md)、[Android Demo](android-demo.md)、[Gateway 模块](modules/gateway.md)

## 1. 背景

用户发起一轮聊天、定时 AI 任务或后台命令后，可能很快锁屏、切到其他 App，或者让系统回收重建 Activity。期望行为是：

- 已经开始的执行继续在后台完成，不因为息屏、切后台或 UI 断开而停止；
- 回到 App 或界面重建后，前端重新连接/同步，拿到完整或正在流式生成的最新状态；
- 定时任务触发后，即使用户没有打开对应会话，也能执行完成并通过通知告知；
- 进程被强行杀掉时，不重放带副作用的操作，而是保留可判断的中断状态。

当前实现已经具备前台服务、本地 PRoot 网关和基础 WakeLock，但“后台继续跑”和“前端可重连”仍有结构性缺口。

## 2. 现状与根因

| 问题 | 代码位置 | 影响 |
| --- | --- | --- |
| turn 绑定在 WebSocket 连接上 | `crates/clawseed-gateway/src/ws.rs` | 客户端 WebSocket 关闭/报错时转发循环执行 `cancel_token.cancel()`，正在执行的 turn 被取消 |
| Agent 与事件转发属于单条连接 | `crates/clawseed-gateway/src/ws.rs` 的 `handle_socket` / `process_chat_message` | 新连接无法直接订阅正在执行的 turn，也没有 live 状态快照；Agent 持有 `&mut` 跨整个 turn |
| UI 状态属于 Activity | `ChatViewModel.kt` 的 `sessionSlots`、`ChatAccumulator`、`viewModelScope` | Activity 重建/销毁后累积状态和事件收集丢失，无法直接恢复流式 UI |
| 会话连接池与 UI 状态分离 | `SessionManager.kt`、`ChatViewModel.kt` | 连接可以留在池里，但 UI 投影、通知和事件游标没有 app 级 owner |
| 定时 AI 任务绕开会话体系 | `ClawseedService.kt` 的 `executeScheduledTask()` | 使用临时 `ClawSeed.createSession()`，不在 `SessionManager` 中，UI 无法观察实时进度 |
| WakeLock 覆盖不完整 | `ClawseedService.kt` 的 `startGenerationKeepAlive()` | 只跟随 `generatingSessionCount` 和后台命令数；定时任务没有登记，息屏后没有持锁 |
| 单例初始化竞态 | `ClawSeedAndroid.sessionManager()` | Service 与 ViewModel 在极端时序下可能拿到不同的 `SessionManager` 实例 |
| 远程工具注册按 session 清理 | `ws.rs` 的 `ToolSource::Remote { session }`、`unregister_by_source` | 同一 session 多连接时，一条连接断开会把其他连接注册的远程工具一并注销 |
| 首条消息路径绕过会话队列 | `ws.rs` 的 `first_msg_fallback` 分支 | 不经过 `session_queue.acquire`，多连接/并发 turn 时缺失串行保护 |
| `ask_user` 状态来源分散 | `AskUserManager::pending_for_session` 与连接内 `ask_user_request` 重放 | 新增 `LiveTurn.pending_question` 后若两处并存，重连会重复提问且状态可能漂移 |
| 缺少系统限制处理 | `AndroidManifest.xml`、设置页 | 没有电池优化豁免申请、厂商后台设置引导，也没有提示系统切断了后台网络 |
| 前端同步协议缺失 | `ChatClient.kt`、`ChatEvent.kt` | Reconnect 只重连连接，没有事件序号、快照、断档检测和重新同步机制 |

## 3. 设计目标与非目标

### 3.1 目标

1. **后台执行独立于 UI 生命周期**：已开始的 turn 不因 Activity 销毁、界面重建、WebSocket 断开或连接切换而取消。
2. **前端可重连、可重建**：界面重新进入或传输重连后，通过快照 + 事件游标恢复当前消息、流式正文、thinking/tool 过程、待回答问题和运行状态。
3. **本地网关是权威状态源**：持久化历史、当前 turn 状态、事件序号和最终结果都以 gateway 为准；客户端 Store 是可替换投影。
4. **统一执行形态**：交互聊天、定时 AI 任务、后台命令、WebDAV 备份共用一套后台宿主与保活规则。
5. **不重放副作用**：进程被杀/服务重建后，不自动重放已经开始或中断的 shell/设备动作；已派发但结果丢失的远程工具调用同样不重放；中断必须可判断并保存状态。
6. **统一协议**：客户端与 gateway 同步升级，所有连接统一使用快照 + 游标续传语义，不保留旧版连接能力协商或断线取消分支。

### 3.2 非目标

- 不实现“永远不被系统杀掉”的保活；不引入双进程互保、定时拉活或开机自启引擎。
- 不在第一版引入 Workspace 后台进程、Sub-agent 或统一 AgentRun 调度体系。
- 不把静音音频、常驻定位等增强保活作为默认依赖。
- 不改变模型对话语义、工具安全策略和消息持久化格式方向；协议变更由客户端与 gateway 同步升级。

## 4. 总体架构

```mermaid
flowchart TB
    subgraph AndroidApp["Android 应用进程"]
        UI["Compose UI\nChatViewModel（薄绑定）"]
        Store["app 级 ChatSessionStore\n会话投影 / 游标 / 通知"]
        Service["ClawseedService\n前台服务 + WorkLeaseTracker + WakeLock"]
        GW["EmbeddedGateway\n本地 clawseed gateway 子进程"]
        UI <--> Store
        Store <-->|"WebSocket 订阅\nREST 快照/历史"| GW
        Service --- Store
        Service --> GW
    end

    subgraph Kernel["gateway 进程"]
        Runtime["SessionRuntime（按 session 常驻 actor）\nAgent / turn 执行 / live state / seq / epoch"]
        DB[("SQLite 会话存储\nmessages / timeline / state")]
        Runtime <--> DB
    end

    Store <-->|"本地回环 127.0.0.1\n控制 + 事件流"| Runtime
```

核心原则：

1. **Gateway SessionRuntime 是唯一权威执行者**：turn 在 gateway 中执行，连接只负责订阅和控制。
2. **两条独立的存活线**：
   - Android 前台服务负责让 App 进程、gateway 和 app 级连接活着（有活跃工作时持 WakeLock）；
   - gateway 的 turn 不要求发起它的连接持续在线。
3. **UI 只是可丢弃投影**：`ChatViewModel` 不再拥有会话状态；Activity 重建只重新观察 app 级 Store。
4. **事件有游标，状态有快照**：每个 session 的事件带单调 `seq` 和 `runtime_epoch`；重连用 `last_seq` 续传，无法续传时回退到快照 + REST 历史重建。
5. **统一连接语义**：所有连接都支持断线续跑与快照/续传；WebSocket 断开只移除订阅者，不取消 turn。
6. **异步发布不阻塞权威状态机**：快照、订阅、event ring 和状态迁移在 session actor 内原子完成；慢订阅者通过独立队列和控制帧处理，绝不反压 turn。

## 5. Gateway 设计

### 5.1 SessionRuntime 模型

在 `AppState` 中按 `session_key`（现有 `gw_<session_id>`）维护 `SessionRuntime` 注册表。每个 session 由一个 **per-session actor task** 独占管理，外部只能通过 mpsc 命令与该 actor 交互。

```rust
enum SessionCommand {
    SendMessage(..),
    Regenerate(..),
    Abort { reply: oneshot::Sender<AbortOutcome> },
    AskUserResponse(..),
    RemoteToolsChanged { connection_id: SubscriberId, tools: Vec<RemoteToolSpec> },
    RemoteToolsRemoved { connection_id: SubscriberId },
    Subscribe { subscriber: SubscriberHandle, resume: Option<ResumeRequest>, reply: .. },
    Unsubscribe(SubscriberId),
    Snapshot { view: SnapshotView, reply: oneshot::Sender<SessionSnapshot> }, // Full | State
    Sync { last_seq: u64, epoch: Option<String>, reply: .. },
    Delete { reply: oneshot::Sender<DeleteOutcome> },
}

struct SessionRuntimeState {
    session_key: String,
    agent: Option<Agent>,             // idle 时由 actor 持有；turn 中 move 给 turn task，TurnFinished 归回
    state: SessionState,              // idle / running / error
    active_turn: Option<LiveTurn>,    // 当前 turn 的权威流式状态
    seq: u64,                         // 当前 actor 生命周期内按 session 单调递增事件序号
    epoch: String,                    // 每个 SessionRuntime actor 实例创建时生成的运行时标识
    recent_events: EventRingBuffer,   // 最近连续序号事件窗口（按事件数 + 字节上限）
    subscribers: BTreeMap<SubscriberId, SubscriberHandle>, // 有界出站队列，慢消费者不阻塞 turn
    turn_id: Option<String>,
    turn_started_at: Option<DateTime<Utc>>,
    history_version: u64,             // 从持久化历史读取并随已提交历史变更递增
    pending_delete: Option<DeleteWaiter>,
}

// turn task 的内部回传（不占外部命令通道的阻塞等待）：
// TurnFinished { agent: Agent, result: TurnResult, persistence: Result<CommitOutcome> }
```

并发与所有权约束：

- **`Agent` 同一时刻只由一个执行者持有**：idle 时保存在 actor state；启动 turn 时 actor 将 `Agent` move 给 turn task（state 中置空），turn task 通过有界事件 channel 向 actor 发送流式事件，结束时回传 `TurnFinished { agent, result, persistence }`，actor 接收后归还 `Agent` 并迁移状态、广播终态。actor 在 turn 期间仍处理 Subscribe/Sync/Snapshot/Abort/AskUserResponse/RemoteTools*/Delete 等不依赖 `Agent` 的命令。
- 不能在 `Arc<Mutex<SessionRuntime>>` 上让整个 turn 持锁：否则快照、订阅、abort、状态查询都会被正在运行的 turn 阻塞。
- `seq` 分配、`LiveTurn` 更新、`recent_events` 写入、订阅者广播和状态迁移必须在 actor 内串行完成，保证所有订阅者看到一致顺序。
- `SessionCommand::Subscribe` / `Sync` 中的快照捕获与订阅者挂载在同一 actor 消息内完成：订阅者从 `snapshot.seq + 1` 开始接收实时事件，避免“取快照后到订阅生效前”丢事件或重复事件。
- 模型选择（`apply_model_selection`）、插件/工具刷新（`refresh_tools_if_stale`）、远程工具规格和 persona/workspace 校验在 turn 启动前由 actor 应用到 `Agent`；turn 运行中的远程工具提供者变化通过共享 provider registry 动态路由，不修改已 move 给 turn task 的 `Agent`，下一轮启动前再同步工具规格。
- 会话并发只由单 actor 保证：同一 session 同一时间最多执行一个 turn。所有入口（首条 `message`、后续 `message`、`regenerate`、定时任务、REST 控制入口）都必须先经过 actor，不允许绕过。
- 空闲回收需要有界策略：建议引入 idle TTL / LRU 上限（可配置），至少保留所有有订阅者、正在运行或有未读终态的 session；回收前注销远程工具提供者、停止 actor 并从注册表移除，避免长期内存增长。重建 actor 会生成新的 `epoch`（见 5.3）。

`LiveTurn` 至少包含：

- `turn_id`、`run_id`、`started_at`
- `accumulated_text`（当前 turn 已产生的全部 assistant 文本）
- `thinking` / `timeline`（thinking、tool call、tool result 等 UI-only 过程；与最终落库的 timeline 结构一致）
- `pending_question: Option<AskUserRequest>`（等待用户回答的结构化问题）
- `metrics: Option<ResponseMetrics>`、`presentations`（当前 turn 已收集的富内容）
- 当前 streaming 占位消息标识（仅用于崩溃恢复与历史去重，不参与 `history_version`）
- 其他会改变 UI 的一次性状态（例如 `image_context` 省略的图片 ID、`debug_prompt` 等，随快照恢复）

### 5.2 turn 执行与连接解耦

执行流程：

1. 任一已连接客户端（或服务端控制入口）向 actor 发送 `message` / `regenerate` 命令。
2. actor 校验状态后启动 turn task，生成 `turn_id`、分配 `seq`，向所有订阅者广播 `turn_started`（或复用现有 `agent_start` 语义并补充 `turn_id`/`seq`）。
3. turn task 持有本轮 `Agent`，通过有界事件 channel 向 actor 产出 chunk、thinking、tool call/result、compaction、metrics 等；actor 的发布路径负责：
   - 更新 `LiveTurn`；
   - 分配 `seq` 并写入 `recent_events`；
   - 广播给所有当前订阅者；
   - 按现有策略增量持久化部分 assistant 文本（500ms 级别），并在完成时写最终 assistant 消息、timeline、metrics、presentation 和 enriched user message。
4. turn 完成、失败或显式取消时：
   - 确认持久化结果成功写入（失败语义见 5.5）；
   - 更新 SessionRuntime 为 `idle`/`error`，清空 `active_turn`；
   - 广播带 `turn_id`、`seq` 的 `done` / `error` / `aborted` 终态事件。

关键行为变化：

- **WebSocket 关闭只移除订阅者，不取消 turn**：所有连接统一采用断线续跑语义，不再按连接能力区分。
- 只有以下情况取消 turn：
  - 客户端显式发送 `abort` 或调用 `POST /api/sessions/{id}/abort`；
  - turn 自身超时/模型/工具错误；
  - gateway 进程关闭（此时 turn 无法继续，按中断处理）；
  - 用户主动停止服务/关闭 gateway 或删除会话。
- **断线期间的 turn 照常执行并持久化**。用户回来后若 turn 已完成，可从历史读到最终回复；若仍在运行，可从快照恢复流式展示。
- **连接不直接参与 turn 的转发循环**：turn 不持有 `sender`/`receiver`。连接只是订阅者之一，订阅者使用有界出站队列；慢消费者不能反压或阻塞 turn（处理方式见 5.3）。

#### Turn 串行、删除与生命周期

- turn 串行只由 per-session actor 保证：actor 在收到 `SendMessage`/`Regenerate` 时校验 `state == idle` 后才启动 turn；turn task 不再额外持有 `session_queue` guard，避免双重串行和潜在死锁。`session_queue` 若继续保留，只用于外部数据库清理写屏障。
- 首条消息 fallback、后续 `message`、`regenerate`、定时任务、REST 控制入口全部先发往 actor；删除现有 `first_msg_fallback` 绕过队列的路径。
- turn 运行中收到新的消息/`regenerate` 返回 `SESSION_BUSY`（第一版保持）。
- `DELETE /api/sessions/{id}`：先写 tombstone，再向 actor 发送 `Delete`；actor 取消当前 turn（若存在）、进入 `deleting` 状态并登记待删除回执，不阻塞等待；等 `TurnFinished` 到达、持久化收尾后由 actor 触发/确认数据库清理并回复 DELETE。`deleting` 期间拒绝新订阅、新 turn 和 `register_tools`。
- `abort`：actor 取消当前 turn 的 cancel token 后立即回复已接受（保持现有 REST/WS 立即返回语义）；最终中断持久化与 `aborted` 终态广播由 turn task/`TurnFinished` 路径完成，调用方通过终态事件或状态查询确认。
- 连接处理函数不持有 turn guard、不等待 turn 完成，只负责传输、订阅和把命令转发给 actor。

#### 远程工具（Android 侧工具）

当前网关在 turn 中通过连接处理 `tool_call_request` / `tool_result`。解耦后：

- 每个连接仍通过 `register_tools` 注册自己可执行的远程工具，但注册信息必须与 **subscriber/connection 身份** 绑定，而不是像现在这样只按 `ToolSource::Remote { session }` 归属。同一 session 多连接时，应按 `(connection_id, tool_name)` 维护提供者集合；一条连接断开只移除自己的注册，不能误删其他连接的提供者。
- `Agent` 使用的远程工具规格在 turn 启动前由 actor 按当前在线提供者汇总并写入 `Agent`：连接 `register_tools`/断开通过 `RemoteToolsChanged`/`RemoteToolsRemoved` 更新共享 provider registry，actor 在下一轮启动前同步工具规格；turn 运行中的工具路由读取共享 provider registry，不改已 move 给 turn task 的 `Agent`。工具名冲突时定义确定的路由优先级（发起当前 turn 的主订阅者优先，其次按注册顺序/最近可用连接），并在响应中记录实际执行的提供者。
- 当 turn 调用远程工具时，向“当前具备该工具且仍在线”的连接发送请求并等待结果。远程工具的等待/执行不能持有 session actor 锁，不得阻塞快照、abort 或其他事件发布。
- 如果没有在线提供者：
  - 在有限等待窗口（例如 5–10 秒，可配置）内等待客户端重连/注册；
  - 超时后向 agent 返回明确的工具失败结果（如 `client_not_connected`），turn 继续，不永久阻塞。
- **已派发给具体连接的调用禁止重放**：如果请求已经发送给连接 A，随后 A 断线或结果丢失，即使 A 重连或连接 B 提供同名工具，也必须让该 call 以 `client_disconnected` 失败，不能重新派发。否则设置闹钟/发送消息/修改设备状态等副作用会被执行两次。
- 每个远程工具调用带唯一 `call_id`；客户端应在重连/重复投递场景下按 `call_id` 幂等去重，并回传结果或明确的失败。
- 客户端重连后重新 `register_tools`，后续新的工具调用可正常路由。
- 定时任务由 Service 侧连接负责提供 `device_info`、定位、闹钟等工具；turn 运行期间该连接保持附着，UI 可作为额外订阅者附着同一 session。

#### `ask_user` 与 `abort`

- `SessionRuntime` 是 pending question 的唯一权威状态源：`AskUserRequested` 写入 `LiveTurn.pending_question`，并通过事件广播给当前订阅者。
- `AskUserManager` 不再保存 pending 请求本体或独立维护重放列表：pending 数据只存在 `LiveTurn.pending_question`（及快照）。`AskUserManager` 仅保留无状态的响应解析/格式校验（或超时计时器仅回报 request_id 给 actor，由 actor 修改 `LiveTurn`）。连接建立时不再调用 `pending_for_session` 额外发送 `ask_user_request`，统一由 `session_snapshot.active_turn.pending_question` 或续传事件恢复。
- 重连快照携带 `pending_question`；任意已连接且有权限的客户端可提交 `ask_user_response`，服务端校验 `request_id`/`turn_id` 与当前 turn 后清除并广播 `ask_user_acknowledged`（含 `request_id`、结果状态），保证多订阅者一致。
- `abort` 仍支持 WebSocket 与 REST 两种入口；取消后按现有语义持久化中断内容和 `[interrupted by user]` 标记，并广播终态 `aborted`。abort 由 actor 串行处理，若已无运行中 turn 返回 `no_active_response`。
- 会话删除（DELETE `/api/sessions/{id}`）仍沿用现有 tombstone + 取消 + 等 session 队列排空语义，但等待对象改为 actor/turn task 的 guard 释放。

#### 并发与多订阅者

- 同一 session 允许同时存在多个订阅者：例如聊天 UI 与 Service 定时任务连接，或 Activity 重建期间的新旧连接短暂重叠。
- turn 运行中收到新的 `message`／`regenerate` 命令时，保留现有 `SESSION_BUSY` 语义或按配置排队；第一版建议保持 `SESSION_BUSY`，避免改变客户端预期。
- `regenerate` 的历史裁剪（`remove_last_assistant_turn`）、持久化删除和下一轮 turn 启动必须在同一 actor 消息内完成；多客户端并发 regenerate 时只有一个成功，其余收到错误。
- 不同客户端带来的模型选择（`apply_model_selection`）只作用于其发起的 turn（或按显式会话配置），不能并发修改共享 `Agent` 的其它字段；persona/workspace 仍是 write-once 绑定。
- 会话列表/删除/重命名等既有 API 继续以 `SessionBackend` 为准；正在运行的 session 可在列表条目中暴露 `state`/`running` 字段供客户端展示，但运行态以 runtime 为准（见 5.6）。

### 5.3 事件序号、live 状态与环形缓冲

- `epoch` 是每个 SessionRuntime actor 实例创建时生成的运行时标识（随机 UUID / 实例 nonce）：gateway 重启或该 session actor 因 idle 回收后重建都会变化，随 `session_start`、`session_resumed`、`session_snapshot` 下发。`seq` 只在单个 actor 实例生命周期内按 session 单调递增；`epoch` 不匹配时客户端强制走快照，因此 actor 重建后 `seq` 归零不会与新连接误续传。
- 参与状态恢复需要排序去重的事件必须带：
  - `seq: u64`
  - `turn_id: string`（若属于某个 turn）
  - 保留原有顶层 `type` 和字段，避免破坏解析。
- **会改变 UI/会话状态的事件集合**全部纳入 seq：`agent_start`/`turn_started`、`chunk`、`thinking`、`tool_call`、`tool_result`、`ask_user_request`、`ask_user_acknowledged`、`context_compaction_*`、`chunk_reset`、`image_context`、`debug_prompt`、`done`、`error`、`aborted`。其中 `image_context`、`debug_prompt` 等一次性状态也写入 `LiveTurn`/快照，重连可恢复。
- **纯传输/遥测帧**（心跳、pong、传输层 metrics 等）不带 `seq`，不进入 `recent_events`，不影响客户端 seq 连续性判断。
- 全局 `state.event_tx` 广播的 session 级事件（如 compaction/cron 结果）与 turn 内事件都必须进入同一个 per-session 发布函数，由 actor 统一排序分配 seq；不能出现两条独立路径分别发送同 session 事件。
- `recent_events` 保存最近一段**跨 turn 的连续全局序号**事件窗口，带事件数上限与字节上限（可配置）。裁剪时只从最旧一端连续裁剪，维护 `oldest_seq`，确保 `last_seq + 1 ..= current_seq` 的可续传判断无洞。
- 订阅者使用有界出站队列：
  - 队列满时不能阻塞 turn，也不能假设还能把 `resync_required` 塞进同一个满队列；
  - 第一版采用：置位该订阅者 overflow 标记，停止投递普通事件，通过独立小容量控制通道尽力发送 `resync_required` 后关闭该连接；客户端重连后走 `session_snapshot`。
  - 显式 `sync` 命令只在未溢出的正常连接上支持，用于不重建连接即可重新对齐。
- 快照大小需要有上限或分片策略：长 turn 的 `accumulated_text` + `timeline` 可能超过单帧限制。超限时可按 `snapshot_id` + `chunk_index`/`chunk_count` 分片发送，或转为 REST `/state` + `/messages` 后备重建。actor 内只做轻量状态拷贝/构造快照对象，JSON 序列化、分片和发送在订阅者/发布任务中执行，不能阻塞 actor 和其他订阅者。
- 事件不是控制面的唯一凭据：客户端带游标续传失败时必须能回退到快照 + REST 历史，保证长时间离线/进程重启后仍可恢复。

### 5.4 WebSocket 同步协议

所有客户端连接统一采用新的同步协议。为避免现有握手顺序冲突，第一版固定使用 URL query 参数携带同步信息，不使用 `connect` 帧（当前服务端在读取 `connect` 帧前就已发送 `session_start`，且 `connect` 帧中的 `session_id` 并未参与会话绑定）。

1. **连接参数**：客户端建立 `/ws/chat` 时通过 query 参数携带：
   - `session_id`：目标会话；
   - `last_seq`（可选）与 `epoch`（可选，或使用最近一次服务端下发的 epoch）。
2. **服务端初始化帧序**：
   - 服务端先发送现有 `session_start`，包含 `epoch`；
   - 服务端在 actor 内原子生成同步结果：
     - **续传**：`epoch` 匹配、`last_seq <= current_seq`，且 `recent_events` 连续覆盖 `last_seq + 1 ..= current_seq`。发送 `session_resumed`（含 `epoch`、`from_seq`、`to_seq`），随后按顺序发送缺失事件帧；
     - **快照**：其他所有情况（无 `last_seq`、`epoch` 不匹配/gateway 已重启、`last_seq > current_seq`、缓冲溢出等）。发送 `session_snapshot`（含 `epoch`、`seq` 和当前 `active_turn` 完整状态）。
   - 同步阶段完成后，服务端只推送 `seq > 同步末尾 seq` 的实时事件。
   - 快照生成、订阅挂载和后续实时事件的排入必须保证不丢不重：在 actor 内完成“捕获快照 + 以 `snapshot.seq + 1` 挂载订阅者”，避免并发发布事件落在两者之间。
3. **断档与重同步**：
   - 客户端发现 `seq` 跳号、`seq <= last_seq` 的重复帧（可丢弃）、`epoch` 变化、收到服务端 `resync_required`，或本地状态无法与快照对齐时，发送同步请求或重连，重新走 `session_snapshot`（并刷新 REST 历史）。
   - 未发生 overflow 的正常连接可以发送显式同步命令（例如 `{"type":"sync","last_seq":...,"epoch":"..."}`），用于不重建连接的情况下重新对齐；已 overflow 的连接按 5.3 关闭后重连走快照。
   - 服务端处理 `sync` 命令同样在 actor 内原子完成：返回 `session_resumed` + 缺失事件，或 `session_snapshot`；同步应答和实时事件必须按 seq 顺序送达，不得插入旧事件。

示例快照：

```json
{
  "type": "session_snapshot",
  "session_id": "b1d9...",
  "epoch": "0f7c2a4e-...",
  "seq": 128,
  "state": "running",
  "turn_id": "7e02...",
  "run_id": null,
  "turn_started_at": "2026-12-18T10:00:00Z",
  "history_version": 41,
  "active_turn": {
    "text": "正在分析代码……",
    "thinking": "先定位入口函数……",
    "timeline": [
      { "kind": "thinking", "content": "先定位入口函数……" },
      { "kind": "tool_call", "id": "call_1", "name": "shell", "args": {} }
    ],
    "pending_question": null,
    "metrics": null,
    "ui_notices": { "image_context_omitted_ids": [], "debug_prompt": null }
  }
}
```

示例事件帧：

```json
{ "type": "chunk", "seq": 129, "turn_id": "7e02...", "content": "下一步" }
```

```json
{ "type": "resync_required", "session_id": "b1d9...", "epoch": "0f7c2a4e-...", "reason": "buffer_overflow" }
```

#### 与 REST 持久化历史的对账

- `GET /api/sessions/{id}/messages` 仍返回持久化历史；为消息补充稳定标识与 turn 关联（例如 `id`、`turn_id`、`status: complete|streaming|interrupted`），便于客户端把持久化的部分 assistant 占位消息与 `active_turn` 合并去重。
- `history_version` 是会话历史的唯一对账水位：仅当**已提交的历史变更**发生时递增——turn 启动时用户消息落库、最终/中断 assistant 消息落库或替换、消息删除等；流式期间每 500ms 更新 `status=streaming` 占位文本**不递增**。该值随历史持久化，gateway 重启或 actor 重建后从存储继续递增，不归零。快照与 `/messages` 响应都携带该版本。
- 客户端投影规则：
  - 已完成消息来自 REST 历史；
  - 当前正在生成的 turn 以 `session_snapshot` / 实时事件为准；
  - REST 历史中 `status=streaming` 的 assistant 占位消息不直接渲染为已完成消息，而是与 `active_turn` 按 `turn_id` 合并去重；`status=interrupted` 显示中断态并保留已有部分；
  - 收到 `done` 后，最终 assistant 消息已落库且 `done.full_response` 为权威内容，客户端用最终消息替换活动 turn 投影并清空 live 状态；后续如刷新历史应能读到同一条 `complete` 消息；
  - 收到 `session_snapshot` 时比较 `history_version` 判断是否需要刷新 REST 历史；
  - 若 active turn 对应的 user message 已写入历史（当前在 turn 启动前持久化），快照通过 `history_version` 提示客户端刷新；若尚未写入，则客户端以事件/历史中的 user message 为准，避免重连后丢失当前提问。
  - 完整重同步时先取快照记录 `history_version`，再拉 `/messages`；若响应中的 `history_version` 与快照不一致，则重试对齐后再应用，避免历史与 `active_turn` 来自不同时刻。
- 快照与事件都按 `turn_id` 归属，避免重连时把上一轮的 partial 文本拼到新一轮；不属于当前 `turn_id` 的事件不得混入当前 turn 投影。

### 5.5 持久化与进程重启

- 现有增量保存：首个 chunk 后 append assistant 占位消息，之后每 500ms `update_last`，完成时覆盖为最终消息。新增要求：
  - streaming 占位消息的 append/update 属于崩溃恢复投影，不递增 `history_version`；User 消息 append、最终/中断 assistant 提交、消息删除等已提交历史变更才递增 `history_version`。
  - 占位消息写入时标记 `status=streaming` 与所属 `turn_id`（如后端 schema 需要，增加列/JSON 字段并兼容已有数据库数据）；
  - 最终完成时更新为 `status=complete`，取消时标记 `interrupted` 并保留 `[interrupted by user]`；
  - 明确 turn 完成时的持久化顺序：先写最终 assistant 消息、timeline、metrics、presentation、enriched user message 和 compaction 状态，全部成功（或按可接受的部分失败策略记录）后才广播 `done` 并更新 runtime 为 `idle`。若关键持久化失败，不能广播成功 `done`：应进入 `error`/可重试状态，并在事件中携带 `code: PERSISTENCE_FAILED`，保留内存状态供下一次快照或历史修复。
- 将 timeline、metrics、presentation、pending question 等 live 状态在 turn 期间尽量维护在 SessionRuntime；最终完成/失败/取消时按现有接口落库。是否对 timeline 做周期性持久化可在实现时按恢复收益决定，第一版至少保证最终/取消路径完整落库，重启后通过历史可读；文档需明确“进程在 turn 中被杀会丢失尚未落库的 live timeline，但已持久化的部分文本必须标记为 interrupted，不被当作完整回复”。
- gateway 启动时扫描持久化 `state = running` 但内存 SessionRuntime 不存在的会话，以及带 `status=streaming` 的残留占位消息：
  - 将状态纠正为 `idle`/`error`（或由上层定时任务标记 `INTERRUPTED`）；
  - 将残留占位消息标记 `status=interrupted`（补中断标记），保留已有部分内容；
  - 清理/失效内存中的 `ask_user` pending 状态、cancel token 和 active turn id；
  - 绝不自动重放 turn 或已派发的工具动作。
- `epoch` 在每个 SessionRuntime actor 实例创建时生成：gateway 重启或 actor 因 idle 回收后重建都会变化，确保客户端面对新 actor 的 `seq=0` 不会误判为续传；`history_version` 从持久化存储恢复并继续递增。
- `session_snapshot` 在 idle 时返回 `active_turn: null`；客户端回到前台看到 idle 后通过历史获取最终回复。

### 5.6 REST API 变更

| 接口 | 变更 |
| --- | --- |
| `GET /api/sessions` | 条目补充 `state`/`running`（以及必要的 `turn_id`）；运行态优先取内存 SessionRuntime |
| `GET /api/sessions/{id}/state` | 已有 `state`、`turn_id`、`turn_started_at`；补充 `epoch`、`seq`、当前 `active_turn` 摘要和 `history_version`，作为 WS 不可用时的后备查询；与 WS `session_snapshot` 共用同一 `SnapshotView` 投影函数。runtime 存在时以 runtime 为准，无 runtime 时再读 DB |
| `GET /api/sessions/{id}/messages` | 新增消息标识、`turn_id`、`status`、`history_version` 等字段 |
| `POST /api/sessions/{id}/abort` | 语义不变，委托 SessionRuntime 取消运行中 turn |
| `DELETE /api/sessions/{id}` | 语义不变：tombstone、向 actor 发删除命令、取消 turn 并等待 `TurnFinished` 完成持久化收尾、清理数据 |
| `GET /api/sessions/running` | 语义不变，按运行中状态返回会话；以内存 SessionRuntime 的权威状态为准，DB 仅作为无 runtime 时的后备 |

状态权威性：SessionRuntime 是 running/idle/active_turn 的唯一权威；DB 中的会话状态由 actor 在状态迁移时持久化，仅作为重启/无 runtime 时的最近已知值与启动清理依据，其他代码不直接写 DB 运行态。命令行解析、WS 快照和 REST `/state` 共用同一投影构造，避免返回不一致字段。

协议字段与事件类型随客户端和 gateway 同步升级，不维护旧版本兼容分支；后续新增扩展字段时客户端仍按忽略未知字段处理。

## 6. Android 端设计

### 6.1 后台宿主与执行保活

`ClawseedService` 保持常驻前台服务，承载 `EmbeddedGateway` 和应用级运行时：

- 启动后使用 `specialUse` 前台服务类型，Manifest 补充对应的 `PROPERTY_SPECIAL_USE_FGS_SUBTYPE` 属性（写明具体 value 及说明用途）；通知保持 ongoing，按当前活跃工作显示状态（生成中 / 执行定时任务 / 后台命令 / 运行中）。
- 引入 `WorkLeaseTracker`（纯 Kotlin 可单测）：
  - `acquire(token, ttl)` / `renew(token)` / `release(token)` / `isActive`，支持多个来源与租约超时/看门狗；
  - token 包括 `chat-generation`、`scheduled-task:<taskId>`、`webdav-backup`、`background-command`、`alarm` 等；
  - 服务只在任意工作活跃时持有单个 `PARTIAL_WAKE_LOCK`（`setReferenceCounted(false)`），全部释放后释放；`onDestroy` 强制释放；
  - 取代分散在 `ExecutionKeepAlive.shouldKeepAlive` 与 `generatingSessionCount` 上的多处判断；生成态统一以 `ChatSessionStore` 的会话投影为唯一来源，`SessionManager` 只暴露派生计数或直接委托；后台命令轮询只负责更新对应 lease，短暂 HTTP 失败保留有界宽限，不影响其他 lease；
  - 防止租约泄漏：每个 lease 设置最大有效期/心跳续期；Service 定期对活跃 lease 与 gateway 权威状态（快照/`/api/sessions/{id}/state`）对账，发现 turn 已结束或 gateway 已重启则释放/纠正；异常路径（协程取消、连接丢失、超时）必须在 `finally`/看门狗中清理。
- 交互生成 lease：
  - 由 `ChatSessionStore` 唯一维护的生成状态驱动（`SessionManager` 不再独立观察生成事件），并在发送/`regenerate` 前同步登记，避免发送瞬间尚未拿锁；
  - **连接断开不能立即释放生成 lease**：turn 可能仍在 gateway 运行，lease 应保持到通过终态事件、重连快照或状态对账确认 turn 结束。
- 定时任务 lease：`executeScheduledTask` 在创建会话/发送消息前取得 `scheduled-task:<id>`，正常、异常、超时、取消均在 `finally` 中释放；WebDAV 备份同样处理。任务运行期间即使没有 UI 订阅，也保持前台服务和 WakeLock。
- 服务停止与中断语义：
  - 服务自动停止条件改为“未绑定、任务队列为空、无响铃、无任何活跃 lease”；
  - 用户主动停止服务/关闭开关时，应先向 gateway 发送 abort/停止内嵌 gateway，将运行中定时任务标记 `INTERRUPTED`，再释放所有 lease 和 WakeLock；不得留下 gateway turn 在后台继续跑但无人持有保活；
  - `onDestroy` 强制释放 WakeLock 并停止 gateway；若因系统回收/进程杀死导致 gateway 同时消失，下次启动按 5.5 的启动清理处理。
- 修正 `ClawSeedAndroid.sessionManager()`：在 `init()` 或加锁的懒创建中保证进程内唯一实例，Service、Store、UI 始终共享同一个 `SessionManager`；`ChatSessionStore` 同样必须进程内唯一并先于 Service/UI 初始化，避免两个 Store 各自维护游标和通知状态。
- 进程恢复语义：交互式启动可保留现有的 sticky/恢复策略；定时任务被系统中断后在 `ScheduledTaskStore` 标记 `INTERRUPTED`，不自动重放；gateway 启动时清理残留的 `running` 状态和 streaming 占位消息。

### 6.2 app 级 ChatSessionStore

新增应用级会话状态 Store。模块边界建议明确拆分：SDK 层负责协议、会话投影、游标与重同步状态机（可被其他嵌入方复用），app 层负责通知、前台服务绑定与 lease 回调，通过接口注入，避免 SDK 直接依赖 Android 通知/Service 实现细节。

Store 按 `sessionId` 持有 UI 投影：

- 连接状态、`SessionInfo`
- 已完成历史消息投影
- 当前活动 turn 的流式文本、thinking、tool timeline、metrics、待回答问题、错误
- 生成状态 `isGenerating`
- 同步游标：`epoch`、`lastSeq`、`turnId`、`historyVersion`、是否正在同步/需要重同步

其他约束：

- 事件收集、会话投影和通知触发运行在 app 级 `SupervisorJob` scope 中，不依赖 `viewModelScope`；Store 持有唯一的会话投影状态机，`ChatAccumulator` 合并进 Store（或退化为仅由 Store 调用的纯 reducer），不再作为独立 accumulator 拥有后台状态。
- `ChatViewModel` 变成薄绑定：
  - 观察当前 session 的 Store `StateFlow`，映射为 `ChatUiState`；
  - 用户操作（发送、regenerate、abort、回答 ask_user、切换会话）转发给 Store；
  - `onCleared()` 不再关闭后台会话 accumulator 或清除后台状态；Activity 销毁只影响 UI 订阅。
- 后台完成/失败通知改由 app 级 Store 或 Service 监听终态事件后触发（复用现有 `BackgroundJobNotifier` 的渠道与跳转目标），避免 Activity 被回收后没人发通知。
  - 除 `done`/`error`/`aborted` 外，Store 还要记录进入后台时已知的运行中 turn；重连/恢复后若通过 `session_snapshot` 或状态对账发现该 turn 已结束（running → idle）、而本地未收到终态事件（可能因断线或缓冲溢出），应补查 REST 历史并补发一次完成/失败通知，避免“静默完成”。
  - 通知去重：以 `turn_id` 为键，避免终态事件和快照补查重复通知。
- 会话池淘汰策略沿用 `SessionManager`：可见会话和未完成 turn 不被淘汰；Store 在会话离开池时释放对应投影，但要保留必要的通知去重/游标信息或在清理时同步移除。
- `SessionManager.disconnectOnBackground` 默认关闭且不用于 `ChatSessionStore` 的后台连接：App 退后台时需要保持订阅以接收终态、发通知并充当远程工具提供者；若用户明确断开连接，turn 仍会在 gateway 续跑，Store 在重连时通过游标/快照恢复。

### 6.3 重连与状态同步流程

客户端把同步分为三个层级：

1. **UI 重新附着**（临时切出 App、Activity 重建/配置变化）：
   - App 进程、前台服务、Store 与 WebSocket 都还活着；
   - 新 `ChatViewModel` 直接绑定 Store 的当前状态，无需重新请求网络；
   - UI 立即显示后台已累积的消息、流式内容、thinking/tool 过程和待回答提问。
2. **传输重连**（WebSocket 断开、重连、网关重启恢复后）：
   - `ChatClient` 在下一轮连接携带 `session_id`、`last_seq` 与 `epoch`；
   - 服务端返回 `session_resumed` + 缺失事件，或 `session_snapshot`；
   - Store 按快照/续传更新投影，随后接收实时事件；如收到 `resync_required`、`epoch` 变化或游标跳号，进入第 3 层。
3. **完整重同步**（长时间离线、事件缓冲溢出、epoch 变化）：
   - 通过 WS 同步命令或新连接获取 `session_snapshot`，记录 `epoch`/`seq`/`history_version`；
   - 拉取 `GET /api/sessions/{id}/messages` 重建已完成历史，并校验响应 `history_version` 与快照一致；不一致则重新对齐快照/历史后再应用；
   - 用快照替换活动 turn 投影，重置 `epoch`/`lastSeq`，再继续订阅。

Store 处理事件时的顺序规则：

```text
收到 session_snapshot:
  等待/暂停应用普通事件（或先缓存 seq > snapshot.seq 的帧）
  校验 epoch，替换活动 turn 投影为 active_turn
  按 history_version 决定是否刷新 REST 历史
  lastSeq = snapshot.seq
  继续应用 seq > lastSeq 的事件

收到事件帧:
  if epoch 变化: 忽略旧游标与旧 seq，触发完整重同步
  if seq <= lastSeq: 丢弃（重复）
  if seq == lastSeq + 1: 应用并更新 lastSeq
  if seq > lastSeq + 1: 标记需要 resync，触发完整重同步

收到 session_resumed:
  lastSeq 保持，等待随后的事件帧（从头缺失处连续应用）

收到 resync_required:
  触发完整重同步（重建历史 + 获取新快照/续传）

收到 done/error/aborted:
  更新生成状态与错误
  最终消息以历史/终态消息为准，清除活动 turn 投影
  触发后台通知（App 不在前台时，按 turn_id 去重）

重连后快照为 idle 且本地记录有运行中 turn:
  刷新历史，补发完成/失败通知（按 turn_id 去重）
```

### 6.4 `ChatClient` 与 SDK 协议适配

- `ChatClient` 连接 URL/握手增加 `last_seq`、`epoch`；记录 `turn_id` 与最后已应用序号。
- 解析新增事件前先处理同步控制帧：`session_snapshot`、`session_resumed`、`resync_required`；普通业务事件携带 `seq`/`turn_id` 供 Store 排序去重。
- 自动重连携带游标；同步状态统一由 `session_snapshot` / `session_resumed` / `resync_required` 驱动。
- `ClawSeedSession` / `DefaultClawSeedSession` 暴露同步完成状态、快照与错误事件；连接断开不再立即把本地生成态判为失败（后台 turn 可能仍在运行，是否失败由重连后的快照/状态决定）。
- 生成状态以 `ChatSessionStore` 的会话投影为唯一来源；`SessionManager` 不再独立订阅生成事件或维护另一套生成集合，只暴露从 Store 派生的计数（供会话池淘汰/兼容调用方）或直接委托。生成态在收到终态、重连快照 idle 或对账确认结束时清理，不能仅依赖连接生命周期；同步更新现有生成计数测试为验证派生语义。

### 6.5 定时任务统一执行路径

- 定时 AI 任务不再在 `executeScheduledTask()` 中创建脱离会话体系的临时 `ClawSeedSession`；改为在统一 SessionRuntime 的同一 `sessionId` 上启动 turn（带 `run_id`），任务的 `ScheduledTaskStore` 只负责幂等领取、运行记录和最终状态落库。
- 明确任务状态机与崩溃恢复：
  - `claimed`（已领取、尚未发送）与 `dispatched`（已发送消息/已启动 turn）分开记录；领取后、发送前崩溃可保持明确的未执行/可重试状态（需定义是否允许下次补跑，避免永久卡住）；
  - 已 `dispatched` 或已开始执行后进程被杀：按 `INTERRUPTED` 处理，不自动重放；
  - 完成/失败/取消/超时分别落库，并确保 `run_id` 与 turn 归属一致。
- 运行期间 Service 保持一条会话连接作为远程工具提供者（`device_info`、定位、闹钟等）和终态观察者；若 UI 此时打开同一会话，作为额外订阅者通过快照恢复实时进度，两者接收同一份事件流。Service 连接同样使用游标同步协议以便断线后续接。
- 任务完成、失败、取消、超时都要：写入 run 状态、释放对应 lease、结束或保留 Service 连接（按是否有其他活跃工作决定）、在 App 后台时发通知。现有 10 秒连接超时、5 分钟生成超时等策略继续保持或按任务类型明确配置；客户端/Service 侧超时到期后必须向 gateway 发送 `abort` 或等待其终态确认，不能仅本地放弃等待而让 turn 继续运行并提前释放 lease。
- 任务触发的 alarm/`WebDav` 等非对话路径同样通过 `WorkLeaseTracker` 持有执行期 WakeLock。
- 若任务运行期间被 UI 以 `SESSION_BUSY` 拒绝发送消息，UI 应展示“定时任务运行中”状态并提供取消/查看入口（后续 UI 增强，不改变第一版 `SESSION_BUSY` 语义）。

### 6.6 系统限制与厂商策略（第二阶段增强）

在网关/客户端解耦之后，补齐系统层的后台运行引导：

- Manifest 增加 `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`。
- 确认前台服务属性完整：`foregroundServiceType="specialUse"` 对应 `PROPERTY_SPECIAL_USE_FGS_SUBTYPE` 元数据要填写明确用途说明，满足 Android 14+ 及上架审核要求；验证从定时任务 Alarm/Receiver 触发或恢复 Service 时遵守 Android 12+ 后台启动 FGS 限制（exact alarm 权限/豁免），无法启动时走失败通知而不是静默丢弃。
- `BackgroundPolicy` 工具类：
  - 查询 `PowerManager.isIgnoringBatteryOptimizations`、`ConnectivityManager.restrictBackgroundStatus`、通知开关；
  - 发起 `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`，按能力回退到电池优化列表或应用详情页；
  - 按 `Build.MANUFACTURER/BRAND` 尝试打开厂商后台设置页（vivo 允许后台高耗电、小米省电策略、华为/荣耀应用启动管理、OPPO 后台行为、三星电池设置），目标 Activity 不可用时回退应用详情页；
  - 在 Service 运行期间注册默认网络回调，监听 `onBlockedStatusChanged`，记录系统切断后台网络的时间与原因，用于 UI 提示和诊断日志。
- 新增设置页“后台运行/后台保活”（Compose）：展示电池优化状态与一键申请、当前厂商开关入口与路径说明、通知权限、网络是否被系统限制；必要时在回前台且后台期间发生过网络受限/传输失败时给一次性轻提示。
- 增强保活（静音音频、粗略定位等）默认关闭，仅在真机证明必要后作为显式 opt-in 选项提供，并明确说明耗电与隐私影响；不作为基础架构依赖。

## 7. 模块与文件改动清单

### Gateway（Rust）

| 文件 | 改动 |
| --- | --- |
| `crates/clawseed-gateway/src/session_runtime.rs`（新增） | per-session actor、`LiveTurn`、`epoch`/`seq`/环形缓冲、订阅者与控制帧、turn task 生命周期与 `Agent` 所有权交接、删除等待、快照/续传/重同步 |
| `crates/clawseed-gateway/src/ws.rs` | 连接改为订阅/控制通道；移除断线即取消 turn；握手同步、续传、快照、`resync_required`、命令转发；远程工具按连接注册/注销 |
| `crates/clawseed-gateway/src/remote_tool.rs` | 提供者按连接身份管理、多提供者路由、已派发调用禁重放、`call_id` 幂等 |
| `crates/clawseed-gateway/src/api/sessions.rs` | `state`/`messages` 补充同步与消息元数据；runtime 优先于 DB 的查询合并；保持 abort/delete/running 语义 |
| `crates/clawseed-gateway/src/session_backend.rs`、`session_sqlite.rs` | 消息 id/`turn_id`/`status`/`history_version`、部分 timeline 持久化、启动时清理残留 running/streaming 占位 |
| `crates/clawseed-gateway/src/lib.rs` | `AppState` 增加 SessionRuntime 注册表、启动恢复与 epoch、路由/能力标记 |
| `crates/clawseed-gateway/src/ask_user.rs` | pending 状态与 SessionRuntime 统一/校验职责拆分 |
| `crates/clawseed-gateway/src/api/tests/*`、`ws.rs` 测试 | 断线续跑、重连快照/续传/断档、epoch 重启、abort、并发、遗留断线取消、远程工具与慢订阅者测试 |

### Android SDK / App（Kotlin）

| 文件 | 改动 |
| --- | --- |
| `clients/android/sdk/core/src/main/kotlin/dev/clawseed/sdk/core/client/ChatClient.kt` | 携带 `last_seq`/`epoch`、处理同步控制帧、序号排序、重连同步 |
| `clients/android/sdk/core/src/main/kotlin/dev/clawseed/sdk/core/model/ChatEvent.kt` | 解析 `seq`/`turn_id`/同步事件 |
| `clients/android/sdk/core/src/main/kotlin/dev/clawseed/sdk/core/ClawSeedSession.kt`、`DefaultClawSeedSession.kt` | 暴露同步状态与快照/事件信息；统一断线语义（断开不立即判失败） |
| `clients/android/sdk/android/src/main/kotlin/dev/clawseed/sdk/android/SessionManager.kt` | 与 Store 协同、线程安全、派生生成计数/会话池 |
| `clients/android/sdk/android/src/main/kotlin/dev/clawseed/sdk/android/ChatAccumulator.kt` | 合并进 `ChatSessionStore` 或改为仅由 Store 调用的纯 reducer，不再独立拥有后台状态 |
| `clients/android/sdk/android/src/main/kotlin/dev/clawseed/sdk/android/ChatSessionStore.kt`（新增） | app 级唯一会话投影（合并 `ChatAccumulator` 职责）、唯一生成态源、`epoch`/游标、通知回调、重同步状态机、按 `turn_id` 去重 |
| `clients/android/sdk/android/src/main/kotlin/dev/clawseed/sdk/android/ClawSeedAndroid.kt` | `sessionManager()` 线程安全单例；Store 单例初始化顺序 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/ClawseedService.kt` | 常驻前台服务、`WorkLeaseTracker` 接入、定时任务/备份 lease、租约对账、停止/中断语义、通知更新 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/WorkLeaseTracker.kt`（新增） | 多来源执行租约、TTL/看门狗与 WakeLock 控制，纯 JVM 可单测 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/ui/chat/ChatViewModel.kt` | 瘦身为 Store 绑定层，移除 Activity 级后台会话状态所有权 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/BackgroundJobNotifier.kt` | 由 app 级 Store/Service 触发后台完成/失败通知，支持快照补发与去重 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/scheduled/*` | 定时 AI 任务走统一 session turn 路径，claim/dispatch/中断状态机，超时 abort |
| `clients/android/app/src/main/AndroidManifest.xml` | 前台服务 `PROPERTY_SPECIAL_USE_FGS_SUBTYPE` 属性、电池优化权限（第二阶段） |
| 设置页与 `ui/settings/*`（第二阶段） | 后台运行/保活引导页与入口 |

## 8. 实施阶段

### P0：先修息屏停止与状态基础

交付：

- `WorkLeaseTracker`（含 TTL/看门狗）与 Service 统一 WakeLock 管理，覆盖交互生成、定时任务、WebDAV 备份、后台命令；
- `ClawSeedAndroid.sessionManager()` 线程安全单例；发送/`regenerate` 同步登记生成态；明确服务停止/中断时的 lease 清理；
- 补 `WorkLeaseTracker` 单测并更新现有 `ExecutionKeepAliveTest` 对应逻辑。

退出标准：

- 定时 AI 任务和交互生成期间息屏，WakeLock 在活跃期间持续持有、结束后释放；
- 无活跃工作时不会额外持锁；异常/泄漏场景租约能超时或被对账释放。

### P1a：Gateway 连接无关化与状态持久化

交付：

- per-session actor 模型、`Agent` actor 独占、首条消息/regenerate/定时入口统一经过 actor；
- actor/turn task 的 `Agent` 所有权与串行模型落地，断线不取消 turn；
- 持久化顺序与失败语义、`status`/`turn_id`/`history_version`、启动清理残留 running/streaming；
- 远程工具按连接注册/多提供者路由/已派发禁重放；`ask_user` 状态统一到 runtime；
- REST `state`/`running`/`messages` 的 runtime 优先与元数据。

退出标准：

- 客户端主动断开 WebSocket 后 turn 继续至完成并正确落库；
- 远程工具在多连接、断线重启后不重复执行副作用；运行中 DELETE/abort/regenerate 行为正确；
- gateway 重启后残留状态和部分消息被正确标记为中断。

### P1b：事件序号与重连同步协议

交付：

- `epoch`、`seq`、连续事件环形缓冲、快照/续传/`resync_required`/显式 `sync`；
- 慢订阅者控制通道/断开策略、快照分片或上限；
- WS 握手固定为 query 参数同步协议；
- 网关测试覆盖续传、快照、断档、epoch 变化、慢消费者与事件一致性。

退出标准：

- 客户端带正确游标重连能通过续传或快照获得无遗漏、无重复的流式状态；
- gateway 重启/缓冲溢出/队列丢弃时自动回退快照或完整重同步，不误用旧序号；

### P2：Android app 级 Store 与重连 UI

交付：

- `ChatSessionStore`（SDK/app 边界清晰）接管会话投影、游标、重同步与通知；
- `ChatViewModel` 薄绑定、Activity 重建/回收后重新附着；
- `ChatClient` 游标/epoch 重连与同步；
- 生成 lease 与 gateway 权威状态对账，断线不误释放；重连快照补发后台完成通知；
- 定时 AI 任务统一到同一会话执行路径，UI 可实时观察任务会话，明确 claim/dispatch/中断状态机。

退出标准：

- 生成中切后台/息屏，回前台或重建 Activity 后能看到完整或继续流式回复；
- 断开重连后无重复消息、无丢失 chunk，断档/epoch 变化时自动重同步；
- 后台完成时即使 Activity 已销毁也能收到可跳转对应会话的通知，包括断线期间错过的完成；
- 定时任务运行中锁屏/后台不停止，完成后状态与通知一致，崩溃后不重复执行。

### P3：系统限制处理与可选增强

交付：

- 电池优化豁免入口、厂商后台设置引导、网络受限检测与提示；
- 设置页后台运行状态展示；
- 按真机结论决定是否提供默认关闭的 opt-in 增强保护。

退出标准：

- 设置页能准确显示电池优化/通知/网络受限状态，并正确打开系统或厂商目标页；
- 受管机型关闭电池优化后，后台 turn 稳定性满足验收；不支持的页面回退到应用详情页。

## 9. 测试与验收

### 9.1 单元测试

- `WorkLeaseTracker`：多来源 acquire/release、重复调用幂等、部分 release 不误释放、TTL 超时、续期、异常/finally 释放、清空后释放锁。
- 网关 SessionRuntime：seq 单调递增、快照与实时事件在并发发布下不丢不重、环形缓冲溢出触发 `resync_required` 并断开、慢订阅者队列满不阻塞 turn、actor 在 turn 期间仍能响应快照/abort/删除请求、`epoch` 在 actor 重建时变化、`history_version` 在 streaming 占位更新时保持不变。
- 远程工具：按连接注册/注销互不影响、多提供者路由、已派发断线返回失败且不重放、重复 `call_id` 幂等。
- 客户端 Store：快照替换、重复 seq 丢弃、跳号/epoch 变化触发重同步、`done` 后活动 turn 清空、历史与活动 turn 去重、`image_context`/`debug_prompt` 快照恢复、Activity 重建后附着恢复、快照 idle 补发通知与去重。

### 9.2 网关/集成测试

- 发起 turn 后断开 WebSocket，等待 turn 完成，验证历史与状态正确、未触发取消。
- turn 中途用 `last_seq`+`epoch` 重连：验证收到缺失事件且不重复；携带过旧 `last_seq`、错误/缺失 epoch、gateway 重启或 actor 回收重建后旧序号时收到快照。
- 快照捕获与并发事件发布竞态测试：无丢事件、无重复 seq、无乱序；actor 重建后 `epoch` 变化强制快照。
- 事件来源一致性：会改变 UI 状态的帧（含 `image_context`、`debug_prompt`）均在 seq 和快照中可恢复。
- turn 中途收到 `abort`（WS 与 REST 两种入口），验证终态与持久化中断内容；运行中 `DELETE` 会话等待 turn 退出并清理；多客户端并发 `regenerate` 只有一个成功。
- 慢订阅者队列满时触发 `resync_required` 并断开，重连走快照，turn 不受影响；正常连接显式 `sync` 生效；大快照分片/上限行为正确。
- 断线期间远程工具调用超时返回明确失败、turn 继续；已派发后断线不重放；重连注册工具后后续调用正常；同一 session 两连接互不注销工具。
- `ask_user` 提问在重连快照中出现（且不重复），回答后多订阅者状态一致；`AskUserManager` 不持有独立 pending 副本。
- `history_version` 校验：流式 500ms 部分更新不递增，用户消息/最终消息提交递增；完整重同步中历史版本不一致会重试对齐。
- 服务重启后残留 `running`/`streaming` 被纠正为中断状态，新连接能正常快照同步并继续聊天。

### 9.3 真机验收

- 慢模型下发起对话后立即息屏 2–5 分钟，确认回复完成、持久化并产生通知；`adb shell dumpsys power` 确认活跃期间持有本应用的 WakeLock、结束后释放。
- 息屏状态下等待定时 AI 任务触发并完成，确认任务状态、通知与关联会话历史正确。
- 生成中按 Home、划掉最近任务或触发 Activity 重建，再进入同一会话：App 进程存活时立即可见后台累积状态；WebSocket 断开重连时能通过快照恢复并继续流式更新。
- 生成中杀掉/重启网关进程（模拟异常恢复），确认旧 turn 不重放、历史保留已持久化内容且标记中断，客户端能重同步到明确状态。
- 模拟传输断线跨越 turn 完成时刻，重连后能收到补发的完成通知且不重复。
- 关闭电池优化后验证后台网络与执行；验证厂商设置页入口回退路径；模拟网络受限回调时 UI/日志能提示。
- 真机重点覆盖目标厂商机型（vivo/Xiaomi/Huawei/Honor/OPPO/三星等），模拟器不能替代厂商策略与真实 Doze 验证。

## 10. 风险与边界

| 风险/边界 | 处理 |
| --- | --- |
| 客户端与 gateway 同步升级 | 不保留旧连接兼容分支；Android 端随 APK 内嵌 gateway 一起发布，协议变更整体升级 |
| Actor 被长 turn 阻塞 | actor 独占 Agent 与状态机，turn 事件经 channel/发布路径串行处理，快照/abort 不持整 turn 锁 |
| 快照与事件竞态 / 重启或 actor 重建序号 | 同一 actor 消息内原子捕获快照并挂载订阅；`epoch` 标识 actor 实例（gateway 重启或 idle 回收重建都会变化），epoch 不匹配强制快照 |
| 慢客户端拖慢 turn 或无法收到 resync 通知 | 订阅者使用有界队列；队列满时置 overflow、停止普通事件并关闭连接，turn 发布逻辑永不等待慢客户端 |
| 快照/timeline 内存增长 | 事件按事件数/字节上限连续裁剪；快照设上限或分片；完整历史依赖 SQLite，不把无限事件留在内存 |
| 远程工具在无客户端时调用 | 有限等待后返回明确工具错误，保证 turn 可继续；已派发调用断线失败不重放，客户端按 `call_id` 幂等 |
| 进程/网关被杀 | 不重放副作用；启动时纠正残留 `running` 和 `streaming` 占位，保留已持久化部分并标记中断，定时任务标记 `INTERRUPTED` |
| 租约泄漏/错误释放 | lease 带 TTL/看门狗并与 gateway 权威状态对账；断线不释放运行中 lease；服务销毁强制清理 |
| 厂商省电/Doze 断网 | 前台服务 + 执行期 WakeLock 为基线；提供电池优化豁免与厂商设置引导；增强保活仅作为显式 opt-in |
| 多订阅者同时操作 | 同一 session 的 turn 串行只由 actor 保证（不叠加 SessionGuard）；提问回答/abort/regenerate 由 actor 状态机校验，先到有效请求生效并广播结果 |
| 隐私与成本 | 后台状态仅保存在本机网关与 App 内部；不采集定位/音频作为默认保活；通知只展示必要摘要 |

## 11. 与现有文档的关系

- [Android 后台长程任务开发计划](android-background-long-running-tasks-plan.md)定义 Plan A/Plan B 的总体目标和验收方向；本文档是其落地架构细化，重点补充“连接无关的 per-session actor、前端 epoch/seq 游标同步、app 级 Store 与统一执行租约”。
- 本文档不引入第三方代码；后台保活与会话同步机制为本仓库独立设计。
