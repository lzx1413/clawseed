# 个人 Agent 架构设计：个人终端唯一入口与 A2A 跨平台调度

> 状态：草案 v0.3（已纳入评审修订与个人终端抽象；M1 初版实现已落地）
>
> 版本：v0.3 · 2026-12-21（v0.2 · 2026-12-19；v0.1 · 2026-12-18）
>
> 修订：v0.3 将“手机/移动端”抽象为 **个人终端（Personal Terminal）**。手机是当前常见、方便的个人终端；未来形态可能包括智能眼镜、手表、耳机、头显、随身/家庭 Hub 等。
>
> 关联文档：[架构总览](../zh/architecture.md)、[Agent 模块](../zh/modules/agent.md)、[Gateway 模块](../zh/modules/gateway.md)、[Tools 模块](../zh/modules/tools.md)、[CETP v2](../zh/external-tool-protocol-v2.md)、[CETP v1](../zh/external-tool-protocol.md)、[远程工具调用](../zh/remote-tool-call.md)、[ACP 独立实施规划](acp-development-plan.md)

## 1. 背景与核心判断

PC 与各类终端的 Agent 形态正在变化：未来的电脑很可能以 **system + agent** 的方式运行——操作系统或常驻服务自带 Agent，AI 能力不再只存在于某个聊天页面里，而是成为设备的一部分。不同的主机、厂商和框架会各自拥有 Agent，它们不可能都运行同一个 runtime。

与此同时，**手机只是当前最方便的个人终端，不是永久形态**。随着智能眼镜、手表、耳机、头显、随身/家庭 Hub 等设备成熟，用户与个人 Agent 交互的入口可能迁移或分散到多个贴身终端；它们通过个人信任域互相配合，共同代表“个人 Agent”。

在这个前提下，ClawSeed 的总体意图是：

1. **个人终端 Agent 成为用户与 AI 之间唯一的沟通媒介**：用户只和贴身个人终端上的 Agent 交互（当前主要是手机，未来可能是智能眼镜、手表、耳机、头显等），由它理解意图、管理记忆、掌握授权、汇总结果。
2. **通过 A2A 调度其他平台上的 Agent**：电脑、服务器、未来系统自带的 Agent 通过标准的 Agent2Agent 协议被个人终端 Agent 发现、委派任务、获取进展和产物。
3. **个人终端是个人安全等级最高的设备类别**：当前以手机为载体；未来通过硬件安全模块、生物识别/佩戴检测、设备证明与多终端信任域继承这一角色，而不是把所有执行和明文数据都堆在单一设备上。

核心判断：

- 该场景是 **单根、层级式** 的个人 Agent 架构（个人终端超级 Agent / supervisor + 远端异构执行 Agent），而不是多台设备上 Agent 平级互联的联邦。
- 因此 **A2A 适合作为设备之间的标准边界**；不需要引入对等 CRDT、房间记录或 peer 提问树之类的自研 Agent 间协作协议。后者解决的是"多个既有 Agent 平级协作、跨设备离线同步"的另一类问题。
- 个人终端 Agent 必须同时是 **控制面（control plane）** 和 **可信度最高的安全锚点**；远端 Agent 是 **不可信执行面（execution plane）**，需要最小权限、短时凭证、不可信输出隔离和可审计的任务委托。
- CETP / MCP 等工具协议继续留在设备本地工具层；A2A 只负责 Agent 与 Agent 之间的发现、任务、消息、流式与产物。ACP 继续作为编辑器/客户端接入 Agent 的协议，与 A2A 正交。

### 1.1 个人终端抽象与形态演进

| 形态 | 角色 | 说明 |
|---|---|---|
| **手机（当前主形态）** | 完整个人终端：唯一入口 + Agent 核心 + 信任锚 + A2A Client | 当前参考实现是 ClawSeed Android 客户端；硬件密钥、生物识别、后台限制等在手机侧处理 |
| **智能眼镜 / 手表 / 耳机等贴身终端** | 交互终端 + 传感器/存在证明；可为瘦终端或轻量 Agent 宿主 | 语音、视觉、HUD、手势等输入；算力/电量/存储有限，通常与手机或个人 Hub 配对；需要佩戴检测、隐私与防误用 |
| **个人 Hub / 家中常驻主机** | 计算、存储、持续联网、中继 | 可承载 Agent 核心、长期任务与任务数据库；不自动成为审批根，能否审批由终端信任等级决定 |
| **其他未来形态（头显、车载、机器人等）** | 交互/执行终端 | 复用个人终端能力画像与信任等级协议，不改变 A2A 边界与委托语义 |

对架构的直接约束：

1. 必须把 **“人类入口 / 存在证明 / 审批根”** 与 **“Agent 核心 / 任务调度执行位置”** 解耦：当前可以都在手机，未来可以拆成“贴身终端 + 个人 Hub/手机”。
2. 每个终端声明 **终端能力画像（Terminal Capability Profile）**：交互模态、生物识别/佩戴检测能力、硬件密钥与设备证明强度、安全等级、网络可达性、算力/电量、是否共享设备等。
3. 高风险审批默认要求达到阈值信任等级的终端（当前以手机硬件密钥 + 生物识别为参考）；眼镜等轻量终端可以发起/展示/转交，但必要时 **升级到更高保证等级的设备确认**。
4. 多终端通过设备注册、密钥绑定、信任域同步与撤销机制协作；同一时刻只允许一个权威审批结果，避免多终端重复或冲突授权。
5. **A2A 协议边界不变**：A2A Client 由运行 Agent 核心的设备承载，远端 Agent 不需要感知对端是手机、眼镜还是 Hub。

## 2. 设计目标

| 编号 | 目标 | 说明 |
|---|---|---|
| G1 | 唯一人类入口 | 用户只需与个人终端 Agent 交互；其他 Agent 的进展、问题、审批都汇聚到个人终端 UI（当前为手机） |
| G2 | 个人信任锚 | 身份密钥、审批和委托签发绑定个人终端硬件安全能力与用户在场证明，按终端信任等级校验 |
| G3 | 标准跨平台调度 | 使用 A2A v1 规范与远端 Agent 互通，不要求远端采用 ClawSeed 运行时 |
| G4 | 最小权限委托 | 远端 Agent 获得按任务/能力/资源限定的短时凭证，不接触用户主凭证 |
| G5 | 可恢复的任务生命周期 | 终端休眠/切换、断网、进程重建、远端离线后，任务状态与结果可恢复、可判断、不重放副作用 |
| G6 | 安全与可审计 | 远端输入不可信；关键动作需达到信任等级的个人终端审批；全链路可追踪、可撤销、可审计 |
| G7 | 开放扩展 | 未来接入更多 system + agent 平台、新终端形态、A2A 版本（JSON-RPC/REST/gRPC）和发现方式时不改核心架构 |

## 3. 非目标

- 不把个人终端 Agent 做成公网可直连的 A2A Server；对外可达入口放在 ClawSeed gateway 或受控中继。
- 不把架构硬编码到手机这一种硬件形态；未来终端通过能力画像与信任等级接入。
- 不实现多 Agent 对等联邦、房间 CRDT、peer 互问树（dsh-Go 蜂巢式方案）作为第一版核心。
- 不用 A2A 承载本地工具调用；本地系统能力继续走内置工具、CETP、插件和远程工具桥。
- 不让单一个人终端形态成为唯一的执行环境或唯一的明文数据仓库；终端离开网络、损坏或更换形态时任务应能暂停/恢复，而不是把系统锁死。
- 不引入云端"总管 Agent"掌握全部用户意图与凭证。
- 第一版不实现跨组织计费、通用支付清算或 Agent 经济系统。

## 4. 设计原则

1. **单一意图根**：用户意图由个人终端 Agent 持有；它负责规划、选择远端 Agent、维护上下文、决定何时以及如何委派，并汇总结果。
2. **控制面与执行面分离**：个人终端信任域是控制面与审批根；远端 Agent 和远端主机是不可信执行面，各自仍保留本地策略与确认。Agent 核心可部署在个人终端、个人 Hub 或未来终端上，但审批必须锚定到满足信任等级的终端。
3. **协议分层、边界清晰**：
   - Agent ↔ Agent：A2A；
   - 编辑器/客户端 ↔ 编码 Agent：ACP（可选，独立子命令）；
   - Agent ↔ 工具/系统能力：CETP、MCP、内置工具；
   - 个人终端 ↔ Gateway：ClawSeed 现有 WebSocket/REST 会话协议。
