# clawseed-tools — Built-in Tool Implementations

## Overview

`clawseed-tools` contains 20 default built-in tools plus optional long-tail tools enabled through `[tools] extras = true`. Tool interfaces are based on `clawseed-api` traits, but the crate also depends on `clawseed-config` and `clawseed-memory` ([Cargo.toml](https://github.com/lzx1413/clawseed/blob/main/crates/clawseed-tools/Cargo.toml)); for example, `KnowledgeTool` is registered with a directly injected `SqliteKnowledgeStore` ([registry.rs](https://github.com/lzx1413/clawseed/blob/main/crates/clawseed-tools/src/registry.rs)). Tools that need runtime dependencies (Memory, etc.) receive them via constructor injection.

ClawSeed's dynamic tools use CETP semantics as well: Python/Node.js plugins in the Linux runtime use stdio, Android external apps use ContentProvider, and remote clients use WebSocket. The transport differs, but each capability is normalized to the same `Tool`/`ToolSpec` model and passes through the same registry, hooks, approvals, and security policy.

## Dynamic Extension Tools

Linux-runtime plugin directories contain a manifest declaring the entrypoint, protocol versions, runtime, workspace/network permissions, and resource limits. Gateway/Agent registers only plugins that pass validation and configuration allowlists. Plugins run as separate child processes and exchange tool specs and results through CETP over stdio.

`permissions.workspace` has four values: `none` mounts nothing; `read` copies the whole workspace into a temporary snapshot exposed at `/workspace`, so writes land in the copy and are discarded when the process ends; `write` mounts the real workspace; `fetch` mounts no `/workspace` and takes no snapshot — before starting the plugin, the host copies the individual files that are both inside the `permissions.workspace_paths` allowlist and requested by parameters annotated `x-clawseed-workspace-path: true` in the tool's JSON Schema into `/plugin/.clawseed-input/<call_id>/workspace/`, and lists them in `params.context.workspace_files`. `fetch` copies regular files only, refusing directories and any symlink component; the defaults are 64 MiB and 20 files per call, with a 32 MiB per-file cap. Denied or over-quota requests fail before the process starts with `WORKSPACE_FETCH_DENIED`, `WORKSPACE_FETCH_NOT_FOUND`, `WORKSPACE_FETCH_NOT_FILE`, `WORKSPACE_FETCH_TOO_LARGE`, or `WORKSPACE_FETCH_QUOTA`.

`params.context.workspace_files` is always present and lists `path`, `guest_path`, `name`, `size_bytes`, `sha256`, and optional `excerpt` (up to 2000 UTF-8 characters). `plugin` action `validate` uses the same active Linux runtime as execution (`tawcroot` first, `PRoot` fallback) and returns a runtime error without falling back to host execution; guest interpreters are `/opt/python/bin/python3` and `/opt/node/bin/node`, not host `python3`/`node`. CETP stdio is JSONL: `negotiate` returns `selected_version` and `session_token`, `list_tools` returns `parameters` (not `inputSchema`), `execute_tool` uses `params.tool_name` and `params.args`, and logs go to stderr only. `plugin` action `create` reloads plugins automatically; after manual edits call `POST /api/plugins/reload`. See [Gateway](gateway.md) and [CETP v2](../external-tool-protocol-v2.md).

Android external apps can expose tools through the CETP v1/v2 ContentProvider binding. The SDK discovers these providers and wraps their capabilities as `RemoteTool`, using the same Agent dispatch path as built-in tools. See the [External Tool Protocol](../external-tool-protocol.md).

Startup failures, timeouts, and exits are recorded as extension failures and cannot bypass Rust hooks, approvals, or tool policy. Android prefers tawcroot and falls back to PRoot on launcher startup errors; both are Linux userspace compatibility layers, not strong security sandboxes.

## MCP Tools

External MCP servers configured under `[mcp]` are connected by `clawseed-agent` over `stdio` or `streamable-http`. Discovered tools are registered as `mcp__<server>__<tool>` with `ToolSource::Mcp { server }` and execute through the same hooks, approvals, and security policy as built-in tools. Image content is admitted into session media instead of being embedded as base64; text output is capped at 256 KiB. Servers advertising `resources` or `prompts` also get capability-gated `list_resources` / `read_resource` / `list_resource_templates` and `list_prompts` / `get_prompt` tools. `deferred_loading` replaces direct MCP tool exposure with `tool_search`, which activates matching tools on demand. On Android, stdio servers launch inside the Linux runtime; the desktop/CLI uses the host process. See [MCP Status](../architecture.md#mcp-status).

## Tool List

Default tool exposure is bounded to keep the provider prompt prefix small. Tools marked **opt-in** below (`csv_process`, `eval_javascript`, `backup`, `knowledge`, `skill_create`, `plugin`) are only registered when `[tools] extras = true`; network tools still follow their existing `enabled` flags. Legacy per-action names (`memory_store`, `plugin_create`, ...) remain accepted as compatibility aliases.


### File Operations

| Tool | Name | Description |
|------|------|-------------|
| `FileReadTool` | `file_read` | Read file contents with offset and line limit support |
| `FileWriteTool` | `file_write` | Write to files, auto-creates parent directories |
| `FileEditTool` | `file_edit` | Precise string replacement editing |
| `GlobSearchTool` | `glob_search` | Filename pattern search |
| `ContentSearchTool` | `content_search` | File content search |
| `CsvProcessTool` | `csv_process` | Inspect, page, filter, sort, write, and append CSV files |

### Web

| Tool | Name | Description |
|------|------|-------------|
| `HttpRequestTool` | `http_request` | Send HTTP requests (configurable domain allowlists) |
| `WebFetchTool` | `web_fetch` | Extract article content or cleaned visible page text with pagination |
| `WebSearchTool` | `web_search_tool` | Web search via DuckDuckGo, Brave, SearXNG, Tavily, Bing, or DeepSeek Search |

`web_fetch` accepts `mode` (`article` by default or `text`), `start_index` (default `0`), and `max_chars` (default `12000`, maximum `50000`). `article` selects the strongest semantic content container and falls back to `text` when no reliable article is found. The JSON result reports `content`, `title`, the mode actually used, `start_index`, `next_start_index`, and `has_more`. Indexes count Unicode characters, so passing `next_start_index` to the next call neither repeats nor splits multibyte text.

HTML extraction removes scripts, styles, navigation, footers, sidebars, forms, and hidden elements. Pages with no readable server-rendered text return a JavaScript-rendering hint; no browser engine is started. Response bodies are streamed into a configured byte limit and rejected as `response_too_large` instead of being read fully and truncated afterward. Failures use one of six stable codes: `network`, `http_status`, `blocked_url`, `unsupported_content`, `parse_failed`, or `response_too_large`. Existing domain allowlists, blocked domains, private-host controls, redirect validation, and timeouts still apply.

### Memory

| Tool | Name | Description |
|------|------|-------------|
| `MemoryTool` | `memory` | Manage memories via `action`: `store`, `update`, `forget`, `purge`, `export` |
| `MemoryRecallTool` | `memory_recall` | Retrieve relevant memories |

`memory` keeps the legacy per-action names (`memory_store`, `memory_update`, `memory_forget`, `memory_purge`, `memory_export`) as compatibility aliases in tool-call parsing, persona/tool filters, and approval allowlists.

### Automation

Cron jobs are managed through the gateway API/CLI cron engine, not chat tools. The former `cron_*` chat tool stubs were removed because they were not wired to the real scheduler.

### Development

| Tool | Name | Description |
|------|------|-------------|
| `ShellTool` | `shell` | Run workspace commands synchronously on host or Linux |
| `BackgroundRunTool` | `background_run` | Start a host/Linux command and immediately return a job ID |
| `LinuxExecTool` | `linux_exec` | Compatibility alias for `shell` with `backend=linux` |
| `RuntimeStatusTool` | `runtime_status` | Check Linux runtime readiness and the bundled tools and versions listed by its active manifest (e.g. Python, Node.js, Git) |
| `PluginTool` | `plugin` | Plugin actions via `action`: `list` manifests, `create` scaffolds and hot-reloads, `validate` checks manifest/entrypoint/CETP handshake |
| `BackgroundStatusTool` | `background_status` | Read job state, exit code, and bounded stdout/stderr |
| `BackgroundCancelTool` | `background_cancel` | Cancel a queued or running command and wait for it to stop |
| `GitOperationsTool` | `git_operations` | Git operations |
| `PdfReadTool` | `pdf_read` | Read PDF files |

`content_search` and `git_operations` probe for their external executables (`rg`/`grep`, `git`) through the platform capability adapter. When no executable is available the tool returns a clear error and is omitted from the built-in registry. `shell` and `background_run` share one command runner and accept `backend`,
`timeout_secs`, and `max_output_bytes`. Backend ids come from the `CommandExecutor` adapters registered in the active `CommandRuntime`; the schema's `backend` enum and description are generated dynamically. The default backend is `host` (the native workspace shell); `android` is accepted as a legacy alias for `host` but is not advertised in schemas. `linux` uses the
installed tawcroot/PRoot runtime when that adapter is registered; it prefers tawcroot and falls back to PRoot only when the launcher cannot start. If the runtime is not ready, it returns an error instead of falling back to the host shell.
Existing command-only calls retain host behavior. `linux_exec` remains a fixed
Linux compatibility alias; new callers should use `shell` with `backend=linux`. Command protocol/trait definitions live in `command.rs`; host/Linux implementations are platform adapters (see [Platform adapters](platform.md)).
`eval_javascript` continues to use embedded QuickJS.

Synchronous calls default to 30 seconds, with a maximum of 300 seconds. The legacy
`linux_exec` alias keeps its 60-second default. Background jobs default to 300
seconds and allow up to 3600 seconds. Each output stream retains 1 MiB by default,
configurable from 1024 bytes to 4 MiB. Waiting for shared Linux execution capacity
counts against the timeout and can be cancelled. Running PRoot tasks receive
SIGQUIT to stop tracees before the remaining process group is cleaned up.
Before executing PRoot, the child restores SIGQUIT handling and unblocks that
signal so ART's inherited mask cannot suppress cancellation. Device regression
also covers tracees in detached process groups.

Background commands share a process-local queue with at most two running and 16
queued jobs. File-backed configurations persist results; after restart, former
active jobs are marked interrupted and never replayed. Completed history is
pruned on access and transitions to 24 hours, 64 entries and 16 MiB total output.
Omit `job_id` from `background_status` to list metadata and the active count.
Status snapshots and completion events include
the actual `backend`; `background_status` and `background_cancel` work for both.
The same command allowlist and sensitive-path policy applies to synchronous and
background commands. All Linux callers
share a maximum of two concurrent executions.

For example, call `shell` to run Python synchronously:

```json
{"backend":"linux","command":"python3 report.py","timeout_secs":60}
```

Call `background_run` for a longer task, then query or cancel its `job_id`:

```json
{"backend":"linux","command":"node process.js","timeout_secs":1800}
```

### Media

| Tool | Name | Description |
|------|------|-------------|
| `MediaReadTool` | `media_read` | Paginate an admitted text document by `media_id`; Unicode code-point offsets, zero-based and end-exclusive |
| `ReadImageTool` | `read_image` | Admit a workspace image (png/jpeg/webp/gif) into session media and return its `media_id` |

Both obtain the session-bound admitter through `ToolContext::media_admitter()`; without media persistence they return a clear error and never read server-local paths. `media_read` takes `media_id` (required), `start` (default 0) and `count` (default 8000, max 200000), returning `content`, `start`, `next`, `eof`, `total_chars`. The client remote tool `media_present` emits presentation v2 `media` / `file` blocks from `media_ids`. Protocol and limits are in [Media (media v2)](media.md).

### Utilities

| Tool | Name | Description |
|------|------|-------------|
| `CalculatorTool` | `calculator` | Math calculations (25+ functions) |
| `JavaScriptTool` | `eval_javascript` | Sandboxed QuickJS ES2020 evaluation with bounded execution and output |
| `KnowledgeTool` | `knowledge` | Manually capture entities and evidence, search entities or one-hop relations, relate entities, and count the visible graph |
| `AskUserTool` | `ask_user` | Request confirmation, a selection, or short text from the current user |
| `TodoWriteTool` | `todo_write` | Maintain the conversation's user-visible task list via complete replacement |
| `BackupTool` | `backup` | Backup management |

`ask_user` supports `confirm`, `single_select`, `multi_select`, and `text` questions. Gateway requests are bound to the session, turn, and tool-call IDs; only the first valid response is accepted. Pending questions expire after five minutes and are cancelled with their agent turn. The tool rejects prompts for passwords, API keys, access tokens, and payment information. Interactive CLI chat uses terminal input, while non-interactive callers receive `interaction_unavailable`.

`todo_write` accepts a complete `todos` array: at most 30 items, each with non-empty `content` up to 200 Unicode scalar values and `status` `pending`, `in_progress`, or `completed`. An empty array clears the list. The tool is stateless and returns only a short count summary; it never echoes the list. Clients fold successful calls from the existing tool-call timeline into the task bar above the composer, keeping the list after a turn ends and clearing it when the next user turn starts. No system-prompt or per-turn context injection is used.

> `LlmTaskTool` (`llm_task`) and `ModelRoutingConfigTool` (`model_routing_config`) are placeholder stubs whose `execute()` paths always fail, so the registry intentionally does not register them ([registry.rs](https://github.com/lzx1413/clawseed/blob/main/crates/clawseed-tools/src/registry.rs) comment: "intentionally NOT registered… so the model never sees capabilities it cannot use"). They will be registered once real implementations land.

`csv_process` supports `inspect`, `read`, `query`, `write`, and `append` operations. Reads and queries use workspace-relative paths, UTF-8 (optionally with a BOM), quoted fields, embedded newlines, configurable single-character delimiters, and pagination. `query` also supports column selection, multiple filters, and sorting. `write` accepts `headers` and array or object `rows` and replaces the file; `append` reads the existing header and adds array or object `rows` to the end of the file. Both write operations remain inside the workspace and use atomic replacement with process-local serialization. Input files are limited to 20 MiB and 200,000 records; each call returns at most 1,000 rows and 1 MiB of JSON.

## Registration Mechanism

All tools are registered through the `all_tools()` function:

```rust
pub fn all_tools(workspace_dir: PathBuf, config: &Config, memory: Arc<dyn Memory>) -> Vec<Box<dyn Tool>>
```

> **Note:** `crates/clawseed-agent/src/tools.rs` contains a transitional `all_tools_with_runtime()` function with a bloated signature (16 parameters, most unused). It delegates to the real `all_tools()` here. The agent crate's `tools.rs` is a stub/re-export layer — the actual implementation lives in this crate.

1. Instantiate all built-in tools
2. Filter based on configuration
   - `http_request` — only when `config.http_request.enabled` is true
   - `web_fetch` — only when `config.web_fetch.enabled` is true
   - `web_search` — only when `config.web_search.enabled` is true
   - `skill` / `skill_create` — only when `config.skills.enabled` is true
3. Conditionally-enabled tools can be configured with domain allowlists, etc.
4. Returns `Vec<Box<dyn Tool>>`

## Tool Implementation Patterns

### Basic Structure

```rust
pub struct MyTool;

impl MyTool {
    pub fn new() -> Self { Self }
}

#[async_trait]
impl Tool for MyTool {
    fn name(&self) -> &str { "my_tool" }
    fn description(&self) -> &str { "Does something useful" }
    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "param": { "type": "string", "description": "Parameter description" }
            },
            "required": ["param"]
        })
    }
    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        // implementation
    }
}
```

### Key Patterns

1. **Stateless struct** — Tools are singletons; state managed via `Arc<Mutex<T>>`
2. **Parameter extraction** — Extract from JSON Value using `.and_then()` chains
3. **Path policy** — File tools resolve paths through `resolve_tool_path`: relative paths are based on the session workspace, absolute paths must land inside the workspace or an allowed root, and writes additionally require a writable root; canonicalize prevents traversal and symlink bypasses
4. **Constructor injection** — Tools that need dependencies (Memory, etc.) receive them via `new(Arc<dyn Memory>)`
5. **Error returns** — All errors wrapped in `ToolResult { success: false, error: Some(...) }`, never panic

### Path Safety Pattern

File tools (`file_read`, `file_write`, `file_edit`, `csv_process`, `pdf_read`, `content_search`, `glob_search`) all call `util_helpers::resolve_tool_path`:

```rust
let path = resolve_tool_path(
    ctx.workspace_dir(),      // Session cwd (the anchor when unbound)
    ctx.allowed_roots(),      // Extra readable roots
    ctx.writable_roots(),     // Extra writable roots
    requested_path,
    PathAccess::Write,        // or PathAccess::Read
)?;
```

- Relative paths keep the existing workspace semantics; `..` traversal is rejected.
- Absolute paths must canonicalize inside the workspace or `allowed_roots`; writes additionally require the workspace or `writable_roots`, otherwise `Path ... is not writable`.
- Paths that do not exist yet use `canonicalize_lenient`: canonicalize the nearest existing ancestor, then append the remaining components, rejecting any `..` among them.
- `csv_process` treats append as a write; `content_search`'s default `"."` canonicalizes the session workspace directly.
- `glob_search` takes a glob pattern: for absolute patterns the literal directory prefix before the first wildcard component is split off, resolved through `resolve_tool_path(Read)`, then joined back with the remaining glob.
- `git_operations` uses the execution-time `ctx.workspace_dir()` (`resolve_working_dir_in`) rather than a directory captured at construction.

### Anchor and External Mounts

- `skill_create` / `plugin` action `create` (including `list`) explicitly use `ctx.home_dir()` so skills and plugins are written to the internal anchor, never a session directory; plugin tools keep the anchor as their workspace.
- `linux_exec`, `command`, `background` and the plugin client take extra `-b host:guest` mounts from `ctx.bind_mounts()` (both the main path and the PRoot fallback), skipping non-existent hosts and the reserved guests (`/workspace`, `/tmp`, `/plugin`, `/dev`, `/proc`, `/system`, `/apex`).
- **shell / `linux_exec` is not a sandbox**: cwd and mounts only describe exposure; real write constraints live in the file-tool layer.

Full semantics in [Workspaces and path policy](workspaces.md).

### Constructor Injection Pattern

```rust
pub struct MemoryStoreTool {
    memory: Arc<dyn Memory>,
}

impl MemoryStoreTool {
    pub fn new(memory: Arc<dyn Memory>) -> Self {
        Self { memory }
    }
}

#[async_trait]
impl Tool for MemoryStoreTool {
    async fn execute(&self, args: Value, _ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        // Use injected memory directly
        self.memory.store("key", &value, MemoryCategory::Core, None).await?;
        Ok(ToolResult { success: true, output: result, error: None })
    }
}
```

## Profile Management Tools

When the profile store is enabled, the registry adds `user_profile_search`, `user_profile_change_plan`, `user_profile_apply_plan`, and `user_profile_undo`. Search is read-only. Mutations first return a structured `ContentBlock::Profile` preview with before/after values and confirmation actions; apply checks identity, version, TTL, item limit, and single-use state. Successful apply returns an undo operation ID.

These tools never accept `user_id` as a model-controlled argument. They read the authenticated `UserContext` from `ToolContext`. The structured presentation is client-facing only; plain `ToolResult.output` remains the model-facing result.
