# 个人 Agent 架构设计：移动端唯一入口与 A2A 跨平台调度

> 状态：草案，待评审
>
> 版本：v0.1 · 2026-12-18
>
> 关联文档：[架构总览](../zh/architecture.md)、[Agent 模块](../zh/modules/agent.md)、[Gateway 模块](../zh/modules/gateway.md)、[Tools 模块](../zh/modules/tools.md)、[CETP v2](../zh/external-tool-protocol-v2.md)、[CETP v1](../zh/external-tool-protocol.md)、[远程工具调用](../zh/remote-tool-call.md)

## 1. 背景与核心判断

PC 与移动设备的 Agent 形态正在变化：未来的电脑很可能以 **system + agent** 的方式运行——操作系统或常驻服务自带 Agent，AI 能力不再只存在于某个聊天页面里，而是成为设备的一部分。不同的主机、厂商和框架会各自拥有 Agent，它们不可能都运行同一个 runtime。

在这个前提下，ClawSeed 的总体意图是：

1. **移动端 Agent 成为用户与 AI 之间唯一的沟通媒介**：用户只和手机上的个人 Agent 说话，由它理解意图、管理记忆、掌握授权、汇总结果。
2. **通过 A2A 调度其他平台上的 Agent**：电脑、服务器、未来系统自带的 Agent 通过标准的 Agent2Agent 协议被移动端 Agent 发现、委派任务、获取进展和产物。
3. **手机是个人安全等级最高的设备**：作为个人意图、身份与审批的信任锚，而不是把所有执行和明文数据都堆在手机上。

核心判断：

- 该场景是 **单根、层级式** 的个人 Agent 架构（移动端超级 Agent / supervisor + 远端异构执行 Agent），而不是多台设备上 Agent 平级互联的联邦。
- 因此 **A2A 适合作为设备之间的标准边界**；不需要引入对等 CRDT、房间记录或 peer 提问树之类的自研 Agent 间协作协议。后者解决的是"多个既有 Agent 平级协作、跨设备离线同步"的另一类问题。
- 移动端 Agent 必须同时是 **控制面（control plane）** 和 **可信度最高的安全锚点**；远端 Agent 是 **不可信执行面（execution plane）**，需要最小权限、短时凭证、不可信输出隔离和可审计的任务委托。
- CETP / MCP 等工具协议继续留在设备本地工具层；A2A 只负责 Agent 与 Agent 之间的发现、任务、消息、流式与产物。ACP 继续作为编辑器/客户端接入 Agent 的协议，与 A2A 正交。

## 2. 设计目标

| 编号 | 目标 | 说明 |
|---|---|---|
| G1 | 唯一人类入口 | 用户只需与移动端 Agent 交互；其他 Agent 的进展、问题、审批都汇聚到手机 UI |
| G2 | 个人信任锚 | 身份密钥、审批和委托签发绑定手机硬件安全能力与用户在场证明 |
| G3 | 标准跨平台调度 | 使用 A2A v1 规范与远端 Agent 互通，不要求远端采用 ClawSeed 运行时 |
| G4 | 最小权限委托 | 远端 Agent 获得按任务/能力/资源限定的短时凭证，不接触用户主凭证 |
| G5 | 可恢复的任务生命周期 | 手机休眠、断网、进程重建、远端离线后，任务状态与结果可恢复、可判断、不重放副作用 |
| G6 | 安全与可审计 | 远端输入不可信；关键动作需手机审批；全链路可追踪、可撤销、可审计 |
| G7 | 开放扩展 | 未来接入更多 system + agent 平台、A2A 版本（JSON-RPC/REST/gRPC）和发现方式时不改核心架构 |

## 3. 非目标

- 不把移动端 Agent 做成公网可直连的 A2A Server；对外可达入口放在 ClawSeed gateway 或受控中继。
- 不实现多 Agent 对等联邦、房间 CRDT、peer 互问树（dsh-Go 蜂巢式方案）作为第一版核心。
- 不用 A2A 承载本地工具调用；本地系统能力继续走内置工具、CETP、插件和远程工具桥。
- 不让移动端成为唯一的执行环境或唯一的明文数据仓库；手机离开网络或不可用时任务应能暂停/恢复，而不是把系统锁死。
- 不引入云端"总管 Agent"掌握全部用户意图与凭证。
- 第一版不实现跨组织计费、通用支付清算或 Agent 经济系统。