4. **能力化委托**：委托的是带范围、时效和预算的 capability，而不是用户的长期账号密码。
5. **审批绑定具体动作**：授权签名绑定 task/action/参数摘要/过期时间/nonce；消息与远端文本不携带权限，不能替用户批准。
6. **远端输出视为不可信输入**：Agent Card、文本、错误、文件与 Artifact 都按不可信数据处理，防 prompt injection、数据外泄与资源耗尽。
7. **个人终端出站优先**：个人终端不作为公网服务暴露；任务与事件通过出站长连接/SSE 或网关中继传递，推送只用于唤醒。
8. **持久化与幂等**：任务是可持久化的实体，有明确状态机、事件日志、幂等键与取消语义；不因重连或重启自动重放有副作用的操作。
9. **有界委派**：限制委派深度、并发任务数、时间、token/费用预算、追问次数和重试次数，防止无限派生与成本失控。
10. **失败可解释**：所有失败映射为稳定错误类别并回到个人终端 UI，不静默吞掉。

## 5. 总体架构

### 5.1 逻辑架构

```mermaid
flowchart TB
    Human["用户"]

    subgraph Phone["个人终端（当前参考：ClawSeed 手机 App；控制面 + 信任锚）"]
        UI["唯一交互界面\n对话 / 任务列表 / 进度 / 通知 / 审批"]
        Agent["个人终端 Agent\n规划、上下文、记忆、工具循环"]
        Policy["策略与审批\n设备密钥 / 生物识别 / 预算 / 白名单"]
        TaskStore[("持久任务存储\n任务 / 事件 / 审批 / 审计")]
        A2AClient["A2A Client\n发现 / 发送 / 流式 / 查询 / 取消"]
        LocalTools["本地工具层\n内置工具 / CETP / 插件 / 远程工具"]

        Human <--> UI
        UI <--> Agent
        Agent <--> Policy
        Agent <--> TaskStore
        Agent <--> A2AClient
        Agent <--> LocalTools
        UI <--> TaskStore
    end

    subgraph Gateway["可选 Gateway / 中继（不可信转发面）"]
        Relay["A2A 中继 / 回调入口\nAgent Card 托管 / SSE / Push / 审计"]
    end

    subgraph RemoteA["远端 system + agent（执行面）"]
        RemoteUI["本机策略 / 本地人工确认"]
        RemoteAgent["远端 Agent\n本地规划 / 执行 / 产物"]
        RemoteTools["本地工具\nMCP / CETP / 系统 API"]
        Card["Agent Card\n/.well-known/agent-card.json"]
        RemoteAgent <--> RemoteTools
        RemoteAgent <--> RemoteUI
        RemoteAgent --- Card
    end

    subgraph RemoteB["其他平台 Agent"]
        OtherAgent["A2A Server Agent\n能力提供方"]
    end

    A2AClient <-->|"A2A: HTTP/JSON-RPC + SSE\n（可选 REST/gRPC）"| RemoteAgent
    A2AClient <-->|"A2A"| OtherAgent
    A2AClient <-.->|"可选：NAT/回调中转\n长连接出站"| Relay
    Relay <-.->|"回调 / 推送"| RemoteAgent
```

> 图中以手机作为当前主形态的参考实现。架构上，`Phone` 子图表示**个人终端层**：交互 UI、Agent 核心、策略/审批根、任务存储与 A2A Client 可以都在同一设备（手机），也可以按形态拆分——例如智能眼镜/手表只做交互与存在证明，Agent 核心和任务存储放在手机或个人 Hub，高风险审批仍由达到信任等级的终端完成（见 1.1）。

### 5.2 组件职责

| 组件 | 位置 | 职责 |
|---|---|---|
| 交互界面（UI） | 个人终端（当前手机） | 唯一人类入口：对话、任务看板、进度、`input-required` 问题、审批弹窗、通知、审计查看；不同终端按能力提供语音/视觉/触控等模态 |
| 个人终端 Agent | 个人终端 | 解析用户意图，决定本地执行或 A2A 委派；管理上下文/记忆/预算；汇总远端结果 |
| 策略与审批 | 个人终端信任域 | 权限策略、委托范围、高危动作审批、硬件密钥签名、用户在场/佩戴校验、预算与限流；按终端能力画像校验信任等级 |
| 持久任务存储 | 个人终端或个人 Hub | A2A 任务、事件、审批、凭证元数据、产物索引、审计日志；支持恢复和去重，可在多终端之间受保护地同步 |
| A2A Client | 运行 Agent 核心的设备（当前手机） | Agent Card 发现与校验、技能映射、发送消息、流式订阅、任务查询/取消、鉴权注入 |
| Gateway / 中继（可选） | 云端/自托管 | 为不可直连的个人终端与远端提供回调/推送/托管 Agent Card/中继；只转发与暂存元数据，不能审批 |
| 远端系统 Agent | 远端主机 | 通过 A2A Server 暴露 skills；在本机权限与策略下执行；必要时触发本机人工确认；返回产物 |
| 本地工具层 | 两端各自 | 个人终端侧内置工具/CETP 插件；远端侧 MCP/CETP/系统 API；不通过 A2A 传输本地工具调用 |

### 5.3 部署形态

| 形态 | 适用场景 | 特点 |
|---|---|---|
| 直连（A） | 个人终端与电脑在同一局域网、VPN/Mesh 或已有可达地址 | 个人终端直接调用远端 A2A 端点；无云端中继；最小信任面 |
| 网关中继（B） | 家庭/办公 NAT 后、需要推送唤醒、个人终端无法公网监听 | 个人终端出站长连接连 gateway；远端回调/推送经 gateway 转发；中继不可信但可保证可达 |
| 公网 Agent（C） | 调用公网/跨组织 A2A Agent | 同 A2A Client；需更强的身份/鉴权（OAuth/mTLS、签名 Agent Card）与数据合规审查 |
| 多终端个人域（D） | 手机 + 智能眼镜/手表/耳机 + 个人 Hub | 贴身终端负责交互/存在证明，Hub 或手机承载 Agent 核心与任务存储；通过个人信任域同步，高风险审批升级到高保证终端 |

各形态共用同一套 A2A 任务语义与委托/审批模型；中继只是传输与可达性补充，不参与业务决策或审批。终端形态变化不影响远端 Agent 的接入方式。

## 6. 协议与接口设计

### 6.1 分层选型

| 边界 | 协议 | 说明 |
|---|---|---|
| 个人终端 Agent ↔ 远端 Agent | **A2A v1** | Agent Card、Task、Message、Artifact、流式、`input-required`、取消；标准跨平台边界 |
| 个人终端 Agent ↔ 本地工具/系统 | CETP / MCP / 内置工具 | 现有 ClawSeed 工具栈，CETP 继续服务 Android 跨 App 与 Linux 插件 |
| 编辑器 ↔ 编码 Agent | ACP（Zed） | 独立能力（`clawseed acp`），不作为 A2A 的替代或底层 |
| 个人终端 App ↔ Gateway | WebSocket/REST（现有） | 会话、任务同步、事件流、审批、通知；不对外暴露原始 A2A |
| Gateway ↔ 远端（回调） | A2A 协议边界（服务端/中继） | 仅当需要远端发起回调或推送时启用；透传任务消息 |

### 6.2 A2A Client（个人终端）

#### 发现与配对

- 支持的 Agent Card 来源：
  1. 用户输入 `agent_card_url`，默认读取 `/.well-known/agent-card.json`；
  2. 个人终端扫描二维码/局域网发现/配对码（后续）；
  3. 用户或企业配置的目录（Gateway/Registry，后续）。
- 读取并校验 Agent Card：`name`、`description`、`supportedInterfaces[]`（`url`、`protocolBinding`、`protocolVersion`）、`capabilities`、`skills`、安全方案（`securitySchemes`/`security`）、提供方信息。
- 记录卡片修订与缓存策略；能力变化时刷新技能映射。
- 二期支持 **JWS 签名 Agent Card 校验**（信任锚配置、密钥轮换与撤销）；一期至少固定 TLS + 用户显式确认添加。
- 明确协议版本策略：第一期实现 A2A v1（JSON-RPC over HTTP + SSE），记录服务端接口版本；后续按需增加 REST 或 gRPC 绑定，不假设旧版 v0.3 操作名。

#### Skill → 工具映射

- 每个已信任 Agent 的 skills 以命名空间化工具暴露给个人终端 Agent：
  - 建议名称：`a2a__<agent_id>__<skill_name>`（清洗为合法且唯一的工具名）；
  - 工具描述包含 skill 描述、输入/输出 schema、远端 Agent 名称；
  - 对应 `ToolSource::A2a { agent }`（或在新的 A2A 模块中维护来源），统一走工具注册、hooks、安全策略和过滤器。
