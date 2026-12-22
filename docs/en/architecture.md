# ClawSeed Architecture Overview

## Overview

ClawSeed is an AI agent runtime written in Rust. It connects to LLM providers (Anthropic, Gemini, Bedrock, OpenAI-compatible endpoints, and more), acts through pluggable tools, and serves clients over HTTP/WebSocket or an ACP v1 stdio agent backend.

Core design principle: **runtime, not application**. ClawSeed provides crates that applications assemble — it does not bundle channels, dashboards, or integrations. See [Runtime vs Application](#runtime-vs-application) below.

More specifically, ClawSeed uses a **static trusted core plus a dynamic extension execution layer**. The compiled Rust core owns the Agent, personas, memory, tool registry, hooks, and security policy. An optional Linux runtime hosts Python/Node.js plugins, scripts, and Linux tooling. Dynamic plugins and constrained Linux execution are implemented today; dynamic Sub-Agent orchestration is not yet implemented and is not a current feature.

## Runtime vs Application

An agent **runtime** should do exactly three things: receive messages, call an LLM, and execute tools. Everything else — where messages come from, how results are displayed, which integrations are wired up — belongs to the application layer.

ClawSeed is a runtime. Applications built on it decide:

- How users interact (CLI, mobile app, chat bot, web dashboard)
- Which channels to connect (Discord, Telegram, email — or none)
- Which tools to expose (built-in, remote from mobile, custom)
- How to handle security and approval flows

```toml
# A Discord bot application
[dependencies]
clawseed-agent = "0.7"
clawseed-providers = "0.7"
serenity = "0.12"          # App chooses its own Discord SDK

# An Android application
[dependencies]
clawseed-gateway = "0.7"
clawseed-agent = "0.7"

# A CLI tool
[dependencies]
clawseed-agent = "0.7"
clawseed-tools = "0.7"
```

This is the fundamental architectural split from ZeroClaw. ZeroClaw bundled 40+ channel adapters, hardware peripherals, a TUI, a web dashboard, and an SOP engine into a single binary — making it an application, not a runtime. Adding a new channel meant modifying the runtime. Adding a new integration meant understanding the entire system.

ClawSeed's approach: **the runtime provides crates with stable traits; applications compose them.** When a new need arises, you write a new application — you don't modify the runtime.

## Architecture Overview

```
┌──────────────────────────────────────────────────────────┐
│                  gateway (REST / WebSocket)               │
│                       ↓                                   │
│  ┌──────────────────────────────────────────────────┐    │
│  │              Agent (stable core)                  │    │
│  │     turn → LLM → dispatch → execute → loop       │    │
│  └──┬──────────┬──────────┬──────────┬─────────────┘    │
│     │          │          │          │                    │
│  provider    tools      memory    hooks                  │
│  (dyn)     (dyn)       (dyn)    (pipeline)               │
│     │          │          │          │                    │
│  Anthropic   25+        SQLite   security                │
│  Gemini      built-in   vector   audit                   │
│  Bedrock                search   approval                │
│  OpenAI*     + remote ──→ mobile client                  │
│  Ollama                                                  │
│  DeepSeek                                                │
│  Groq                                                    │
└──────────────────────────────────────────────────────────┘
   * and any OpenAI-compatible endpoint
```

## Dependency Flow

Dependencies flow one-way, forming a clean layered architecture:

```
clawseed-api (zero deps, trait definitions only)
    ↑
    ├← clawseed-config      (config loading)
    ├← clawseed-providers   (LLM providers; also depends on config)
    ├← clawseed-memory      (storage backends; also depends on config)
    ├← clawseed-tools       (tool implementations; also depends on config, memory)
    ├← clawseed-agent       (agent core + runtime assembly; depends on config/providers/memory/tools)
    ├← clawseed-gateway     (HTTP/WS server + remote tool bridge; depends on all six crates above)
    ├← clawseed-acp         (ACP v1 stdio agent backend for dsh-Go desktop; depends on api/agent/config/tools)
    └← clawseed             (binary entry point; depends on gateway/agent/config/api; enables ACP via feature "acp")
```

**Key rule**: `clawseed-api` is the only crate with broad dependencies, and it depends on no other crate. Core never imports extensions.

> **Note:** The arrows above show crate-level import direction. At runtime, `Agent::from_config_with_registry()` directly instantiates provider, memory, and tools from their respective crates — the agent crate is not a pure orchestration layer, it also owns runtime assembly. The gateway uses `Agent::from_config_with_shared_components()` to reuse shared `AppState` components (provider, memory, observer) across connections instead of creating new ones per connection.

## Core Abstractions

All extension points in ClawSeed are traits:

| Trait | Purpose | How to extend |
|-------|---------|---------------|
| `Provider` | LLM inference backend | Implement in `clawseed-providers`, or register a custom `ProviderFactory` |
| `Tool` | Agent-callable capability | Implement in `clawseed-tools`, or register remote tools via WebSocket |
| `ToolRegistry` | Unified tool registration and lookup | `DefaultToolRegistry` in `clawseed-agent`; supports BuiltIn / MCP / Remote / Plugin sources. MCP client tools are registered with `ToolSource::Mcp` — see "MCP Status" below |
| `Hook` | Tool call interceptor | Implement `before_tool_call` / `after_tool_call`, or create declaratively via `HookFactory` from config |
| `Memory` | Conversation memory backend | Implement in `clawseed-memory` |

## Static Core, Dynamic Extensions

### Static trusted core

The Rust core owns the long-lived and policy-sensitive capabilities: the Agent turn loop, Provider/Tool/Memory traits, persona resolution, session persistence, hooks, approvals, and `SecurityPolicy`. These capabilities are compiled and tested with the main runtime; extension code still enters through the tool registry and security pipeline.

### Dynamic extension execution layer

The Linux runtime and CETP place fast-changing, dependency-heavy, or app-owned capabilities behind explicit extension boundaries:

- Python/Node.js CETP plugins declare entrypoints, protocol versions, permissions, and resource limits in a manifest;
- `linux_exec` provides a constrained backend for scripts, Git, compilers, and Linux CLI tools;
- Android external apps expose tools through the CETP ContentProvider binding, while remote clients register tools over WebSocket;
- local plugins communicate with the Rust core over stdio/CETP, so a plugin timeout or exit does not change the core's type or policy model;
- Android prefers tawcroot for Linux userspace compatibility and falls back to PRoot on launcher failure; neither is a kernel-level sandbox. Network, filesystem, and high-risk operations remain governed by Rust/Android policy.

New tools can therefore come from Linux plugins, other Android apps, or remote clients without recompiling the main Agent; all sources are normalized into the same `Tool`/`ToolSpec` registry, hook, and approval path. The core remains auditable and regression-testable. Dynamic Sub-Agent creation, scheduling, and result aggregation are outside the current implementation scope.

## Agent Assembly & Loop

`Agent::from_config_with_registry()` is the primary constructor for CLI/embedded use. It does runtime assembly — directly instantiates provider (via `ProviderFactoryRegistry`), memory (via `clawseed_memory::create_memory_with_storage_and_routes()`), and tools (via `clawseed_tools::registry::all_tools()`), then selects a dispatcher based on `provider.supports_native_tools()`. Tools depend on memory being constructed first; dispatcher depends on provider capabilities. All components are passed to `Agent::builder()` for final construction.

`Agent::from_config_with_shared_components()` is the constructor for gateway use. It accepts pre-built `Arc<dyn Provider>`, `Arc<dyn Memory>`, `Arc<dyn Observer>`, model name, temperature, and `shared_builtin_tools: Arc<[Arc<dyn Tool>]>` from `AppState` — these shared components are reused across all WebSocket/webhook connections. BuiltIn tools are no longer re-created per connection; the shared `Arc<dyn Tool>` instances are registered into each agent's per-connection `DefaultToolRegistry` via `register_all_arc()`. HookRunner remains per-connection (SecurityPolicy rate limits and remote tools must be isolated). The provider field is `Arc<dyn Provider>` (not `Box`); `AgentBuilder.provider()` wraps `Box→Arc`, and `shared_provider()` accepts `Arc` directly. Gateway WebSocket/webhook connections actually call the `from_config_with_shared_components_and_sources()` variant, which preserves each shared tool's source metadata.

The agent's core is a turn loop, triggered by each user message:

```
User message
  ↓
Build system prompt (prompt.rs)
  ↓
Call LLM (Provider::chat())
  ↓
Parse response (ToolDispatcher::parse_response())
├── NativeToolDispatcher: extract directly from provider's native tool_calls
└── XmlToolDispatcher: try ◁▷ format first, fallback to multi-format parser (12+ formats)
    ├── Text-only response → return to user
    └── Contains tool calls → enter tool loop
        ↓
  For each tool call:
    1. before_hook interception (can cancel/modify)
    2. Tool::execute()
    3. after_hook observation
        ↓
  Format tool results, send back to LLM
        ↓
  Return to "parse response" step until LLM returns text-only
```

## Remote Tool Calls

Mobile clients register tools over WebSocket. The gateway wraps each spec as a `RemoteTool` (implementing the `Tool` trait). Remote tool registration is a three-step flow:

1. **Register to shared registry** — `state.tool_registry.register_or_replace(tool, ToolSource::Remote { session })` so `/api/tools` reflects the tool globally
2. **Inject into per-connection Agent** — `agent.add_remote_tools(tools, session)` before processing each message
3. **Cleanup on disconnect** — `state.tool_registry.unregister_by_source(&ToolSource::Remote { session })`

The agent has no branching for remote vs. local tools:

```
┌──────────────┐     register_tools       ┌──────────────┐
│   Mobile     │ ───────────────────────→ │   Gateway    │
│   Client     │                          │              │
│              │ ←── tool_call_request ── │   Agent      │
│  (executes   │ ──── tool_result ──────→ │   calls it   │
│   on device) │                          │   like any   │
│              │ ←── result_acknowledged─ │   other tool │
└──────────────┘                          └──────────────┘
```

## Tool Context

Tools receive runtime dependencies (Memory, etc.) via constructor injection. The `ToolContext` trait provides the workspace directory for file operations:

```rust
// Constructor injection — tools receive dependencies at creation time
let tool = MemoryStoreTool::new(Arc::clone(&memory));

// Workspace directory from context
let workspace = ctx.workspace_dir();
```

## Tool Registry

The Agent manages all tool sources through the `ToolRegistry` trait (defined in `clawseed-api`):

```rust
// Three tool sources
pub enum ToolSource {
    BuiltIn,                        // Built-in tools
    Mcp { server: String },         // MCP server tools
    Remote { session: String },     // Remote client tools (e.g., Android)
}

// Registration and lookup
registry.register(tool, ToolSource::BuiltIn);
registry.register_or_replace(tool, ToolSource::Remote { session });
let tool = registry.get_tool("shell");
let specs = registry.tool_specs();  // Cached ToolSpec list
```

`DefaultToolRegistry` (in `clawseed-agent`) uses `DashMap` for lock-free concurrent access, with glob pattern-based tool filtering (`allowed_tools` / `denied_tools`) and per-MCP-server filtering. In addition to `register()`/`register_all()` (which take `Box<dyn Tool>`), it provides `register_arc()`/`register_all_arc()` (which take `Arc<dyn Tool>`) for reusing shared tool instances without re-construction.

## Dual Tool Registry & Shared Components

At runtime there are **two independent `ToolRegistry` instances** with different scopes:

| Registry | Scope | Created in | Purpose |
|---|---|---|---|
| `AppState.tool_registry` | Gateway-wide (shared) | `clawseed-gateway/src/lib.rs` | `/api/tools` endpoint visibility, global tool listing |
| `Agent.tool_registry` | Per-connection (isolated) | `clawseed-agent/src/agent.rs` (`Agent::builder().build()`) | Actual tool dispatch during agent turns |

Implications:
- `/api/tools` may show tools (from remote connections) that a given agent cannot actually invoke
- Remote tools must be registered in **both** registries to be both visible and executable
- In single-connection scenarios (current Android demo), the two registries are effectively in sync

**Shared components**: `AppState` holds `Arc<dyn Provider>`, `Arc<dyn Memory>`, `Arc<dyn Observer>`, `model: String`, `temperature: f64`, and `shared_builtin_tools: Arc<[Arc<dyn Tool>]>`. Gateway connections use `from_config_with_shared_components()` to reuse these, avoiding per-connection provider (HTTP connection pools), memory (SQLite connections), and BuiltIn tool duplication. The shared `Arc<dyn Tool>` instances are registered into each agent's per-connection `DefaultToolRegistry` (with connection-specific filters) via `register_all_arc()`, so each agent still has its own registry with independent filtering while sharing the underlying tool objects. HookRunner remains per-connection (SecurityPolicy rate limits and remote tools must be isolated). Config updates via `/api/config` do **not** rebuild shared components — restart the gateway for provider/model/temperature/memory/BuiltIn-tool changes to take effect.

## MCP Status {#mcp-status}

MCP is implemented as an outbound client in `crates/clawseed-agent/src/mcp/` and configured under `[mcp]` (`McpServerConfig`). Supported transports are `stdio` (newline-delimited JSON-RPC 2.0 with child-process lifecycle management) and `streamable-http` (JSON or SSE responses, `Mcp-Session-Id` passthrough). The client performs the `initialize` / `notifications/initialized` handshake, paginates `tools/list`, and forwards `tools/call`.

- Tools are named `mcp__<server>__<tool>`, registered with `ToolSource::Mcp { server }`, and pass through the normal hooks, approvals, and `SecurityPolicy`.
- `[agent].mcp_tool_filters` matches both the full tool name and the server-local tool name; a leading `!` excludes a tool; `allowed_tools` / `denied_tools` still apply and denied wins.
- Server status (`connected` / `failed` / `disabled`), tool counts, and sanitized errors are managed by the gateway (`GET /api/mcp/servers`); credentials in `env` / `headers` are never returned by API responses and are masked by `/api/config`.
- `fail_on_startup_error = true` aborts gateway startup on connection failure; otherwise the failed server is recorded and skipped.
- Capability-gated synthetic tools: servers advertising `resources` expose `list_resources`, `read_resource`, and `list_resource_templates`; servers advertising `prompts` expose `list_prompts` and `get_prompt` (all named `mcp__<server>__*`).
- `deferred_loading = true` hides MCP tools behind a per-agent `tool_search` tool; executing `tool_search(query)` activates matching tools so they appear on the next model call.
- Failed MCP calls reconnect lazily when `reconnect.enabled` is true, using exponential backoff (`initial_delay_ms` .. `max_delay_ms`), and retry once; `POST /api/mcp/servers/{name}/reconnect` reconnects only that server. `notifications/tools/list_changed` observed during a request refreshes that server's routes.
- MCP tool definitions belong to the static tool list prefix. Configuration changes and reconnects only affect new connections; existing sessions keep their previous tool generation unless the model explicitly activates deferred tools.
- On Android, stdio servers run inside the installed Linux runtime (`spawn_linux_mcp_stdio`, a dedicated long-running lane separate from the 2-slot shell queue). If the runtime is unavailable the server reports a `runtime-not-ready` error.
- ACP sessions reuse the same client implementation (`crates/clawseed-acp/src/mcp.rs`) when `[acp].allow_client_mcp = true`.

## ACP Agent Backend (dsh-Go Desktop)

Besides the HTTP/WebSocket gateway, ClawSeed can run as a stdio Agent Client
Protocol v1 server (`clawseed acp`) for desktop clients such as dsh-Go. The
`clawseed-acp` crate is enabled by the `acp` Cargo feature and is wired into
the binary without starting the gateway. The desktop client spawns
`clawseed acp` as a child process and exchanges JSON-RPC 2.0 messages over
stdin/stdout.

- `clawseed-acp` reuses `Agent::from_config_with_registry()` and the same
  provider, memory, tool registry, hooks, and `SecurityPolicy` as other
  runtimes; each ACP session maps to an isolated Agent/session state with
  persisted structured history and media under the workspace `acp/` directory.
- On startup dsh-Go injects its bound model channel as `OPENAI_*`,
  `ANTHROPIC_*`, or `GEMINI_*` environment variables. ClawSeed applies
  `CLAWSEED_* > dsh-Go env > clawseed.toml` precedence and normalizes dsh-Go
  context suffixes such as `deepseek-flash[1m]` to the API model name while
  keeping the implied context window.
- The adapter implements session lifecycle (`new`, `resume`, `load`, `list`,
  `delete`, `close`), streaming assistant/tool updates, live shell progress,
  permission requests with session-scoped choices, model and `thought_level`
  config options, image and resource prompts, complete `stopReason` mapping,
  and structured redacted errors. Structured history resume preserves the
  provider-visible prompt prefix bytes for prompt-cache hits.
- Client filesystem and terminal bridges, and client-provided stdio MCP
  servers, are opt-in through `[acp].allow_client_fs`,
  `[acp].allow_client_terminal`, and `[acp].allow_client_mcp` (all default
  false). When enabled, calls are routed through ACP server→client requests
  and remain subject to the agent's security policy and hooks.
- On Windows, `HostShellExecutor` uses `platform/windows.rs`: it prefers Git
  Bash, then `pwsh`, Windows PowerShell, and `cmd.exe`; closes stdin; bounds
  output capture; streams cumulative progress; and assigns each child to a
  Job Object with `KILL_ON_JOB_CLOSE` so timeouts, cancellation, or ACP process
  exit terminate the whole child tree (with a `taskkill /T /F` fallback).

See [ACP Agent for dsh-Go Desktop](acp-agent.md) for installation and client
configuration.

## Runtime Init Chain

The initialization flow from entry point to running agent:

```
CLI (clawseed/src/main.rs)
  └→ Gateway: run_gateway() (clawseed-gateway/src/lib.rs)
       ├─ Creates AppState with shared provider, memory, observer, model, temperature, shared_builtin_tools, tool_registry
       └─ Each WebSocket connection (clawseed-gateway/src/ws.rs):
             ├─ Agent::from_config_with_shared_components_and_sources() — reuses shared components
            │    ├─ Reuses state.provider, state.mem, state.observer, state.model, state.temperature, state.shared_builtin_tools
            │    ├─ Creates per-connection hooks, dispatcher, skill index; BuiltIn tools use shared Arc instances
            │    └─ Agent::builder().build() — creates agent-local tool_registry (shared tool objects, per-connection filters)
            ├─ Remote tools: register to shared registry + inject into agent
            └─ Message loop: agent.chat() / agent.run()

Webhook (clawseed-gateway/src/handlers.rs)
  └→ Agent::from_config_with_shared_components_and_sources() — same shared components, per-request Agent

Chat mode (clawseed/src/main.rs)
  └→ Agent::from_config() directly — creates own provider/memory, no gateway layer
```

## Provider Factory

Providers register through the `ProviderFactory` trait + `ProviderFactoryRegistry`:

```rust
// Custom provider factory
impl ProviderFactory for MyFactory {
    fn name(&self) -> &str { "my-provider" }
    fn aliases(&self) -> &[&str] { &["my-alias"] }
    fn create(&self, name: &str, api_key: Option<&str>,
              base_url: Option<&str>, options: &ProviderRuntimeOptions
    ) -> Result<Box<dyn Provider>> { /* ... */ }
}

// Register in the registry
let mut reg = ProviderFactoryRegistry::new();
reg.register(MyFactory);

// Create Agent with a custom registry
Agent::from_config_with_registry(&config, Some(Arc::new(reg))).await?;
```

Replaces the previous 300+ line match chain. Android/embedded scenarios can pass a minimal provider set.

## Security Model

- **Autonomy levels**: `ReadOnly` / `Supervised` / `Full`
- **SecurityPolicy**: Injected as a Hook — implements the `Hook` trait to globally intercept tool calls before execution (checking autonomy level, rate limits, command allowlists, path guards); always the first hook in the pipeline
- **Command allowlists**: `allowed_commands` validates shell commands
- **Path guards**: Blocks access to sensitive paths (`/etc/passwd`, `/root/.ssh`, etc.)
- **Rate limiting**: `max_actions_per_hour` limits actions per session
- **Hook pipeline**: `Hook::before_tool_call()` can cancel or modify any tool call; SecurityPolicy is always the first hook in the pipeline
- **Tool filtering**: `allowed_tools` / `denied_tools` glob patterns, `mcp_tool_filters` per MCP server

## History Management

Each agent turn appends messages to a conversation history (`Vec<ChatMessage>`) that is sent to the LLM on every request. Unbounded history growth causes token overflow and cost escalation, so the agent applies automatic trimming:

- **`trim_history()`** — Legacy message-count trimming. There is no `max_history` config field; the cap is `max_tool_iterations * 4` (default 25 × 4 = 100 messages). When exceeded, it drops the oldest non-system messages, always preserves system messages, and avoids leaving orphaned tool results at the head of the history. When `context_compaction_enabled` (default true) and either `context_compaction_trigger_tokens` or `context_window_tokens` is configured, this count-based trim is skipped entirely and history sizing is owned by token-aware compaction
- **`prune_tool_result()`** — Prunes oversized tool output in model-facing history to configured head/tail Unicode code-point limits with a `[... N characters truncated ...]` marker (defaults: threshold 8192, head 4096, tail 1024). Clients still receive the full output through turn events.
- **`truncate_tool_result()`** — Truncates text to `max_chars` code points, keeping the head (2/3) and tail (1/3) with a `[... N characters truncated ...]` marker
- **`estimate_history_tokens()`** — Character-aware token estimation (`~4 ASCII chars` or `1 non-ASCII char` per token, plus 4 per message) so CJK text is not underestimated
- **Optional token-aware compaction** — Set `[agent].context_compaction_enabled = true` and configure either `context_window_tokens` or `context_compaction_trigger_tokens`. Once the threshold is reached, the oldest prefix is summarized in chunks while a recent raw tail is retained. The stable synthetic summary keeps the provider cache prefix from shifting on every trim.
- **Map/reduce summarization** — Large histories are summarized per chunk and reduced toward the configured target. The summarizer is instructed to preserve goals, decisions, constraints, facts, paths, tool results, and unresolved questions while treating the source as data.
- **Separate request and transcript state** — Gateway SQLite keeps the full `messages` transcript and stores request-only metadata in `session_compactions`; reconnects restore the summary plus raw tail without changing UI/export history.

Compaction is enabled by default with a conservative 128K-token fallback context limit. Provider channels can set `context_window_tokens` and per-model `model_context_windows`, and the effective window follows the selected model (including mid-session model switches). For a larger known context window, override it; for example, configure a 1M-token context:

```toml
[agent]
context_compaction_enabled = true
context_window_tokens = 1_000_000
context_compaction_threshold_percent = 80
context_compaction_target_tokens = 8_000
context_compaction_keep_recent_turns = 1
```

```
System prompt (always kept)
  ↓
User message ─→ LLM response ─→ tool result ─→ ...
  ↑                                            │
  └──── trim_history() removes oldest ─────────┘
```

This ensures long-running sessions remain within token budgets without losing the system prompt.

## Memory System

History is the short-term conversation context sent to the LLM; Memory is the long-term knowledge store that persists across sessions. They serve different purposes:

| | History | Memory |
|---|---------|--------|
| **Scope** | Current session | Cross-session, persistent |
| **Storage** | In-memory `Vec<ChatMessage>` | SQLite database |
| **Lifecycle** | Cleared when session ends | Survives restarts |
| **Access** | Automatic (sent to LLM each turn) | Explicit (tools call `memory.recall()`) |
| **Content** | Full conversation text | Structured entries with metadata |

Memory is backed by `clawseed-memory`, implementing the `Memory` trait from `clawseed-api`:

```
┌─────────────────────────────────────┐
│            Memory trait              │
│  store / recall / get / list /      │
│  forget / count / health_check      │
└─────────────┬───────────────────────┘
              │
     ┌────────┴────────┐
     │                  │
┌────┴─────┐     ┌─────┴──────┐
│SqliteMemory│    │ NoneMemory │
│ (default)  │    │ (fallback) │
└────┬──────┘    └────────────┘
     │
┌────┴──────────────────────────────┐
│          Retrieval Engine          │
│  ┌──────────────┐ ┌─────────────┐ │
│  │   Vector     │ │    BM25     │ │
│  │  Similarity  │ │  Keyword    │ │
│  │  (embedding) │ │  Search     │ │
│  └──────┬───────┘ └──────┬──────┘ │
│         └────┬───────────┘        │
│              ↓                     │
│        Hybrid Ranking              │
└────────────────────────────────────┘
```

Key features:
- **Hybrid search**: Combines vector similarity (semantic) and BM25 (keyword) with configurable weights; controlled by `SearchMode` enum (`Hybrid` / `Embedding` / `Bm25`)
- **Memory categories**: `Core` (persistent knowledge), `Daily` (ephemeral), `Conversation` (context), `Custom(String)` (user-defined)
- **Consolidation**: Heuristic two-phase extraction after each agent turn — creates timestamped Daily entries and promotes high-importance content (≥ 0.8) to Core memory
- **Hygiene**: Cadence-gated pruning (12-hour cycle) of stale Conversation/Daily entries; Core memories are never pruned
- **Snapshot**: Exports Core memories to `MEMORY_SNAPSHOT.md` with auto-hydration on cold boot if `brain.db` is missing
- **Conflict detection**: Jaccard similarity on word overlap to find contradictory Core entries; marks older as `[SUPERSEDED by 'newer_key']`
- **Namespace isolation**: `recall_namespaced()` filters by namespace for multi-tenant or per-user separation
- **Export**: `export()` with `ExportFilter` supports filtering by namespace, session, category, and time range
- **Graceful degradation**: If SQLite initialization fails, `NoneMemory` is used as a no-op fallback — tools that depend on memory simply skip the feature

## Design Principles

1. **Explicit over implicit** — `all_tools()` lists every tool; the full capability set is visible at a glance
2. **Declarative over imperative** — Config drives composition, not code changes
3. **Traits at boundaries** — Core depends on abstractions; implementations live outside
4. **Graceful degradation** — Missing capability → tool skips the feature; failed memory → NoneMemory fallback; flaky provider → ReliableProvider retries

## Crate Overview

| Crate | Role | Depends on api | Depends on agent |
|-------|------|:--------------:|:----------------:|
| `clawseed-api` | Trait definitions only | — | — |
| `clawseed-agent` | Agent loop, hooks, dispatch, parsing, runtime assembly | yes | — |
| `clawseed-tools` | 25+ built-in tools | yes | no |
| `clawseed-providers` | LLM provider implementations | yes | no |
| `clawseed-memory` | SQLite-backed memory + vector search | yes | no |
| `clawseed-config` | TOML config schema and loading | yes | no |
| `clawseed-gateway` | Axum HTTP/WS server + remote tool bridge | yes | yes |
| `clawseed` | Binary (CLI); depends on gateway/agent/config/api | yes | yes |
