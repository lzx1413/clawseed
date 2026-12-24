---
title: Android 端内 AI Agent 应用
description: 下载并了解 ClawSeed Android AI Agent 应用；完整 Rust Agent 运行时直接在设备端运行，并支持远程设备工具调用。
---

# Android Demo 架构设计

## 概述

ClawSeed Android Demo 是一个完整的端侧 AI Agent 应用，在 Android 设备上运行整个 Agent 栈。Rust 编译的 Gateway 二进制作为前台服务进程运行，Android 客户端通过 WebSocket 连接并注册设备端工具。

Android 端体现了 ClawSeed 的动静结合模型：Rust Gateway、Agent、记忆和安全策略构成静态可信内核；可选的 tawcroot Linux Runtime（启动失败回退 PRoot）承载 Python/Node.js 插件、Linux CLI 和编译工具。插件以及其他 Android 应用提供的工具都通过 CETP 语义接入，再统一注册到 Agent 的 Tool Registry。Sub-Agent 动态编排暂未实现。

## 下载 Android 应用

[下载最新 Android APK](https://github.com/lzx1413/clawseed/releases/latest){ .md-button .md-button--primary }

在最新 Release 页面的 **Assets** 中选择 `.apk` 文件。历史版本及其更新说明可在
[ClawSeed Releases 页面](https://github.com/lzx1413/clawseed/releases)查看。

## 面向用户的 Agent 功能

- **分身系统**为新会话绑定专注于特定任务的助手。每个分身可以覆盖 Soul、模型、思考模式、
  记忆命名空间、可用工具，以及启用或禁用的技能。
- **用户画像**以结构化条目保存长期偏好和上下文。画像既可以人工维护，也可以在成功回复后
  自动推断；用户可以审核、拒绝不正确的推断，并随备份导入导出。
- **语音播报**使用 Android Text-to-Speech 或 MiMo 云端音色朗读助手回复。自动朗读在回复
  仍在生成时就按句开始播放，并在最终消息落地后接续；用户也可以在会话中播放或停止单条回复。
- **待办进度**在输入框上方显示多步任务的任务列表。模型通过内置 `todo_write` 工具更新；
  应用从对话时间线折叠成功调用，回合结束后保留，下一次用户消息开始时清空。
- **工具权限审批**：每个分身在设置中可选择权限模式，按权限从小到大为无、只读（默认）、完全权限。`无` 要求每次工具调用都经过审批；`只读` 直接执行只读工具和只读 shell 命令，写入或未知调用（例如 bash 写文件）会弹出审批；`完全权限` 全部直接放行。需要确认的工具调用会在输入框上方显示审批卡，展示命令/参数与
  风险说明，可拒绝、允许本次或本对话都允许；选择本对话都允许后显示可关闭的“自动允许中”状态。
  审批请求和决定通过 WebSocket 传输，断线重连后待审批卡片会从会话快照恢复。
- **定时任务**可以在后台执行提示，并保留自己的会话，因此执行期间仍可使用设备工具和
  CETP 外部工具。
- **跨应用工具**通过 CETP 自动发现并桥接到当前工具注册表。[九财花联动](integrations/jiucaihua.md)
  展示了使用真实投资数据完成工具调用闭环的方式。
- **自定义模型渠道**（2.4.0）在 LLM 设置中新增自定义渠道，可编辑 base URL、模型、API Key、
  wire 协议与上下文窗口（`ui/settings/SettingsViewModel.kt` 的渠道编辑）。
- **ChatGPT 登录**（2.4.0）通过浏览器完成 ChatGPT 订阅账号 OAuth 登录，自动建立
  `chatgpt-subscription` 渠道并拉取可用模型（`ui/settings/ChatGptSignIn.kt`）。
- **推理强度统一控制**（2.4.0）用滑块按模型适配的档位统一调节推理强度
  （`ui/components/ReasoningEffortSlider.kt`）。
- **MCP 服务器**：设置 → 工具与能力 → MCP 服务器通过 Gateway 的 `/api/mcp/*` 接口管理外部
  MCP 服务器（Streamable HTTP 或 stdio），支持添加/编辑/删除、重连、连接状态、发现的工具数量
  与脱敏错误信息；密钥只写不读。工具是否可用由各分身控制（分身工具权限按 MCP 服务器分组，
  每个 MCP 服务器只有整体开关，并以 `mcp__<server>__*` 模式保存），设置里的 MCP 工具列表只读。每个服务器提供详情页，可浏览
  工具、资源（带长度上限的内联文本预览）、资源模板和提示词（参数表单与渲染预览）；结果只在
  详情页内展示，不插入聊天页面。Android 上 Streamable HTTP 直接可用；stdio 服务器通过独立
  长驻进程通道运行在已安装的 Linux 运行时内，运行时不可用时报告 `runtime-not-ready` 错误。
- **embedding 模型应用内下载**（2.4.0）APK 不再内置 embedding 模型；首次使用时在应用内从
  ModelScope 下载 `gte-multilingual-base`（约 340MB），带 SHA-256 校验与断点续传
  （`sdk/embedded/EmbeddingModelDownloader.kt`）。

## 整体架构

```
┌─────────────────────────────────────────────────────────┐
│                    Android 设备                          │
│                                                         │
│  ┌──────────────────────────────────────────────────┐  │
│  │  ClawseedService (前台服务)                       │  │
│  │                                                   │  │
│  │  ┌────────────────────────────────────────────┐  │  │
│  │  │  libclawseed.so (Rust Gateway 进程)        │  │  │
│  │  │  - Axum HTTP/WS 服务器 (端口 42617)        │  │  │
│  │  │  - Agent 循环 + LLM 调用                   │  │  │
│  │  │  - 内置工具执行                            │  │  │
│  │  │  - 远程工具桥接                            │  │  │
│  │  └────────────────────────────────────────────┘  │  │
│  │         ↑ EmbeddedGateway 启动                    │  │
│  │         ↓ /health 轮询就绪                        │  │
│  └──────────────────────────────────────────────────┘  │
│                      ↕ WebSocket                       │
│  ┌──────────────────────────────────────────────────┐  │
│  │  MainActivity (Compose UI)                        │  │
│  │  ┌────────────────────────────────────────────┐  │  │
│  │  │  ClawSeed SDK (core/android)               │  │  │
│  │  │  - OkHttp WebSocket 连接                   │  │  │
│  │  │  - 工具注册 (device_info 等)              │  │  │
│  │  │  - 工具调用处理                            │  │  │
│  │  │  - 流式响应回调                            │  │  │
│  │  └────────────────────────────────────────────┘  │  │
│  └──────────────────────────────────────────────────┘  │
│                                                         │
│                    ↕ 网络                                │
│              LLM Provider (Anthropic 等)                │
└─────────────────────────────────────────────────────────┘
```

**关键设计**：整个 Agent 栈在设备端运行，LLM 推理通过网络调用云端 Provider。

### 静态内核与动态执行层

内核进程负责会话、分身、记忆、工具注册、Hook 和审批；动态层包括 Linux Runtime 中的本地插件、CETP 跨应用工具和 WebSocket 远程工具。它们都以工具规格和调用结果接入同一个注册表，插件退出或超时应被视为单个扩展故障，而不是改变内核的权限模型。tawcroot 和 PRoot 都只提供用户态兼容性，不等价于强隔离沙箱。

### 用户画像备份

设置中的数据迁移页面可以将结构化用户画像导出到备份 ZIP 内的
`user_profile/profile.json`。导入支持合并、追加和替换策略，并通过已认证的 Gateway API
原子更新正在使用的 SQLite 数据库，无需重启应用。

## 模块结构

```
clients/android/
├── sdk/                          # ClawSeed SDK（三个 Gradle 模块）
│   ├── core/                     # 纯 Kotlin 核心，包 dev.clawseed.sdk.core
│   │   └── src/main/kotlin/dev/clawseed/sdk/core/
│   │       ├── ClawSeed.kt       # createSession 入口
│   │       ├── ClawSeedConfig.kt # Gateway 地址、鉴权与重连策略
│   │       ├── ClawSeedSession.kt # 会话接口
│   │       ├── client/           # ChatClient（WebSocket）、GatewayClient（REST）
│   │       ├── model/            # ChatEvent 等协议模型
│   │       └── tool/             # ToolRegistry、ToolSpec、ToolResult
│   ├── android/                  # Android 集成层，包 dev.clawseed.sdk.android
│   │   └── src/main/kotlin/dev/clawseed/sdk/android/
│   │       ├── ClawSeedAndroid.kt # 应用级单例入口
│   │       ├── SessionManager.kt # 会话池管理
│   │       └── cetp/             # CETP 跨应用工具桥接
│   └── embedded/                 # 嵌入式 Gateway，包 dev.clawseed.sdk.embedded
│       └── src/main/kotlin/dev/clawseed/sdk/embedded/
│           ├── EmbeddedGateway.kt      # Gateway 进程启动与健康检查
│           ├── GatewayConfigManager.kt # 配置初始化与修补
│           └── EmbeddingModelDownloader.kt # embedding 模型下载
├── app/                          # Demo 应用
│   ├── build.gradle.kts
│   └── src/main/kotlin/dev/clawseed/demo/
│       ├── MainActivity.kt       # Compose 主界面
│       └── ClawseedService.kt    # 前台服务（持有 EmbeddedGateway）
└── settings.gradle.kts           # include(":sdk:core", ":sdk:android", ":sdk:embedded", ":app")
```

### sdk — SDK 库

| 类 | 职责 |
|----|------|
| `ClawSeed` | SDK 入口，`createSession(ClawSeedConfig)` 创建会话 |
| `ClawSeedConfig` | Gateway URL、bearer token 提供者、重连策略 |
| `ClawSeedSession` | 单个聊天会话：连接/断开、发送消息、事件流、工具注册表与 REST 客户端 |
| `ChatClient` | 内部 WebSocket 传输：协议解析、自动重连、工具调用分发 |
| `GatewayClient` | 绑定同一 Gateway 配置的 REST 客户端 |
| `ToolRegistry` | 客户端工具注册：`register(tool)` 或 `register(name, description, parameters, handler)` |
| `ToolSpec` | 工具规格（名称、描述、JSON Schema 参数，`parameters: JsonObject`） |
| `ToolResult` | 工具结果密封类（`Success` / `Failure`） |
| `ChatEvent` | 所有服务端事件的密封类（含 `ToolCallRequested` 工具调用请求） |
| `ClawSeedAndroid` | Android 单例入口：`SessionManager`、`GatewayClient`、CETP 桥接 |
| `EmbeddedGateway` | 嵌入式 Gateway 进程启动、健康检查与状态流 |

### app — Demo 应用

| 类 | 职责 |
|----|------|
| `MainActivity` | Compose UI，连接/消息/工具注册入口 |
| `ClawseedService` | 前台服务，持有 SDK `EmbeddedGateway` 实例管理 Gateway 生命周期，定时任务执行 |

## ClawSeed SDK — 会话与工具调用

### 创建会话与注册工具

```kotlin
val session = ClawSeed.createSession(
    ClawSeedConfig(
        gatewayUrl = "http://127.0.0.1:42617",
        authToken = null, // 也可用 authTokenProvider 动态提供 bearer token
    )
)

session.tools.register(
    name = "device_info",
    description = "获取Android设备信息",
    parameters = """{"type":"object","properties":{},"required":[]}""",
) { args ->
    ToolResult.Success(queryDeviceInfo())
}

// connect()/disconnect() 为 suspend 函数，需在协程中调用
runBlocking {
    session.connect()            // 建立 WebSocket 连接；可传 sessionId 恢复会话、persona 绑定分身
    session.sendMessage("你好")   // 发送用户消息
    session.disconnect()          // 断开连接
}
```

`ToolRegistry.register` 的 `parameters` 是 JSON Schema 字符串（内部解析为 `JsonObject`），handler 为 `suspend (JsonObject) -> ToolResult`；也可以直接注册实现 `ClawSeedTool` 接口的实例。

### 事件流

服务端消息解析为 `ChatEvent` 密封类，通过 `session.events`（`SharedFlow`）收集：

```kotlin
scope.launch {
    session.events.collect { event ->
        when (event) {
            is ChatEvent.TextChunk -> { /* 流式文本块 */ }
            is ChatEvent.ThinkingChunk -> { /* 思考过程 */ }
            is ChatEvent.Done -> { /* 回合完成（fullResponse） */ }
            is ChatEvent.ToolCallRequested -> { /* SDK 自动分发执行，无需手动处理 */ }
            is ChatEvent.Error -> { /* 错误 */ }
            else -> { /* session_start、tools_registered、aborted 等 */ }
        }
    }
}
```

### 连接流程

1. OkHttp 建立 WebSocket 连接（readTimeout=0，支持流式），URL 携带可选的 `session_id` 与 `persona` 参数
2. `onOpen` 回调发送 `connect` 握手与 `register_tools` 消息
3. 服务端返回 `session_start` 并确认工具注册（`tools_registered`）
4. 连接就绪，可发送消息；连接后新注册的工具会自动补发 `register_tools`
5. 意外断开按 `ReconnectPolicy`（默认指数退避）自动重连；恢复会话时 `persona` 参数被网关忽略，沿用已保存绑定

### 工具调用处理

```kotlin
// ChatClient 收到 tool_call_request（ChatEvent.ToolCallRequested）后自动分发
private fun dispatchToolCall(id: String, name: String, args: JsonObject) {
    val tool = toolRegistry.get(name)
    if (tool == null) {
        sendToolError(id, "Unknown tool: $name")
        return
    }
    val job = scope.launch(start = CoroutineStart.LAZY) {
        val result = try {
            tool.execute(args)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            ToolResult.Failure(error.message ?: "Handler threw exception")
        }
        when (result) {
            is ToolResult.Success -> sendToolResult(id, result.output, result.presentation, result.assets)
            is ToolResult.Failure -> sendToolError(id, result.error)
        }
    }
    activeToolCalls.put(id, job)?.cancel()
    job.invokeOnCompletion { activeToolCalls.remove(id, job) }
    job.start()
}
```

**要点**：
- 每个工具调用在独立协程中执行（IO 调度器），handler 是 suspend 函数，不再使用单线程 executor
- 未注册的工具返回 `tool_error`（"Unknown tool: <name>"）
- 异常被捕获并包装为 `ToolResult.Failure`；取消异常正常传播
- 同一 id 的重复请求会取消旧任务；abort 或断开连接会取消所有进行中的工具调用
- 结果通过 WebSocket 立即以 `tool_result` / `tool_error` 发送回服务端

## 消息协议

### 客户端 → 服务端

| 类型 | 格式 | 说明 |
|------|------|------|
| 用户消息 | `{"type":"message","content":"..."}` | 发送聊天消息 |
| 工具注册 | `{"type":"register_tools","tools":[...]}` | 注册工具列表 |
| 工具结果 | `{"type":"tool_result","id":"...","output":"...","success":true}` | 返回成功结果 |
| 工具错误 | `{"type":"tool_error","id":"...","error":"...","success":false}` | 返回执行错误 |
| 重新生成 | `{"type":"regenerate"}` | 重新生成最后一条助手响应 |

### 服务端 → 客户端

| 类型 | 说明 |
|------|------|
| `session_start` | 会话开始（sessionId, name, resumed, messageCount, context_window_tokens） |
| `connected` | 连接确认 |
| `chunk` | 流式文本块 |
| `thinking` | Agent 思考过程 |
| `done` | 回合完成（full_response） |
| `tool_call` | 工具调用通知（信息性） |
| `tool_result` | 工具结果通知（信息性） |
| `tool_call_request` | 请求客户端执行工具（需要响应） |
| `tools_registered` | 工具注册确认（count, registered） |
| `result_acknowledged` | 结果已确认 |
| `chunk_reset` | 重置流式输出 |
| `aborted` | 回合中止 |
| `error` | 错误消息 |

### 完整交互流程示例

```
客户端                                  服务端
  │                                       │
  │ ──── WebSocket 连接 ──────────────→  │
  │ ──── register_tools ──────────────→  │
  │ ←─── tools_registered ────────────  │
  │                                       │
  │ ──── message: "告诉我设备信息" ────→  │
  │ ←─── chunk: "让我查看" ───────────  │
  │ ←─── tool_call_request ────────────  │
  │      {id:"tc1", name:"device_info"}  │
  │                                       │
  │ ──── tool_result ─────────────────→  │
  │      {id:"tc1", output:"..."}        │
  │                                       │
  │ ←─── chunk: "您的设备是..." ──────  │
  │ ←─── done ─────────────────────────  │
```

## ClawseedService — 前台服务

`ClawseedService` 持有 SDK 的 `EmbeddedGateway` 实例（[ClawseedService.kt](https://github.com/lzx1413/clawseed/blob/main/clients/android/app/src/main/kotlin/dev/clawseed/demo/ClawseedService.kt)）；二进制定位、`ensureConfig()`、`ProcessBuilder` 启动与环境变量注入都在 [EmbeddedGateway.kt](https://github.com/lzx1413/clawseed/blob/main/clients/android/sdk/embedded/src/main/kotlin/dev/clawseed/sdk/embedded/EmbeddedGateway.kt) 的 `start()` 中完成。

### 生命周期

```
onCreate()
  ├── 创建通知渠道
  └── startForeground("启动 clawseed gateway...")

onStartCommand()
  └── scope.launch { gateway.start() }   // gateway 为 SDK EmbeddedGateway 实例
        ├── ensurePortIsFree() — 清理占用端口的残留进程
        ├── GatewayConfigManager.ensureConfig() — 配置初始化
        ├── ProcessBuilder 启动 Gateway 进程
        │     环境: HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, CLAWSEED_API_KEY 等
        │     参数: gateway --port 42617
        │     API Key: 从 .clawseed/api_key 加载
        └── waitUntilReady()
              └── 轮询 http://127.0.0.1:42617/health
                    每 500ms，总超时 300 秒（为首次启动下载模型预留）

onDestroy()
  ├── 取消协程
  ├── gateway.stop() — 销毁 Gateway 进程
  └── 清理资源
```

### 二进制提取与执行

```kotlin
// APK 打包时 useLegacyPackaging = true
// libclawseed.so 被解压到 nativeLibraryDir
val binary = File(context.applicationInfo.nativeLibraryDir, config.binaryName)

// EmbeddedGateway.start() 作为子进程启动
process = ProcessBuilder(binary.absolutePath, "gateway", "--port", config.port.toString())
    .redirectErrorStream(true)
    .also { pb ->
        pb.environment()["HOME"] = filesDir.absolutePath
        pb.environment()["XDG_CONFIG_HOME"] = filesDir.absolutePath
        pb.environment()["XDG_DATA_HOME"] = filesDir.absolutePath
        // 还注入 CLAWSEED_PROOT_RUNTIME_DIR、CLAWSEED_LINUX_BACKEND、
        // ORT_DYLIB_PATH 及 tawcroot/PRoot 相关变量
        val apiKeyFile = File(filesDir, ".clawseed/api_key")
        if (apiKeyFile.exists()) {
            pb.environment()["CLAWSEED_API_KEY"] = apiKeyFile.readText().trim()
        }
    }
    .start()
```

**为什么命名为 `.so`**：Android APK 只允许打包 `.so` 文件到 `jniLibs/`，但实际这是一个可执行的 Rust 二进制，通过 `ProcessBuilder` 执行而非 `System.loadLibrary()`。

### 配置管理

`GatewayConfigManager.ensureConfig()`（由 `EmbeddedGateway.start()` 调用）负责初始化和修补配置：

1. 创建 `~/.clawseed/` 和 `workspace/` 目录
2. 若 `clawseed.toml` 不存在，生成初始配置
3. 若存在，修补缺失字段（workspace_dir、缺失的 `[gateway]`/`[memory]` 段及升级字段等），只补缺失键，不覆盖用户已设置的值
4. 自动启用 `web_fetch`、`http_request`、`web_search`
5. 为网络工具添加 `allowed_domains = ["*"]`；`[web_search]` 缺少 provider 时补 `provider = "bing"`

初始配置模板（[GatewayConfigManager.kt](https://github.com/lzx1413/clawseed/blob/main/clients/android/sdk/embedded/src/main/kotlin/dev/clawseed/sdk/embedded/GatewayConfigManager.kt) 的 `INITIAL_CONFIG`）：

```toml
workspace_dir = "{WORKSPACE_DIR}"

[gateway]
session_persistence = true
session_ttl_hours = 0
require_pairing = false

# 新安装默认启用所有已注册的内置工具：不设白名单，也不设黑名单。
# 已有配置文件不会被改写，用户手动关闭的工具在升级后保持不变。
[agent]
allowed_tools = []
denied_tools = []

[memory]
merge_strategy = "rrf"
defer_embedding = true
stable_memory_in_system_prompt = true
conflict_mode = "combined"
min_retention_floor = 30
backfill_on_startup = true

[web_fetch]
enabled = true
allowed_domains = ["*"]

[http_request]
enabled = true
allowed_domains = ["*"]

[web_search]
enabled = true
provider = "bing"
```

### 首次启动

全新安装启动时，所有内置工具默认启用（即上面的空 `[agent]` 白/黑名单），并会提示安装一次 Linux 运行环境：

- 仅全新安装会提示：通过比较 `PackageInfo.firstInstallTime` 与 `lastUpdateTime` 判断，升级安装不会弹窗。
- 没有安装来源（APK 内置 `clawseed-runtime` 资源或配置了 `prootRuntimeManifestUrl`）或运行环境已经是 `READY` 时跳过弹窗。
- 点「下载并安装」会调用 `ProotRuntimeManager.ensureReady()`，在弹窗内显示阶段和字节进度；点「稍后」则不再自动提示。两种选择都会写入 `runtime_prompt_shown` DataStore 标记，该标记不进入配置备份。
- 安装与网关并行进行，不阻塞聊天，也不需要重启网关：`linux_exec` 每次调用都会解析 `active.json`。跳过后仍可在「设置 → 开发者选项 → Linux 运行环境」中手动安装。

### 就绪检测

```kotlin
// EmbeddedGateway.waitUntilReady()
private suspend fun waitUntilReady() {
    val maxAttempts = (config.healthCheckTimeoutMs / config.healthCheckIntervalMs).toInt()
    val healthUrl = "http://127.0.0.1:${config.port}/health"
    var attempts = 0
    while (attempts < maxAttempts) {
        val code = // HTTP GET healthUrl（500ms 连接/读取超时）
        if (code in 200..299) {
            _state.value = GatewayState.Running(config.port)
            return
        }
        delay(config.healthCheckIntervalMs)  // 500ms 间隔
        attempts++
    }
    // 超时：销毁进程并置为 Failed
    process?.destroy()
    process = null
    _state.value = GatewayState.Failed("Gateway did not become ready in time")
}
```

默认 `healthCheckTimeoutMs = 300_000`（300 秒）、`healthCheckIntervalMs = 500`，为首次启动下载本地 embedding 模型（约 340MB）预留时间（[EmbeddedGatewayConfig.kt](https://github.com/lzx1413/clawseed/blob/main/clients/android/sdk/embedded/src/main/kotlin/dev/clawseed/sdk/embedded/EmbeddedGatewayConfig.kt)）。超时不再 `stopSelf()`，而是销毁 Gateway 进程并把状态置为 `GatewayState.Failed`，由 UI 按状态展示失败。

## 网络安全配置

```xml
<network-security-config>
    <base-config cleartextTrafficPermitted="true" />
    <domain-config cleartextTrafficPermitted="true">
        <domain includeSubdomains="false">127.0.0.1</domain>
        <domain includeSubdomains="false">localhost</domain>
    </domain-config>
</network-security-config>
```

允许对任意主机发起明文连接。这是自定义渠道使用 `http://` base URL 所必需的（App 会直连 `{base_url}/models` 拉取模型列表），例如局域网内的 Ollama 或 vLLM 端点；此时该渠道的 API key 会以明文发往该地址。Gateway 本身仍在本地 42617 端口运行。

## 权限

| 权限 | 用途 |
|------|------|
| `INTERNET` | 网络访问（LLM API、WebSocket） |
| `FOREGROUND_SERVICE` | 前台服务运行 |
| `FOREGROUND_SERVICE_SPECIAL_USE` | Android 14+ 前台服务类型声明 |
| `POST_NOTIFICATIONS` | Android 13+ 通知权限 |
| `ACCESS_FINE_LOCATION` / `ACCESS_COARSE_LOCATION` | `get_location` 工具读取当前位置（按需在权限管理中申请） |
| `READ_MEDIA_IMAGES` / `READ_MEDIA_VISUAL_USER_SELECTED` / `READ_EXTERNAL_STORAGE` | 聊天附件面板显示最近图片 |
| `WRITE_EXTERNAL_STORAGE` | Android 8–9 保存会话图片到公共相册目录 |
| `MANAGE_EXTERNAL_STORAGE` | 可选，文件工具访问手机存储 |
| `REQUEST_INSTALL_PACKAGES` | 应用内更新安装 APK |
| `NEARBY_WIFI_DEVICES` | Android 16 本地网络保护；启动本机网关前申请 |
| `SCHEDULE_EXACT_ALARM` | 精确定时闹钟权限，用于定时任务（Android 12+；未授予时回退到非精确闹钟） |
| `RECEIVE_BOOT_COMPLETED` | 设备重启后重新调度已启用的任务 |

设置中的“权限管理”页面集中显示各项权限的状态、用途与申请/系统设置入口，返回前台时自动刷新。位置、照片、通知等运行时权限只在对应功能需要或用户点击申请时请求；普通权限（网络、唤醒锁、震动等）不在页面展示。

## 构建配置

| 项目 | 值 |
|------|-----|
| minSdk | 26 (Android 8.0) |
| targetSdk / compileSdk | 37 |
| Java 版本 | 17 |
| Compose BOM | 2026.04.01 |
| OkHttp | 4.12.0 |
| Kotlin Coroutines | 1.9.0 |
| useLegacyPackaging | true（二进制提取） |

## 自定义 Demo 的步骤

1. **添加工具**：在活动的 `ClawSeedSession` 上调用 `session.tools.register(name, description, parameters, handler)`（Demo 示例见 `ChatViewModel.registerTools()`）
2. **修改 UI**：调整 Compose 布局
3. **添加权限**：如需设备能力（相机、位置等），在 `AndroidManifest.xml` 中声明
4. **配置 Gateway**：修改 `GatewayConfigManager.INITIAL_CONFIG`（sdk/embedded）调整默认配置
5. **API Key**：放置在 `filesDir/.clawseed/api_key` 文件中

## 定时后台任务

任务列表分别显示下次计划执行时间与上次执行时间；点击任务或详情图标可查看完整提示词、已保存的执行结果和错误。失败详情提供设置入口，不会自动重跑任务。编辑任务时，时间选择器按需弹出，重复模式与指定星期保留在紧凑表单内。

应用支持基于 AlarmManager 的定时任务，可在指定时间唤醒设备、通过 WebSocket 执行 AI 提示，并通知用户结果。实现细节、后台执行与重连边界见下文。

### 架构

- `ScheduledTaskManager` — 管理 AlarmManager 调度；允许精确闹钟时使用 `setExactAndAllowWhileIdle()`，Android 12+ 未授予精确闹钟权限时回退到 `setAndAllowWhileIdle()`
- `ScheduledTaskStore` — DataStore 持久化，支持原子合并/领取更新和运行记录
- `BootReceiver` — 设备重启、应用替换和时间/时区变化后重新调度已启用任务（`RECEIVE_BOOT_COMPLETED`）
- `ClawseedService` 任务模式 — 通过 Gateway WebSocket 执行任务，把运行关联到应用级会话存储，并在执行期间持有工作租约和 WakeLock

### 任务模型

| 字段 | 类型 | 说明 |
|------|------|------|
| `id` | UUID | 唯一任务 ID |
| `name` | String | 显示名称 |
| `message` | String | 发送给 AI 的提示 |
| `hour` / `minute` | Int | 定时时间（24 小时制） |
| `repeat` | Enum | `ONCE`（一次）、`DAILY`（每天）、`WEEKDAY`（工作日）、`CUSTOM`（指定星期） |
| `repeatDays` | List<Int> | `CUSTOM` 模式选中的星期，1 为周一，7 为周日 |
| `enabled` | Boolean | 启用/禁用（不删除） |
| `persona` | String? | 执行任务的分身 |
| `sessionMode` | `TaskSessionMode?` | `NEW`、`DEDICATED` 或 `EXISTING`；旧任务由 `migrateBinding()` 迁移 |
| `sessionId` | String? | `DEDICATED`/`EXISTING` 任务的目标会话 |
| `sessionIds` | List<String> | 任务创建/使用过的最近会话（有上限） |
| `nextTriggerAt` | Long? | 持久化的计划触发时间，用于拒绝过期或重复的闹钟投递 |
| `runs` | List<TaskRun> | 最近运行记录（`id`、`scheduledAt`、`startedAt`、`finishedAt`、`sessionId`、`persona`、`mode`、`status`、`summary`、`dispatched`；有上限） |
| `lastRunAt` / `lastStatus` / `lastResult` / `lastError` | — | 任务列表和详情显示的最近一次运行结果 |

### 重复模式

- **ONCE** — 触发一次后自动禁用
- **DAILY** — 每天在指定时间触发
- **WEEKDAY** — 仅周一至周五触发
- **CUSTOM**：仅在选中的星期触发，编辑和重启后保留选择。

### 会话模式

| 模式 | 到点执行时的行为 |
|---|---|
| `NEW` | 每次运行分配新会话 ID，并以配置的分身开始提示 |
| `DEDICATED` | 首次运行创建任务专属会话，后续运行复用 |
| `EXISTING` | 续接用户选中的已有聊天会话 |

### 执行流程

1. `AlarmManager` 在计划时间触发（允许时精确触发，否则使用非精确回退）
2. `onTaskFired()` 唤醒 `ClawseedService`；`ScheduledTaskStore.claim()` 原子校验 `nextTriggerAt`，并通过 `ScheduledTask.claimRun()` 追加一条 `TaskRun`
3. 根据会话模式和分身解析目标会话
4. 服务通过 Gateway WebSocket 连接、绑定运行 ID、发送提示并标记已派发；可使用设备工具和 CETP 工具
5. 完成或失败会更新运行记录、最近运行字段和通知；失败不会自动重跑
6. 循环任务重新调度下一次触发并持久化 `nextTriggerAt`；`ONCE` 任务自动禁用
7. 点击通知打开该任务对应会话的聊天界面

### 后台执行与重连

- 定时任务通过 `ScheduledTaskStore.claim()` / `ScheduledTask.claimRun()` 原子校验计划时间并追加 `TaskRun`，重复或过期闹钟被忽略；旧任务绑定由 `migrateBinding()` 迁移，目标被删除时暂停并提示重新绑定。
- `ClawseedService` 执行聊天、定时任务和后台命令时持有工作租约与 WakeLock；`WorkLeaseTracker` 按活动任务计数，单个任务结束不会释放其他任务的保活。
- 网关用每会话 `SessionRuntime` 维护活跃 turn、事件序号 `seq`、`epoch` 和 `history_version`，生成生命周期不绑定到单个 WebSocket 连接；UI 断开或 Activity 重建后客户端用游标补发事件，并通过历史快照对账 `active_turn` 与 `history_version`。
- 持久化 assistant 消息携带 `turn_id` 和状态，实时流与历史快照合并时不重复插入消息；进程被回收后不重放有副作用的操作，未完成 turn 通过状态对账显示为中断或允许用户重发。
- 已验证核心路径和单元/集成测试；锁屏、Doze、切网、系统回收、跨时区、目标删除和长时间保活仍以真机实测记录为准。

## 本地与 WebDAV 备份

设置页的数据传输支持选择分类导出/导入到本地文件或 WebDAV。WebDAV 备份使用 AES-GCM 加密，可选登录密码由 Android Keystore 加密保存，服务端不会收到备份加密密码；配置只保存远端目录（例如 `OneDrive/clawseed`），文件名由应用自动生成。

- 自动备份支持每天或每周、自定义时间、仅非计费网络、本地/WebDAV/两者同时保存，以及保留最近 N 个应用生成的备份；由前台服务执行并记录最近成功、失败原因和重试次数。
- 本地自动备份目录通过系统文件夹选择器授权并持久化，避免使用卸载时会被清理的私有目录；恢复页面同时列出应用生成的本地备份，也可从系统文件选择器导入其他 ZIP。
- WebDAV 使用 `PROPFIND` 列出应用生成的历史备份并恢复任意一个；设置中的“测试连接”依次检查 URL、认证、目录访问和写入权限。
- 传输使用应用缓存文件和流式处理，避免将完整压缩包和明文/密文同时保存在内存中；网络恢复后支持手动重试。**暂未实现断点续传**，当前仅对可恢复的连接中断、超时和临时 HTTP 错误做有限重试。
- 自动备份目录可通过系统文件夹选择器设置；不同 WebDAV 服务的目录创建和错误响应仍有兼容差异。备份可能包含配置中的 API 密钥和所选个人数据，请按敏感数据处理与分享。

## 外观设置

聊天输入框仅在用户点击时获取焦点，打开历史会话不会自动弹出键盘。历史抽屉支持按标题、分身和会话 ID 搜索，按分身分组并支持折叠，每条会话显示本地活动日期。会话操作菜单支持置顶和取消置顶：所有分身的置顶会话统一放在列表最上方，只显示一次并标注所属分身。每个分身的菜单支持删除全部会话，包含已置顶、被搜索或折叠隐藏的会话；确认弹窗显示总数，按已确认的清单逐条删除，失败项保留并提示。即使全部会话已置顶，仍保留分身入口。置顶和折叠状态保存在本机，应用重启后保留；搜索会展开匹配分组，不改变已保存的折叠状态。加载失败与空列表分别展示。LLM 配置使用独立视图和固定保存栏，服务技术详情默认折叠。分身详情按类别折叠工具权限，仅改变展示，不改变授权规则。

在平板（最短边 ≥ 600 dp）横屏且窗口宽度 ≥ 720 dp 时，历史抽屉会变成宽 340 dp 的常驻左侧栏，与正文之间以竖向分界线隔开，聊天或设置内容与其并排渲染而不再被覆盖，顶栏的菜单按钮同时隐藏；竖屏、窄窗口和分屏模式仍使用抽屉。

应用支持浅色/深色/跟随系统主题选择、OLED 模式，以及主题色选择：

配色集中在 `ui/theme/AppColors.kt` 与 `ui/theme/AppAccent.kt`：中性灰背景搭配青灰操作与选中态，成功使用绿色，错误和删除使用红色。聊天输入框默认显示中性细描边，聚焦时切换为强调色。分身自定义色保留在头像与标签中，大面积背景仅作轻微着色；标签文字按应用当前主题调整对比度。

- **跟随系统** — 跟随 Android 系统设置（默认）
- **浅色** — 始终使用浅色主题
- **深色** — 始终使用深色主题
- **OLED** — 深色主题，使用纯黑背景适合 OLED 屏幕
- **主题色** — 海雾（默认）、雾蓝、暮紫、松绿、琥珀、石墨、自定义
- **触感反馈** — 默认关闭；点按、开关、回复完成和等待回答时轻微震动

主题色不是手挑的，而是推导出来的：每个角色保持默认色板的相对亮度、在 OKLCH 中替换色相，背景与描边只带一点主题色的染色。因此每套预设的对比度都不变，单测覆盖六套预设 × 浅色/深色/OLED 的完整矩阵。选「自定义」后色板下方出现色相滑条，拖动即时换色且亮度不变，任意色相都满足同样的对比度。默认「海雾」不改动现有色板。

触感沿用同一套「小节奏」：按钮和行是轻点，标签与分段控件是 tick，开关用明亮/钝的两拍区分方向，发送消息是起势后落定，回复完成是弱→强，失败是三拍下行，等待回答是两拍。Android 12+ 用 composition primitives，Android 10+ 用系统预设效果，Android 8+ 退到振幅波形；统一带 touch 用途，系统的触感强度和总开关仍然生效。没有马达的模拟器保持静默。

## Soul 自定义

工作区人格文件（SOUL.md 等）通过 `/api/personality` API 端点读写，仅允许编辑白名单中的文件。`PUT /api/personality` 只写入文件，不会重启 Gateway；应用文案为“修改后需要新会话才能生效”，人格变更在新建会话时生效。

Soul 的实际编辑入口在分身编辑页（`PersonaManagerScreen`），每个分身可以覆盖自己的 Soul。设置页保留了 `SoulEditor` 组件与 `saveSoul()` 逻辑，但当前没有调用入口。

## 画像与记忆管理

抽屉中的“记忆管理”与“分身”处于同一层级。右上角的记忆设置可以开启对话学习、自动保存长期记忆，并通过与分身共用的选择器指定学习服务商和模型。默认跟随当前对话。回复后静默 3 分钟，后台一次总结提取已开启的项目记忆和画像。页面包含“关于我”“记忆”和“知识图谱”三个标签页。“关于我”支持类别、推断来源和已拒绝状态筛选，以及多选删除/拒绝、删除全部推断项、限时变更预览、冲突刷新和应用后的单次撤销。Activity 重建后会保留待确认计划的标识，但绝不会自动应用计划。记忆条目显示类别与 namespace，使 Persona 作用域保持可见。

聊天中的画像工具结果使用相同的结构化预览和动作控件，不解析模型文本。破坏性操作必须确认。

画像和记忆均属于个人数据。导出按所选分类显式执行：选择 `USER_PROFILE` 和/或 `MEMORY` 会把对应数据写入归档，配置文件也可能包含 API 密钥。完整归档可能以明文包含个人数据，必须按敏感数据存储和分享。应用覆盖升级不要求清除应用数据或从归档恢复。

在 Android 16 上，应用会先请求 `NEARBY_WIFI_DEVICES`，再启动嵌入式回环 Gateway。Android 16 启用本地网络保护试验开关时会使用该权限；缺少权限会导致本地监听以 `EPERM` 失败。该权限的状态和申请入口同时显示在设置的“权限管理”页面。

## 图片对话

配置 DeepSeek，模型选择 `deepseek-v4-flash-vision-exp`。连接会话后点击输入栏内的“添加附件”图标，从相册选取最多 4 张，检查缩略图、移除或重试上传；支持纯图片及图文发送。点击已发送图片放大并双指缩放。旧 Gateway 会明确提示不支持图片上传。

图片草稿副本保存在 App 文件目录，按 Gateway 地址和会话隔离。处理时校正方向，缩到最长边 2560 并以 JPEG 质量 88 重新编码（HEIC/HEIF 等可解码格式也转成 JPEG，PNG 截图不再保留无损）；GIF 取静态帧。发送失败保留图片草稿，进程重启后也可重试。历史图片通过会话对应的 Gateway 认证读取，App 或 Gateway 重启后仍可恢复。旧图超出模型图片上下文时会提示重新附图，但历史仍可查看。

### 视觉能力配置

LLM 设置提供“自动 / 开启 / 关闭”。旧配置默认自动，继续识别原有 DeepSeek
视觉模型；其他未知模型需手动指定。本阶段尚未接入服务商元数据发现或测试图探测。

分身可以继承或独立设置视觉能力。继承仅用于同一模型，更换模型后按自动判断。
附件图标根据当前会话实际 Provider 的能力启用；未知或不支持时置灰且不能点击。
Gateway 在 `session_start`（包括恢复会话）返回这一判断，并在处理图片时再次校验。
分身修改在新建连接后生效。

媒体协议、限额与客户端渲染见 [Android 媒体](android-file-attachments.md)。
