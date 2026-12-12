# Remote Tool Call Mechanism

## Overview

Remote Tool Call is one of ClawSeed's core features, allowing mobile clients to register and execute tools over WebSocket. The agent has no distinction between local and remote tools — both implement the `Tool` trait and are invoked identically.

> **Note:** Remote tools are registered in **two** separate registries — the gateway-wide `AppState.tool_registry` (for `/api/tools` visibility) and the per-connection `Agent.tool_registry` (for actual execution). See "Connection Lifecycle" below for the full three-step registration flow.

## Architecture Overview

```
┌──────────────────┐                          ┌──────────────────┐
│   Mobile Client   │                          │   Gateway Server  │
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
│  Tool Executor   │   3. tool_call_request   │  Agent Loop      │
│  (ToolRegistry   │ ←──────────────────────  │  calls RemoteTool│
│   handler)       │                          │  .execute()      │
│                  │                          │                  │
│                  │   4. tool_result         │  Waits for       │
│                  │ ──────────────────────→  │  response        │
│                  │                          │  (30s timeout)   │
│                  │                          │       ↓          │
│                  │   5. result_acknowledged │  Returns result  │
│                  │ ←──────────────────────  │  to Agent Loop   │
└──────────────────┘                          └──────────────────┘
```

## Server-Side Implementation

### RemoteTool — Remote Tool Wrapper