## 4. 设计原则

1. **单一意图根**：用户意图由移动端 Agent 持有；它负责规划、选择远端 Agent、维护上下文、决定何时以及如何委派，并汇总结果。
2. **控制面与执行面分离**：手机是控制面与审批根；远端 Agent 和远端主机是不可信执行面，各自仍保留本地策略与确认。
3. **协议分层、边界清晰**：
   - Agent ↔ Agent：A2A；
   - 编辑器/客户端 ↔ 编码 Agent：ACP（可选，独立子命令）；
   - Agent ↔ 工具/系统能力：CETP、MCP、内置工具；
   - 移动端 ↔ Gateway：ClawSeed 现有 WebSocket/REST 会话协议。
4. **能力化委托**：委托的是带范围、时效和预算的 capability，而不是用户的长期账号密码。
5. **审批绑定具体动作**：授权签名绑定 task/action/参数摘要/过期时间/nonce；消息与远端文本不携带权限，不能替用户批准。
6. **远端输出视为不可信输入**：Agent Card、文本、错误、文件与 Artifact 都按不可信数据处理，防 prompt injection、数据外泄与资源耗尽。
7. **手机出站优先**：手机不作为公网服务暴露；任务与事件通过出站长连接/SSE 或网关中继传递，推送只用于唤醒。
8. **持久化与幂等**：任务是可持久化的实体，有明确状态机、事件日志、幂等键与取消语义；不因重连或重启自动重放有副作用的操作。
9. **有界委派**：限制委派深度、并发任务数、时间、token/费用预算、追问次数和重试次数，防止无限派生与成本失控。
10. **失败可解释**：所有失败映射为稳定错误类别并回到手机 UI，不静默吞掉。

## 5. 总体架构

### 5.1 逻辑架构

