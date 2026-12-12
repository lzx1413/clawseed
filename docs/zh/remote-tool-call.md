# 远程工具调用机制

## 概述

远程工具调用（Remote Tool Call）是 ClawSeed 的核心特性之一，允许移动客户端通过 WebSocket 注册和执行工具。Agent 无需区分本地工具和远程工具——两者都实现 `Tool` trait，调用方式完全相同。

> **注意：** 远程工具注册在**两个**独立的注册表中——网关级 `AppState.tool_registry`（用于 `/api/tools` 可见性）和连接级 `Agent.tool_registry`（用于实际执行）。完整的三步注册流程见下方"连接生命周期"。

## 架构总览

```
┌──────────────────┐                          ┌──────────────────┐
│   移动客户端      │                          │   Gateway 服务端  │
│                  │                          │                  │
│ ClawSeedSession  │   1. register_tools      │  WebSocket       │
│  (OkHttp WS)     │ ──────────────────────→  │  Handler         │
│                  │                          │       ↓          │
│                  │   2. tools_registered    │  RemoteTool      │
│                  │ ←──────────────────────  │  Registry        │
│                  │                          │       ↓          │
│                  │                          │  Agent           │
│                  │                          │  .tool_registry  │
│                  │                          │  (Arc<dyn        │
│                  │                          │   ToolRegistry>) │
│                  │                          │                  │
│  工具执行器      │   3. tool_call_request   │  Agent Loop      │
│  (ToolRegistry   │ ←──────────────────────  │  调用 RemoteTool │
│   handler)       │                          │  .execute()      │
│                  │                          │                  │
│                  │   4. tool_result         │  等待响应        │
│                  │ ──────────────────────→  │  (30s 超时)     │
│                  │                          │       ↓          │
│                  │   5. result_acknowledged │  返回结果给      │
│                  │ ←──────────────────────  │  Agent Loop      │
└──────────────────┘                          └──────────────────┘
```

## 服务端实现

### RemoteTool — 远程工具包装

`RemoteTool` 实现了 `Tool` trait，将工具执行桥接到 WebSocket 客户端：

```rust
pub struct RemoteTool {
    name: String,
    description: String,
    parameters: serde_json::Value,
    handle: Arc<RemoteToolRegistryHandle>,
}

#[async_trait]
impl Tool for RemoteTool {
    fn name(&self) -> &str { &self.name }
    fn description(&self) -> &str { &self.description }
    fn parameters_schema(&self) -> serde_json::Value { self.parameters.clone() }

    async fn execute(&self, args: serde_json::Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let call_id = uuid::Uuid::new_v4().to_string();
        let (response_tx, response_rx) = oneshot::channel();

        // 发送请求到 WebSocket 处理器（ws.rs）
        let request = RemoteToolRequest { call_id, tool_name: self.name.clone(), args, response_tx };
        if self.handle.request_tx.send(request).await.is_err() {
            return Ok(ToolResult {
                success: false,
                output: String::new(),
                error: Some("WebSocket handler not available".into()),
                presentation: None,
            });
        }

        // 等待客户端响应（30 秒超时）
        match tokio::time::timeout(Duration::from_secs(REMOTE_TOOL_TIMEOUT_SECS), response_rx).await {
            Ok(Ok(result)) => {
                let mut result = result;
                // 校验并重写 presentation 引用的媒体：v2 块按 media_id 直通，
                // 旧 v1 块的 path 按已上传资产映射重写为不透明 id
                materialize_remote_media(&self.handle, ctx, &mut result).await?;
                Ok(ToolResult {
                    success: result.success,
                    output: result.output,
                    error: result.error,
                    presentation: result.presentation,
                })
            }
            Ok(Err(_)) => Ok(ToolResult {
                success: false,
                output: String::new(),
                error: Some("Response channel closed".into()),
                presentation: None,
            }),
            Err(_) => Ok(ToolResult {
                success: false,
                output: String::new(),
                error: Some(format!(
                    "Timeout waiting for remote tool response after {REMOTE_TOOL_TIMEOUT_SECS}s"
                )),
                presentation: None,
            }),
        }
    }
}
```

**关键设计**：
- 使用 `mpsc::Sender` 发送请求到 WebSocket handler
- 使用 `oneshot::channel` 等待单次响应
- 30 秒超时防止无限等待；超时、响应通道关闭、handler 不可用均返回 `Ok(ToolResult { success: false, .. })` 而非 `Err`，Agent 拿到的是结构化失败结果
- 使用 `ToolContext`：`execute` 通过 `ctx.user_context()` 获取 `user_id`/`session_id`，校验 `presentation` 引用的媒体归属本会话。客户端产物先经 `POST /api/sessions/{id}/media` 上传取得 `media_id`，再用 v2 `media` / `file` 块引用；内联 base64 载荷已退役。`materialize_remote_media` 对 v2 块直接校验通过，对残留的 v1 块把 `media.path` 按已上传资产映射重写为不透明 id，以保持远程旧工具的渲染能力。详见[媒体（media v2）](modules/media.md)