- 为避免上下文膨胀：
  - 默认按 Agent 配置 `allowed_skills`；
  - 支持懒加载/分组加载（先暴露检索工具，再按需注册 skill 工具）；
  - 当远端 skills 很多时，优先只注册用户或策略允许的技能，或使用通用 `a2a_call(agent, skill, ...)`。
- 同时暴露通用任务管理工具（或内部编排能力）：
  - `a2a_task_status`、`a2a_task_cancel`、`a2a_task_input`（回答 `input-required`）；
  - 供长任务查询和恢复，避免一次工具调用无限阻塞。

#### 任务操作

- 使用 A2A v1 操作（以当前稳定规范为准）：
  - `SendMessage`：发送消息/任务；
  - `SendStreamingMessage`：流式发送并接收 SSE 事件；
  - `GetTask`、`ListTasks`：查询任务状态与历史；
  - `CancelTask`：取消；
  - `SubscribeToTask`：订阅任务事件；
  - 推送通知配置按需启用。
- 任务状态映射（以 A2A v1 定义为准）：`submitted`、`working`、`input-required`、`completed`、`failed`、`canceled`、`rejected`、`auth-required` 等。
- 客户端本地状态与远端任务状态分开存储：本地状态额外表示"等待审批/等待用户回答/等待鉴权/网络恢复中/结果未知/已过期/本地取消中"等编排状态。
- 错误映射：
  - 传输/网络错误、鉴权错误、协议版本不匹配、参数 schema 错误、远端业务失败、超时、被取消、策略拒绝、结果过大/下载失败；
  - 统一转换为个人终端 Agent 可读的失败结果和用户可理解的 UI 状态，保留远端 error code/details 供审计。
- **版本锁定与协商**：M0 产出锁定版本的方法名、字段名、状态枚举、HTTP 路径与版本头对照表（以 A2A v1 正式规范为准，不依赖 v0.3 操作名）；握手/请求携带并校验协议版本，不兼容时明确失败并提示升级，不静默降级。
- **幂等标识承载**：A2A 标准未强制要求幂等键，约定通过消息 `metadata` 携带稳定的 `request_id`（与本地 `DelegatedTask.request_id` 关联）；远端若在 Agent Card 能力中声明支持幂等，则重试沿用同一 `request_id`；未声明的远端只允许非副作用或低风险任务，或在恢复时仅做 `GetTask` 对账而不重发。
- **`auth-required`**：远端返回该状态时先走凭证刷新/重新鉴权流程（不触发高危审批）；刷新失败或用户不可用时任务挂起并在 UI 展示可操作项，不自动重试循环。

#### 流式、轮询与离线

- 优先 `SendStreamingMessage` / `SubscribeToTask` 的 SSE 流；断线时使用 `GetTask` 查询和重订阅补齐；
- 流式事件持久化到本地任务事件日志（先落盘再更新 UI），断线重连按最后事件位置/任务快照恢复；
- 个人终端休眠/进程被杀后恢复：从本地任务存储恢复未完成任务，向远端查询当前状态；不自动重发已经产生副作用的请求；
- 任务完成产物保存在本地索引中，按需下载；限制大小、类型、域名与存储配额。

#### `input-required` 与用户交互

- 远端返回 `input-required` 时，把远端问题展示在个人终端 UI，并标明来源 Agent/skill/task；
- 用户回答作为同任务消息发回（沿用 taskId/contextId）；会话上下文由远端维护；
- **区分两类交互**：
  - 回答信息（数据/选择）：可来自对话或表单，不产生授权；
  - 授权操作（执行写操作、付款、删除等）：必须走本地审批流程并产生硬件签名的审批凭证，不能由远端文本诱导用户直接确认。
- 用户长时间不回答或拒绝时，任务保持可查询/可取消/可过期，不自动替用户选择。

#### 鉴权与凭证

- 每个远端 Agent 单独配置鉴权档案（`AuthProfile`）：首期支持 Bearer Token（`token_env` 引用环境变量/密钥库，不写明文配置）、API Key 自定义 Header；
- 后续支持 OAuth 2.0（PKCE / Device Code）、mTLS、动态凭证 / 令牌交换（token exchange / on-behalf-of）；
- 远端 Agent 只获得 **短时、限定 skill、限定资源、可撤销** 的委托凭证；个人终端保存用户主凭证；
- 不在日志、事件、错误或 UI 中回显完整 token/key。

### 6.3 A2A Server / Gateway 中继（可选）

- 只为"个人终端不可公网直连但需要接收回调/推送/被其他 Agent 找到"而存在；
- 暴露面向远端的 A2A 入口（可托管 Agent Card、JSON-RPC/REST 转发、SSE/回调、推送），与个人终端保持出站长连接；
- 中继原则：
  - 只转发消息/任务元数据，不替用户审批；
  - 推送通知仅用于唤醒个人终端 App；真实审批与展示必须在个人终端完成；
  - 敏感内容尽量端到端加密或最小化留存；
  - 记录转发日志与任务关联 ID，不记录明文凭证；
  - 后续可开放"其他 Agent 主动联系用户"的入口，但都必须先转化为个人终端通知/待办，并由本地策略决定是否接受。
- Gateway 侧同时可承担未来"ClawSeed 对其他平台暴露 A2A Agent"的能力（需单独的能力开关和权限策略），与个人终端 Client 角色解耦。

#### 中继最小安全设计（M3 准入）

- 传输层仍使用 TLS（个人终端 ↔ Gateway 出站长连接、Gateway ↔ 远端 A2A）；
- E2EE 一期范围：对任务消息体、用户回答、产物内容等敏感载荷做端到端加密（个人终端与远端的设备/Agent 密钥协商），中继只保留路由元数据（`taskId`/`contextId`/`agent_id`/时间/大小/错误码）；
- 中继托管/缓存 Agent Card 时只做签名文档或引用转发，签名校验失败必须在个人终端可见，不静默接受；
- 推送载荷只包含不敏感唤醒信息（任务 id 哈希、事件类型），真实内容由个人终端拉取后解密；
- 密钥协商、轮换与撤销方案在 M3 编码前单独评审；一期未实现 E2EE 时，中继只能标记为"受信任自托管"形态，不向跨组织公网场景开放。

### 6.4 本地工具层

- 继续使用 ClawSeed 现有工具注册体系：`Tool` / `ToolRegistry` / `ToolSource` / hooks / `SecurityPolicy`；
- CETP（Android 外部 App、Linux 插件 stdio）与远程工具桥保持不变，不经过 A2A；
- MCP 在仓库中目前仍是占位类型，不能声称已支持；后续实现 MCP Client 后可作为本地工具来源，与 A2A 的远端 Agent 工具并列；
- 如未来需要把 CETP 工具暴露给外部 MCP Host，在边缘适配器中转换，不侵入 CETP 核心线协议。

### 6.5 ACP（Zed）定位

- `clawseed acp` 是独立方向：让编辑器/IDE 把 ClawSeed 当作编码 Agent 驱动，使用 stdio JSON-RPC；
- 与"个人终端 Agent 通过 A2A 调度远端 Agent"正交；共享 Agent 核心与工具层，但协议、会话模型、权限呈现分别实现；
- ACP 的实现范围、阶段与验收单独维护在 [ACP 实施规划](acp-development-plan.md)，不阻塞本方案的 A2A 里程碑。

## 7. 身份、信任与安全模型

### 7.1 信任区与威胁模型

| 区域 | 信任假设 | 主要风险 | 对策 |
|---|---|---|---|
| 个人终端硬件/OS（当前以手机为主） | 高信任根，但非绝对安全 | 越狱/root、恶意应用、无障碍/悬浮窗、锁屏丢失、云账号接管；眼镜/耳机等新形态还有佩戴误用、共享、旁观者隐私、录音/拍摄泄露等风险 | 硬件密钥、生物识别/佩戴检测、设备证明、风险环境降级、最小化本地明文；按终端能力画像分级 |
| ClawSeed App/终端运行时 | 中高 | 本地存储泄露、日志泄露、后台任务被系统杀、瘦终端与 Hub 链路窃听/劫持 | Keystore/Keychain、加密存储、日志脱敏、可恢复任务状态、终端配对与链路加密 |
| 个人终端 ↔ Gateway 传输 | 不可信网络 | 窃听、篡改、降级 | TLS、证书校验、端到端加密（视部署）、签名/防重放 |
| Gateway/中继 | 不可信转发方 | 越权、日志泄露、伪造推送 | 零信任转发、不掌握审批权、最小元数据、审计哈希 |
| 远端 Agent/主机 | 不可信执行面 | prompt injection、数据外泄、越权操作、虚假进度、产物恶意 | 最小授权、输出隔离、schema 校验、沙箱/白名单、远端本地策略、审计 |
| 其他 App（CETP Provider） | 信任按来源分级 | 恶意工具描述/结果、权限滥用 | 保持 CETP v1/v2 的 UID/签名、确认、幂等与结果校验 |