```mermaid
flowchart TB
    Human["用户"]

    subgraph Phone["移动端（ClawSeed App，控制面 + 信任锚）"]
        UI["唯一交互界面\n对话 / 任务列表 / 进度 / 通知 / 审批"]
        Agent["移动端 Agent\n规划、上下文、记忆、工具循环"]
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

### 5.2 组件职责

| 组件 | 位置 | 职责 |
|---|---|---|
| 交互界面（UI） | 移动端 | 唯一人类入口：对话、任务看板、进度、`input-required` 问题、审批弹窗、通知、审计查看 |
| 移动端 Agent | 移动端 | 解析用户意图，决定本地执行或 A2A 委派；管理上下文/记忆/预算；汇总远端结果 |
| 策略与审批 | 移动端 | 权限策略、委托范围、高危动作审批、硬件密钥签名、用户在场校验、预算与限流 |
| 持久任务存储 | 移动端 | A2A 任务、事件、审批、凭证元数据、产物索引、审计日志；支持恢复和去重 |
| A2A Client | 移动端 | Agent Card 发现与校验、技能映射、发送消息、流式订阅、任务查询/取消、鉴权注入 |
| Gateway / 中继（可选） | 云端/自托管 | 为不可直连的手机与远端提供回调/推送/托管 Agent Card/中继；只转发与暂存元数据，不能审批 |
| 远端系统 Agent | 远端主机 | 通过 A2A Server 暴露 skills；在本机权限与策略下执行；必要时触发本机人工确认；返回产物 |
| 本地工具层 | 两端各自 | 手机侧内置工具/CETP 插件；远端侧 MCP/CETP/系统 API；不通过 A2A 传输本地工具调用 |

### 5.3 部署形态

| 形态 | 适用场景 | 特点 |
|---|---|---|
| 直连（A） | 手机与电脑在同一局域网、VPN/Mesh 或已有可达地址 | 手机直接调用远端 A2A 端点；无云端中继；最小信任面 |
| 网关中继（B） | 家庭/办公 NAT 后、需要推送唤醒、手机无法公网监听 | 手机出站长连接连 gateway；远端回调/推送经 gateway 转发；中继不可信但可保证可达 |
| 公网 Agent（C） | 调用公网/跨组织 A2A Agent | 同 A2A Client；需更强的身份/鉴权（OAuth/mTLS、签名 Agent Card）与数据合规审查 |

三种形态共用同一套 A2A 任务语义；中继只是传输与可达性补充，不参与业务决策或审批。

## 6. 协议与接口设计

### 6.1 分层选型

| 边界 | 协议 | 说明 |
|---|---|---|
| 移动端 Agent ↔ 远端 Agent | **A2A v1** | Agent Card、Task、Message、Artifact、流式、`input-required`、取消；标准跨平台边界 |
| 移动端 Agent ↔ 本地工具/系统 | CETP / MCP / 内置工具 | 现有 ClawSeed 工具栈，CETP 继续服务 Android 跨 App 与 Linux 插件 |
| 编辑器 ↔ 编码 Agent | ACP（Zed） | 独立能力（`clawseed acp`），不作为 A2A 的替代或底层 |
| 移动端 App ↔ Gateway | WebSocket/REST（现有） | 会话、任务同步、事件流、审批、通知；不对外暴露原始 A2A |
| Gateway ↔ 远端（回调） | A2A 协议边界（服务端/中继） | 仅当需要远端发起回调或推送时启用；透传任务消息 |

### 6.2 A2A Client（移动端）

#### 发现与配对

- 支持的 Agent Card 来源：
  1. 用户输入 `agent_card_url`，默认读取 `/.well-known/agent-card.json`；
  2. 手机扫描二维码/局域网发现/配对码（后续）；
  3. 用户或企业配置的目录（Gateway/Registry，后续）。
- 读取并校验 Agent Card：`name`、`description`、`supportedInterfaces[]`（`url`、`protocolBinding`、`protocolVersion`）、`capabilities`、`skills`、安全方案（`securitySchemes`/`security`）、提供方信息。
- 记录卡片修订与缓存策略；能力变化时刷新技能映射。
- 二期支持 **JWS 签名 Agent Card 校验**（信任锚配置、密钥轮换与撤销）；一期至少固定 TLS + 用户显式确认添加。
- 明确协议版本策略：第一期实现 A2A v1（JSON-RPC over HTTP + SSE），记录服务端接口版本；后续按需增加 REST 或 gRPC 绑定，不假设旧版 v0.3 操作名。

#### Skill → 工具映射

- 每个已信任 Agent 的 skills 以命名空间化工具暴露给移动端 Agent：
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
- 客户端本地状态与远端任务状态分开存储：本地状态额外表示"等待审批/等待用户回答/网络恢复中/已过期/本地取消中"等编排状态。
- 错误映射：
  - 传输/网络错误、鉴权错误、协议版本不匹配、参数 schema 错误、远端业务失败、超时、被取消、策略拒绝、结果过大/下载失败；
  - 统一转换为移动端 Agent 可读的失败结果和用户可理解的 UI 状态，保留远端 error code/details 供审计。

#### 流式、轮询与离线

- 优先 `SendStreamingMessage` / `SubscribeToTask` 的 SSE 流；断线时使用 `GetTask` 查询和重订阅补齐；
- 流式事件持久化到本地任务事件日志（先落盘再更新 UI），断线重连按最后事件位置/任务快照恢复；
- 手机休眠/进程被杀后恢复：从本地任务存储恢复未完成任务，向远端查询当前状态；不自动重发已经产生副作用的请求；
- 任务完成产物保存在本地索引中，按需下载；限制大小、类型、域名与存储配额。

#### `input-required` 与用户交互

- 远端返回 `input-required` 时，把远端问题展示在手机 UI，并标明来源 Agent/skill/task；
- 用户回答作为同任务消息发回（沿用 taskId/contextId）；会话上下文由远端维护；
- **区分两类交互**：
  - 回答信息（数据/选择）：可来自对话或表单，不产生授权；
  - 授权操作（执行写操作、付款、删除等）：必须走本地审批流程并产生硬件签名的审批凭证，不能由远端文本诱导用户直接确认。
- 用户长时间不回答或拒绝时，任务保持可查询/可取消/可过期，不自动替用户选择。

#### 鉴权与凭证

- 每个远端 Agent 单独配置鉴权档案（`AuthProfile`）：首期支持 Bearer Token（`token_env` 引用环境变量/密钥库，不写明文配置）、API Key 自定义 Header；
- 后续支持 OAuth 2.0（PKCE / Device Code）、mTLS、动态凭证 / 令牌交换（token exchange / on-behalf-of）；
- 远端 Agent 只获得 **短时、限定 skill、限定资源、可撤销** 的委托凭证；手机保存用户主凭证；
- 不在日志、事件、错误或 UI 中回显完整 token/key。

### 6.3 A2A Server / Gateway 中继（可选）

- 只为"手机不可公网直连但需要接收回调/推送/被其他 Agent 找到"而存在；
- 暴露面向远端的 A2A 入口（可托管 Agent Card、JSON-RPC/REST 转发、SSE/回调、推送），与手机保持出站长连接；
- 中继原则：
  - 只转发消息/任务元数据，不替用户审批；
  - 推送通知仅用于唤醒手机 App；真实审批与展示必须在手机端完成；
  - 敏感内容尽量端到端加密或最小化留存；
  - 记录转发日志与任务关联 ID，不记录明文凭证；
  - 后续可开放"其他 Agent 主动联系用户"的入口，但都必须先转化为手机端通知/待办，并由本地策略决定是否接受。
- Gateway 侧同时可承担未来"ClawSeed 对其他平台暴露 A2A Agent"的能力（需单独的能力开关和权限策略），与移动端 Client 角色解耦。

### 6.4 本地工具层

- 继续使用 ClawSeed 现有工具注册体系：`Tool` / `ToolRegistry` / `ToolSource` / hooks / `SecurityPolicy`；
- CETP（Android 外部 App、Linux 插件 stdio）与远程工具桥保持不变，不经过 A2A；
- MCP 在仓库中目前仍是占位类型，不能声称已支持；后续实现 MCP Client 后可作为本地工具来源，与 A2A 的远端 Agent 工具并列；
- 如未来需要把 CETP 工具暴露给外部 MCP Host，在边缘适配器中转换，不侵入 CETP 核心线协议。

### 6.5 ACP（Zed）定位

- `clawseed acp` 是独立方向：让编辑器/IDE 把 ClawSeed 当作编码 Agent 驱动，使用 stdio JSON-RPC；
- 与"手机 Agent 通过 A2A 调度远端 Agent"正交；共享 Agent 核心与工具层，但协议、会话模型、权限呈现分别实现。

## 7. 身份、信任与安全模型

### 7.1 信任区与威胁模型

| 区域 | 信任假设 | 主要风险 | 对策 |
|---|---|---|---|
| 手机硬件/OS | 高信任根，但非绝对安全 | 越狱/root、恶意应用、无障碍/悬浮窗、锁屏丢失、云账号接管 | 硬件密钥、生物识别、设备证明、风险环境降级、最小化本地明文 |
| ClawSeed App | 中高 | 本地存储泄露、日志泄露、后台任务被系统杀 | Keystore/Keychain、加密存储、日志脱敏、可恢复任务状态 |
| 移动端 ↔ Gateway 传输 | 不可信网络 | 窃听、篡改、降级 | TLS、证书校验、端到端加密（视部署）、签名/防重放 |
| Gateway/中继 | 不可信转发方 | 越权、日志泄露、伪造推送 | 零信任转发、不掌握审批权、最小元数据、审计哈希 |
| 远端 Agent/主机 | 不可信执行面 | prompt injection、数据外泄、越权操作、虚假进度、产物恶意 | 最小授权、输出隔离、schema 校验、沙箱/白名单、远端本地策略、审计 |
| 其他 App（CETP Provider） | 信任按来源分级 | 恶意工具描述/结果、权限滥用 | 保持 CETP v1/v2 的 UID/签名、确认、幂等与结果校验 |

### 7.2 手机作为个人信任锚

- **密钥**：主身份密钥生成并保存在 Android Keystore/StrongBox、iOS Secure Enclave（不可导出）；后续接入硬件支持的证明/通行密钥。
- **用户在场**：高危审批必须触发系统级生物识别/锁屏凭证；应用内弹窗不能作为唯一认证；审批动作由硬件密钥签名。
- **环境风险**：检测 root/越狱、调试、模拟器、可疑无障碍/悬浮窗环境；按风险降级为只读或强制重新认证；不把检测结果当作绝对安全保证。
- **丢失与恢复**：
  - 提供设备吊销/远程撤销委托凭证的机制；
  - 恢复码/备用设备流程预置；
  - 高敏感任务在手机不可用时默认暂停等待，不自动放行；
  - 审计与任务状态在 Gateway 或加密存储中有备份。
- **局限性写入文档与 UI**：手机是个人设备中最佳的存在证明与日常控制面，但不是强隔离执行环境，也不是对所有远端系统的万能信任背书。

### 7.3 委托凭证

建议结构（逻辑模型）：

| 字段 | 说明 |
|---|---|
| `delegation_id` | 唯一标识，可撤销 |
| `subject` | 用户/手机身份 |
| `audience` | 远端 Agent / origin |
| `agent_id` / `skill` | 允许调用的能力范围 |
| `scopes` | 允许的资源/动作/数据级别 |
| `budget` | 时间、调用次数、token/费用上限 |
| `expires_at` | 短时过期 |
| `task_id` / `action_hash` / `nonce` | 绑定具体任务/动作，防重放与挪作他用 |
| `signature` | 手机硬件密钥签名（或令牌交换后的服务端可验证凭证） |

- 凭证按任务签发并在完成后失效；可随时撤销；
- 远端只获得派生凭证，不接触用户主凭证；
- 首期可用 Bearer/API Key 实现最小版本，但把 `delegation` 语义与校验点先设计好，后续平滑升级 OAuth/mTLS。

### 7.4 审批协议

- 高危动作（写文件/执行命令/付款/下单/删除/控制真实设备等）必须产生 **ApprovalRequest**：
  - 展示：远端 Agent、skill、任务摘要、具体动作、参数摘要（路径/金额/对象）、影响与不可逆性；
  - 绑定：`task_id`、`action_hash`、`nonce`、过期时间、授权 scope/预算；
  - 结果：批准/拒绝/修改参数后批准；由手机硬件密钥签名后交给本地策略/远端校验。
- 一次性、防重放：过期、nonce 重放、参数变化、跨任务复用均拒绝；
- 通知只是提醒，不能直接"一键批准"；语音/锁屏快捷确认不作为默认高危授权方式；
- 远端本地的策略和确认不可被手机审批替代，形成双重校验；
- 手机离线或用户未响应时：默认挂起/拒绝，不自动批准。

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
| `RemoteAgent` | `id`、名称、Agent Card URL、接口绑定/版本、信任级别、缓存卡片、启用的 skills | 远端 Agent 配置与发现结果 |
| `AuthProfile` | `agent_id`、类型（bearer/api_key/oauth/...）、密钥引用、过期时间 | 鉴权配置（不存明文密钥） |
| `DelegatedTask` | `task_id`（本地）、远端 `taskId`/`contextId`、`agent_id`、skill、状态、预算、超时、创建/更新时间 | 一次 A2A 委派任务 |
| `TaskEvent` | `task_id`、序号、时间、类型、来源、摘要、远端原始引用 | 追加式事件日志，用于流式恢复与审计 |
| `ApprovalRequest` | `task_id`、动作摘要、scope、nonce、状态、签名、过期 | 本地审批记录 |
| `ArtifactRef` | `task_id`、远端 artifact 标识、类型、大小、哈希、本地存储路径 | 产物索引与按需下载 |
| `AuditEvent` | 主体、动作、目标 Agent、结果、凭证 ID、追踪 ID | 安全审计 |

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
    Sending --> Failed: 网络/鉴权/协议错误
    Running --> WaitingInput: 远端 input-required
    Running --> Completed: 远端完成并返回产物
    Running --> Failed: 远端失败
    Running --> Canceled: 本地取消
    WaitingInput --> Running: 用户回答并续发
    WaitingInput --> Canceled: 用户取消/超时
    Running --> Completed: 流结束
    Running --> Interrupted: 网络断开/进程被杀
    Interrupted --> Running: 恢复并查询/重订阅
    Interrupted --> Failed: 不可恢复/过期
    Completed --> [*]
    Failed --> [*]
    Canceled --> [*]
    Rejected --> [*]
    Expired --> [*]
```