### RemoteToolRegistryHandle — 工具注册管理

```rust
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RemoteToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Clone)]
pub struct RemoteToolRegistryHandle {
    pub request_tx: mpsc::Sender<RemoteToolRequest>,
    pub specs: HashMap<String, RemoteToolSpec>,
    pub asset_store: Option<Arc<dyn SessionBackend>>,
}
```

持有请求发送通道、已注册的工具规格（`RemoteToolSpec`）与会话资产存储。WebSocket handler 通过 `RemoteToolRegistryHandle::new(request_tx)` 创建；`register()` 写入规格，`build_tools()` 依据规格生成 `RemoteTool` 实例。

### WebSocket 处理器

WebSocket handler 处理工具注册和请求转发：

```rust
async fn handle_ws(socket: WebSocket, agent: Agent) {
    let (request_tx, mut request_rx) = mpsc::channel::<RemoteToolRequest>(32);
    let registry_handle = Arc::new(RemoteToolRegistryHandle::new(request_tx));
    let session_id = generate_session_id();

    while let Some(msg) = socket.next().await {
        match msg {
            // 工具注册
            Ok(Text(text)) if type == "register_tools" => {
                let remote_tools = registry_handle.build_tools();
                agent.add_remote_tools(remote_tools, session_id.clone());
                socket.send(tools_registered(count)).await;
            }

            // 工具结果返回
            Ok(Text(text)) if type == "tool_result" => {
                let result = RemoteToolResult { success: true, output, error: None, presentation, assets };
                response_tx.send(result);
            }

            // 工具错误返回
            Ok(Text(text)) if type == "tool_error" => {
                let result = RemoteToolResult { success: false, output: String::new(), error: Some(err), presentation: None, assets: Vec::new() };
                response_tx.send(result);
            }
        }
    }

    // WebSocket 断开时，通过 ToolSource::Remote { session } 批量移除
    // tool_registry.unregister_by_source() 自动清理该会话的所有远程工具
}
```

## 客户端实现

### 工具注册

```kotlin
// 创建会话：gatewayUrl 为网关 HTTP 地址（默认端口 42617）
// connect() 是 suspend 函数，需在协程中调用
suspend fun setupSession(): ClawSeedSession {
    val session = ClawSeed.createSession(
        ClawSeedConfig(gatewayUrl = "http://127.0.0.1:42617", authToken = null)
    )

    // 通过 ToolRegistry 注册客户端工具
    // parameters 为 JSON Schema 字符串；handler 是返回 ToolResult 的 suspend lambda
    session.tools.register(
        name = "device_info",
        description = "获取Android设备信息，包括型号、制造商、Android版本",
        parameters = """{"type":"object","properties":{},"required":[]}""",
    ) { args ->
        ToolResult.Success(queryDeviceInfo())
    }

    // 连接建立后 SDK 自动发送 register_tools；
    // 已连接状态下注册新工具也会自动触发重新注册
    session.connect()
    return session
}
```

### 工具调用处理

收到 `tool_call_request` 后，SDK 内部的 `ChatClient.dispatchToolCall` 按名称在 `ToolRegistry` 中查找工具，在 `Dispatchers.IO` 协程中执行其 suspend handler，并自动回传结果：

- `ToolResult.Success` → `tool_result` 消息（可携带 `presentation` 与 `assets`）
- `ToolResult.Failure` → `tool_error` 消息
- 工具未注册 → 直接返回 `tool_error`，消息为 `Unknown tool: <name>`
- handler 抛异常 → 捕获并转为 `ToolResult.Failure(error.message ?: "Handler threw exception")`

应用侧可通过事件流观察 `ChatEvent.ToolCallRequested`，跟踪调用请求：

```kotlin
scope.launch {
    session.events.collect { event ->
        when (event) {
            is ChatEvent.ToolCallRequested ->
                Log.d("ClawSeed", "远程工具调用: ${event.name}, args=${event.args}")
            is ChatEvent.ResultAcknowledged ->
                Log.d("ClawSeed", "网关已确认工具结果: ${event.id}")
            else -> Unit
        }
    }
}
```

## 消息协议详解

### 工具注册阶段

```json
// 客户端 → 服务端
{
    "type": "register_tools",
    "tools": [
        {
            "name": "device_info",
            "description": "获取设备信息",
            "parameters": {"type": "object", "properties": {}, "required": []}
        },
        {
            "name": "camera",
            "description": "拍摄照片",
            "parameters": {
                "type": "object",
                "properties": {
                    "quality": {"type": "string", "enum": ["low", "medium", "high"]}
                }
            }
        }
    ]
}

// 服务端 → 客户端
{
    "type": "tools_registered",
    "count": 2,
    "registered": 2
}
```