`RemoteTool` implements the `Tool` trait, bridging execution to the WebSocket client:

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

        // Send request to the WebSocket handler (ws.rs)
        let request = RemoteToolRequest { call_id, tool_name: self.name.clone(), args, response_tx };
        if self.handle.request_tx.send(request).await.is_err() {
            return Ok(ToolResult {
                success: false,
                output: String::new(),
                error: Some("WebSocket handler not available".into()),
                presentation: None,
            });
        }

        // Wait for client response (30-second timeout)
        match tokio::time::timeout(Duration::from_secs(REMOTE_TOOL_TIMEOUT_SECS), response_rx).await {
            Ok(Ok(result)) => {
                let mut result = result;
                // Validate and rewrite media referenced by presentation: v2 blocks pass
                // through by media_id; legacy v1 paths are rewritten to opaque ids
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

**Key design**:
- Uses `mpsc::Sender` to send requests to the WebSocket handler
- Uses `oneshot::channel` to await a single response
- 30-second timeout prevents indefinite waiting; timeout, closed response channel, and unavailable handler all return `Ok(ToolResult { success: false, .. })` rather than `Err`, so the agent receives a structured failure result
- Uses `ToolContext`: `execute` reads `user_id`/`session_id` via `ctx.user_context()` and verifies that media referenced by `presentation` belongs to this session. Client artifacts are uploaded first via `POST /api/sessions/{id}/media` to obtain a `media_id`, then referenced by v2 `media` / `file` blocks; inline base64 payloads are retired. `materialize_remote_media` validates v2 blocks directly and, for residual v1 blocks, rewrites `media.path` through the uploaded-asset map to an opaque id so older remote tools still render. See [Media (media v2)](modules/media.md)

### RemoteToolRegistryHandle — Tool Registration Manager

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

Holds the request sender channel, registered tool specs (`RemoteToolSpec`), and session asset storage. The WebSocket handler creates it via `RemoteToolRegistryHandle::new(request_tx)`; `register()` stores specs and `build_tools()` builds `RemoteTool` instances from them.

### WebSocket Handler

The WebSocket handler processes tool registration and request forwarding:

```rust
async fn handle_ws(socket: WebSocket, agent: Agent) {
    let (request_tx, mut request_rx) = mpsc::channel::<RemoteToolRequest>(32);
    let registry_handle = Arc::new(RemoteToolRegistryHandle::new(request_tx));
    let session_id = generate_session_id();

    while let Some(msg) = socket.next().await {
        match msg {
            // Tool registration
            Ok(Text(text)) if type == "register_tools" => {
                let remote_tools = registry_handle.build_tools();
                agent.add_remote_tools(remote_tools, session_id.clone());
                socket.send(tools_registered(count)).await;
            }

            // Tool result response
            Ok(Text(text)) if type == "tool_result" => {
                let result = RemoteToolResult { success: true, output, error: None, presentation, assets };
                response_tx.send(result);
            }

            // Tool error response
            Ok(Text(text)) if type == "tool_error" => {
                let result = RemoteToolResult { success: false, output: String::new(), error: Some(err), presentation: None, assets: Vec::new() };
                response_tx.send(result);
            }
        }
    }

    // On WebSocket disconnect, bulk-remove via ToolSource::Remote { session }
    // tool_registry.unregister_by_source() automatically cleans up all remote tools for this session
}
```

## Client-Side Implementation

### Tool Registration

```kotlin
// Create a session: gatewayUrl is the gateway HTTP address (default port 42617)
// connect() is a suspend function and must be called from a coroutine
suspend fun setupSession(): ClawSeedSession {
    val session = ClawSeed.createSession(
        ClawSeedConfig(gatewayUrl = "http://127.0.0.1:42617", authToken = null)
    )

    // Register a client tool via ToolRegistry
    // parameters is a JSON Schema string; handler is a suspend lambda returning ToolResult
    session.tools.register(
        name = "device_info",
        description = "Get Android device information including model, manufacturer, Android version",
        parameters = """{"type":"object","properties":{},"required":[]}""",
    ) { args ->
        ToolResult.Success(queryDeviceInfo())
    }

    // On connect the SDK automatically sends register_tools;
    // registering tools while connected also triggers re-registration
    session.connect()
    return session
}
```

### Tool Call Handling

On receiving `tool_call_request`, the SDK's internal `ChatClient.dispatchToolCall` looks up the tool by name in `ToolRegistry`, runs its suspend handler in a `Dispatchers.IO` coroutine, and sends the result back automatically:

- `ToolResult.Success` → `tool_result` message (may carry `presentation` and `assets`)
- `ToolResult.Failure` → `tool_error` message
- Tool not registered → returns `tool_error` with message `Unknown tool: <name>`
- Handler throws → caught and converted to `ToolResult.Failure(error.message ?: "Handler threw exception")`

The app can observe `ChatEvent.ToolCallRequested` on the event stream to track invocation requests:

```kotlin
scope.launch {
    session.events.collect { event ->
        when (event) {
            is ChatEvent.ToolCallRequested ->
                Log.d("ClawSeed", "Remote tool call: ${event.name}, args=${event.args}")
            is ChatEvent.ResultAcknowledged ->
                Log.d("ClawSeed", "Gateway acknowledged tool result: ${event.id}")
            else -> Unit
        }
    }
}
```

## Message Protocol Details

### Tool Registration Phase

```json
// Client → Server
{
    "type": "register_tools",
    "tools": [
        {
            "name": "device_info",
            "description": "Get device information",
            "parameters": {"type": "object", "properties": {}, "required": []}
        },
        {
            "name": "camera",
            "description": "Take a photo",
            "parameters": {
                "type": "object",
                "properties": {
                    "quality": {"type": "string", "enum": ["low", "medium", "high"]}
                }
            }
        }
    ]
}

// Server → Client
{
    "type": "tools_registered",
    "count": 2,
    "registered": 2
}
```

### Tool Invocation Phase

```json
// Server → Client (request tool execution)
{
    "type": "tool_call_request",
    "id": "550e8400-e29b-41d4-a716-446655440000",
    "name": "device_info",
    "args": {}
}

// Client → Server (success result)
{
    "type": "tool_result",
    "id": "550e8400-e29b-41d4-a716-446655440000",
    "output": "{\"model\":\"Pixel 8\",\"manufacturer\":\"Google\",\"android_version\":\"14\"}",
    "success": true
}

// Client → Server (error result)
{
    "type": "tool_error",
    "id": "550e8400-e29b-41d4-a716-446655440000",
    "error": "Camera permission denied",
    "success": false
}

// Server → Client (acknowledge result received)
{
    "type": "result_acknowledged",
    "id": "550e8400-e29b-41d4-a716-446655440000"
}
```

## Remote vs. Local Tools

| Feature | Local Tool | Remote Tool |
|---------|-----------|-------------|
| Registration | `all_tools()` (CLI) or `shared_builtin_tools` (gateway), registered as `ToolSource::BuiltIn` | WebSocket `register_tools` message, registered as `ToolSource::Remote { session }` |
| Execution location | Gateway server | Client device |
| ToolContext | Full access (Memory, SecurityPolicy, etc.) | Only `user_context()` for session identity, used to persist media assets |
| Timeout | Unlimited | 30 seconds |
| Lifecycle | With Gateway process | With WebSocket connection |
| Typical use | File ops, shell, web requests | Device capabilities (camera, sensors, contacts) |
| Error handling | `ToolResult::error` | `tool_error` message or timeout |

## Connection Lifecycle

```
WebSocket connection established
    ↓
Client sends register_tools
    ↓
Gateway creates RemoteTool instances:
  1. Register to shared AppState.tool_registry via register_or_replace() (ToolSource::Remote { session })
     → Makes tools visible via /api/tools endpoint
  2. Inject into per-connection Agent via agent.add_remote_tools(tools, session)
     → Makes tools callable by the agent
    ↓
Normal conversation and tool calls
    ↓
WebSocket disconnects
    ↓
Gateway removes remote tools from shared registry via tool_registry.unregister_by_source()
(Agent-scoped tools are cleaned up when the Agent is dropped)
    ↓
Subsequent conversations no longer call the disconnected client's tools
```

**Important**: Remote tool lifecycle is bound to the WebSocket connection. On disconnect, associated tools are automatically removed from both the shared registry and the agent.

> **Dual Registry Implication:** The shared `AppState.tool_registry` and each `Agent.tool_registry` are independent. `/api/tools` may show tools from other connections that the current agent cannot invoke. In single-connection scenarios (current Android demo), the two registries are effectively in sync.

## Typical Use Cases

### Device Information

```kotlin
ToolSpec("device_info", "Get device information",
    Json.parseToJsonElement("""{"type":"object","properties":{},"required":[]}""").jsonObject)
```

### Camera Operations

```kotlin
ToolSpec("camera", "Take a photo",
    Json.parseToJsonElement("""{"type":"object","properties":{"quality":{"type":"string","enum":["low","high"]}},"required":[]}""").jsonObject)
```

### Contact Queries

```kotlin
ToolSpec("contacts", "Query phone contacts",
    Json.parseToJsonElement("""{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}""").jsonObject)
```

### Sensor Data

```kotlin
ToolSpec("sensors", "Read sensor data",
    Json.parseToJsonElement("""{"type":"object","properties":{"type":{"type":"string","enum":["accelerometer","gyroscope","gps"]}},"required":["type"]}""").jsonObject)
```

## Error Handling

| Scenario | Handling |
|----------|----------|
| Tool not registered | Return `tool_error` with message `Unknown tool: <name>` |
| Tool execution throws exception | Catch exception, return `tool_error` with exception message |
| Client doesn't respond within 30s | Gateway returns a failure result to the agent (`success: false`, error `Timeout waiting for remote tool response after 30s`) |
| WebSocket disconnects | Remove all remote tools; agent won't call them |
| Unmatched call_id | Discard uncorrelatable responses |

## Security Considerations

- Remote tools **cannot** access server-side capabilities (Memory, SecurityPolicy, Provider)
- Tool parameters are validated by the client
- Gateway still intercepts tool calls through the Hook pipeline
- `before_tool_call` hooks can cancel remote tool calls
- Recommendation: Restrict registerable tool name ranges in `SecurityPolicy`

See [Android media](android-file-attachments.md) for the media protocol, limits and client-side rendering.