- 本地状态机管理"编排"；远端 `task.state` 单独同步保存，二者不一致时以远端返回与本地超时/策略共同决定，并记录事件。
- 单任务同一时刻只允许一个活跃发送/续发请求，避免并发重复提交；重连后的查询/重订阅是只读操作，可直接执行。

### 8.3 恢复、幂等与防重放

- 任务与事件先持久化（SQLite/WAL 或现有会话存储扩展）再更新 UI；
- 发起有副作用的远端任务必须携带稳定 `request_id`/幂等标识（在 A2A 字段与本地记录中关联）；重试沿用同一标识，不生成新标识猜测结果；
- 网络断开/手机被杀后：恢复时优先 `GetTask`/`SubscribeToTask` 查询远端状态；若远端明确未受理，才按策略重发；
- 已受理/结果未知的任务：标记 `Interrupted`/待核对，不自动重放副作用；
- 用户取消：发送 `CancelTask` 并记录"取消请求已发出"与"远端确认取消"两个状态；
- 超时/过期：按任务预算与审批过期规则收敛到 `Failed`/`Expired`，通知用户；
- 事件日志支持去重（远端事件 ID/序号）与快照压缩，避免长期膨胀。

### 8.4 有界委派与成本控制

- 每个任务/每轮对话限制：最大委派深度、并发任务数、总时长、单次流时长、token/费用预算、重试次数、追问/`input-required` 次数；
- 移动端 Agent 不接受远端再要求"再去调用 N 个 Agent"的无限代理链；如需二次委派，必须在配置的深度和预算内，并由移动端 Agent 决定；
- 记录每任务成本与时长，超预算时暂停并询问用户，不静默继续；
- 对远端流式事件和产物设置大小上限，超限返回结构化错误。

