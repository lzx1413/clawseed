# clawseed-agent — Agent Core Runtime

## Overview

`clawseed-agent` is the core agent crate, responsible for tool dispatch, hook execution, security policy, cron scheduling, and more. It is the hub connecting Provider, Tool, Memory, and Hook.

> **Note:** Beyond orchestration, this crate also owns **runtime assembly**. `Agent::from_config_with_registry()` directly instantiates provider (via `ProviderFactoryRegistry`), memory (via `clawseed_memory::create_memory_with_storage_and_routes()`), and tools (via `clawseed_tools::registry::all_tools()`), then selects a dispatcher based on `provider.supports_native_tools()`. Tools depend on memory being constructed first; dispatcher depends on provider capabilities.

## Core Structures

### Agent — Agent Registry

```rust
pub struct Agent {
    provider: Arc<dyn Provider>,
    tool_registry: Arc<dyn ToolRegistry>,
    memory: Arc<dyn Memory>,
    observer: Arc<dyn Observer>,
    tool_dispatcher: Box<dyn ToolDispatcher>,
    workspace_dir: PathBuf,
    tool_workspace_dir: Option<PathBuf>,
    // ...
}
```

Agent is a **registry** that manages all tool sources (built-in, MCP, remote) through the `ToolRegistry` trait, and manages the Hook pipeline through `HookRunner`. Core code has no knowledge of specific tool implementations — extensions simply add entries to the registry.

**Dual workspace fields**: `workspace_dir` is the internal data anchor (memory, skills, SOUL.md, identity, session DB); `tool_workspace_dir` is this session's tool working directory. The gateway calls `set_tool_workspace_dir()` after a successful session bind, and `effective_tool_workspace()` returns the effective directory (falling back to the anchor when unset). The tool execution context is built with the effective directory, while read paths for skills / knowledge / personality / memory stay unchanged. See [Workspaces and path policy](workspaces.md).

