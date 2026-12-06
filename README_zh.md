<p align="center">
  <img src="assets/clawseed.png" alt="ClawSeed" width="240" />
</p>


<p align="center">
  <strong>基于 Rust、可在 Android 手机上运行的 AI Agent。</strong>
</p>

<p align="center">
  <a href="https://github.com/lzx1413/clawseed/releases/latest"><strong>下载最新 Android APK</strong></a>
</p>

<p align="center">
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache%202.0-blue.svg" alt="License" /></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-edition%202024-orange?logo=rust" alt="Rust Edition 2024" /></a>
  <a href="https://github.com/lzx1413/clawseed/actions/workflows/ci.yml"><img src="https://github.com/lzx1413/clawseed/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="README.md">English</a> | <strong>中文</strong>
</p>

<p align="center">
  <img src="docs/assets/clawseed-prev.jpeg" alt="ClawSeed 在笔记本与 Android 手机上的运行界面" width="720" />
</p>

---

ClawSeed 是一个可以直接运行在 Android 手机上的移动端 AI Agent。应用会在设备本地运行 Rust Gateway、Agent 循环、记忆和工具系统，再连接你选择的 LLM 提供商。它同时也是一个开源的 Rust Agent 运行时和 SDK，方便开发者构建自己的 Agent 与 Android 集成。

ClawSeed 的核心特色是**动静结合**：用 Rust 编译得到稳定、可审计的 Agent 核心，负责会话、分身、记忆、工具注册和安全策略；用可选的 Linux Runtime 承载 Python/Node.js 插件、脚本和 Linux 工具链。Android 默认使用轻量 tawcroot，启动失败回退 PRoot；两者共享 rootfs 和 generation。核心能力保持静态可靠，扩展能力可以动态发现、加载、限权和回收。当前动态层已经支持本地 CETP 插件和受约束的 Linux 执行；动态 Sub-Agent 编排仍是后续方向，不属于当前已实现能力。

## 在 Android 上体验 ClawSeed