## 9. 关键流程

### 9.1 正常委派流程

```mermaid
sequenceDiagram
    actor U as 用户
    participant M as 移动端 Agent
    participant S as 本地任务存储/策略
    participant R as 远端 Agent（A2A Server）

    U->>M: “帮我在这台电脑上完成 X”
    M->>M: 规划：选择远端 Agent 与 skill
    M->>S: 创建 DelegatedTask + 检查策略/预算
    alt 需要审批
        M->>U: 展示动作与影响，请求批准
        U->>S: 生物识别 + 硬件密钥签名
    end
    M->>R: A2A SendStreamingMessage（带 scoped 凭证）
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
    participant M as 移动端 Agent
    actor U as 用户

    M->>R: SendMessage(taskId=...)
    R-->>M: task.state = input-required + 问题消息
    M-->>U: 展示问题（标注来源 Agent/skill）
    U->>M: 回答（数据/选择）
    M->>R: SendMessage(taskId=..., 用户回答)
    R-->>M: 继续执行/完成
```

- 若远端问题是"请确认执行某个有副作用动作"，不得把它当成普通 `input-required` 直接发送"同意"文本；必须转换为本地 ApprovalRequest 并由硬件签名授权。

### 9.3 手机休眠/断网/进程重启后的恢复

1. 任务与事件已落盘；SSE 断开；
2. 手机恢复后从本地任务存储读取未完成任务；
3. 对 `Running`/`Interrupted` 任务调用 `GetTask`/`SubscribeToTask` 补齐事件；
4. 若远端状态仍为 `input-required`，在 UI 重新展示问题（不重复创建任务）；
5. 若远端已完成，拉取/校验产物并汇总；若远端不可达，按退避重试并通知用户，不无限重试。

