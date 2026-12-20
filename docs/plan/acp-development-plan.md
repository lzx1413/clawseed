# ClawSeed ACP 接入实施规划

> 状态：草案 v0.3（ACP-0 契约已按官方 ACP v1 规范锁定，待评审）
>
> 版本：v0.3 · 2026-12-19（v0.1 · 2026-12-19）
>
> 关联文档：[ACP-0 协议契约](acp-0-contract.md)、[ACP-0 测试用例与 mock client 规格](acp-0-test-cases.md)、[Windows 平台开发计划](windows-platform-development-plan.md)、[个人 Agent A2A 架构](personal-agent-a2a-architecture.md)、[架构总览](../zh/architecture.md)、[Agent 模块](../zh/modules/agent.md)、[Tools 模块](../zh/modules/tools.md)、[Config 模块](../zh/modules/config.md)、[ACP 规范](https://agentclientprotocol.com/)

## 1. 背景与定位

### 1.1 背景

ClawSeed 已有完整的本地 Agent 运行时：模型调用、工具循环、hooks、`SecurityPolicy`、会话、会话存储、配置与 CLI（`clawseed chat`）。但这些能力目前主要通过自带 CLI/网关/Android 入口使用，尚不能直接被支持 **ACP（Agent Client Protocol）** 的编辑器作为编码 Agent 驱动。

ACP 面向“编辑器/客户端 ↔ 编码 Agent”：编辑器通过本地 stdio JSON-RPC 启动并驱动 Agent，进行会话创建、prompt 提交、流式进展、工具调用展示、权限确认与取消等交互。它是独立于 A2A 的协议方向：

- **ACP**：编辑器/IDE 等客户端 → ClawSeed Agent（本地会话与编码协作）；
- **A2A**：个人 Agent ↔ 远端 Agent（跨平台任务委派与调度）；
- **CETP/MCP/内置工具**：Agent ↔ 工具/系统能力。

### 1.2 为什么先做 ACP

1. **范围小、落地快**：只涉及本地 stdio JSON-RPC 适配与会话桥接，不引入远端信任锚、任务持久化恢复、凭证委托、中继、硬件审批签名等 A2A 必需体系。
2. **复用现有能力**：可直接复用 `Agent` 工具循环、`ToolRegistry`、hooks、`SecurityPolicy`、session 与 providers，不需要改动 Agent 核心语义。
3. **用户价值明确**：完成后即可在支持 ACP 的编辑器中通过 `clawseed acp` 使用 ClawSeed。
4. **反哺 A2A**：权限请求、事件流映射、取消与错误分类等共性设计可为后续 A2A `input-required`/审批/事件日志提供经验。
5. **风险可控**：通过 Cargo feature `acp` 门控，默认构建与移动端二进制不受影响。

### 1.3 定位边界

- ACP 作为**独立适配层**实现，不把 ACP 的会话/协议模型写入 `clawseed-agent` 核心；
- ACP 不依赖 A2A，A2A 也不依赖 ACP，二者共享 Agent 核心与工具层，但各自独立排期；
- ACP 不与 MCP 混合：MCP Client 仍为独立方向，不在本规划范围内。

## 2. 目标与非目标

### 2.1 目标

| 编号 | 目标 | 说明 |
|---|---|---|
| A1 | 编辑器可驱动 | 支持 ACP 客户端以 stdio 方式启动 `clawseed acp` 并完成初始化与会话交互 |
| A2 | 核心会话闭环 | 新建会话、提交 prompt、流式返回消息与工具进展、取消生成 |
| A3 | 权限不绕过现有策略 | ACP 权限请求与工具执行映射到现有 hooks/`SecurityPolicy`，无旁路 |
| A4 | 协议隔离 | ACP 协议版本、方法名与能力协商封装在适配层，不污染 Agent 核心 |
| A5 | 可测试与可回退 | 具备 mock ACP 客户端/一致性测试；feature 关闭时默认构建无额外依赖与体积增量 |
| A6 | 安全边界清晰 | 工作区路径限制、路径穿越防护、日志脱敏、客户端提供能力受限 |

### 2.2 非目标（首期）

- 不实现 A2A、远端 Agent 调度或移动端集成；
- 不实现 MCP Client / MCP Server；
- 不抢先实现全部 ACP 客户端能力（文件系统读写、终端执行等作为后续阶段按需接入）；
- 不实现跨编辑器私有扩展、非标准协议字段；
- 不做多用户鉴权、远程 ACP over 网络；
- 不保证会话在进程重启后的完整恢复（按规范支持程度在 ACP-2 再评估）。

## 3. 设计原则与关键决策

1. **适配层独立**：新增可选 crate `clawseed-acp`，依赖 `clawseed-api`/`clawseed-agent`/`clawseed-config`，不依赖 `clawseed-gateway` 或 Android 客户端；由 `clawseed` 二进制在 `acp` feature 下组装 `clawseed acp` 子命令。
   - 保持单向依赖：`clawseed-api <- agent <- tools/providers/memory <- gateway <- binary`，ACP 与 gateway 同属入口适配层，不在 agent 内反向依赖。
2. **规范版本锁定**：ACP-0 锁定具体规范版本，产出方法/通知/字段/错误码/能力协商对照表；兼容性变更必须同步更新 conformance 测试。
3. **协议与核心解耦**：ACP 的 session、content block、permission request、update 分类只存在于适配层，由 Bridge 映射到 ClawSeed `Agent` 会话与 `TurnEvent`/工具事件。
4. **权限仍然由本地策略决定**：
   - ACP 客户端/编辑器是本地交互方，但工作区内容、工具输出和远端内容仍按不可信输入处理；
   - 权限请求不能默认自动批准；映射现有 `SecurityPolicy`/hooks 的判定结果，需要用户确认时再向客户端发权限请求；
   - 不允许通过 ACP 客户端请求绕过被策略拒绝的工具调用。
5. **会话并发与取消**：同一会话同一时刻仅允许一个活跃 prompt；`session/cancel` 必须取消当前 turn 并停止后续工具调度，清理状态后允许新 prompt。
6. **Feature 门控**：Cargo feature `acp` 默认关闭；`clawseed` 二进制仅在启用时编译 ACP 适配层，CI 同时验证默认构建与 `--features acp`。

## 4. 总体架构

### 4.1 逻辑架构

```mermaid
flowchart TB
    Editor["编辑器 / ACP Client\n(Zed 等)"]

    subgraph Binary["clawseed 二进制（入口层）"]
        CLI["CLI 其他子命令\nchat / gateway ..."]
        subgraph ACP["clawseed-acp 适配层（feature = acp）"]
            Transport["stdio JSON-RPC 传输\nframing / request / notification"]
            Protocol["ACP 协议处理\ninitialize / 能力协商 / 版本锁定"]
            SessionBridge["会话桥\nsession 生命周期 / prompt / cancel"]
            PermBridge["权限桥\npermission request ↔ SecurityPolicy/hooks"]
            EventMap["事件映射\nTurnEvent / 工具事件 → ACP update"]
        end
        Agent["clawseed-agent\nAgent 循环 / hooks / 会话"]
    end

    Tools["工具层\n内置工具 / CETP / 远程工具"]
    Providers["模型 Provider"]
    Config["clawseed-config\nTOML 配置"]

    Editor <-->|"stdio JSON-RPC（双向）"| Transport
    Transport <--> Protocol
    Protocol <--> SessionBridge
    Protocol <--> PermBridge
    SessionBridge <--> EventMap
    SessionBridge <--> Agent
    PermBridge <--> Agent
    Agent <--> Tools
    Agent <--> Providers
    CLI --> Agent
    ACP --> Config
```

### 4.2 组件职责

| 组件 | 职责 |
|---|---|
| stdio JSON-RPC 传输 | 按锁定规范处理消息分帧、request/response/notification 路由、错误响应与流控；不解析业务语义 |
| 协议处理 | `initialize`、能力协商、协议版本校验、方法分派、未知方法/非法参数错误映射 |
| 会话桥 | `session/new` 创建 ClawSeed Agent 会话；`session/prompt` 驱动一次 turn；`session/cancel` 取消；维护 ACP session ↔ Agent session 映射与并发约束 |
| 权限桥 | 工具执行前把现有策略/审批结果映射为 ACP 权限请求；处理客户端允许/拒绝/取消与超时；确保无策略旁路 |
| 事件映射 | 将 Agent 流式输出、工具调用开始/进展/结果等事件映射为 ACP 更新通知；过滤/脱敏敏感字段 |
| `clawseed-acp` crate | 封装以上模块、协议类型（或轻量手写 DTO）、统一错误类型与测试夹具 |
| `clawseed` 二进制 | 注册 `acp` 子命令与配置加载；feature 关闭时不编译该子命令 |

### 4.3 配置草案

```toml
[acp]
enabled = true
max_concurrent_sessions = 2
permission_timeout_secs = 120
allow_client_fs = false       # 后续阶段按需开启，仍需过策略
allow_client_terminal = false # 后续阶段按需开启，仍需过策略
```

- 配置沿用现有 `~/.clawseed/clawseed.toml` 加载机制；
- `enabled = false` 或未编译 `acp` feature 时，`clawseed acp` 明确报错退出，不影响其他子命令。

## 5. 协议与映射设计

> 具体方法名、字段、错误码与能力字段以 ACP-0 锁定的官方规范版本为准；以下为职责划分，不替代规范对照表。

### 5.1 交互面范围

| 交互面 | ACP-1（最小可用） | ACP-2（增强） | 说明 |
|---|---|---|---|
| 初始化与能力协商 | 必须 | 完善 | 校验协议版本、声明/读取客户端与 Agent 能力，不兼容时明确报错 |
| 新建会话 | 必须 | 完善 | 工作目录/工作区信息注入 Agent 会话，校验路径 |
| 提交 prompt | 必须 | 完善 | 支持文本内容块；其他内容块按规范逐步支持 |
| 流式更新 | 必须 | 完善 | 文本增量、工具调用状态/进展；不含内部敏感字段 |
| 取消 | 必须 | 完善 | 取消当前 turn，中止工具循环，状态可恢复 |
| 权限请求 | 基础映射 | 完善 | 与 `SecurityPolicy`/hooks 联动；支持允许/拒绝/取消/超时 |
| 客户端文件系统能力 | 不启用 | 按需、策略限制 | 默认关闭；启用时作为受策略约束的工具来源 |
| 客户端终端能力 | 不启用 | 按需、策略限制 | 默认关闭；启用时受命令白名单/确认策略约束 |
| 鉴权/加载已有会话等 | 按规范需要评估 | 可选 | 不影响 ACP-1 核心闭环 |

### 5.2 会话与事件映射

- **会话**：`session/new` 创建 ClawSeed Agent 会话，保存 ACP session id ↔ 内部 session 映射；同一 ACP session 只允许一个进行中的 prompt；
- **Prompt**：把 ACP prompt 内容转换为 ClawSeed 用户消息，驱动一次 Agent turn；turn 期间输出按规范以更新通知流式返回；
- **事件**：Agent 文本增量、工具调用开始/结束/失败等映射为对应 ACP 更新类型；映射保持“先产生事件再更新协议输出”，避免 UI 与内部状态不一致；
- **取消**：收到客户端取消后触发当前 turn 的中止信号，停止后续工具调用；已执行工具的结果仍需按策略记录/返回，不伪造未发生的结果；
- **错误**：传输/解析/方法/参数/会话不存在/策略拒绝/内部失败映射到规范错误码与可读错误信息，保留内部 trace 供日志定位但不泄露敏感内容。

### 5.3 权限与安全映射

- 工具调用完全复用现有 `ToolRegistry`、hooks 与 `SecurityPolicy`；ACP 权限桥只负责把“需要用户确认”的决策呈现给客户端并等待结果；
- 若策略直接拒绝，直接返回拒绝错误，不向客户端发起“可否允许”的请求；
- 权限请求绑定工具调用标识、参数摘要/必要展示信息与超时；拒绝或超时后不得执行该工具；
- 客户端提供的文件系统/终端能力（若启用）必须受工作区根目录、路径规范化与防路径穿越、命令白名单/确认策略约束；
- 日志默认脱敏，不输出完整 prompt（除非调试开关显式开启）、凭证、绝对敏感路径或工具敏感输出；
- 工作区中出现的内容（文件、工具输出）视为潜在不可信输入，不能替代用户授权审批。

## 6. 实现阶段

### 6.1 ACP-0：契约与测试夹具

交付物：

1. 锁定 ACP 规范版本与协议对照表：方法与通知、请求/响应字段、能力协商字段、权限请求/结果、错误码、取消语义；
2. crate 与模块边界评审：`clawseed-acp` 与 `clawseed` 二进制、agent/config 的接口确认；
3. `TurnEvent`/工具事件/权限决策到 ACP 消息的映射表；
4. mock ACP client / 测试夹具与用例清单（成功、流式、工具调用、权限允许/拒绝、取消、畸形消息、版本不兼容、并发 prompt、超时）；
5. 配置 schema 与子命令参数确认。

出口门禁：规范对照表与测试清单通过评审；无跨层依赖违规；所有术语与 A2A 文档一致。

**已产出（v0.3，规范已在线复核）：**

- [ACP-0 协议契约与适配层设计](acp-0-contract.md)：**已锁定**官方 ACP v1（`protocolVersion = 1`，官方仓库提交 `0514d64fa228df0b9def0446829d49046fc2e0f4`，schema 发布 `schema-v1.39.0`）；包含方法/字段/能力协商/错误码/取消语义、ClawSeed 运行时/事件/权限映射、crate 与配置契约、已知接口差距（含加法式 `ToolApprovalGate` 方案）；
- [ACP-0 测试用例与 mock client 规格](acp-0-test-cases.md)：mock client 行为契约、P0/P0(S)/P1 用例矩阵与出口验收映射；
- 复核项 O-1～O-6 已关闭；ACP-1 编码前剩余决策见契约第 7 节（`ToolApprovalGate`、`mcpServers` 非空处理等）。

### 6.2 ACP-1：最小可用适配

工作项：

- 新增 `clawseed-acp` crate 与 `acp` feature 门控；`clawseed` 二进制注册 `clawseed acp` 子命令；
- 实现 stdio JSON-RPC 传输（换行分帧、双向请求/响应/通知、错误码映射）、`initialize` 与版本协商/能力声明；
- 实现 `session/new`、`session/close`、`session/prompt`、`session/cancel`、`$/cancel_request` 与会话桥（`cwd` 校验、并发上限、同会话忙错误）；
- 支持基线内容块 `text`/`resource_link`，将 Agent 文本/推理流与工具调用事件映射为 ACP `session/update`；
- 权限桥接入现有 `SecurityPolicy`/hooks（加法式 `ToolApprovalGate`），实现允许/拒绝/取消/超时处理且策略优先；
- 错误分类与日志脱敏基线；`DebugPrompt` 等内部事件禁止外泄。

测试：

- mock ACP client 集成测试：初始化、能力协商、会话创建、prompt 流式输出、工具调用、权限允许/拒绝、取消、并发/非法请求、版本不兼容、畸形消息；
- 默认 `cargo test` 与 `cargo test --features acp` 均通过；关闭 feature 时依赖与二进制不包含 ACP 适配层。

出口门禁：ACP-1 测试全部通过；策略旁路用例为零；默认构建无回归。

### 6.3 ACP-2：能力完善与编辑器联调

工作项：

- 与 Zed 等目标编辑器进行端到端联调（启动命令、工作区目录、流式展示、权限弹窗、取消体验）；
- 评估并实现（在策略和配置开关下）客户端文件系统/终端能力桥接；默认关闭；
- 如需鉴权或加载历史会话/恢复，按锁定规范实现并补充测试；
- 强化工作区路径约束、防路径穿越、命令确认与输出脱敏；
- 补齐错误提示、日志与用户可理解的失败原因。

测试：

- 编辑器实测闭环；权限拒绝后不执行工具；路径穿越被拒绝；取消进行中的工具调用；
- 客户端能力关闭时无多余工具注册；开启时受策略与白名单约束；
- 安全回归（日志扫描无凭证、策略绕过测试）。

出口门禁：目标编辑器端到端可用；安全与回归测试通过；使用文档与已知限制整理完成。

### 6.4 ACP-3：稳定化与发布

工作项：

- 一致性/兼容性测试固化进 CI；
- 性能与资源基线（启动延迟、流式延迟、内存/进程行为）；
- 文档：`clawseed acp` 配置、编辑器接入步骤、故障排查、安全说明；
- Feature 开关与二进制体积影响检查；`./tools/ci-local.sh` 通过。

## 7. 测试与验收标准

### 7.1 功能验收

- 编辑器可通过 `clawseed acp` 完成初始化并创建会话；
- 提交 prompt 后能流式看到回答文本与工具调用进展；
- 需要确认的工具调用能在客户端触发权限请求，允许后执行、拒绝后不执行；
- 取消能中止当前 turn 并允许后续新 prompt；
- `acp` feature 关闭时默认构建与其他子命令行为不变。

### 7.2 安全验收

- 现有 `SecurityPolicy`/hooks 判定不能被 ACP 权限请求绕过或降级；
- 策略拒绝的工具不会因客户端批准而执行；
- 工作区路径越界/路径穿越被拒绝（含启用客户端 fs 能力时）；
- 未初始化或版本不兼容的客户端无法驱动会话；
- 日志与错误中不出现凭证和未脱敏的敏感内容；
- 启用客户端 terminal 能力时，命令执行受确认/白名单约束。

### 7.3 可靠性与兼容性验收

- 畸形 JSON-RPC、未知方法、非法参数、慢客户端、并发 prompt 得到明确错误且不崩溃；
- 客户端断连时清理会话/任务状态，不遗留后台循环；
- 取消与工具执行竞态下状态一致，不重复执行工具；
- 锁定规范版本有 conformance 用例覆盖；升级版本有对照更新记录。

## 8. 风险与缓解

| 风险 | 影响 | 缓解 |
|---|---|---|
| ACP 规范演进导致接口返工 | 中 | ACP-0 锁定版本；协议类型与映射隔离在适配层；conformance 测试覆盖 |
| 权限映射破坏现有安全策略 | 高 | 权限桥只消费策略结论，不自行放行；策略拒绝用例作为回归门禁 |
| 会话/取消语义与 Agent 事件不一致 | 中 | 明确一对一活跃 prompt 约束；事件映射表评审；取消竞态测试 |
| 客户端 fs/terminal 能力扩大攻击面 | 中高 | 首期默认关闭，后续按配置+白名单+策略开关逐项接入 |
| 依赖/二进制体积增加 | 低 | feature 门控；CI 校验默认构建与体积变化 |
| 编辑器联调环境差异 | 低 | 先支持一个目标客户端；协议测试不依赖具体编辑器 |

## 9. 待确认问题与建议

1. **实现形态**：新建 `clawseed-acp` crate 还是放 `clawseed` 二进制模块？建议独立 crate，feature `acp` 门控，便于测试与边界隔离。
2. **规范版本**：已锁定官方 ACP v1（`protocolVersion = 1`，提交 `0514d64fa228df0b9def0446829d49046fc2e0f4`，`schema-v1.39.0`）；v2 预览不在本期范围。
3. **首期目标客户端**：先只验证 Zed，还是同时兼容多个客户端？建议先保证 Zed 端到端，再扩展。
4. **客户端 fs/terminal 能力**：是否首期就接入？建议 ACP-1 不启用，ACP-2 按配置开关与策略评估后再接入。
5. **权限超时策略**：默认超时时间与超时结果（拒绝/挂起）？建议默认拒绝并返回明确错误，超时可配置。
6. **会话恢复**：是否需要加载/恢复历史会话？建议放 ACP-2 按规范能力评估，首期只保证进程内会话闭环。
7. **配置字段**：已按契约第 5.1 节草案定稿（`enabled`/`max_concurrent_sessions`/`permission_timeout_secs`/`allow_client_fs`/`allow_client_terminal`），评审确认即可。
8. **二进制与依赖**：是否允许新增 JSON-RPC/序列化依赖？建议优先复用工作区已有依赖，新增项必须 feature 门控并做体积检查。

## 10. 术语与参考

| 术语 | 定义 |
|---|---|
| ACP | Agent Client Protocol，编辑器/客户端与编码 Agent 之间的本地协议（stdio JSON-RPC） |
| A2A | Agent2Agent Protocol，Agent 间任务委派与跨平台调度协议；与 ACP 正交 |
| MCP | Model Context Protocol，Agent/模型与工具/上下文之间的协议 |
| CETP | ClawSeed External Tool Protocol，跨 App/插件工具供给协议 |
| Turn | 一次用户输入驱动的 Agent 推理与工具执行循环 |

参考：

- ACP 规范：<https://agentclientprotocol.com/>
- [个人 Agent A2A 架构（独立主线）](personal-agent-a2a-architecture.md)
- 本仓库：[架构总览](../zh/architecture.md)、[Agent 模块](../zh/modules/agent.md)、[Tools 模块](../zh/modules/tools.md)
