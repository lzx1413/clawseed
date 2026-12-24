# 对话任务待办列表开发计划

> 状态：已实施（2026-12-24）。  
> 参考 dsh-Go 的 `todo_write` 工具 + 会话事件投影模式；只借鉴机制与交互，不复制其 AGPL-3.0 代码。

## 目标

- 多步任务进行中，Agent 通过工具维护待办清单；Android 聊天页在输入框上方显示紧凑待办条，点开可看完整清单。
- 清单随工具调用实时更新；一轮结束后保留，下一次用户发送开始时清空；会话重连、切换、历史恢复后显示一致。
- 不修改 system prompt，不做每轮动态上下文注入，不重写历史消息，保持 provider 前缀缓存稳定。
- 首版不改 gateway REST/WS 协议和数据库表结构，复用现有 `tool_call` / `tool_result` 与持久化 `timeline`。

## 非目标

- 不实现 gateway 级独立 `todos` 投影、快照字段或跨客户端共享状态（后续有需求再升级）。
- 不强制模型必须调用工具，不替代 plan mode，不做跨会话共享待办。
- 不实现后台通知、桌面组件、会话详情“进度”页或独立待办管理页。
- 不做中途动态增删工具或按用户每轮切换工具目录。

## 机制约定

### 工具侧

新增内置工具 `todo_write`，整表替换而非增量 diff：

```json
{
  "todos": [
    { "content": "读代码", "status": "completed" },
    { "content": "写实现", "status": "in_progress" },
    { "content": "跑测试", "status": "pending" }
  ]
}
```

- 状态枚举：`pending`、`in_progress`、`completed`；允许并行多个 `in_progress`，与 dsh-Go 的 `allowParallelInProgress: true` 一致。
- 校验常量：最多 30 项；每项 `content` 去除首尾空白后非空且不超过 200 个 Unicode 标量；`status` 必须是上述枚举之一；`todos` 必须为数组。
- `todos: []` 合法，表示清空。
- 工具无状态；校验失败返回 `success: false` 和简短错误，不写入任何服务端状态。
- 成功结果只返回简短确认，不回显完整清单：非空为 `Todo list updated (done/total).`，清空为 `Todo list cleared.`。
- 工具描述说明：用于多步任务维护用户可见任务列表；每次传完整列表；完成一项或计划变化时更新；单步/简单问答不要调用。不向 system prompt 添加任何待办指令。

### 客户端折叠规则

状态完全由会话时间线折叠得到：

- 遇到新的用户消息（新回合开始）→ 清空当前待办。
- 遇到成功的 `todo_write` 工具调用（`success == true`）→ 用其参数中的 `todos` 整表替换。
- 工具结果缺失、失败或参数无法解析 → 忽略，保持上一状态。
- 空数组 → 清空（隐藏待办条）。
- 普通助手回复或回合结束不清空，因此已完成回合的待办仍显示到下一轮开始。

折叠输入使用消息状态层的完整时间线（含 `TurnActivity` 内嵌的 `ToolInvocations`），不依赖经过 UI 过滤后的活动摘要；实时流、历史加载和重连后的活动快照共用同一纯函数。

## 改动范围

### 1. Rust 工具

| 文件 | 改动 |
|---|---|
| `crates/clawseed-tools/src/todo_write.rs` | 新增 `TodoWriteTool`：schema、参数校验、简短结果和单元测试 |
| `crates/clawseed-tools/src/lib.rs` | 导出 `pub mod todo_write;` |
| `crates/clawseed-tools/src/registry.rs` | 在 `all_tools_with_runtime` 中以固定顺序注册 `TodoWriteTool`，默认常驻 |

### 2. Android 状态与折叠

| 文件 | 改动 |
|---|---|
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/ui/chat/TodoFold.kt` | 新增 `TodoItem`、`TodoSummary` 与纯函数 `foldTodos(entries)`；工具名、状态和参数解析集中在此 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/ui/chat/ChatViewModel.kt` | `ChatUiState` 增加 `todos`；在组装有效消息列表时计算折叠结果，实时更新和历史装载共用 |
| 现有消息映射逻辑 | 保证 `ToolCallInfo` 的 `toolArgs`、`toolSuccess` 在实时、快照和历史路径都可用；不新增 SDK 协议字段 |