## 10. 与 ClawSeed 现有架构的映射

| 模块/位置 | 现状 | 本方案中的职责/改动方向 |
|---|---|---|
| `clawseed-api` | `Tool`、`ToolRegistry`、`ToolSource` 等核心 trait，无外部依赖 | 新增 A2A 相关的抽象类型/接口（远端 Agent、技能、任务事件、委托与审批凭证类型）；保持不依赖具体网络实现 |
| `clawseed-agent` | Agent 循环、工具调度、hooks、安全策略、会话状态；`tools.rs` 中 MCP 为 stub | 移动端 Agent 规划与委派逻辑；A2A 远端 skill 作为工具来源；`TurnEvent`/工具执行与任务状态、审批交互对接；不要在此实现传输细节 |
| `clawseed-config` | TOML 配置 schema | 新增 `[a2a]` 配置：远端 Agent 列表、Agent Card URL、允许 skills、鉴权引用、预算/超时/白名单、信任级别、是否启用中继 |
| `clawseed-tools` | 内置工具、CETP 插件等实现 | 保持 CETP/本地工具不变；可放置 A2A 工具适配器（或由独立 crate 提供）；实现 `Tool` 生成与结果映射 |
| `clawseed-gateway` | Axum HTTP/WS 网关、会话、远程工具桥、认证 | 可选 A2A 中继/Server：托管 Agent Card、转发任务/事件、推送唤醒、鉴权入口；不承担审批决策 |
| `clients/android` | Android Compose 客户端、会话、后台服务、通知 | 唯一交互 UI、任务看板/审批/输入回答、硬件 Keystore 与生物识别、持久任务/事件存储、后台恢复与通知 |
| 新 crate（可选） | 当前 8 个 workspace crate | 倾向新增 `clawseed-a2a`（依赖 `clawseed-api`/config，封装 Agent Card、A2A v1 绑定、任务状态机），由 agent/tools/gateway 消费；若暂不新增 crate，可先在 tools 下模块化并保持接口可迁移 |
| 特性门控 | release 使用 `opt-level = "z"` + fat LTO | A2A/ACP 等可选能力使用 Cargo feature 门控，避免增大默认移动端二进制；默认关闭重型协议依赖或按需编译 |

