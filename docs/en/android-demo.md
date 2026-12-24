---
title: Android On-Device AI Agent App
description: Download and explore ClawSeed's Android AI agent app, which runs the complete Rust agent runtime on-device and supports remote device tools.
---

# Android Demo Architecture

## Overview

The ClawSeed Android Demo is a complete on-device AI agent application. The entire agent stack runs on the Android device — the Rust-compiled Gateway binary runs as a foreground service process, while the Android client connects via WebSocket and registers device-side tools.

Android demonstrates ClawSeed's static/dynamic split: the Rust Gateway, Agent, memory, and security policy form the static trusted core; an optional tawcroot Linux runtime with PRoot fallback hosts Python/Node.js plugins, Linux CLI tools, and compilers. Local plugins and tools supplied by other Android apps enter through CETP semantics and are exposed through the same Agent Tool Registry. Dynamic Sub-Agent orchestration is not implemented yet.

## Download the Android App

[Download the latest Android APK](https://github.com/lzx1413/clawseed/releases/latest){ .md-button .md-button--primary }

Choose the `.apk` file under **Assets** on the latest release page. Previous builds
and their release notes remain available in
[all ClawSeed releases](https://github.com/lzx1413/clawseed/releases).

## User-Facing Agent Features

- **Personas** bind each new session to a focused assistant. A persona can override
  its Soul, model, thinking mode, memory namespace, allowed tools, and enabled or
  blocked skills.
- **User profiles** preserve durable preferences and context as structured items.
  Items may be added manually or inferred after successful replies, reviewed in
  the app, rejected so they are not learned again, and included in backups.
- **Speech output** reads assistant replies aloud with Android Text-to-Speech or the
  MiMo cloud voice. Automatic playback starts while the reply is still streaming,
  sentence by sentence, and hands over to the finalized message; users can also play
  or stop individual replies from the chat screen.
- **Todo progress** shows the assistant's task list for multi-step work above the
  composer. The model updates it with the built-in `todo_write` tool; the app folds
  successful calls from the conversation timeline, keeps the list after a turn ends,
  and clears it when the next user turn starts.
- **Tool approval**: each persona has a permission mode ordered from least to most
  permissive — `none`, `readonly` (default), and `full access` — in Persona settings.
  `none` requires approval for every tool call; `readonly` runs read-only tools and
  read-only shell commands directly and asks before mutating or unknown calls (such as
  bash writes); `full access` runs without prompts. Approval requests show a
  card above the composer with the command/arguments and risk note, offering
  reject, allow once, or allow for the whole conversation. The last choice shows a
  dismissible auto-approving pill; approval requests and decisions travel over
  WebSocket and pending cards restore from the session snapshot after reconnect.
- **Scheduled tasks** run prompts in the background and retain their own session so
  device and CETP tools remain available during execution.
- **Cross-app tools** are discovered through CETP and bridged into every active tool
  registry. The [Jiucaihua integration](integrations/jiucaihua.md) demonstrates the
  complete flow with real investment data.
- **Custom model channels** (2.4.0) add user-defined providers in LLM settings, editing
  base URL, model, API key, wire API and context window (channel editing in
  `ui/settings/SettingsViewModel.kt`).
- **ChatGPT sign-in** (2.4.0) completes OAuth login for a ChatGPT subscription account in
  the browser, creating the `chatgpt-subscription` channel and fetching its models
  (`ui/settings/ChatGptSignIn.kt`).
- **Unified reasoning effort** (2.4.0) adjusts reasoning effort with a slider whose levels
  adapt to each model (`ui/components/ReasoningEffortSlider.kt`).
- **MCP servers**: Settings → Tools and capabilities → MCP Servers manages external
  MCP servers (Streamable HTTP or stdio) through the gateway `/api/mcp/*` API,
  including add/edit/delete, reconnect, connection status, discovered tool
  counts, and sanitized errors. Tool availability is controlled per persona
  (persona tool access groups MCP tools by server and enables or disables each
  whole server through a `mcp__<server>__*` pattern); the Settings MCP pages are
  read-only for tools. A
  per-server detail page browses tools, resources (with bounded inline text
  preview), resource templates, and prompts (with an argument form and rendered
  preview); results stay inside the detail page and are not inserted into the
  chat screen. Secret values are write-only. On Android, Streamable HTTP works
  directly and stdio servers run inside the installed Linux runtime through a
  dedicated long-running process lane; if the runtime is unavailable the server
  reports a `runtime-not-ready` error.
- **In-app embedding model download** (2.4.0): the APK no longer bundles an embedding
  model. On first use the app downloads `gte-multilingual-base` (~340MB) from ModelScope
  with SHA-256 verification and resumable transfers
  (`sdk/embedded/EmbeddingModelDownloader.kt`).

## Architecture Overview

```
┌─────────────────────────────────────────────────────────┐
│                    Android Device                        │
│                                                         │
│  ┌──────────────────────────────────────────────────┐  │
│  │  ClawseedService (Foreground Service)             │  │
│  │                                                   │  │
│  │  ┌────────────────────────────────────────────┐  │  │
│  │  │  libclawseed.so (Rust Gateway Process)     │  │  │
│  │  │  - Axum HTTP/WS server (port 42617)        │  │  │
│  │  │  - Agent loop + LLM calls                  │  │  │
│  │  │  - Built-in tool execution                 │  │  │
│  │  │  - Remote tool bridge                      │  │  │
│  │  └────────────────────────────────────────────┘  │  │
│  │         ↑ EmbeddedGateway launch                  │  │
│  │         ↓ /health polling for readiness           │  │
│  └──────────────────────────────────────────────────┘  │
│                      ↕ WebSocket                        │
│  ┌──────────────────────────────────────────────────┐  │
│  │  MainActivity (Compose UI)                        │  │
│  │  ┌────────────────────────────────────────────┐  │  │
│  │  │  ClawSeed SDK (core/android)               │  │  │
│  │  │  - OkHttp WebSocket connection             │  │  │
│  │  │  - Tool registration (device_info, etc.)   │  │  │
│  │  │  - Tool call handling                      │  │  │
│  │  │  - Streaming response callbacks            │  │  │
│  │  └────────────────────────────────────────────┘  │  │
│  └──────────────────────────────────────────────────┘  │
│                                                         │
│                    ↕ Network                             │
│              LLM Provider (Anthropic, etc.)             │
└─────────────────────────────────────────────────────────┘
```

**Key design**: The entire agent stack runs on-device; LLM inference is called over the network to a cloud provider.

### Static core and dynamic execution layer

The core process owns sessions, personas, memory, tool registration, hooks, and approvals. The dynamic layer includes local Linux-runtime plugins, CETP cross-app tools, and WebSocket remote tools. All of them enter through the same tool-spec and result model, so a plugin exit or timeout can be handled as an extension failure without changing the core's policy model. Tawcroot and PRoot provide userspace compatibility, not strong isolation.

### User Profile Backup

The Settings data-transfer screen can export the structured user profile into
`user_profile/profile.json` inside the backup ZIP. Imports support merge, append,
and replace strategies. Profile imports are applied through the authenticated Gateway
API so the live SQLite database is updated atomically without restarting the app.

## Module Structure

```
clients/android/
├── sdk/                          # ClawSeed SDK (three Gradle modules)
│   ├── core/                     # Pure Kotlin core, package dev.clawseed.sdk.core
│   │   └── src/main/kotlin/dev/clawseed/sdk/core/
│   │       ├── ClawSeed.kt       # createSession entry point
│   │       ├── ClawSeedConfig.kt # Gateway URL, auth and reconnect policy
│   │       ├── ClawSeedSession.kt # Session interface
│   │       ├── client/           # ChatClient (WebSocket), GatewayClient (REST)
│   │       ├── model/            # ChatEvent and other protocol models
│   │       └── tool/             # ToolRegistry, ToolSpec, ToolResult
│   ├── android/                  # Android integration, package dev.clawseed.sdk.android
│   │   └── src/main/kotlin/dev/clawseed/sdk/android/
│   │       ├── ClawSeedAndroid.kt # App-scoped singleton entry
│   │       ├── SessionManager.kt # Session pool management
│   │       └── cetp/             # CETP cross-app tool bridge
│   └── embedded/                 # Embedded gateway, package dev.clawseed.sdk.embedded
│       └── src/main/kotlin/dev/clawseed/sdk/embedded/
│           ├── EmbeddedGateway.kt      # Gateway process launch and health checks
│           ├── GatewayConfigManager.kt # Config initialization and patching
│           └── EmbeddingModelDownloader.kt # Embedding model download
├── app/                          # Demo Application
│   ├── build.gradle.kts
│   └── src/main/kotlin/dev/clawseed/demo/
│       ├── MainActivity.kt       # Compose UI
│       └── ClawseedService.kt    # Foreground service (holds EmbeddedGateway)
└── settings.gradle.kts           # include(":sdk:core", ":sdk:android", ":sdk:embedded", ":app")
```

### sdk — SDK Library

| Class | Responsibility |
|-------|---------------|
| `ClawSeed` | SDK entry point; `createSession(ClawSeedConfig)` creates a session |
| `ClawSeedConfig` | Gateway URL, bearer token provider, reconnect policy |
| `ClawSeedSession` | One chat session: connect/disconnect, messaging, event flow, tool registry and REST client |
| `ChatClient` | Internal WebSocket transport: protocol parsing, auto-reconnect, tool call dispatch |
| `GatewayClient` | REST client bound to the same gateway configuration |
| `ToolRegistry` | Client tool registration: `register(tool)` or `register(name, description, parameters, handler)` |
| `ToolSpec` | Tool specification (name, description, JSON Schema parameters; `parameters: JsonObject`) |
| `ToolResult` | Sealed tool result class (`Success` / `Failure`) |
| `ChatEvent` | Sealed class for all server events (including `ToolCallRequested`) |
| `ClawSeedAndroid` | Android singleton entry: `SessionManager`, `GatewayClient`, CETP bridge |
| `EmbeddedGateway` | Embedded gateway process launch, health checks and state flow |

### app — Demo Application

| Class | Responsibility |
|-------|---------------|
| `MainActivity` | Compose UI, connection/message/tool registration entry point |
| `ClawseedService` | Foreground service; holds the SDK `EmbeddedGateway` instance for gateway lifecycle, scheduled task execution |

## ClawSeed SDK — Sessions and Tool Calls

### Creating a Session and Registering Tools

```kotlin
val session = ClawSeed.createSession(
    ClawSeedConfig(
        gatewayUrl = "http://127.0.0.1:42617",
        authToken = null, // or supply a bearer token dynamically via authTokenProvider
    )
)

session.tools.register(
    name = "device_info",
    description = "Get Android device information",
    parameters = """{"type":"object","properties":{},"required":[]}""",
) { args ->
    ToolResult.Success(queryDeviceInfo())
}

// connect()/disconnect() are suspend functions; call them from a coroutine
runBlocking {
    session.connect()            // Establish WebSocket; pass sessionId to resume, persona to bind
    session.sendMessage("Hello") // Send user message
    session.disconnect()         // Disconnect
}
```

`ToolRegistry.register` takes `parameters` as a JSON Schema string (parsed into a `JsonObject` internally); the handler is `suspend (JsonObject) -> ToolResult`. You can also register an instance implementing the `ClawSeedTool` interface directly.

### Event Flow

Server messages are parsed into the `ChatEvent` sealed class and collected from `session.events` (a `SharedFlow`):

```kotlin
scope.launch {
    session.events.collect { event ->
        when (event) {
            is ChatEvent.TextChunk -> { /* Streaming text chunk */ }
            is ChatEvent.ThinkingChunk -> { /* Thinking process */ }
            is ChatEvent.Done -> { /* Turn complete (fullResponse) */ }
            is ChatEvent.ToolCallRequested -> { /* Dispatched automatically by the SDK */ }
            is ChatEvent.Error -> { /* Error */ }
            else -> { /* session_start, tools_registered, aborted, etc. */ }
        }
    }
}
```

### Connection Flow

1. OkHttp establishes the WebSocket connection (readTimeout=0 for streaming); the URL carries optional `session_id` and `persona` parameters
2. The `onOpen` callback sends the `connect` handshake and the `register_tools` message
3. The server returns `session_start` and confirms tool registration (`tools_registered`)
4. The connection is ready for messages; tools registered after connecting automatically re-send `register_tools`
5. Unexpected disconnects reconnect according to `ReconnectPolicy` (exponential backoff by default); on resume the gateway ignores `persona` and uses the stored binding

### Tool Call Handling

```kotlin
// ChatClient dispatches automatically on tool_call_request (ChatEvent.ToolCallRequested)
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

**Key points**:
- Each tool call runs in its own coroutine (IO dispatcher); handlers are suspend functions — no single-threaded executor
- Unregistered tools return `tool_error` ("Unknown tool: <name>")
- Exceptions are caught and wrapped as `ToolResult.Failure`; cancellation propagates normally
- A repeated request with the same id cancels the previous job; abort or disconnect cancels all active tool calls
- Results are sent back immediately via WebSocket as `tool_result` / `tool_error`

## Message Protocol

### Client → Server

| Type | Format | Description |
|------|--------|-------------|
| User message | `{"type":"message","content":"..."}` | Send a chat message |
| Tool registration | `{"type":"register_tools","tools":[...]}` | Register tool list |
| Tool result | `{"type":"tool_result","id":"...","output":"...","success":true}` | Return success result |
| Tool error | `{"type":"tool_error","id":"...","error":"...","success":false}` | Return execution error |
| Regenerate | `{"type":"regenerate"}` | Regenerate last assistant response |

### Server → Client

| Type | Description |
|------|-------------|
| `session_start` | Session started (sessionId, name, resumed, messageCount, context_window_tokens) |
| `connected` | Connection confirmed |
| `chunk` | Streaming text chunk |
| `thinking` | Agent thinking process |
| `done` | Turn completed (full_response) |
| `tool_call` | Tool call notification (informational) |
| `tool_result` | Tool result notification (informational) |
| `tool_call_request` | Request client to execute a tool (requires response) |
| `tools_registered` | Tool registration confirmed (count, registered) |
| `result_acknowledged` | Result acknowledged |
| `chunk_reset` | Reset streaming output |
| `aborted` | Turn aborted |
| `error` | Error message |

### Complete Interaction Example

```
Client                                  Server
  │                                       │
  │ ──── WebSocket connect ────────────→  │
  │ ──── register_tools ──────────────→  │
  │ ←─── tools_registered ────────────  │
  │                                       │
  │ ──── message: "Tell me about device" │
  │ ←─── chunk: "Let me check" ────────  │
  │ ←─── tool_call_request ────────────  │
  │      {id:"tc1", name:"device_info"}  │
  │                                       │
  │ ──── tool_result ─────────────────→  │
  │      {id:"tc1", output:"..."}        │
  │                                       │
  │ ←─── chunk: "Your device is..." ───  │
  │ ←─── done ─────────────────────────  │
```

## ClawseedService — Foreground Service

`ClawseedService` holds an SDK `EmbeddedGateway` instance ([ClawseedService.kt](https://github.com/lzx1413/clawseed/blob/main/clients/android/app/src/main/kotlin/dev/clawseed/demo/ClawseedService.kt)); binary location, `ensureConfig()`, the `ProcessBuilder` launch and environment injection all happen inside `start()` in [EmbeddedGateway.kt](https://github.com/lzx1413/clawseed/blob/main/clients/android/sdk/embedded/src/main/kotlin/dev/clawseed/sdk/embedded/EmbeddedGateway.kt).

### Lifecycle

```
onCreate()
  ├── Create notification channel
  └── startForeground("Starting clawseed gateway...")

onStartCommand()
  └── scope.launch { gateway.start() }   // gateway is the SDK EmbeddedGateway instance
        ├── ensurePortIsFree() — kill stale processes occupying the port
        ├── GatewayConfigManager.ensureConfig() — configuration initialization
        ├── ProcessBuilder launches Gateway process
        │     Env: HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, CLAWSEED_API_KEY, etc.
        │     Args: gateway --port 42617
        │     API Key: loaded from .clawseed/api_key
        └── waitUntilReady()
              └── Poll http://127.0.0.1:42617/health
                    Every 500ms, 300-second total timeout (allows first-run model download)

onDestroy()
  ├── Cancel coroutines
  ├── gateway.stop() — destroy Gateway process
  └── Cleanup resources
```

### Binary Extraction and Execution

```kotlin
// useLegacyPackaging = true in build.gradle.kts
// libclawseed.so is extracted to nativeLibraryDir
val binary = File(context.applicationInfo.nativeLibraryDir, config.binaryName)

// EmbeddedGateway.start() launches as subprocess
process = ProcessBuilder(binary.absolutePath, "gateway", "--port", config.port.toString())
    .redirectErrorStream(true)
    .also { pb ->
        pb.environment()["HOME"] = filesDir.absolutePath
        pb.environment()["XDG_CONFIG_HOME"] = filesDir.absolutePath
        pb.environment()["XDG_DATA_HOME"] = filesDir.absolutePath
        // Also injects CLAWSEED_PROOT_RUNTIME_DIR, CLAWSEED_LINUX_BACKEND,
        // ORT_DYLIB_PATH and tawcroot/PRoot variables
        val apiKeyFile = File(filesDir, ".clawseed/api_key")
        if (apiKeyFile.exists()) {
            pb.environment()["CLAWSEED_API_KEY"] = apiKeyFile.readText().trim()
        }
    }
    .start()
```

**Why the `.so` naming**: Android APKs only allow `.so` files to be packaged in `jniLibs/`, but this is actually an executable Rust binary, executed via `ProcessBuilder` rather than `System.loadLibrary()`.

### Configuration Management

`GatewayConfigManager.ensureConfig()` (called by `EmbeddedGateway.start()`) handles initialization and patching:

1. Creates `~/.clawseed/` and `workspace/` directories
2. Generates initial config if `clawseed.toml` doesn't exist
3. Patches missing fields if it does (workspace_dir, missing `[gateway]`/`[memory]` sections and upgrade fields, etc.); only absent keys are added, user-set values are never overwritten
4. Auto-enables `web_fetch`, `http_request`, `web_search`
5. Adds `allowed_domains = ["*"]` for network tools; adds `provider = "bing"` when `[web_search]` has no provider

Initial config template (`INITIAL_CONFIG` in [GatewayConfigManager.kt](https://github.com/lzx1413/clawseed/blob/main/clients/android/sdk/embedded/src/main/kotlin/dev/clawseed/sdk/embedded/GatewayConfigManager.kt)):

```toml
workspace_dir = "{WORKSPACE_DIR}"

[gateway]
session_persistence = true
session_ttl_hours = 0
require_pairing = false

# Fresh installs enable every registered built-in tool: no allow list, no deny
# list. Existing configs are never rewritten, so user choices survive upgrades.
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

### First-Run Setup

A clean install starts with every built-in tool enabled (the empty `[agent]` allow/deny lists above) and offers to install the Linux runtime once:

- Only clean installs prompt: the gate compares `PackageInfo.firstInstallTime` with `lastUpdateTime`, so an upgraded install never shows the dialog.
- The dialog is skipped when the build has no install source (bundled `clawseed-runtime` assets or `prootRuntimeManifestUrl`) or the runtime is already `READY`.
- **Download and install** calls `ProotRuntimeManager.ensureReady()` and shows the phase plus byte progress in the dialog; **Later** dismisses the prompt for good. Either choice records the `runtime_prompt_shown` DataStore flag, which is excluded from configuration backups.
- Installing runs beside the gateway: chat is not blocked and no gateway restart is needed, because `linux_exec` resolves `active.json` on every call. A skipped install remains available under Settings → Developer options → Linux Runtime.

### Readiness Detection

```kotlin
// EmbeddedGateway.waitUntilReady()
private suspend fun waitUntilReady() {
    val maxAttempts = (config.healthCheckTimeoutMs / config.healthCheckIntervalMs).toInt()
    val healthUrl = "http://127.0.0.1:${config.port}/health"
    var attempts = 0
    while (attempts < maxAttempts) {
        val code = // HTTP GET healthUrl (500ms connect/read timeout)
        if (code in 200..299) {
            _state.value = GatewayState.Running(config.port)
            return
        }
        delay(config.healthCheckIntervalMs)  // 500ms interval
        attempts++
    }
    // Timeout: destroy the process and mark Failed
    process?.destroy()
    process = null
    _state.value = GatewayState.Failed("Gateway did not become ready in time")
}
```

Defaults are `healthCheckTimeoutMs = 300_000` (300 seconds) and `healthCheckIntervalMs = 500`, allowing for the first-run local embedding model download (~340MB) ([EmbeddedGatewayConfig.kt](https://github.com/lzx1413/clawseed/blob/main/clients/android/sdk/embedded/src/main/kotlin/dev/clawseed/sdk/embedded/EmbeddedGatewayConfig.kt)). On timeout the service no longer calls `stopSelf()`; the gateway process is destroyed and the state becomes `GatewayState.Failed`, which the UI surfaces as a failure.

## Network Security Configuration

```xml
<network-security-config>
    <base-config cleartextTrafficPermitted="true" />
    <domain-config cleartextTrafficPermitted="true">
        <domain includeSubdomains="false">127.0.0.1</domain>
        <domain includeSubdomains="false">localhost</domain>
    </domain-config>
</network-security-config>
```

Cleartext connections are permitted for every host. This is required for custom model channels whose base URL is `http://` (the app fetches `{base_url}/models` directly), such as a LAN Ollama or vLLM endpoint; the channel's API key is then sent in cleartext to that URL. The Gateway itself runs locally on port 42617.

## Permissions

| Permission | Purpose |
|------------|---------|
| `INTERNET` | Network access (LLM API, WebSocket) |
| `FOREGROUND_SERVICE` | Run foreground service |
| `FOREGROUND_SERVICE_SPECIAL_USE` | Android 14+ foreground service type declaration |
| `POST_NOTIFICATIONS` | Android 13+ notification permission |
| `ACCESS_FINE_LOCATION` / `ACCESS_COARSE_LOCATION` | `get_location` tool reads current position (requested on demand from Permission management) |
| `READ_MEDIA_IMAGES` / `READ_MEDIA_VISUAL_USER_SELECTED` / `READ_EXTERNAL_STORAGE` | Recent images in the chat attachment panel |
| `WRITE_EXTERNAL_STORAGE` | Save session images to the public gallery on Android 8–9 |
| `MANAGE_EXTERNAL_STORAGE` | Optional phone-wide storage access for file tools |
| `REQUEST_INSTALL_PACKAGES` | Install APKs for in-app updates |
| `NEARBY_WIFI_DEVICES` | Android 16 local-network protection; requested before starting the local gateway |
| `SCHEDULE_EXACT_ALARM` | Schedule exact alarms for scheduled tasks (Android 12+; falls back to inexact alarms if not granted) |
| `RECEIVE_BOOT_COMPLETED` | Re-schedule enabled tasks after device reboot |

Settings > Permission management lists each permission's status, purpose, and request/system-settings action, refreshing automatically on resume. Runtime permissions such as location, photos, and notifications are requested only when the related feature needs them or the user taps Allow; normal permissions (network, wake lock, vibration, etc.) are not listed.

## Build Configuration

| Item | Value |
|------|-------|
| minSdk | 26 (Android 8.0) |
| targetSdk / compileSdk | 37 |
| Java version | 17 |
| Compose BOM | 2026.04.01 |
| OkHttp | 4.12.0 |
| Kotlin Coroutines | 1.9.0 |
| useLegacyPackaging | true (binary extraction) |

## Steps to Customize the Demo

1. **Add tools**: Call `session.tools.register(name, description, parameters, handler)` on the active `ClawSeedSession` (see `ChatViewModel.registerTools()` for demo examples)
2. **Modify UI**: Adjust Compose layout
3. **Add permissions**: Declare device capabilities (camera, location, etc.) in `AndroidManifest.xml`
4. **Configure Gateway**: Modify `GatewayConfigManager.INITIAL_CONFIG` (sdk/embedded) to adjust defaults
5. **API Key**: Place in `filesDir/.clawseed/api_key` file

## Scheduled Background Tasks

The task list distinguishes the next planned run from the previous execution. Open a task or its details icon to inspect the full prompt, stored result, and error. Failure details link to settings without automatically rerunning the task. The time picker opens on demand, keeping repeat modes and selected weekdays in a compact editor.

The app supports AlarmManager-based scheduled tasks that wake the device at specified times, execute AI prompts via WebSocket, and notify the user of results.

### Architecture

- `ScheduledTaskManager` — Manages AlarmManager scheduling; uses `setExactAndAllowWhileIdle()` when exact alarms are allowed and falls back to `setAndAllowWhileIdle()` when Android 12+ exact-alarm permission is unavailable
- `ScheduledTaskStore` — DataStore persistence with atomic merge/claim updates and run history
- `BootReceiver` — Re-schedules enabled tasks after boot, package replacement, and clock/timezone changes (`RECEIVE_BOOT_COMPLETED`)
- `ClawseedService` task mode — Executes tasks through the Gateway WebSocket, attaches the run to the app-level session store, and uses work leases/wake locks while running

### Task Model

| Field | Type | Description |
|-------|------|-------------|
| `id` | UUID | Unique task ID |
| `name` | String | Display name |
| `message` | String | AI prompt to send |
| `hour` / `minute` | Int | Scheduled time (24-hour format) |
| `repeat` | Enum | `ONCE`, `DAILY`, `WEEKDAY`, or `CUSTOM` |
| `repeatDays` | List<Int> | Selected weekdays for `CUSTOM`: 1 = Monday through 7 = Sunday |
| `enabled` | Boolean | Enable/disable without deletion |
| `persona` | String? | Persona that executes the task |
| `sessionMode` | `TaskSessionMode?` | `NEW`, `DEDICATED`, or `EXISTING`; legacy tasks are migrated by `migrateBinding()` |
| `sessionId` | String? | Target session for `DEDICATED`/`EXISTING` tasks |
| `sessionIds` | List<String> | Recent sessions created/used by the task (bounded) |
| `nextTriggerAt` | Long? | Persisted planned trigger used to reject stale/duplicate alarm deliveries |
| `runs` | List<TaskRun> | Recent run records (`id`, `scheduledAt`, `startedAt`, `finishedAt`, `sessionId`, `persona`, `mode`, `status`, `summary`, `dispatched`; bounded) |
| `lastRunAt` / `lastStatus` / `lastResult` / `lastError` | — | Last-run summary shown in the task list/details |

### Repeat Modes

- **ONCE** — Fires once, then auto-disables
- **DAILY** — Fires every day at the specified time
- **WEEKDAY** — Fires Monday–Friday only
- **CUSTOM**: Fires only on the selected weekdays; selections persist across edits and restarts.

### Session Modes

| Mode | Behavior at run time |
|---|---|
| `NEW` | Allocates a new session ID per run and starts the prompt with the configured persona |
| `DEDICATED` | Creates a dedicated session on first run and reuses it on later runs |
| `EXISTING` | Continues a user-selected chat session |

### Execution Flow

1. `AlarmManager` fires at the scheduled time (exact when permitted, otherwise inexact fallback)
2. `onTaskFired()` wakes `ClawseedService`; `ScheduledTaskStore.claim()` atomically validates `nextTriggerAt` and appends a `TaskRun` from `ScheduledTask.claimRun()`
3. The target session is resolved from the task's session mode and persona
4. The service connects via the Gateway WebSocket, binds the run ID, sends the prompt, and marks the run dispatched; device tools and CETP tools are available
5. Completion or failure updates the run record, last-run fields, and notification; failures do not rerun automatically
6. For recurring tasks, the next trigger is scheduled and `nextTriggerAt` is persisted; `ONCE` tasks are disabled
7. Tapping a notification opens the task's session in chat

### Background Execution and Reconnect

- Scheduled tasks atomically validate the planned trigger through `ScheduledTaskStore.claim()` / `ScheduledTask.claimRun()`, append a `TaskRun`, and ignore stale or duplicate alarms; `migrateBinding()` migrates legacy bindings, pausing tasks when the target session is gone.
- `ClawseedService` holds work leases and wake locks for chats, scheduled tasks, and background commands; `WorkLeaseTracker` counts active owners so one finishing task cannot release another's keep-alive.
- The gateway keeps a per-session `SessionRuntime` with the active turn, event `seq`, `epoch`, and `history_version`, decoupling generation from any single WebSocket connection. After UI disconnect or Activity recreation, clients replay events from their cursor and reconcile `active_turn` / `history_version` against a history snapshot.
- Persisted assistant messages carry `turn_id` and status, and merging live updates with snapshots does not duplicate messages. Process death never replays side-effecting operations; interrupted turns are reconciled as interrupted or left for the user to resend.
- Core paths are covered by unit and integration tests; lock screen, Doze, network switching, system reclaim, time-zone changes, deleted targets, and long keep-alive runs still require device verification records.

## Local and WebDAV Backup

The data transfer page exports and imports selected categories to a local file or WebDAV. WebDAV backups use AES-GCM encryption; the optional login password is encrypted with Android Keystore and the server never receives the backup encryption password. Settings store only the remote folder (for example `OneDrive/clawseed`), and file names are generated by the app.

- Automatic backup supports daily or weekly schedules, a custom time, unmetered-network-only mode, local/WebDAV/both destinations, and retaining the latest N app-generated backups. A foreground service records the last success, failure reason, and retry count.
- The local auto-backup directory is chosen with the system folder picker and persisted, avoiding private directories that are wiped on uninstall. The restore page lists app-generated local backups and can also import another ZIP through the system picker.
- WebDAV lists app-generated historical backups with `PROPFIND` and restores any of them. “Test connection” checks URL, authentication, directory access, and write permission in order.
- Transfers use app cache files and streaming so the full archive and plaintext/ciphertext are not kept in memory at once; manual retry is available after network recovery. **Resume from an interrupted transfer is not implemented**; only limited retries cover recoverable disconnects, timeouts, and transient HTTP errors.
- Different WebDAV services still vary in directory creation and error responses. Backups may contain API keys from configuration and selected personal data; treat them as sensitive.

## Appearance Settings

The chat composer only takes focus on user interaction, so opening history does not open the keyboard. The history drawer searches titles, personas, and session IDs, groups conversations into collapsible persona sections, and shows each conversation’s local activity date. Conversation actions include pin/unpin: pinned conversations from all personas appear once in a dedicated section at the top, with their persona labels. Each persona menu can delete all its conversations, including pins and conversations hidden by search or collapse. The confirmation shows the total count; the confirmed snapshot is deleted sequentially, with failed conversations retained and reported. Persona headers remain available even when all their conversations are pinned. Pin and collapse preferences persist locally across app restarts. Search expands matching groups without changing the saved collapse preference. Loading failures are distinguished from an empty list. LLM configuration uses a dedicated view with a persistent save bar; service diagnostics are collapsed by default. Persona tool permissions are grouped and expandable without changing authorization rules.

On tablets (smallest width ≥ 600 dp) in landscape with at least 720 dp of window width, the history drawer becomes a persistent 340 dp left pane separated from the content by a vertical divider, and the chat or settings content is laid out beside it instead of being covered; the top-bar menu button is hidden. Portrait, narrow windows, and split-screen configurations keep the modal drawer.

The app supports light/dark/system theme selection, an OLED mode, and a choice of theme color:

Colors are centralized in `ui/theme/AppColors.kt` and `ui/theme/AppAccent.kt`: neutral gray surfaces, teal actions and selections, green success states, and red errors and destructive actions. The composer uses a neutral outline that turns to the accent on focus. Persona colors remain in avatars and labels with only a subtle tint on large surfaces; label contrast follows the selected app theme.

- **System** — Follows Android system setting (default)
- **Light** — Always light theme
- **Dark** — Always dark theme
- **OLED** — Dark theme with true black backgrounds for OLED displays
- **Theme color** — Sea Mist (default), Mist Blue, Dusk Violet, Pine Green, Amber, Graphite, or Custom
- **Haptic feedback** — Off by default; light vibration on taps, switches, finished replies, and waiting questions

Theme color presets are derived rather than hand-picked: each role keeps the default palette's relative luminance and swaps its hue in OKLCH, and surfaces and outlines take a faint tint of the accent. Contrast is therefore preserved for every preset, and the unit tests assert the palette matrix across all six presets in light, dark, and OLED. Custom adds a hue slider after the swatches: dragging recolors the app live at the same luminance, so the contrast guarantees hold for any hue. The default Sea Mist leaves the shipped palette untouched.

Haptics follow the same small-rhythm idea: buttons and rows use a light tap, tabs and segmented controls a tick, switches a bright or dull beat for on/off, sending a message a swell then a click, a finished reply weak-then-strong, a failure three falling beats, and a pending question two even knocks. The Android player uses composition primitives on Android 12+, system predefined effects on Android 10+, and an amplitude waveform on Android 8+, always with the touch usage so the system's haptics strength and master switch still apply. Emulators without a vibrator simply stay silent.

## Soul Customization

Workspace personality files (SOUL.md, etc.) are read and written through the `/api/personality` API endpoint; only files in the allowlist can be edited. `PUT /api/personality` only writes the files — the Gateway does not restart. The app states that changes take effect in new sessions, so personality changes apply to newly created sessions.

The actual Soul editing entry point is the persona editor (`PersonaManagerScreen`), where each persona can override its own Soul. The settings screen's `SoulEditor` component and `saveSoul()` logic remain in the codebase but currently have no call site.

## Profile and Memory Management

Open Memory Management next to Personas in the drawer to view About Me, Memory, and Knowledge Graph. The settings button opens the learning controls and the same provider and model selector used by Personas. Leaving the overrides empty follows the current chat. After a reply, the app stays idle for three minutes and then runs a single background summarization pass that extracts the enabled project memory and profile items. About me supports category, inferred-source, and rejected-status filters; multi-select delete/reject; delete-all-inferred; expiring change previews; conflict refresh; and one-tap undo after apply. Pending plan identity is retained across activity recreation, but a plan is never applied automatically. Memory entries show category and namespace so persona scope remains visible.

Profile tool results in chat use the same structured preview and action controls instead of parsing model text. Destructive operations require confirmation.

Profile and memory data are personal data. Export categories are explicit: selecting `USER_PROFILE` and/or `MEMORY` includes them in the archive, and configuration files may contain API keys. Full archives may include personal data in plaintext and must be stored and shared accordingly; an in-place app upgrade never requires clearing app data or restoring an archive.

On Android 16, the app requests `NEARBY_WIFI_DEVICES` before starting the embedded loopback gateway. Android 16 uses this permission when its opt-in local-network protection is active; without it, opening the local listener can fail with `EPERM`. Its status and request entry also appear on the Settings > Permission management page.

## Image conversations

Configure DeepSeek with model `deepseek-v4-flash-vision-exp`. In a connected chat, use the **attachment icon inside the input field** ("Add attachment") to choose up to four gallery images, inspect thumbnails, remove an image, or retry a failed upload. Send images alone or with text. Tap a sent image to open it and pinch to zoom. Older gateways report unsupported image uploads.

Draft copies are stored in app files and scoped to the gateway URL and session. Orientation is corrected; images are scaled to a 2560px long side and re-encoded as JPEG quality 88 (HEIC/HEIF and other decodable formats become JPEG too, and PNG screenshots are no longer kept lossless). GIF selection uses a still frame. Failed turns retain image drafts for retry, including after process restart. Sent image history is fetched with the session's gateway authentication and survives gateway/app restarts. When earlier images leave the model context, a chat notice asks you to attach them again if needed; they remain viewable.

### Vision configuration

LLM settings expose `auto`, `enabled`, and `disabled` vision modes. Existing
profiles default to `auto`; the legacy DeepSeek vision model remains recognized.
Other unknown models require an explicit setting in this first phase (provider
metadata discovery and image probes are not yet implemented).

Personas can inherit or override vision independently. Inheritance applies only
to the same model; changing the model resets capability to automatic. The chat
attachment icon is disabled unless the effective session provider supports
images. The gateway sends this decision in `session_start`, including on resume,
and enforces it when processing images. Persona changes apply on new connections.

See [Android media](android-file-attachments.md) for the media protocol, limits and client-side rendering.