[下载最新 APK](https://github.com/lzx1413/clawseed/releases/latest)，安装到 Android 设备后，打开应用，在设置中配置 Provider 和模型，即可开始对话。所有已发布 APK 和更新说明都在 [GitHub Releases](https://github.com/lzx1413/clawseed/releases) 页面。

Android 应用提供：

- 支持流式 Markdown 的聊天，以及图片、PDF、DOCX、Markdown、文本和 CSV 附件
- 可为不同任务设置独立人格、模型、思考模式、记忆、工具和技能的分身
- 用户画像、会话记忆、定时提示和可选的语音播报
- 设备信息、位置等设备端工具
- 通过 [CETP 协议](docs/zh/external-tool-protocol.md)调用其他 Android App 提供的工具
- DeepSeek、通义千问、OpenAI 兼容接口、Anthropic、Ollama 等 Provider 预设
- 浅色、深色和 OLED 主题，会话管理、重新生成和用量统计

Agent 栈运行在手机上；所选 LLM Provider 通常通过网络访问。安装和运行方式参见 [Android 使用指南](docs/zh/android-demo.md)，支持的附件格式与限制参见[附件使用说明](docs/zh/android-file-attachments.md)。

## ClawSeed 是什么？

ClawSeed 既是一个可以直接使用的 Android 应用，也是一个 Rust AI Agent 运行时。想先体验功能，可以直接安装 Android 应用；想构建 CLI、机器人、移动客户端或嵌入式 Agent，则可以使用它提供的稳定 trait 和可复用 crate。

## NEWS

- **ClawSeed Android 2.4.0** 不再内置 embedding 模型，改为应用内下载（SHA-256 校验、断点续传）。新增知识图谱记忆、自定义模型渠道与 ChatGPT 登录、统一推理强度控制，Rust runtime 升级至 0.7.0。[发布说明](CHANGELOG.md)
- 2026-11-26：**ClawSeed Android 2.3.0** 内置 arm64 Linux 环境和 Rust runtime 0.6.0，支持 Linux 插件管理、备份和聊天媒体展示。[发布说明](CHANGELOG.md)
- 2026-11-10：**ClawSeed Android 2.2.0** 更新界面，新增分身专属聊天快捷卡片、会话批量选择、MiMo 云端语音播放和 CSV 处理工具。完整变更见[发布说明](CHANGELOG.md)。
- 2026-09-11：**ClawSeed Android 2.0.0** 带来图片与文件对话：支持添加图片、PDF、DOCX、Markdown、文本和 CSV 附件；附件面板提供最近图片预览及拍照、相册、文件入口；支持从其他 Android 应用分享图片和文件到新会话草稿。本次更新还优化了拍照预览与上传速度、聊天滚动和会话资源占用，并完善了模型用量统计。支持格式与限制详见[附件使用说明](docs/zh/android-file-attachments.md)。
- 2026-07-03：ClawSeed 正式支持分身功能。

## 面向开发者的运行时

一个 Agent 运行时应该只做三件事：接收消息、调用 LLM、执行工具。其他一切——渠道、面板和集成——都属于应用层。ClawSeed 提供稳定的 trait crate，由应用自行组装。

运行时由两层组成：

- **静态可信内核**：Rust Agent、Provider、Memory、Persona、Hook、审批和工具注册表，提供稳定的类型和安全边界。
- **动态扩展执行层**：Linux Runtime 中的 Python/Node.js 插件、CLI，以及通过 CETP 接入的 Android 外部应用工具和 WebSocket 远程工具，通过 manifest、协议、超时、并发和输出限制接入内核。

这使得新工具不必修改或重新编译主 Agent，同时把动态代码限制在独立的执行边界内。Android 默认使用轻量 tawcroot，启动失败回退 PRoot；两者都是兼容层而不是强安全沙箱，高风险插件仍必须经过权限和审批策略。

```toml
# 一个 Discord 机器人应用
[dependencies]
clawseed-agent = "0.7"
clawseed-providers = "0.7"
serenity = "0.12"          # 应用自己选择 SDK

# 一个 Android 应用
[dependencies]
clawseed-gateway = "0.7"
clawseed-agent = "0.7"

# 一个 CLI 工具
[dependencies]
clawseed-agent = "0.7"
clawseed-tools = "0.7"
```

在随项目提供的 Android 应用中，Gateway 和 Agent 运行在设备本地。在其他部署方式中，Agent 也可以运行在服务端，由 Android、iOS 或其他客户端通过 WebSocket 注册设备工具；当 Agent 调用这些工具时，Gateway 会将请求转发给客户端执行。

ClawSeed 的 trait 驱动架构借鉴自 [ZeroClaw](https://github.com/zeroclaw-labs/zeroclaw)，但定位不同：ZeroClaw 把渠道、面板、硬件和 SOP 集成在一个应用中；ClawSeed 提供 crate，让应用自行组装。ClawSeed 还加入了 Android 应用、扩展思维支持和模块化 prompt 构建器。

## 架构

```
┌──────────────────────────────────────────────────────────┐
│                  gateway (REST / WebSocket)               │
│                       ↓                                   │
│  ┌──────────────────────────────────────────────────┐    │
│  │              Agent (稳定核心)                      │    │
│  │     turn → LLM → dispatch → execute → loop       │    │
│  └──┬──────────┬──────────┬──────────┬─────────────┘    │
│     │          │          │          │                    │
│  provider    tools      memory    hooks                  │
│  (dyn)     (dyn)       (dyn)    (pipeline)               │
│     │          │          │          │                    │
│  Anthropic   25+        SQLite   security                │
│  Gemini      内置       向量搜索  audit                   │
│  Bedrock                search   approval                │
│  OpenAI*     + remote ──→ 移动客户端                     │
│  Ollama                                                  │
│  DeepSeek                                                │
│  Groq                                                    │
└──────────────────────────────────────────────────────────┘
   * 及任何 OpenAI 兼容接口
```

依赖流是单向的：**api ← agent ← tools / providers / memory ← gateway**。没有反向依赖。注意：运行时 `Agent::from_config_with_registry()` 直接实例化 provider、memory 和 tools——agent crate 不只是纯编排层，还承担运行时装配职责。在网关中，`Agent::from_config_with_shared_components()` 复用 `AppState` 的共享组件（provider、memory、observer），避免每个连接重复创建。

## 远程工具调用

移动客户端通过 WebSocket 连接时注册工具规格。网关将每个规格包装为 `RemoteTool`——一个 `Tool` trait 实现，将执行桥接到客户端：

```
┌──────────────┐     register_tools       ┌──────────────┐
│   移动客户端  │ ───────────────────────→ │    网关      │
│              │                          │              │
│              │ ←── tool_call_request ── │   Agent      │
│  (设备端执行) │ ──── tool_result ──────→ │   像调用     │
│              │                          │   普通工具   │
│              │ ←── result_acknowledged─ │   一样调用   │
└──────────────┘                          └──────────────┘
```

流程：

1. 客户端连接并发送 `register_tools`，包含工具规格（名称、描述、JSON Schema）
2. 网关为每个规格创建 `RemoteTool`，注册到共享 `AppState.tool_registry`（用于 `/api/tools` 可见性），并注入到当前连接 Agent 的工具注册表（用于实际执行）
3. Agent 调用工具；`RemoteTool::execute()` 通过 WebSocket 向客户端发送 `tool_call_request`
4. 客户端本地执行，以 `tool_result` 或 `tool_error` 响应
5. 网关通过 call ID 关联回调（30 秒超时），将结果返回给 Agent
6. 连接断开时，网关通过 `unregister_by_source()` 从共享注册表中移除该会话的远程工具

Agent 循环对远程和本地工具没有分支——两者实现同一个 `Tool` trait。远程工具不使用 `ToolContext`（无法访问服务端的内存、安全策略等能力）。

> **注意：** 运行时存在两个独立的工具注册表——`AppState.tool_registry`（网关级，用于 `/api/tools` 端点可见性）和 `Agent.tool_registry`（连接级，用于实际工具调度）。在单连接场景下两者保持同步，但多连接并发时 `/api/tools` 可能显示当前 Agent 无法实际调用的工具。

### Android SDK

```kotlin
val client = ClawseedClient(
    gatewayUrl = "ws://localhost:3000/ws/chat",
    tools = listOf(
        ToolSpec("local_contacts", "查询手机通讯录", contactsSchema),
        ToolSpec("camera", "拍照", cameraSchema),
    )
) { request ->
    when (request.name) {
        "local_contacts" -> ToolCallResult.Success(queryContacts(request.args))
        "camera" -> ToolCallResult.Success(takePhoto(request.args))
        else -> ToolCallResult.Failure("unknown tool")
    }
}
client.connect()
```

SDK 还将网关二进制作为前台服务运行在设备上——整个 Agent 栈运行在 Android 设备上，通过网络访问 LLM 提供商。

### Android Demo 应用

[`clients/android/`](clients/android/) 目录包含一个完整功能的 Android 聊天客户端。它在设备本地运行 clawseed gateway（编译为 `.so`），提供：

- 实时流式对话，支持 Markdown 渲染（标题、代码块、表格、加粗/斜体）
- 扩展思维链展示——可折叠卡片显示模型的推理过程
- 会话管理（创建、恢复、重命名、删除、自动命名）
- 重新生成——一键重新生成最后一条助手响应
- 设备端工具：`device_info`、`get_location`（WGS84 转 GCJ-02 + 逆地理编码）
- 定时后台任务——基于 AlarmManager 的定时提示，支持每日/工作日/单次模式
- Soul 自定义——应用内人格编辑器，编辑工作区 SOUL.md
- 外观设置——浅色/深色/跟随系统主题，支持 OLED 模式
- LLM 配置界面，内置 11 个提供商预设（DeepSeek、Qwen、OpenAI、Anthropic、Ollama 等）
- Thinking Mode 开关，支持扩展思维链模型（如 DeepSeek V4）
- Debug 模式查看完整 LLM prompt 和 token 估算

详见 [`clients/android/README_zh.md`](clients/android/README_zh.md)。

## Crate 组成

| Crate | 职责 | 依赖 api | 依赖 agent |
|-------|------|:-:|:-:|
| `clawseed-api` | 仅 trait 定义 | — | — |
| `clawseed-agent` | Agent 循环、Hook、分发、解析、运行时装配 | 是 | — |
| `clawseed-tools` | 25+ 内置工具 | 是 | 否 |
| `clawseed-providers` | LLM 提供商实现 | 是 | 否 |
| `clawseed-memory` | SQLite 存储 + 向量搜索 | 是 | 否 |
| `clawseed-config` | TOML 配置 schema 与加载 | 是 | 否 |
| `clawseed-gateway` | Axum HTTP/WS 服务器 + 远程工具桥接 | 是 | 是 |
| `clawseed` | 二进制（CLI） | — | — |

## 快速开始

```bash
git clone https://github.com/lzx1413/clawseed.git
cd clawseed
cargo build --release

# 启动网关（HTTP/WebSocket 服务器，供移动客户端连接）
./target/release/clawseed gateway --host 0.0.0.0 --port 3000

# 或启动本地交互式对话（无需启动服务器）
./target/release/clawseed chat
./target/release/clawseed chat --model gpt-4o --temperature 0.5

# 构建并安装 Android Demo 应用（需要 NDK）
./tools/build-clawseed-android.sh aarch64 build
cd clients/android && ./gradlew assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

两种模式默认读取 `~/.clawseed/clawseed.toml`。最小配置：

```toml
workspace_dir = "/home/user/workspace"

[providers]
fallback = "anthropic"

[providers.models.anthropic]
model = "claude-sonnet-4-20250514"
api_key = "${ANTHROPIC_API_KEY}"
```

## 扩展 ClawSeed

### 添加工具

在 `clawseed-tools` 中实现 `Tool` trait，注册到 `all_tools()`：

```rust
pub struct MyTool;

impl Tool for MyTool {
    fn name(&self) -> &str { "my_tool" }
    fn description(&self) -> &str { "做些有用的事" }
    fn parameters_schema(&self) -> Value { /* JSON Schema */ }
    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> Result<ToolResult> {
        let workspace = ctx.workspace_dir();
        // ...
    }
}
```

### 添加 Hook

实现 `Hook` trait 拦截工具调用：

```rust
pub struct AuditHook;

impl Hook for AuditHook {
    fn before_tool_call(&self, call: &mut ToolCall) -> HookResult {
        log::info!("工具 {} 被调用", call.name);
        HookResult::Continue
    }

    fn after_tool_call(&self, result: &ToolExecutionResult) -> HookResult {
        log::info!("工具 {} → {:?}", result.name, result.status);
        HookResult::Continue
    }
}
```

`HookResult` 有三个变体：`Continue`（继续）、`Cancel(String)`（取消）、`Modify(ToolCall)`（修改）。

### 添加提供商

在 `clawseed-providers` 中实现 `Provider` trait，加入工厂函数。支持原生工具调用、流式输出、视觉理解和提示缓存。

### 添加 Hook

**文件操作** — 读取、写入、编辑、glob 搜索、内容搜索
**网络** — HTTP 请求、网页抓取、网页搜索（DuckDuckGo、Brave、SearXNG、Tavily、Bing 或 DeepSeek Search）
**记忆** — 存储、回忆、遗忘、清除、导出
**自动化** — 定时任务增删查改执行
**开发** — Shell、后台命令（启动/查询/取消）、Git 操作、PDF 读取
**工具** — 计算器、LLM 子任务、知识库、模型路由、备份

Agent 不需要的工具通过配置中的 `allowed_tools` 排除——不会注册，不消耗 token。

## 安全

- **自主级别** — `ReadOnly` / `Supervised` / `Full`，按部署配置
- **SecurityPolicy** — 实现 `Hook` trait 在工具执行前全局拦截
- **命令白名单** — SecurityPolicy 中的 `allowed_commands` 验证 Shell 命令
- **路径守卫** — `forbidden_path_argument()` 阻止敏感路径（`/etc/passwd`、`/root/.ssh` 等）
- **频率限制** — `max_actions_per_hour` 限制每会话总操作数
- **Hook 管道** — `Hook::before_tool_call()` 可在执行前取消或修改任何工具调用

## 设计原则

1. **显式优于隐式** — `all_tools()` 列出每个工具，能力集一目了然
2. **声明式优于命令式** — 配置驱动组合，而非代码修改
3. **边界用 trait** — 核心依赖抽象，实现在外部
4. **优雅降级** — 能力缺失 → 工具跳过该功能；内存失败 → NoneMemory 回退；提供商不稳 → ReliableProvider 重试

## 致谢

ClawSeed 的 trait 驱动架构和 Provider/Tool/Memory 抽象模式源自 [ZeroClaw](https://github.com/zeroclaw-labs/zeroclaw)。

根本区别在于定位：ZeroClaw 是一个应用（渠道、面板、硬件、SOP 塞进一个二进制）；ClawSeed 是一个运行时（提供 crate 让应用自己组装）。这意味着：

- 不捆绑渠道——应用自己集成消息 SDK
- 不捆绑面板——应用自己构建 UI（如 Android Demo 应用）
- 新增原生远程工具调用，支持移动客户端
- 新增统一的 `Hook` trait 拦截工具调用
- 新增 `ProviderFactory` 注册机制，支持按平台裁剪提供商（Android/嵌入式）
- 新增扩展思维链支持，推理内容在工具调用中完整传递
- 新增 Android Demo 应用，整个 Agent 栈运行在设备上

## 许可证

双重许可：[MIT](LICENSE-MIT) 或 [Apache 2.0](LICENSE-APACHE)，可任选其一。

> AI生成