### 7.2 个人终端作为信任锚

- **信任锚的定义**：个人终端不是某个固定硬件型号，而是**满足信任等级要求的贴身终端信任域**。当前参考实现以手机为主（Android Keystore/StrongBox、iOS Secure Enclave）；未来智能眼镜、手表、耳机或个人 Hub 可按终端能力画像与信任等级加入同一信任域。
- **密钥**：主身份密钥生成并保存在硬件安全模块（不可导出）；每台被注册终端分配设备密钥；多终端之间通过密钥绑定/授权链或阈值签名共享“代表用户”的能力，不导出主密钥。
- **用户在场**：高危审批必须触发系统级生物识别/锁屏凭证；应用内弹窗不能作为唯一认证；审批动作由硬件密钥签名。眼镜/手表等形态需要佩戴检测、近场关系（BLE/UWB）与活体检测共同证明“是用户本人在场”，共享设备或摘下的眼镜不能直接批准。
- **环境风险**：检测 root/越狱、调试、模拟器、可疑无障碍/悬浮窗环境；按风险降级为只读或强制重新认证；不把检测结果当作绝对安全保证。眼镜等设备还要考虑旁观者隐私、公共场合显示/语音泄露、被他人短暂佩戴等场景，高风险动作应升级到更高保证等级终端确认。
- **丢失与恢复**：
  - 提供设备吊销/远程撤销委托凭证的机制；多终端信任域中可撤销单个终端而不吊销整个用户；
  - 恢复码/备用设备流程预置；
  - 高敏感任务在达到信任等级的终端不可用时默认暂停等待，不自动放行；
  - 审计与任务状态在 Gateway 或加密存储中有备份。
- **形态升级/替换**：新终端接入需要用户显式配对、能力画像声明与信任等级分配；旧终端可降级为只读或撤销。**不能假设未来终端沿用手机的硬件密钥、生物识别或后台模型**，核心协议只依赖抽象的终端信任等级与签名能力。
- **局限性写入文档与 UI**：个人终端（当前以手机为代表）是个人设备中最佳的存在证明与日常控制面，但不是强隔离执行环境，也不是对所有远端系统的万能信任背书。

### 7.3 凭证模型：调用凭证与委托凭证分离

必须区分两类方向不同的凭证，避免把"调用远端的鉴权"误写成"给远端下发委托凭证"：

| 类型 | 方向 | 用途 | 首期实现 |
|---|---|---|---|
| **调用凭证（Call Credential）** | 个人终端 → 远端 | 个人终端作为 A2A Client 调用远端 Agent，对应 Agent Card `securitySchemes` 声明的鉴权方式（Bearer/API Key/OAuth/mTLS） | Bearer Token / API Key 自定义 Header；密钥放 Keystore/环境变量引用，不写明文配置、不回显日志 |
| **委托凭证（Delegation Credential）** | 远端 → 下游资源 | 远端代表用户访问第三方 API/资源时的短时、限定范围、可撤销授权（token exchange / on-behalf-of） | 定义逻辑模型与签发/校验接口；由个人终端签发并绑定任务/范围作为审计与约束，是否被远端消费取决于 Agent Card 能力声明 |

委托凭证建议结构（逻辑模型）：

| 字段 | 说明 |
|---|---|
| `delegation_id` | 唯一标识，可撤销 |
| `subject` | 用户/个人终端身份（含终端与信任等级信息） |
| `audience` | 远端 Agent / origin |
| `agent_id` / `skill` | 允许调用的能力范围 |
| `scopes` | 允许的资源/动作/数据级别 |
| `budget` | 时间、调用次数、token/费用上限 |
| `expires_at` | 短时过期 |
| `task_id` / `action_hash` / `nonce` | 绑定具体任务/动作，防重放与挪作他用 |
| `signature` | 满足信任等级的个人终端硬件密钥签名（或令牌交换后的服务端可验证凭证） |

- 委托凭证按任务签发并在完成后失效，可随时撤销；远端只获得派生凭证，不接触用户主凭证；
- 首期用 Bearer/API Key 完成调用凭证最小可用版本；若远端需要代表用户访问下游，则必须走委托凭证或使用远端自有凭证，**不得把用户主凭证交给远端**；
- 后续按需升级 OAuth 2.0（PKCE / Device Code）、mTLS、token exchange，替换具体鉴权实现而不改变调用/委托分层。

### 7.4 审批协议

- 高危动作（写文件/执行命令/付款/下单/删除/控制真实设备等）必须产生 **ApprovalRequest**：
  - 展示：远端 Agent、skill、任务摘要、具体动作、参数摘要（路径/金额/对象）、影响与不可逆性；
  - 绑定：`task_id`、`action_hash`、`nonce`、过期时间、授权 scope/预算；
  - 结果：批准/拒绝/修改参数后批准；由达到信任等级的个人终端硬件密钥签名后交给本地策略/远端校验。
- 一次性、防重放：过期、nonce 重放、参数变化、跨任务复用均拒绝；
- 终端分级：轻量终端（如眼镜/手表）可以发起和展示审批，但高风险动作在能力画像不足时需升级到更高保证等级终端确认；语音/锁屏快捷确认不作为默认高危授权方式；
- 远端本地的策略和确认不可被个人终端审批替代，形成双重校验；
- 个人终端离线或用户未响应时：默认挂起/拒绝，不自动批准。

### 7.5 远端不可信输入与数据保护

- 远端返回的 Agent Card、消息、错误、描述和 Artifact 都视为不可信内容，不得直接作为本机指令、系统提示或审批依据；
- 防 prompt injection：工具/远端输出与用户指令分层，敏感工具调用仍受本地策略和 hooks 约束；
- 数据最小化：默认只传完成任务所需的上下文；不自动上传通讯录、相册、全部记忆或本地路径；
- 出站域名白名单、超时、响应大小限制、重定向限制、产物下载类型/大小校验与防 SSRF；
- 日志与遥测脱敏，密钥不写入任务事件、错误详情或 UI；
- 审计记录：谁（Agent/skill/task）在何时请求/执行了什么、谁批准/拒绝、凭证 ID、产物摘要；支持用户查看与导出。

## 8. 任务、状态与可靠性

### 8.1 本地数据模型（逻辑）

| 实体 | 关键字段 | 用途 |
|---|---|---|
| `RemoteAgent` | `id`、名称、Agent Card URL、接口绑定/版本、信任级别、缓存卡片、启用的 skills、能力声明（含幂等/签名/推送支持） | 远端 Agent 配置与发现结果 |
| `AuthProfile` | `agent_id`、类型（bearer/api_key/oauth/...）、密钥引用、过期时间 | 鉴权配置（不存明文密钥） |
| `DelegatedTask` | `task_id`（本地）、`request_id`（幂等键）、`device_id`、远端 `taskId`/`contextId`、`agent_id`、skill、状态、预算、超时、创建/更新时间 | 一次 A2A 委派任务；`device_id` 为未来多入口预留 |
| `TaskEvent` | `task_id`、序号、时间、类型、来源、远端事件 ID/序号、摘要、远端原始引用 | 追加式事件日志，用于流式恢复、去重与审计 |
| `ApprovalRequest` | `task_id`、动作摘要、scope、nonce、状态、签名、过期 | 本地审批记录 |
| `ArtifactRef` | `task_id`、远端 artifact 标识、类型、大小、哈希、本地存储路径 | 产物索引与按需下载 |
| `AuditEvent` | 主体、`device_id`、动作、目标 Agent、结果、调用/委托凭证 ID、追踪 ID | 安全审计 |

### 8.2 本地任务状态机