说明：

- 现有 `clawseed-agent/src/tools.rs` 中的 MCP 类型是占位实现，A2A Client 是独立能力，不依赖 MCP 已完成；
- 现有 Android 后台重连/长任务设计（见相关设计文档）中的"持久任务、不可重放副作用、快照+游标续传"原则应直接复用于本方案的任务恢复；
- 远端 Agent 的本地执行可以继续使用其自己的 MCP/CETP/系统 API，不需要改造成 ClawSeed 工具。

## 11. 分阶段路线

| 阶段 | 范围 | 交付/验收 |
|---|---|---|
| **M0 设计与契约** | 本设计文档评审；确定配置 schema、任务状态机、错误分类、Agent Card 解析与 skill 映射规则；定义 mock A2A server | 文档定稿；接口与数据模型评审通过；测试用例清单 |
| **M1 A2A Client 核心** | Agent Card 获取/解析/校验；`SendMessage`、`SendStreamingMessage`、`GetTask`、`ListTasks`、`CancelTask`、`SubscribeToTask`；Bearer/API Key；skill→工具注册；超时/大小/白名单/错误映射 | 对 wiremock/本地 A2A 服务完成成功、流式、错误、超时、取消、鉴权测试；工具注册在 `/api/tools` 可见 |
| **M2 移动端交互与安全** | 任务存储与事件日志；审批 UI 与绑定签名；`input-required` 回手机；后台恢复/通知；设备密钥接入；预算与有界委派 | 真机验证：锁屏/断网/进程重建后恢复；审批防重放；远端文本不能绕过审批；日志无密钥 |
| **M3 Gateway 中继与增强** | NAT 场景下中继/回调/推送；配对与发现；签名 Agent Card 校验；OAuth PKCE/Device Code、mTLS；产物下载与媒体接入 | 手机不可公网直连时可接收回调与恢复；中继无法替代审批；安全审计覆盖 |
| **M4 扩展与开放** | 可选 A2A Server 对外暴露 ClawSeed；ACP server 并行；MCP Client（替换 stub）；REST/gRPC 绑定与 A2A 版本升级 | 互操作测试、兼容性矩阵、性能与成本报告 |

## 12. 验收标准与测试

### 12.1 功能验收