### 工具调用阶段

```json
// 服务端 → 客户端（请求执行工具）
{
    "type": "tool_call_request",
    "id": "550e8400-e29b-41d4-a716-446655440000",
    "name": "device_info",
    "args": {}
}

// 客户端 → 服务端（成功结果）
{
    "type": "tool_result",
    "id": "550e8400-e29b-41d4-a716-446655440000",
    "output": "{\"model\":\"Pixel 8\",\"manufacturer\":\"Google\",\"android_version\":\"14\"}",
    "success": true
}

// 客户端 → 服务端（错误结果）
{
    "type": "tool_error",
    "id": "550e8400-e29b-41d4-a716-446655440000",
    "error": "Camera permission denied",
    "success": false
}

// 服务端 → 客户端（确认结果已收到）
{
    "type": "result_acknowledged",
    "id": "550e8400-e29b-41d4-a716-446655440000"
}
```

## 远程工具 vs 本地工具

| 特性 | 本地工具 | 远程工具 |
|------|---------|---------|
| 注册方式 | `all_tools()`（CLI）或 `shared_builtin_tools`（网关），注册为 `ToolSource::BuiltIn` | WebSocket `register_tools` 消息，注册为 `ToolSource::Remote { session }` |
| 执行位置 | Gateway 服务端 | 客户端设备 |
| ToolContext | 完整访问（Memory、SecurityPolicy 等） | 仅使用 `user_context()` 获取会话身份，用于媒体资产落库 |
| 超时 | 无限制 | 30 秒 |
| 生命周期 | 随 Gateway 进程 | 随 WebSocket 连接 |
| 典型用途 | 文件操作、Shell、Web 请求 | 设备能力（相机、传感器、联系人） |
| 错误处理 | `ToolResult::error` | `tool_error` 消息或超时 |

## 连接生命周期

```
WebSocket 连接建立
    ↓
客户端发送 register_tools
    ↓
Gateway 创建 RemoteTool 实例：
  1. 注册到共享 AppState.tool_registry，通过 register_or_replace()（ToolSource::Remote { session }）
     → 使工具在 /api/tools 端点可见
  2. 注入到当前连接 Agent，通过 agent.add_remote_tools(tools, session)
     → 使 Agent 可实际调用这些工具
    ↓
正常对话和工具调用
    ↓
WebSocket 断开
    ↓
Gateway 通过 tool_registry.unregister_by_source() 从共享注册表中移除远程工具
（Agent 侧的工具随 Agent 被丢弃而清理）
    ↓
后续对话不再调用已断开客户端的工具
```

**重要**：远程工具的生命周期与 WebSocket 连接绑定。连接断开后，相关工具自动从共享注册表和 Agent 中移除。

> **双重注册表影响：** 共享 `AppState.tool_registry` 和每个 `Agent.tool_registry` 是独立的。`/api/tools` 可能显示来自其他连接但当前 Agent 无法调用的工具。在单连接场景下（当前 Android Demo），两个注册表实际上保持同步。

## 典型应用场景

### 设备信息查询

```kotlin
ToolSpec("device_info", "获取设备信息",
    Json.parseToJsonElement("""{"type":"object","properties":{},"required":[]}""").jsonObject)
```

### 相机操作

```kotlin
ToolSpec("camera", "拍摄照片",
    Json.parseToJsonElement("""{"type":"object","properties":{"quality":{"type":"string","enum":["low","high"]}},"required":[]}""").jsonObject)
```

### 联系人查询

```kotlin
ToolSpec("contacts", "查询手机联系人",
    Json.parseToJsonElement("""{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}""").jsonObject)
```

### 传感器数据

```kotlin
ToolSpec("sensors", "读取传感器数据",
    Json.parseToJsonElement("""{"type":"object","properties":{"type":{"type":"string","enum":["accelerometer","gyroscope","gps"]}},"required":["type"]}""").jsonObject)
```

## 错误处理

| 场景 | 处理方式 |
|------|---------|
| 工具未注册 | 返回 `tool_error`，消息：`Unknown tool: <name>` |
| 工具执行抛异常 | 捕获异常，返回 `tool_error`，包含异常消息 |
| 客户端未在 30s 内响应 | Gateway 返回失败结果给 Agent（`success: false`，error 为 `Timeout waiting for remote tool response after 30s`） |
| WebSocket 断开 | 移除所有远程工具，Agent 不再调用 |
| call_id 不匹配 | 丢弃无法关联的响应 |

## 安全考虑

- 远程工具**无法**访问服务端能力（Memory、SecurityPolicy、Provider）
- 工具参数由客户端自行验证
- Gateway 仍然通过 Hook 管线拦截工具调用
- `before_tool_call` Hook 可以取消远程工具调用
- 建议：在 `SecurityPolicy` 中限制可注册的工具名称范围

媒体协议、限额与客户端渲染见 [Android 媒体](android-file-attachments.md)。