```mermaid
stateDiagram-v2
    [*] --> Draft
    Draft --> NeedsApproval: 高风险/需用户确认
    Draft --> Sending: 允许直接发送
    NeedsApproval --> Sending: 用户批准并签名
    NeedsApproval --> Rejected: 用户拒绝
    NeedsApproval --> Expired: 审批超时
    Sending --> Running: 远端受理
    Sending --> Failed: 确定未受理/明确协议或鉴权错误
    Sending --> Interrupted: 请求已发出但结果未知（超时/断连/进程被杀）
    Running --> WaitingInput: 远端 input-required
    Running --> NeedsAuth: 远端 auth-required
    Running --> Completed: 远端完成并返回产物
    Running --> Failed: 远端失败/本地超时
    Running --> Canceled: 本地取消并远端确认
    Running --> Interrupted: 流断开/网络断开/进程被杀
    WaitingInput --> Running: 用户回答并续发
    WaitingInput --> NeedsAuth: 凭证过期
    WaitingInput --> Canceled: 用户取消/远端已取消
    WaitingInput --> Expired: 等待输入超时
    WaitingInput --> Interrupted: 断网/进程被杀
    NeedsAuth --> Running: 刷新/补充凭证后续发
    NeedsAuth --> Failed: 鉴权失败/用户拒绝
    NeedsAuth --> Interrupted: 等待鉴权期间断网
    Interrupted --> Running: 恢复后确认仍在执行（GetTask/SubscribeToTask）
    Interrupted --> WaitingInput: 恢复后远端仍为 input-required
    Interrupted --> NeedsAuth: 恢复后远端仍为 auth-required
    Interrupted --> Completed: 恢复后确认已完成
    Interrupted --> Canceled: 恢复后确认远端已取消
    Interrupted --> Failed: 确认未受理且不可重试/过期
    Completed --> [*]
    Failed --> [*]
    Canceled --> [*]
    Rejected --> [*]
    Expired --> [*]
```

- **`Sending` 的结果未知分支**：请求已发出但超时、断连或进程被杀时，不能直接判为 `Failed`，必须进入 `Interrupted`；只有明确未受理（连接失败/协议拒绝/远端明确错误）才可进入 `Failed`。
- 本地状态机管理"编排"；远端 `task.state` 单独同步保存，二者不一致时以远端返回与本地超时/策略共同决定，并记录事件。
- `Draft`/`NeedsApproval` 阶段即分配本地 `task_id` 与 `request_id` 并落盘，保证审批与草稿可恢复。
- 单任务同一时刻只允许一个活跃发送/续发请求，避免并发重复提交；重连后的查询/重订阅/取消是只读或控制操作，可直接执行，但取消结果区分"请求已发"与"远端确认"。
- `auth-required` 与 `input-required` 分开处理：前者走凭证刷新/重新鉴权，后者走用户补充信息；两者都不等同于授权审批。
- 状态转移表与错误分类在 M0 固化为枚举/转换表，UI 层只消费映射后的状态，不自行推断。

### 8.3 恢复、幂等与防重放

- 任务与事件先持久化（SQLite/WAL 或现有会话存储扩展）再更新 UI；
- 发起有副作用的远端任务必须携带稳定 `request_id`：通过 A2A 消息 `metadata` 传递并与本地记录关联；只在 Agent Card 能力声明支持幂等时依赖远端去重，未声明时恢复阶段只对账不重发；重试沿用同一标识，不生成新标识猜测结果；
- 网络断开/个人终端被杀后：恢复时优先 `GetTask`/`SubscribeToTask` 查询远端状态；若远端明确未受理，才按策略重发；
- 已受理/结果未知的任务：标记 `Interrupted`/待核对，不自动重放副作用；
- 个人终端长时间离线：恢复时对每个未完成任务做一次对账（远端状态/是否过期/产物是否仍有界）；远端任务应约定 TTL，过期后收敛为 `Failed`/`Expired` 并在 UI 解释，不静默丢弃；
- 用户取消：发送 `CancelTask` 并记录"取消请求已发出"与"远端确认取消"两个状态；
- 超时/过期：按任务预算与审批过期规则收敛到 `Failed`/`Expired`，通知用户；
- 事件日志支持去重（远端事件 ID/序号）与快照压缩，避免长期膨胀。

### 8.4 有界委派与成本控制

- 每个任务/每轮对话限制：最大委派深度、并发任务数、总时长、单次流时长、token/费用预算、重试次数、追问/`input-required` 次数；
- 个人终端 Agent 不接受远端再要求"再去调用 N 个 Agent"的无限代理链；如需二次委派，必须在配置的深度和预算内，并由个人终端 Agent 决定；
- 记录每任务成本与时长，超预算时暂停并询问用户，不静默继续；
- 对远端流式事件和产物设置大小上限，超限返回结构化错误。

## 9. 关键流程

### 9.1 正常委派流程

```mermaid
sequenceDiagram
    actor U as 用户
    participant M as 个人终端 Agent
    participant S as 本地任务存储/策略
    participant R as 远端 Agent（A2A Server）

    U->>M: “帮我在这台电脑上完成 X”
    M->>M: 规划：选择远端 Agent 与 skill
    M->>S: 创建 DelegatedTask + 检查策略/预算
    alt 需要审批
        M->>U: 展示动作与影响，请求批准
        U->>S: 生物识别 + 硬件密钥签名
    end
    M->>R: A2A SendStreamingMessage（带调用凭证 + request_id metadata）
    R-->>M: SSE: 任务状态/进展消息
    M-->>U: 实时进度
    R-->>M: completed + artifacts
    M->>S: 记录结果/产物/审计
    M-->>U: 汇总结果与可操作项
```

### 9.2 远端需要用户补充信息（`input-required`）

```mermaid
sequenceDiagram
    participant R as 远端 Agent
    participant M as 个人终端 Agent
    actor U as 用户

    M->>R: SendMessage(taskId=...)
    R-->>M: task.state = input-required + 问题消息
    M-->>U: 展示问题（标注来源 Agent/skill）
    U->>M: 回答（数据/选择）
    M->>R: SendMessage(taskId=..., 用户回答)
    R-->>M: 继续执行/完成
```

- 若远端问题是"请确认执行某个有副作用动作"，不得把它当成普通 `input-required` 直接发送"同意"文本；必须转换为本地 ApprovalRequest 并由达到信任等级的个人终端硬件签名授权。
- 若远端返回 `auth-required`：走 `AuthProfile` 的凭证刷新/重新鉴权流程（如重新登录/OAuth 刷新），只影响调用凭证，不产生审批记录；用户不可用或刷新失败时任务挂起并在 UI 展示，不自动循环重试。

### 9.3 个人终端休眠/断网/进程重启后的恢复

1. 任务与事件已落盘；SSE 断开；
2. 个人终端恢复后从本地任务存储读取未完成任务；
3. 对 `Running`/`Interrupted` 任务调用 `GetTask`/`SubscribeToTask` 补齐事件；
4. 若远端状态仍为 `input-required`，在 UI 重新展示问题（不重复创建任务）；
5. 若远端已完成，拉取/校验产物并汇总；若远端不可达，按退避重试并通知用户，不无限重试。

## 10. 与 ClawSeed 现有架构的映射

| 模块/位置 | 现状 | 本方案中的职责/改动方向 |
|---|---|---|
| `clawseed-api` | `Tool`、`ToolRegistry`、`ToolSource` 等核心 trait，无外部依赖 | 新增 A2A 相关的抽象类型/接口（远端 Agent、技能、任务事件、委托与审批凭证类型）；保持不依赖具体网络实现 |
| `clawseed-agent` | Agent 循环、工具调度、hooks、安全策略、会话状态；`tools.rs` 中 MCP 为 stub | 个人终端 Agent 规划与委派逻辑；A2A 远端 skill 作为工具来源；`TurnEvent`/工具执行与任务状态、审批交互对接；不要在此实现传输细节 |
| `clawseed-config` | TOML 配置 schema | 新增 `[a2a]` 配置：远端 Agent 列表、Agent Card URL、允许 skills、鉴权引用、预算/超时/白名单、信任级别、是否启用中继 |
| `clawseed-tools` | 内置工具、CETP 插件等实现 | 保持 CETP/本地工具不变；可放置 A2A 工具适配器（或由独立 crate 提供）；实现 `Tool` 生成与结果映射 |
| `clawseed-gateway` | Axum HTTP/WS 网关、会话、远程工具桥、认证 | 可选 A2A 中继/Server：托管 Agent Card、转发任务/事件、推送唤醒、鉴权入口；不承担审批决策 |
| `clients/android` | Android Compose 客户端、会话、后台服务、通知 | 唯一交互 UI、任务看板/审批/输入回答、硬件 Keystore 与生物识别、持久任务/事件存储、后台恢复与通知 |
| 终端抽象（新增） | 目前只有 Android 参考实现 | 定义终端能力画像、信任等级、审批路由与多终端配对/同步协议；未来智能眼镜/手表/耳机/个人 Hub 等以终端适配器实现同一抽象，不把手机特性写死在核心协议中 |
| 新 crate（可选） | 当前 8 个 workspace crate | 倾向新增 `clawseed-a2a`（依赖 `clawseed-api`/config，封装 Agent Card、A2A v1 绑定、任务状态机），由 agent/tools/gateway 消费；若暂不新增 crate，可先在 tools 下模块化并保持接口可迁移 |
| 特性门控 | release 使用 `opt-level = "z"` + fat LTO | A2A/ACP 等可选能力使用 Cargo feature 门控，避免增大默认个人终端二进制；默认关闭重型协议依赖或按需编译 |