> **Note on MCP:** MCP client support lives in `crates/clawseed-agent/src/mcp/` (`McpRegistry`, `McpClient`, `McpToolWrapper`). Configured servers are connected through `stdio` or `streamable-http` and their tools are registered as `mcp__<server>__<tool>` with `ToolSource::Mcp { server }`. Every call still flows through the agent registry, hooks, approvals, and `SecurityPolicy`. See [Architecture: MCP Status](../architecture.md#mcp-status).

> **Note on provider field:** The `provider` field is `Arc<dyn Provider>`, not `Box`. This enables gateway connections to share a single provider instance (with its HTTP connection pools) across all WebSocket/webhook sessions. `AgentBuilder.provider()` accepts `Box<dyn Provider>` and wraps it as `Arc`; `shared_provider()` accepts `Arc<dyn Provider>` directly for gateway use.

### AgentBuilder — Builder Pattern

```rust
let agent = Agent::builder()
    .provider(provider)                          // Box<dyn Provider> → wrapped as Arc
    .shared_provider(arc_provider)               // Arc<dyn Provider> directly (gateway use)
    .tools(tools)                    // Option 1: pass tool list, auto-builds DefaultToolRegistry
    .tool_registry(registry)         // Option 2: pass pre-built ToolRegistry (takes priority)
    .memory(memory)
    .observer(observer)
    .tool_dispatcher(dispatcher)
    .workspace_dir(path)
    .allowed_tools(Some(vec!["file_*".into()]))   // Glob pattern tool allowlist
    .denied_tools(Some(vec!["shell".into()]))      // Glob pattern tool denylist
    .mcp_tool_filters(Some(filters))               // Per-MCP-server filtering
    .hook_runner(Some(Arc::new(hook_runner)))       // Hook pipeline
    .build()?;

// Build from config (optionally with a custom ProviderFactoryRegistry) — CLI/embedded use
let agent = Agent::from_config(&config).await?;
let agent = Agent::from_config_with_registry(&config, Some(provider_factory_registry)).await?;

// Build with shared components — gateway use (reuses AppState provider/memory/observer/builtin-tools)
let agent = Agent::from_config_with_shared_components(
    &config, state.provider, state.mem, state.observer, state.model, state.temperature,
    Some(state.shared_builtin_tools)
).await?;
```

## Module Architecture

### agent.rs — Types and Runtime Assembly

Defines `Agent`, `AgentBuilder`, `TurnEvent`, and the configuration-based constructors. Runtime behavior is split into focused child modules while the public `clawseed_agent::agent::Agent` path remains unchanged.

### agent/state.rs — Conversation State and Prompt Context

Owns conversation history, memory and user-profile refresh, skill activation, dynamic turn-context assembly, remote tool registration, and history trimming. When `AgentConfig.context_compaction_enabled` is set, it also performs token-thresholded chunk summarization while retaining a stable summary prefix and recent raw tail.

### agent/tool_execution.rs — Hook and Tool Execution

- Resolves before-hooks before dispatch
- Looks up tools via `tool_registry.get_tool(name)`
- Executes independent tool calls in parallel
- Records observer events and fires after-hooks

### agent/turn.rs — Agent Turn Orchestration

Implements standard and streaming turns:

1. Prepare the user message and system prompt
2. Send conversation history and tool specs to the provider
3. Parse text and tool calls through the selected dispatcher
4. Execute tools and append their results to history
5. Repeat until the provider returns a final response

`agent_loop.rs` and `tool_loop.rs` are compatibility shims for older gateway integrations; they do not contain the active turn implementation.

### dispatcher.rs — Tool Dispatcher

Two implementations:

| Dispatcher | Use Case | How It Works |
|------------|----------|--------------|
| `NativeToolDispatcher` | Providers with native tool calling | Extracts `tool_calls` directly from response |
| `XmlToolDispatcher` | Providers without native tool calling | Tries ◁▷ format first, falls back to multi-format parser |

### parser.rs — Tool Call Parser

Multi-format tool call parsing supporting 12+ LLM output formats:

- OpenAI native JSON `tool_calls` array
- XML tags: `◁▷`, `<toolcall>`, `<tool-call>`, `<invoke>`
- MiniMax `<invoke>` format
- Markdown code blocks (` ```tool_call `)
- Anthropic `<FunctionCall>` tags
- GLM shortened format
- Perl/hash-ref style
- xAI grok ` ```tool <name> ` format

`XmlToolDispatcher::parse_response()` tries ◁▷ format first (deterministic prompt-guided parsing), then falls back to `parser::parse_tool_calls()` with the original response text for multi-format parsing.

**Security design**: Raw JSON without explicit wrappers is never extracted, preventing prompt injection attacks.

### context.rs — Tool Context

```rust
pub struct AgentToolContext {
    workspace_dir: PathBuf,
    home_dir: Option<PathBuf>,
    allowed_roots: Vec<PathBuf>,
    writable_roots: Vec<PathBuf>,
    bind_mounts: Vec<BindMount>,
    knowledge_namespace: String,
    image_attachments: Vec<ImageAttachment>,
    media_admitter: Option<Arc<dyn MediaAdmitter>>,
    user_context: Option<UserContext>,
    turn_id: Option<String>,
    tool_call_id: Option<String>,
}

impl ToolContext for AgentToolContext {
    fn workspace_dir(&self) -> &Path { &self.workspace_dir }
    fn home_dir(&self) -> &Path { self.home_dir.as_deref().unwrap_or(&self.workspace_dir) }
    fn allowed_roots(&self) -> &[PathBuf] { &self.allowed_roots }
    fn writable_roots(&self) -> &[PathBuf] { &self.writable_roots }
    fn bind_mounts(&self) -> &[BindMount] { &self.bind_mounts }
    fn user_context(&self) -> Option<&UserContext> { self.user_context.as_ref() }
    fn knowledge_namespace(&self) -> &str { &self.knowledge_namespace }
    fn turn_id(&self) -> Option<&str> { self.turn_id.as_deref() }
    fn tool_call_id(&self) -> Option<&str> { self.tool_call_id.as_deref() }
    fn image_attachments(&self) -> &[ImageAttachment] { &self.image_attachments }
    fn media_admitter(&self) -> Option<Arc<dyn MediaAdmitter>> { self.media_admitter.clone() }
}
```

`AgentToolContext` holds the tool execution context in explicit fields; there is no `capabilities` map. The [ToolContext trait](https://github.com/lzx1413/clawseed/blob/main/crates/clawseed-api/src/tool_context.rs) has no generic `get<T>()` capability lookup either: besides the required `workspace_dir()`, `home_dir()`, `allowed_roots()`, `writable_roots()`, `bind_mounts()`, `user_context()`, `knowledge_namespace()`, `turn_id()`, `tool_call_id()`, `image_attachments()`, and `media_admitter()` all have default implementations, which `AgentToolContext` overrides one by one.

`media_admitter()` returns the session-bound `MediaAdmitter` used by `media_read`, `read_image` and the plugin host to admit bytes, snapshot workspace files and paginate documents. The gateway or ACP runtime injects it via `Agent::set_media_admitter()` before a turn, and tool execution binds it to the context with `with_media_admitter()`. Runtimes without media persistence leave it `None`, and those tools return a clear error instead of touching server-local paths. `image_attachments()` remains the internal vision carrier. See [Media (media v2)](media.md).

`new()` keeps its five-argument signature; the anchor and path policy are injected through `with_home_dir()` / `with_path_policy()`. `home_dir()` falls back to `workspace_dir()` when unset and is what `skill_create` / `plugin` action `create` write to. `allowed_roots` / `writable_roots` / `bind_mounts` come from `clawseed_config::workspace::filesystem_policy()`.

### hooks.rs — Hook Runner

```rust
pub struct HookRunner {
    hooks: Vec<Box<dyn Hook>>,
}
```

Execution flow:
1. `run_before_tool_call()` — Iterates hooks sequentially
   - First hook to return `Cancel` stops the pipeline
   - `Modify` passes the modified call to the next hook
2. `fire_after_tool_call()` — Notifies all hooks, observation only, no modification

**Declarative hook chain**: Hooks can be declared in the `[hooks]` config section. `HookFactoryRegistry` creates Hook instances by `hook_type`. In `from_config()`, `SecurityPolicy` is always auto-registered as the first hook in the pipeline.

```rust
pub trait HookFactory: Send + Sync {
    fn hook_type(&self) -> &str;
    fn create(&self, config: &serde_json::Value) -> Option<Box<dyn Hook>>;
}
```

### tool_registry.rs — Tool Registry Implementation

`DefaultToolRegistry` is the default implementation of the `ToolRegistry` trait:

- Uses `DashMap` for lock-free concurrent access, safe in async contexts
- `ToolSpec` caching with write-time invalidation to avoid recomputation
- Three-layer glob pattern filtering: denied takes precedence → allowed allowlist → per-MCP-server filtering
- `register_all()` for bulk registration, `register_all_arc()` for bulk registration with shared `Arc<dyn Tool>` instances (avoids re-construction in gateway), `unregister_by_source()` for bulk removal by source

> **Dual Registry Note:** At runtime there are two independent `ToolRegistry` instances. The gateway-level `AppState.tool_registry` serves `/api/tools` endpoint visibility; each Agent's `tool_registry` serves actual tool dispatch. Remote tools must be registered in both. See the "Dual Tool Registry" section in [Architecture Overview](../architecture.md) for details.

### security/ — Security Policy

- `mod.rs` — `SecurityPolicy` struct
  - Autonomy levels (None / ReadOnly / Full)
  - Command allowlists
  - Medium-risk command list (touch, rm, cp, mv, mkdir, chmod, chown, kill)
  - Path restrictions (`/etc/passwd`, `/etc/shadow`, `/etc/ssh`, `/root/.ssh`)
  - Action rate limiting (`max_actions_per_hour`)
  - **Implements `Hook` trait**: `before_tool_call()` checks autonomy level, rate limits, command allowlists, and path guards; `after_tool_call()` records action count. SecurityPolicy is always registered as the first hook in the pipeline, and is no longer injected as a Capability
- `pairing.rs` — `PairingGuard` for device pairing verification with constant-time comparison
- `secrets.rs` — `SecretStore` credential management, `WebAuthnManager` support

### cron/ — Cron Scheduling

- `scheduler.rs` — Job execution engine, tracks jobs and run history
- `store.rs` — Persistent storage
  - `add_agent_job()` / `add_shell_job()` — Create cron jobs
  - `update_job()` / `remove_job()` — Modify/delete
  - `list_jobs()` / `due_jobs()` — Query
  - `record_run()` / `list_runs()` — Run history
  - `sync_declarative_jobs()` — Sync from config files
- `types.rs` — `CronJob`, `Schedule`, `SessionTarget`, `DeliveryConfig`
- `mod.rs` — Security integration
  - `validate_shell_command()` — Security policy check
  - `add_shell_job_with_approval()` — Approval before persistence

### prompt.rs — Modular System Prompt Builder

The system prompt is assembled from pluggable `PromptSection` implementations via `SystemPromptBuilder`:

```
SystemPromptBuilder::with_defaults()
  ├── IdentitySection       — AIEOS identity + personality markdown files
  ├── PlatformSection       — Platform and environment info
  ├── WorkspaceSection      — Working directory path (session cwd, anchor when unbound)
  ├── ToolsSection          — Available tool descriptions
  ├── MemorySection         — Memory system instructions
  ├── SafetySection         — Safety rules (autonomy-level-aware)
  └── ToolHonestySection    — Tool honesty constraints
```

**Mutable context is not part of the system prompt**: profile entries, stable-memory lookup keys, and the skill index are rendered by `render_turn_context_sections()` and appended to the newest user message as `[Context]` / `[Context update]` deltas by `inject_turn_context()` only when their per-section hash changes. Activated skill instructions are returned in the `Skill` tool result and enter append-only history. This keeps the system prompt byte-stable across turns and resume. The current time is provided via the `[YYYY-MM-DD HH:MM:SS TZ]` prefix on each user message. See [Prompt Cache Optimization](../prompt-cache-optimization.md).

Custom sections can be added via `SystemPromptBuilder::add_section()`.

### personality.rs — Personality File Loader

Loads well-known markdown files from the workspace directory:

| File | Purpose |
|------|---------|
| `SOUL.md` | Core personality and behavioral guidelines |
| `IDENTITY.md` | Name, role, background |
| `USER.md` | User preferences and context |
| `AGENTS.md` | Multi-agent coordination rules |
| `TOOLS.md` | Tool usage guidelines |
| `HEARTBEAT.md` | Periodic self-check instructions |
| `BOOTSTRAP.md` | First-run initialization instructions |
| `MEMORY.md` | Memory management guidelines |

Files are truncated at 20K characters. A default `SOUL.md` is auto-generated on first run.

### identity.rs — AIEOS Identity System

Supports AIEOS v1.1 (AI Entity Object Specification) — a structured JSON format for portable AI identity. Covers identity, psychology, linguistics, motivations, capabilities, physicality, history, and interests.

- `load_aieos_identity()` — loads from file or inline JSON
- `aieos_to_system_prompt()` — renders AIEOS identity to markdown
- Handles both official generator shape and simplified JSON formats via normalization

See [Personality & Identity Tutorial](../tutorials/personality-and-identity.md) for full documentation.

### Other Modules

| Module | Responsibility |
|--------|---------------|
| `cost.rs` | Token-based cost tracking |
| `observer.rs` | Event emission (NoopObserver by default, defined locally in clawseed-agent) |
| `observability.rs` | Re-exports Observer types for external consumers |
| `approval.rs` | Approval workflow for risky operations |
| `history.rs` | Conversation history management |
| `parser.rs` | Multi-format tool call parsing (12+ LLM output formats) |
| `health.rs` | Health check stubs |

## Post-Turn Learning and Context Assembly

Both `turn` and `turn_streamed` call `begin_learning_turn()` at the start to bump the learning generation and cancel the previous idle timer, and call `complete_turn()` only after a final successful response, submitting the exchange (`Exchange`) and learning job (`LearningJob`) to the session-scoped `KnowledgeCoordinator::submit()`. Failed, cancelled, and intermediate truncated responses do not learn. The coordinator keeps a pending-exchange queue and spawns a session-level idle-timer worker (summarizing after 180 idle seconds by default); a new turn cancels the old timer, and `shutdown_and_drain()` drains accepted work during shutdown. Gateway transports do not perform a second memory write.

`KnowledgeRouter` deterministically assigns user text to profile, memory, or drop. Profile inference receives only user text, remains disabled by default, filters sensitive categories, and cannot replace explicit, imported, or rejected values. The profile key registry canonicalizes built-in keys and migrates aliases while retaining recovery snapshots.

`ContextAssembler` treats active, unexpired profile values as authoritative for user attributes. It selects them by category priority, provenance, confidence, recency, and per-category quota. Stable and dynamic Core memory exclude matching profile keys or exact values. The stable index and dynamic recall are not mutually exclusive: the injected `memory_refs` section contains lookup keys rather than record bodies, so dynamic recall passes empty `exclude_ids`/`exclude_keys`, and indexed entries remain eligible for relevance-based recall.