### 3. Android UI

| 文件 | 改动 |
|---|---|
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/ui/chat/components/TodoBar.kt` | 新增待办条与展开清单组件 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/ui/chat/ChatScreen.kt` | 在底部 `ChatBottomBar` 上方渲染 `TodoBar`，无待办时不占位 |
| `clients/android/app/src/main/res/values/strings.xml` | 英文文案 |
| `clients/android/app/src/main/res/values-zh-rCN/strings.xml` | 中文文案 |

UI 行为：

- 紧凑条显示完成数/总数、进度线和当前说明：
  - 有 `in_progress` 且回合运行中：`3/7 · 正在：<当前项>`；
  - 回合已结束或只有未完成项：`3/7 · 下一步：<当前项>`；
  - 全部完成：`3/7 · 全部完成`。
- 当前项取第一条 `in_progress`；没有则取第一条 `pending`。
- 点击原地展开/收起完整清单；展开时滚动到当前项；清单区最大高度不超过屏幕约 30% 且封顶约 196dp。
- 完成项淡化，进行中项加重；复用现有 `GlassSurface` 和设计 token，补充无障碍语义与可测试 tag。
- 若后续决定隐藏 `todo_write` 的工具活动行，折叠仍从完整时间线计算，不改变投影结果。

### 4. 文档

- `docs/en/modules/tools.md`、`docs/zh/modules/tools.md` 的工具清单补充 `todo_write` 行为和限制。
- 如更新 Android 聊天页说明，则同步 `docs/en/android-demo.md` 与 `docs/zh/android-demo.md`。

## 测试与验证

### Rust

- 合法替换、空数组清空、三种状态、多个 `in_progress`。
- 超过 30 项、空白/超长内容、非法状态、缺失 `todos` 或非数组时返回明确失败。
- 成功结果不回显完整清单；空列表返回清空文案。
- 注册后工具名、顺序稳定，重复构建工具表一致。

### Android 单元测试

新增 `clients/android/app/src/test/kotlin/dev/clawseed/demo/ui/chat/TodoFoldTest.kt` 及汇总测试：

- 成功写入整表替换；后一次写入覆盖前一次；空数组清空。
- 新用户消息清空；助手完成、回合结束不主动清空。
- 失败、无结果、参数损坏的调用不改变状态。
- 嵌套在 `TurnActivity` / `ToolInvocations` 中的调用也能正确折叠。
- 实时累计消息路径与历史 `timeline` 路径得到相同结果。
- 当前项选择、完成计数、进度比例和三种文案判断。
- 折叠结果在会话历史重新加载后保持一致，不重复、不丢失。

### UI / 真机验证

- Compose/设备测试：有待办时显示在输入框上方，无待办时隐藏；点击展开/收起；中文/英文文案正确。
- 在模拟器或真机验证一次真实多步对话：任务开始、进行中、全部完成、下一轮清空、会话切换和重连恢复。

### 缓存与上下文回归

- 使用现有 mock-provider/agent 集成测试检查两轮请求和恢复请求：
  - `system_sha` 跨回合和恢复不变；
  - 工具列表顺序和字节确定，不因待办状态变化；
  - 上一请求的消息是下一请求的精确前缀；
  - 未发生待办调用时不产生额外注入块；
  - 恢复历史不额外注入待办快照。
- 记录实际观测到的工具定义 token、单次 `todo_write` 调用与结果 token，并写入提交说明/验收记录。

## 上下文与缓存成本