说明：

- 现有 `clawseed-agent/src/tools.rs` 中的 MCP 类型是占位实现，A2A Client 是独立能力，不依赖 MCP 已完成；MCP Client 单独排期，不阻塞 A2A；
- ACP 当前仓库中尚无实现，作为独立子项目排期，详细规划见 [ACP 实施规划](acp-development-plan.md)；M0 只锁定与 A2A 共享的 Agent 核心接口，两者不互相阻塞；
- 现有 Android 后台重连/长任务设计（见相关设计文档）中的"持久任务、不可重放副作用、快照+游标续传"原则应直接复用于本方案的任务恢复；
- 远端 Agent 的本地执行可以继续使用其自己的 MCP/CETP/系统 API，不需要改造成 ClawSeed 工具。

## 11. 分阶段路线

| 阶段 | 范围 | 交付/验收 |
|---|---|---|
| **M0 设计与契约** | 本设计文档评审；锁定 A2A v1 方法/字段/状态/版本头对照表；确定配置 schema、任务状态机与错误分类、`request_id` metadata 约定、调用/委托凭证模型、Agent Card 解析与 skill 映射规则；定义 mock A2A server 与测试用例清单 | 文档定稿；接口与数据模型评审通过；状态机/错误映射/配置 schema/conformance 用例清单评审通过 |
| **M1 A2A Client 核心** | Agent Card 获取/解析/校验；`SendMessage`、`SendStreamingMessage`、`GetTask`、`ListTasks`、`CancelTask`、`SubscribeToTask`；Bearer/API Key；skill→工具注册；超时/大小/白名单/错误映射；版本校验与 `request_id` metadata | 对 wiremock/本地 A2A 服务完成成功、流式、错误、超时、取消、鉴权、版本不匹配测试；工具注册在 `/api/tools` 可见 |
| **M2 个人终端交互与安全** | 任务存储与事件日志；未知结果/恢复对账；审批 UI 与绑定签名；`input-required` 与 `auth-required` 回个人终端；后台恢复/通知；设备密钥接入；预算与有界委派 | 真机验证：锁屏/断网/进程重建后恢复且不重放副作用；审批防重放；远端文本不能绕过审批；日志无密钥 |
| **M3 Gateway 中继与增强** | NAT 场景下中继/回调/推送；配对与发现；签名 Agent Card 校验；中继最小 E2EE 设计评审与实现；OAuth PKCE/Device Code、mTLS；产物下载与媒体接入 | 个人终端不可公网直连时可接收回调与恢复；中继无法替代审批；E2EE 评审通过；安全审计覆盖 |
| **M4 A2A 绑定与互操作扩展** | REST/gRPC 绑定与 A2A 版本升级（v1.1 特性按准入条件）；可选 A2A Server 对外暴露 ClawSeed（独立能力开关） | 互操作测试、兼容性矩阵、性能与成本报告 |
| **M5 独立方向（不阻塞 A2A）** | ACP server（见 [ACP 实施规划](acp-development-plan.md)）、MCP Client（替换 stub）、多入口/多设备身份模型（如需要） | 各自独立验收，不作为 A2A 里程碑前置条件 |

## 12. 验收标准与测试

### 12.1 功能验收

- 用户可添加一个远端 Agent（Agent Card URL），查看其 skills，并委派任务；
- 支持流式进度、`input-required` 往返、取消、超时、失败展示；
- 高风险操作必须经个人终端审批且参数摘要一致才发送；
- 个人终端锁屏/断网/App 被杀/恢复网络后，任务状态能恢复，不重复执行有副作用的操作；
- `Sending` 后断连/进程被杀进入"结果未知（`Interrupted`）"，恢复时先 `GetTask`/`SubscribeToTask` 对账，不直接判失败或重发；
- 远端返回 `auth-required` 时可走凭证刷新/重新鉴权恢复，且不会误触发授权审批；
- 远端未声明幂等能力时，恢复阶段只对账不重发；
- 任务产物可在个人终端查看并受大小/类型限制；
- 未来形态验证预留：瘦终端发起审批时，在高风险场景能被正确路由/升级到更高保证等级终端确认；
- 所有远端调用有本地审计记录。

### 12.2 安全验收

- 远端 Agent Card/返回文本/错误的 prompt injection 不能触发未授权本地工具或审批；
- 重放审批、修改参数、跨任务复用审批、过期审批全部拒绝；
- 远端只能拿到 scoped 委托凭证，日志/事件/UI 不出现用户主凭证；
- 中继不能批准任务或伪造审批结果；
- 出站请求受域名白名单、TLS 校验、大小/超时限制；产物下载防 SSRF/恶意类型；
- 个人终端丢失/撤销场景下凭证可失效，默认不自动放行高敏感任务；共享或低信任终端不能单独批准高风险动作。

### 12.3 可靠性与兼容性验收

- 分区/断网后重连、慢流、重复事件、远端重启、远端返回 `auth-required` 等场景有测试；
- `request_id` metadata 在重试/恢复中保持一致；不支持幂等的远端不会收到自动重发请求；
- 并发委派受预算与并发限制约束；取消在远端不可达时状态可解释；
- 锁定 A2A v1 语义并记录版本兼容策略；对多种绑定（JSON-RPC/REST/gRPC）预留扩展点；
- 个人终端二进制体积增量在可接受范围（feature 门控），不影响默认构建。

## 13. 待确认问题与建议结论

以下为基于当前架构与仓库现状的建议结论，评审确认后冻结进入 M0：

1. **Gateway 形态**：建议 M1/M2 只做局域网/VPN 直连 A2A；中继/云端、推送唤醒放 M3，避免一期同时承担网络可达性与协议验证。
2. **鉴权首期**：建议先做 Bearer/API Key，但 `AuthProfile` 与 `securitySchemes` 按可插拔方式设计；OAuth 2.0 PKCE/Device Code、mTLS 放 M3。
3. **Agent 入口**：建议一期只做个人终端 A2A Client（终端出站）；Gateway 托管 A2A Server/回调入口放 M4，作为独立能力开关。
4. **Skill 暴露粒度**：建议两级：默认暴露通用 `a2a_call(agent, skill, ...)` 与任务查询工具，具体 skill 工具按 `allowed_skills` 白名单懒注册，避免上下文膨胀。
5. **任务存储**：建议先复用 Android 客户端现有加密本地存储/SQLite（WAL），Gateway 侧仅做可选加密备份；数据模型预留 `device_id` 以支持未来多入口。
6. **安全审批**：建议首期定义 `ApprovalSigner`/`ApprovalVerifier` 接口，M2 接入 Android Keystore/StrongBox（设备支持时）与 BiometricPrompt；Android 外的 iOS/鸿蒙作为后续独立实现。
7. **凭证与远端信任**：区分调用凭证与委托凭证（见 7.3）；首期 TLS + 用户显式确认添加 Agent，信任级别枚举预留（自有设备/组织设备/公网），签名 Agent Card 校验放 M3。
8. **与 dsh-Go 等外部形态的关系**：建议坚持 A2A 为唯一跨 Agent 边界，不做对等 peer 工具互通适配，避免引入第二套协作语义。
9. **多终端与未来形态**：建议数据模型与审计预留 `device_id`、终端能力画像与密钥/身份迁移接口，V1 不做多入口；后续智能眼镜/手表/耳机/个人 Hub 等形态按终端适配器接入，先评审终端信任分级、审批升级规则、密钥同步与任务归属模型。
10. **A2A 版本**：建议 M0 锁定一个具体 v1 版本并写入 conformance 测试；v1.1 特性（如 BiDi 流式）仅在明确场景需要且具备互操作测试覆盖后按准入条件评估。

## 14. 实现规划

### 14.1 目标 crate 与模块边界