- 用户可添加一个远端 Agent（Agent Card URL），查看其 skills，并委派任务；
- 支持流式进度、`input-required` 往返、取消、超时、失败展示；
- 高风险操作必须经手机端审批且参数摘要一致才发送；
- 手机锁屏/断网/App 被杀/恢复网络后，任务状态能恢复，不重复执行有副作用的操作；
- 任务产物可在手机查看并受大小/类型限制；
- 所有远端调用有本地审计记录。

### 12.2 安全验收

- 远端 Agent Card/返回文本/错误的 prompt injection 不能触发未授权本地工具或审批；
- 重放审批、修改参数、跨任务复用审批、过期审批全部拒绝；
- 远端只能拿到 scoped 委托凭证，日志/事件/UI 不出现用户主凭证；
- 中继不能批准任务或伪造审批结果；
- 出站请求受域名白名单、TLS 校验、大小/超时限制；产物下载防 SSRF/恶意类型；
- 手机丢失/撤销场景下凭证可失效，默认不自动放行高敏感任务。

### 12.3 可靠性与兼容性验收

- 分区/断网后重连、慢流、重复事件、远端重启、远端返回 `auth-required` 等场景有测试；
- 并发委派受预算与并发限制约束；取消在远端不可达时状态可解释；
- 锁定 A2A v1 语义并记录版本兼容策略；对多种绑定（JSON-RPC/REST/gRPC）预留扩展点；
- 移动端二进制体积增量在可接受范围（feature 门控），不影响默认构建。

## 13. 待确认问题

1. **Gateway 形态**：第一阶段是否必须支持中继/云端，还是先支持局域网/VPN 直连 A2A？
2. **鉴权首期**：先 Bearer/API Key，还是一开始就做 OAuth 2.0 PKCE/Device Code？
3. **Agent 入口**：是否只做 A2A Client（手机出站），还是同步规划 Gateway 托管的 A2A Server 回调入口？
4. **Skill 暴露粒度**：按 skill 一工具、统一 `a2a_call`，还是两级（检索 + 按需注册）？
5. **任务存储**：放在现有 Android 客户端存储、gateway SQLite，还是独立加密存储？
6. **安全审批**：首期是否需要硬件密钥签名 + 生物识别，还是先做本地确认并预留签名接口？是否覆盖 Android 之外的 iOS/鸿蒙？
7. **凭证与远端信任**：是否要求签名 Agent Card；信任级别如何区分"自己的设备/组织设备/公网 Agent"？
8. **与 dsh-Go 等外部形态的关系**：是否需要与蜂巢/MCP peer 工具互通，还是坚持 A2A 为唯一跨 Agent 边界？
9. **多设备**：未来是否允许多个手机/平板作为入口，如果允许，需要提前考虑身份与任务同步的密钥/迁移模型。
10. **A2A 版本**：以 v1.0/1.0.1 为准固定实现，v1.1 特性（如 BiDi 流式）采用什么准入条件？

## 14. 术语与参考

| 术语 | 定义 |
|---|---|
| A2A | Agent2Agent Protocol，Agent 间任务委派与协作的开放标准（Linux Foundation / AAIF） |
| Agent Card | A2A 中描述 Agent 身份、接口、能力与 skills 的元数据文档，通常位于 `/.well-known/agent-card.json` |
| CETP | ClawSeed External Tool Protocol，跨 App/插件工具供给协议 |
| ACP | Agent Client Protocol（Zed），编辑器/客户端与编码 Agent 之间的协议 |
| MCP | Model Context Protocol，Agent/模型与工具/上下文之间的协议 |
| 控制面 / 执行面 | 本设计中手机侧负责意图、身份、审批、编排（控制面）；远端 Agent 负责实际执行（执行面） |

参考：

- A2A 规范与项目：<https://a2a-protocol.org/>、<https://github.com/a2aproject/A2A>
- Agent Client Protocol：<https://agentclientprotocol.com/>
- Agentic AI Foundation 项目：<https://aaif.io/>
- 本仓库：[架构总览](../zh/architecture.md)、[Gateway](../zh/modules/gateway.md)、[CETP v2](../zh/external-tool-protocol-v2.md)