- **工具定义**：`todo_write` 常驻 tools 段，估计约 100–250 tokens/请求，实施后实测确认。属于稳定缓存前缀，不降低缓存命中率；首版上线时工具目录变化会导致一次前缀失效，属预期事件。
- **单次更新**：完整列表在 assistant tool call 参数中，加一条简短 tool result；列表受 30 项、200 字符上限约束。参数作为普通工具历史会随请求重复发送，直到上下文压缩；通过上限和“仅在变化时更新”的工具描述控制增长。
- **恢复**：客户端从已有 timeline 折叠，0 额外模型注入 token；不修改旧消息，不破坏 append-only 前缀。
- **缓存命中**：不改 system prompt、不每轮注入动态块、不重排或删除旧工具消息；不提供会话中途动态切换该工具的能力。

## 实施顺序

1. 实现 `todo_write` 工具、导出、注册和 Rust 测试，运行 `cargo test -p clawseed-tools`。
2. 实现 Android 折叠模型和单元测试，先不接 UI。
3. 接入 `ChatUiState` 与 `TodoBar`/`ChatScreen`，补双语文案和 UI 测试。
4. 运行 Android 单元测试与构建检查；完成 mock-provider 缓存/上下文回归。
5. 更新工具文档和必要的 Android 文档；记录实际 token 数据、验证命令与结果。

## 验收标准

- 多步对话中待办条能按工具调用实时更新，完整清单可展开查看，下一轮开始时清空，回合结束后保留；重连/恢复后状态一致。
- `todo_write` 参数非法时失败且不改变界面；空数组可清空。
- `system_sha`、工具列表顺序和消息前缀回归通过；无待办调用时模型可见上下文与基线一致（仅新增稳定工具定义本身）。
- `cargo test -p clawseed-tools`、Android 单元测试、相关构建与 lint 通过；真机/模拟器实际验证结果如实记录。

## 默认决策与后续扩展

- 默认决策：工具名 `todo_write`；完整替换；最多 30 项、单项 200 字符；允许并行 `in_progress`；首版默认常驻注册、不新增配置开关；不改 gateway 协议和数据库。
- 若后续需要其他客户端共享权威状态、后台通知或避免历史窗口截断，再评估在 `session_runtime` 增加服务端 `todos` 投影与快照字段（方案 B）。

## 实施与验证记录（2026-12-24）

- Rust：`cargo test -p clawseed-tools --lib`（392 passed）、`cargo test -p clawseed-tools registry_all_tools_instantiated`、`cargo test -p clawseed-agent todo_tool_keeps_system_prompt_and_tool_catalog_stable` 通过；`cargo fmt --check`、`cargo clippy -p clawseed-tools -p clawseed-agent --all-targets -- -D warnings` 通过。
- Android：`./gradlew :app:testDebugUnitTest` 全部通过（含 `TodoFoldTest` 与 `SessionSlotTest` 的实时/恢复折叠测试）；Kotlin 编译通过。已添加 `TodoBarTest` 设备测试，但当前环境 `:app:processDebugAndroidTestManifest` 在解析 `debugAndroidTestRuntimeClasspath` 时报 Gradle Binary store 错误，未能编译/运行该自动化设备测试。
- 模拟器验证：已构建 x86_64 debug APK（含重新编译的 `libclawseed.so`）并安装到 `emulator-5554`。用真实模型调用 `todo_write` 验证：工具调用成功、待办条以 36dp 胶囊 dock 显示在输入框上方（`1/3 · Next: Write tests`，右侧进度线）、点击展开三条清单并显示当前项状态、进程重启/切换会话后从历史恢复、发送下一条用户消息后待办条清空；未做真机验证。
- 上下文与缓存：工具定义按仓库 `estimate_text_tokens` 规则静态估算约 187–196 tokens（未调用真实 provider tokenizer）；4 项典型列表调用参数约 56 tokens，结果约 7 tokens。新增回归 `todo_tool_keeps_system_prompt_and_tool_catalog_stable` 验证 system prompt 不变、两轮历史前缀不变、工具列表跨回合稳定且不注入 `[Context]` 块。
- 文档：`docs/{en,zh}/modules/tools.md` 与 `docs/{en,zh}/android-demo.md` 已同步。