保持现有依赖单向：`clawseed-api <- agent <- tools/providers/memory <- gateway <- binary`。新增可选 crate `clawseed-a2a`，通过 Cargo feature `a2a` 门控，默认关闭，避免增大默认个人终端二进制：

```text
clawseed-api  (纯类型/trait：任务、事件、错误类别、审批/签名接口，无网络依赖)
      ↑
clawseed-a2a  (feature = "a2a"：Agent Card、A2A Client、状态机、skill 映射、鉴权引用)
      ↑
clawseed-config / clawseed-tools / clawseed-agent / clawseed-gateway
   (配置 schema / skill→Tool 适配 / 编排与 hooks / 可选中继与 Server)
      ↑
clawseed (CLI/二进制入口，组装与 feature 开关)
```

> 终端形态约束：`clawseed-api` 定义抽象的终端能力画像/信任等级/审批路由接口；Android 客户端是当前参考适配器，不把手机特性写入 `clawseed-a2a` 核心；`device_id` 已在数据模型与审计中预留。

| 模块（`clawseed-a2a`） | 职责 | 主要依赖 |
|---|---|---|
| `card` | Agent Card 获取/解析/校验/缓存、能力声明（幂等/签名/推送）、信任级别 | `clawseed-api`、HTTP 客户端 |
| `client` | `A2aClient` trait 与 JSON-RPC/HTTP+SSE 实现、版本协商、超时/重试/大小/SSRF 限制、错误映射 | `card`、`auth` |
| `task` | `DelegatedTask` 状态机、转移表、错误分类、幂等键与预算语义 | `clawseed-api` |
| `store` | `TaskStore` trait（事件追加、快照、去重、待恢复任务查询）；具体 SQLite 实现由消费方提供 | `task` |
| `auth` | `AuthProfile`、密钥引用解析、调用/委托凭证模型、`ApprovalSigner`/`ApprovalVerifier` trait | `clawseed-api` |
| `skill` | skill 白名单、`a2a_call` 通用工具与按需注册具体 skill 工具 | `card`、`clawseed-api` |
| `error` | 稳定错误分类与到 UI 状态的映射表 | — |
| `fixture`（test 特性） | 可编排的 mock A2A Server（SSE 脚本、错误/超时/鉴权/版本场景） | `axum` 等测试依赖 |

逻辑接口（示意，具体签名在 M0 评审冻结）：

```rust
enum TaskState {
    Draft, NeedsApproval, Sending, Running, WaitingInput, NeedsAuth,
    Interrupted, Completed, Failed, Canceled, Rejected, Expired,
}

#[async_trait]
trait A2aClient {
    async fn discover(&self, agent: &RemoteAgent) -> Result<AgentCard, A2aError>;
    async fn send_stream(&self, agent: &RemoteAgent, req: SendMessageRequest)
        -> Result<A2aEventStream, A2aError>;
    async fn get_task(&self, agent: &RemoteAgent, remote_task_id: &str)
        -> Result<RemoteTask, A2aError>;
    async fn cancel_task(&self, agent: &RemoteAgent, remote_task_id: &str)
        -> Result<RemoteTask, A2aError>;
    async fn subscribe(&self, agent: &RemoteAgent, remote_task_id: &str)
        -> Result<A2aEventStream, A2aError>;
}

#[async_trait]
trait TaskStore {
    async fn create_task(&self, task: &DelegatedTask) -> Result<(), StoreError>;
    async fn append_event(&self, event: &TaskEvent) -> Result<(), StoreError>;
    async fn update_state(&self, task_id: &str, next: TaskState) -> Result<(), StoreError>;
    async fn list_pending(&self) -> Result<Vec<DelegatedTask>, StoreError>;
}

#[async_trait]
trait ApprovalSigner {
    async fn sign(&self, request: &ApprovalRequest) -> Result<SignedApproval, SignError>;
}
```

### 14.2 M0：设计与契约冻结

交付物：

1. 本文档评审记录与第 13 节结论冻结（v0.3 定稿）；
2. **A2A v1 锁定表**：方法名、请求/响应字段、任务状态枚举、版本头/协议协商、错误结构、推送配置、`securitySchemes`；每个条目对应 conformance fixture；
3. 配置 schema 草案（见 14.6）与校验规则；
4. 状态机转移表 + 错误分类表：枚举定义、合法迁移、错误→本地状态/UI 文案映射；
5. `request_id` metadata 约定与远端能力声明/降级规则；
6. mock A2A Server 契约与测试用例清单（含慢流、重复事件、`Interrupted`、`auth-required`）；
7. 接口/trait 评审：`clawseed-api`、`clawseed-a2a` 与 agent/tools/gateway 的边界。

出口门禁：第 13 节待确认项有明确结论；无相互矛盾的协议/状态描述；测试用例清单覆盖第 12 节验收项。

### 14.3 M1：A2A Client 核心

工作项：

- 配置解析与 feature `a2a` 门控；关闭时 `clawseed-a2a` 不参与默认构建、工具不注册；
- Agent Card 获取、解析、校验（必填字段、`supportedInterfaces`、`protocolBinding`/`protocolVersion`、`capabilities`、`securitySchemes`、skills）与缓存刷新；
- A2A Client（JSON-RPC over HTTP + SSE）：`SendMessage`、`SendStreamingMessage`、`GetTask`、`ListTasks`、`CancelTask`、`SubscribeToTask`；
- 流式处理：总超时/空闲超时、单条与总响应大小上限、事件 ID/序号去重、断流错误分类；
- 鉴权：`AuthProfile` 的 Bearer Token / API Key 自定义 Header，密钥来自环境变量/密钥库引用，日志与错误统一脱敏；
- 安全边界：出站域名白名单、TLS 校验、重定向限制、禁止访问云元数据/回环（除非显式信任的本地设备）、大小/超时限制；
- Skill 映射：默认注册 `a2a_call(agent, skill, ...)` 与任务查询/取消工具，具体 skill 工具按 `allowed_skills` 白名单懒注册；接入 `ToolRegistry`、hooks 与 `SecurityPolicy`；
- 错误映射：传输/鉴权/版本/协议/schema/业务失败/超时/取消/策略拒绝/过大统一映射到稳定类别；
- `request_id` metadata 注入与版本校验。

测试：

- 基于 mock/fixture A2A Server 的成功、流式、慢流、重复事件、畸形 SSE、鉴权失败、超时、取消、版本不匹配、超大响应测试；
- `cargo test`（默认 feature 关闭）与 `cargo test --features a2a` 均通过；工具注册在 `/api/tools` 可见、关闭时不出现。

出口门禁：第 11 节 M1 验收项全部通过；无明文密钥进入日志/错误。

### 14.4 M2：个人终端交互、存储与安全

工作项：

- **本地任务存储**：Android 侧 SQLite（WAL）实现 `TaskStore`，表覆盖 `delegated_tasks`、`task_events`、`approval_requests`、`artifact_refs`、`audit_events`、`remote_agents`、`auth_profiles`；先落盘再更新 UI，支持事件去重与快照压缩；
- **恢复与对账**：App 启动/网络恢复/后台任务唤醒时，从 `list_pending()` 恢复未完成任务，按状态机走 `GetTask`/`SubscribeToTask` 对账；`Sending` → `Interrupted` 不自动重发有副作用请求；
- **交互 UI**：任务看板、实时进度、`input-required` 回答（对话/表单，标注来源 Agent/skill/task）、`auth-required` 重新鉴权入口、审批弹窗（动作、参数摘要、影响与不可逆性、批准/拒绝/修改）；
- **审批签名**：实现 `ApprovalSigner`（Android Keystore/StrongBox 可用时 + BiometricPrompt 用户在场校验），审批绑定 `task_id/action_hash/nonce/expires_at`；通知不提供一键批准；
- **有界委派与成本**：并发任务数、委派深度、总时长、单次流时长、重试次数、`input-required` 次数、token/费用预算（本地计量 + 远端 usage 可选），超限暂停并询问用户；
- **后台恢复与通知**：WorkManager/前台服务策略、推送只作唤醒、进程被杀后状态恢复；
- **审计**：记录主体、`device_id`、动作、目标 Agent、结果、凭证 ID、追踪 ID；日志/UI 脱敏。

测试（真机/仿真器）：

- 锁屏/Doze/断网/切网/进程被杀后恢复，任务状态正确且不重复副作用；
- `Sending` 断连进入 `Interrupted`，恢复只对账不重发；不支持幂等的远端不自动重发；
- 审批重放、参数篡改、跨任务复用、过期审批全部拒绝；
- 远端返回文本/错误/prompt injection 不能触发未授权本地工具或审批；
- `input-required` 与 `auth-required` 分支正确，日志与 UI 不出现 token。

出口门禁：第 11 节 M2 验收通过；安全验收项在真机完成；`a2a` feature 在个人终端 release 构建中的体积增量在可接受范围。

### 14.5 M3：Gateway 中继、推送与增强

工作项：

- Gateway 中继：个人终端出站长连接（WebSocket/SSE）、远端回调/事件转发、Agent Card 托管/引用、推送唤醒（仅不敏感载荷）、转发审计；
- 中继最小 E2EE：按 6.3 的方案单独评审后实现密钥协商/轮换/撤销与敏感载荷加密；
- 配对与发现（二维码/配对码）、签名 Agent Card（JWS）校验与信任锚配置；
- OAuth 2.0 PKCE/Device Code、mTLS、token exchange 等鉴权扩展；
- 产物下载与媒体接入：类型/大小/哈希校验、域名白名单、防 SSRF；离线任务 TTL 与恢复对账。

测试：

- NAT/个人终端不可直连场景下回调与恢复；中继无法审批或伪造审批结果；
- E2EE 篡改检测与密钥轮换；推送载荷不含任务内容；
- 签名 Card 校验失败拒绝添加；OAuth 刷新失败挂起不循环重试。

出口门禁：第 11 节 M3 验收通过；中继在未启用 E2EE 时仅允许自托管形态。

### 14.6 M4 / M5 与配置草案

- **M4（A2A 绑定与互操作扩展）**：REST/gRPC 绑定（通过 `A2aClient`/传输抽象扩展）、A2A v1.1 特性按准入条件评估、可选 Gateway A2A Server（默认关闭、独立能力开关、不承载审批）、互操作/兼容矩阵与性能报告。
- **M5（独立方向，不阻塞 A2A）**：ACP server（详见 [ACP 实施规划](acp-development-plan.md)）、MCP Client（替换 stub）、多终端/多形态身份与信任域模型。

配置草案（示意，字段名在 M0 冻结）：

```toml
[a2a]
enabled = false
default_timeout_secs = 60
max_concurrent_tasks = 2
max_delegation_depth = 1
max_artifact_bytes = 10485760

[[a2a.agents]]
id = "desktop-1"
name = "Workstation"
agent_card_url = "https://desktop.local/.well-known/agent-card.json"
trust_level = "personal"          # personal | organization | public
allowed_skills = ["code_edit", "shell"]
auth_profile = "desktop-bearer"
max_task_secs = 900

[a2a.auth_profiles.desktop-bearer]
kind = "bearer"                   # bearer | api_key | oauth | mtls
token_env = "CLAWSEED_A2A_DESKTOP_TOKEN"
# 密钥只允许引用环境变量/密钥库，禁止明文写入 TOML
```

### 14.7 测试与工程化门禁

- 状态机单测：覆盖全部合法迁移与非法迁移拒绝；状态/错误枚举变更必须更新测试；
- 协议集成测试：`clawseed-a2a::fixture` 提供可编排 mock A2A Server，配合 `wiremock`/集成测试覆盖流式、错误、超时、版本、鉴权；
- 安全回归：SSRF/域名白名单、Header 注入、日志脱敏（扫描无 token）、Prompt injection 固定样例、审批重放/参数篡改、超大流/产物；
- Android 测试：单元测试 + 仪器测试覆盖存储、恢复、权限与 Keystore 签名（模拟器/真机差异在文档注明）；
- CI：默认 `cargo test`（feature 关闭）+ `cargo test --features a2a` + `cargo clippy` + Android Gradle 测试 + 二进制体积检查；
- 可观测性：日志/指标只含 `task_id/agent_id/request_id/state/error_category` 等非敏感字段，不记录凭证与完整远端内容。

### 14.8 交付顺序与风险门禁

| 里程碑 | 前置 | 出口门禁 / 风险控制 |
|---|---|---|
| M0 | 本文档定稿 | 接口/状态机/配置/测试清单评审通过；第 13 节问题关闭 |
| M1 | M0 | Client + mock 测试通过；默认构建不引入依赖；`/api/tools` 注册验证 |
| M2 | M1 | 真机恢复与安全验收通过；`a2a` 默认关闭直至安全验收 |
| M3 | M2 | 中继不可审批；E2EE 设计评审通过；签名 Card/鉴权扩展测试通过 |
| M4 | M1/M2 | 互操作与兼容矩阵；A2A Server 默认关闭且独立开关 |
| M5 | 独立排期 | 各自验收，不作为 A2A 前置 |

### 14.9 M1 实现状态（2026-12-21）

已落地（`feat/a2a` 分支）：

- `crates/clawseed-a2a`：Agent Card 解析/校验/缓存、JSON-RPC over HTTP + SSE Client、Bearer/API Key 鉴权档案、错误分类、本地任务状态机、skill 白名单与固定工具 `a2a_call` / `a2a_task_status` / `a2a_task_cancel`；
- `crates/clawseed-gateway/src/a2a_server.rs`：`GET /.well-known/agent-card.json`、`POST /a2a`、内存任务表、SSE 流式、`CancelTask`/`SubscribeToTask`、`LocalA2aExecutor`；
- CLI `clawseed a2a-serve`；`[a2a]` 配置 schema；`a2a` feature 在 tools/agent/gateway/binary 间传递（默认关闭）；Android 构建脚本默认启用 `a2a`，Windows 构建脚本/CI 使用 `acp,a2a`；
- 自动化测试：`a2a_e2e`（4 个端到端测试，含真实 `LocalA2aExecutor` + mock provider、Bearer 鉴权、流式与任务取消）；`./tools/ci-local.sh` 通过（1958 个测试）；
- 跨端手工验证：Android 模拟器（更新后的 2.4.8 APK）经内嵌 Gateway/A2A Client 调用 Windows `clawseed.exe a2a-serve`，任务完成并返回 artifact；Windows 端配置有效 provider key 时任务成功，无 key 时返回 401 并落为 `TASK_STATE_FAILED`。

与本文档规划的当前差异/待补项：

- 任务表仍为内存态，尚未接入 SQLite TaskStore、持久事件日志和重启恢复；
- Server 仅暴露固定 `assistant` skill，尚未按配置动态生成多 skill；Agent Card 尚未写入动态 `securitySchemes`；
- 尚未实现 `input-required`/`auth-required` 交互、push notifications、`request_id` 幂等去重；
- 仅实现 JSON-RPC 绑定；REST/gRPC、签名 Agent Card、OAuth/mTLS 尚未实现；
- `a2a_call` 默认阻塞，长任务后台跟踪、流式 UI 更新、App 侧 Agent 管理/任务卡片属于 M1.5/M2；
- 尚未新增 `a2a_list_agents` 查询工具与 `a2a-delegation` skill（M1.5）。

## 15. 术语与参考

| 术语 | 定义 |
|---|---|
| A2A | Agent2Agent Protocol，Agent 间任务委派与协作的开放标准（Linux Foundation / AAIF） |
| Agent Card | A2A 中描述 Agent 身份、接口、能力与 skills 的元数据文档，通常位于 `/.well-known/agent-card.json` |
| CETP | ClawSeed External Tool Protocol，跨 App/插件工具供给协议 |
| ACP | Agent Client Protocol（Zed），编辑器/客户端与编码 Agent 之间的协议 |
| MCP | Model Context Protocol，Agent/模型与工具/上下文之间的协议 |
| 个人终端（Personal Terminal） | 用户贴身的个人 Agent 入口与信任锚；当前主形态是手机，未来可包括智能眼镜、手表、耳机、头显、个人 Hub 等 |
| 终端能力画像 | 描述终端交互模态、生物识别/佩戴检测、硬件密钥/证明强度、安全等级、算力/电量、网络等能力的元数据，用于审批路由与信任等级判定 |
| 控制面 / 执行面 | 本设计中个人终端侧负责意图、身份、审批、编排（控制面）；远端 Agent 负责实际执行（执行面） |

参考：

- A2A 规范与项目：<https://a2a-protocol.org/>、<https://github.com/a2aproject/A2A>
- Agent Client Protocol：<https://agentclientprotocol.com/>
- Agentic AI Foundation 项目：<https://aaif.io/>
- 本仓库：[架构总览](../zh/architecture.md)、[Gateway](../zh/modules/gateway.md)、[CETP v2](../zh/external-tool-protocol-v2.md)
