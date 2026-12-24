# clawseed-gateway — HTTP/WebSocket Gateway

## Overview

`clawseed-gateway` is built on the Axum framework, providing HTTP/REST and WebSocket endpoints. It serves as the entry point for external clients to interact with the agent. It also handles remote tool bridging — wrapping client-registered tools as `RemoteTool` instances.

## Architecture

```
┌──────────────────────────────────────────────────┐
│                   Gateway                         │
│                                                   │
│  ┌────────────┐  ┌────────────┐  ┌────────────┐ │
│  │  REST API  │  │  WebSocket │  │  Static    │ │
│  │  (api.rs)  │  │  (ws.rs)   │  │  Files     │ │
│  └─────┬──────┘  └─────┬──────┘  └────────────┘ │
│        │               │                         │
│  ┌─────┴───────────────┴──────────────────────┐ │
│  │           Middleware Layer                   │ │
│  │  CORS · Body limit (64KB) · Timeout (300s) │ │
│  │  Tracing · Rate limiting · Auth             │ │
│  └─────────────────────────────────────────────┘ │
│                                                   │
│  ┌─────────────────────────────────────────────┐ │
│  │           Session Storage                    │ │
│  │  SQLite (session_sqlite.rs)                  │ │
│  │  In-memory queue (session_queue.rs, backup) │ │
│  └─────────────────────────────────────────────┘ │
│                                                   │
│  ┌─────────────────────────────────────────────┐ │
│  │           Remote Tool Bridge                 │ │
│  │  RemoteTool (remote_tool.rs)                 │ │
│  └─────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────┘
```

## Core Modules

### ws.rs — WebSocket Endpoint

The primary communication channel, supporting the following message types:

Each WebSocket connection creates its own Agent via `Agent::from_config_with_shared_components_and_sources()`, reusing the shared provider, memory, observer, model, temperature, and BuiltIn tool instances from `AppState` while preserving each tool's source metadata (`SharedToolBundle`). Per-connection components (hooks, dispatcher, skill index) are still created fresh; BuiltIn tools reuse shared `Arc<dyn Tool>` instances registered via `register_all_arc()`. Plugin hot reload (`POST /api/plugins/reload` or the `plugin` create action hook) rebuilds the shared bundle and bumps `tools_epoch`; established connections refresh plugin tools at their next turn boundary (`refresh_plugin_tools`), leaving BuiltIn/MCP/Remote tools untouched. See [Architecture Overview](../architecture.md) for the runtime init chain.

**Client → Server**:
- `{"type": "message", "content": "..."}` — Send a chat message; optional `request_id` (idempotency) and `mode` (`now` / `steer` / `queue` / `interrupt`). Idle sends start a turn; while running, `steer` joins the next step, `queue` waits for the next turn, and `interrupt` stops the current turn and handles this prompt first; legacy clients without `mode` still get `SESSION_BUSY` while running
- `{"type": "queue_update", "item_id": "...", "action": {"kind": "remove" | "steer"}}` — Withdraw a waiting prompt or move a queued prompt to steering
- `{"type": "register_tools", "tools": [...]}` — Register client tools
- `{"type": "tool_result", "call_id": "...", "output": "..."}` — Return tool execution result
- `{"type": "tool_error", "call_id": "...", "error": "..."}` — Return tool execution error

**Server → Client**:
- `session_start` — Session started (includes `workspace_id`, `cwd`, `workspace_title`; see [Workspaces and path policy](workspaces.md))
- `message_ack` — Send acknowledgement (`request_id`, `item_id`, `status`: `started` / `queued` / `steered` / `stopping` / `failed`)
- `queue_updated` — Session inbox snapshot (`next-step` steering and `next-turn` queued prompts); `session_snapshot` also carries `inbox`
- `queue_update_ack` — Queue action acknowledgement
- `user_message_injected` — A queued/steering prompt entered the current or next turn (raw text lets clients clear their waiting bubble)
- `chunk` — Streaming text chunk
- `thinking` — Agent thinking process
- `tool_call` — Tool call notification
- `tool_call_request` — Request client to execute a remote tool
- `done` — Turn completed (carries provider token metrics when reported)
- `result_acknowledged` — Result received acknowledgment
- `aborted` — Turn aborted; if queued prompts exist, the gateway starts the next one automatically
- `error` — Error notification

The chat input inbox lives in the `SessionActor` in memory (`gateway.inbox_max_depth`, default 16). A completed or user-aborted turn starts the queue head; a failed turn pauses the queue. The inbox is not persisted, so waiting prompts are lost on gateway restart. Steering prompts are appended as new user messages at Agent step boundaries (after a tool batch) without modifying the system prompt or history prefix.

`session_start` also carries `context_window_tokens` (the effective context
window for the selected model/channel used by compaction). Clients use it to
show context pressure; absence or `null` means an older gateway or no configured
window.

Connection query parameters are `?session_id=&workspace_id=&cwd=&name=&persona=`. On first connect, `workspace_id` (remote clients) or `cwd` (local/embedded clients) binds the session's tool working directory to a workspace. The binding is write-once: on resume the stored `cwd` wins and different query values are ignored; if the bound directory was deleted the connection fails with `WORKSPACE_NOT_FOUND` instead of falling back to another directory. The internal data anchor never follows the session cwd.

### api.rs — REST Endpoints

`api.rs` is the stable REST API facade. It retains bearer-token authentication,
shared entry points, and handler re-exports. Implementations live under `api/` and
are grouped by configuration, identity and personas, providers, skills, cron,
integrations, memory and user profiles, sessions, system status, and hooks. Domain
request DTOs and sensitive-config restoration stay with their handlers, while
`api/tests/` shares common fixtures and groups regression tests by domain. Routes
continue to reference `api::handle_*`, so the split does not change HTTP paths,
request/response shapes, or authentication behavior.

#### System
- `GET /health` — Health check
- `GET /api/doctor` — System diagnostics (tool count, memory health, etc.)
- `GET /api/cost` — Token cost metrics

#### Tools & Skills
- `GET /api/tools` — List registered tools (via `tool_registry.tool_specs()`)
- `GET /api/cli-tools` — List available CLI tools
- `POST /api/skills/reload` — Re-read skill index from disk without restarting (returns `{ ok, skills_count }`)
- `POST /api/plugins/reload` — Hot-reload plugins: stop resident sessions, rebuild the plugin tool registry; live conversations refresh at their next turn. Optional body `{"admit_to":["persona"]}` admits loaded tools (unknown persona returns 400). Returns `{ status, loaded_plugins, registered_tools, admitted, stopped_sessions }`

#### MCP
- `GET /api/mcp/servers` — List configured MCP servers with connection state (`connected` / `failed` / `disabled`), tool count, sanitized `last_error`, and configured `env`/`headers` **names** (values are never returned)
- `POST /api/mcp/servers` — Add one server (`name`, `transport`, stdio `command/args/env/cwd` or `streamable-http` `url/headers`, timeout, `fail_on_startup_error`), persist config, and connect; adding an enabled server enables `[mcp]`
- `PUT /api/mcp/servers/{name}` — Update provided fields (omitted `env`/`headers` keep stored values); persist and reconnect. Error codes: `invalid-config`, `duplicate-name`, `not-found`, `write-failed`, `connect-failed`
- `DELETE /api/mcp/servers/{name}` — Remove config and disconnect its tools
- `POST /api/mcp/servers/{name}/reconnect` — Reconnect only this server and report its status
- `POST /api/mcp/reload` — Reconnect all configured MCP servers
- `PATCH /api/mcp/servers/{name}/tools` — Body `{"tool":"mcp__<server>__<tool>","enabled":bool}`; toggles one MCP tool through `agent.mcp_tool_filters` (`!tool` negation) and applies it to new and live sessions at the next turn boundary
- `PUT /api/mcp/servers/{name}/tool-filters` — Body `{"filters":["pattern","!excluded"]}`; replaces raw per-server filter patterns
- `GET /api/mcp/servers/{name}/resources` — List resources and resource templates exposed by the server (requires the `resources` capability)
- `POST /api/mcp/servers/{name}/resources/read` — Body `{"uri":"..."}`; returns a bounded preview (`text` limited to 64 KiB, binary blobs reported as `blob_bytes` without base64)
- `GET /api/mcp/servers/{name}/prompts` — List prompts and their arguments (requires the `prompts` capability)
- `POST /api/mcp/servers/{name}/prompts/get` — Body `{"name":"...","arguments":{...}}`; returns rendered prompt messages as bounded text

Server views also report `tools` (`name`, `description`, `enabled`), `tool_filters`, `supports_resources`, and `supports_prompts`. MCP tool definitions are part of the static tool prefix: reloads affect new connections, while existing sessions keep their previous MCP tool generation. `/api/tools` lists MCP tools with `source_type: "mcp"` and `source` set to the server name.

#### Sessions
- `GET /api/sessions` — List all sessions
- `GET /api/sessions/running` — Get running sessions
- `GET /api/sessions/{id}/messages` — Get session messages
- `GET /api/sessions/{id}/state` — Get session state
- `PUT /api/sessions/{id}` — Rename session
- `DELETE /api/sessions/{id}` — Delete session (tombstone transaction, supports `?purge_memory=true`)
- `POST /api/sessions/{id}/abort` — Abort running session

Session deletion runs in a fixed order: write the tombstone → cancel the running turn → wait for the session actor queue → purge messages/persona binding/compaction (optionally the session's long-term memory) → reclaim orphaned images. After the tombstone is written every write is rejected (`SESSION_DELETING`), repeated deletes are idempotent, and a turn that does not exit in time returns 409 `SESSION_BUSY` with the tombstone retained for retry. Long-term memory is kept by default and only purged with `?purge_memory=true`. See [Workspaces and path policy](workspaces.md).

#### Workspaces & Directories
- `GET /api/workspaces` — List registered workspaces (default anchor entry first)
- `POST /api/workspaces` — Register a directory `{"path","title"?}`; canonical duplicates return the existing entry
- `PATCH /api/workspaces/{id}` — Rename (title only; path is immutable)
- `DELETE /api/workspaces/{id}` — Unregister (files and session bindings untouched; the default entry cannot be removed)
- `GET /api/workspaces/{id}/sessions` — Sessions in that workspace; the default workspace also includes legacy sessions without a binding
- `GET /api/directories?path=` — Directory picker browsing; directories only, sorted by name, capped at 500 entries

Registration, `?cwd=` and directory browsing are all constrained by the `gateway.workspace_roots` allowlist (the anchor is always allowed); internal state directories `gateway/`, `memory/`, `user_model/`, `cron/` are always rejected. Error codes: `WORKSPACE_INVALID`(400), `WORKSPACE_FORBIDDEN`(403), `WORKSPACE_NOT_FOUND`(404), `WORKSPACE_CONFLICT`(400). Full contract in [Workspaces and path policy](workspaces.md).

#### Memory
- `GET /api/memory` — List memories
- `POST /api/memory` — Store new memory
- `DELETE /api/memory/{key}` — Delete memory
- `POST /api/memory/organize` — Run local maintenance on persisted memories (organize)
- `POST /api/memory/embeddings/repair` — Start background re-embedding of memories whose vectors are missing or version-mismatched; returns a progress snapshot (`state/processed/total/failed/pending/error`)
- `GET /api/status` — Includes `memory.embedding_repair` progress plus `memory.semantic_search_status` and embedding configuration

#### User Profile
- `GET /api/users/me/profile` — Get the authenticated local user's profile
- `POST /api/users/me/profile` — Create or replace a profile key
- `PATCH /api/users/me/profile/items/{id}` — Update a profile item or set `status` to `rejected`
- `DELETE /api/users/me/profile/items/{id}` — Delete a profile item
- `DELETE /api/users/me/profile` — Delete all profile items
- `PUT /api/users/me/profile/import` — Atomically import profile items with `replace`, `merge`, or `append`
- `POST /api/users/me/profile/search` — Read-only profile search and summary input
- `POST /api/users/me/profile/change-plans` — Create a versioned, expiring change preview
- `POST /api/users/me/profile/change-plans/{id}/apply` — Apply a plan once
- `POST /api/users/me/profile/operations/{id}/undo` — Undo a retained operation
- `POST /api/users/me/knowledge/forget-plans` — Preview exact and possible profile/memory matches
- `POST /api/users/me/knowledge/forget-plans/{id}/apply` — Apply an explicit cross-store forget plan
- `GET /api/users/me/knowledge/legacy-report` — Read-only profile/Core duplicate report

Memory endpoints accept `namespace` or `persona` query fields. The default view combines the configured private namespace and `public`; an arbitrary unconfigured namespace is rejected with 403. Cross-store forget plans use a local operation journal. An interrupted `applying` operation is retried from its snapshots, memory deletion is compensated on failure, and profile deletion is the final atomic commit.

Profile plans are bound to the authenticated local user, expected profile version, TTL, and single-use state. Version conflicts return 409 and expired plans return 410.

The current local gateway maps authenticated connections to the stable `owner`
principal. Session ownership is bound on first use and cannot be reassigned.
Rejecting an inferred item preserves its provenance and prevents automatic inference
from replacing the same key. Editing an item makes it explicit and active.
Imported items use the `imported` source while retaining their confidence, status,
evidence session, and expiration metadata.

#### Knowledge Graph
- `POST /api/users/me/knowledge` — Manually capture entities and evidence
- `POST /api/users/me/knowledge/search` — Search entities
- `POST /api/users/me/knowledge/relate` — Relate entities
- `GET /api/users/me/knowledge/stats` — Visible-graph statistics
- `GET /api/users/me/knowledge/entities/{entity_id}/relations` — Expand an entity's one-hop relations
- `GET /api/users/me/knowledge/evidence/{evidence_id}` — Read one evidence record
- `GET /api/users/me/knowledge/outbox` — Outbox record statistics

#### Cron Jobs
- `GET /api/cron` — List jobs
- `POST /api/cron` — Add job
- `PATCH /api/cron/{id}` — Update job
- `DELETE /api/cron/{id}` — Delete job
- `GET /api/cron/{id}/runs` — Job execution history
- `GET /api/cron/settings` — Cron settings
- `PATCH /api/cron/settings` — Update cron settings

#### Personality & Configuration
- `GET /api/personality` — Read personality files (SOUL.md, etc.) from workspace
- `PUT /api/personality` — Write personality files (allowlist-validated)
- `GET /api/config` — Get TOML configuration
- `PUT /api/config` — Update configuration (returns warning: provider/model/memory changes require gateway restart)
- `GET /api/provider/models` — Proxy fetch available models using configured API key
- `GET /api/personas` — List personas (named agent clones)
- `GET /api/personas/{name}` — Read one persona
- `PUT /api/personas/{name}` — Create or update a persona (preserves the existing API key; optional `max_tool_iterations` overrides the global tool loop limit, `null`/omitted inherits the global default 25, `0` returns 400, applies to new connections)
- `DELETE /api/personas/{name}` — Delete a persona

#### Webhook
- `POST /webhook` — Webhook ingestion (persists messages to session store, returns session_id)

### remote_tool.rs — Remote Tool Bridge

Wraps client-registered tools as `RemoteTool`, implementing the `Tool` trait. Remote tools follow a three-step registration flow:

1. **Register to shared registry** — `state.tool_registry.register_or_replace(tool, ToolSource::Remote { session })` so `/api/tools` reflects the tool globally
2. **Inject into per-connection Agent** — `agent.add_remote_tools(tools, session)` before processing each message
3. **Cleanup on disconnect** — `state.tool_registry.unregister_by_source(&ToolSource::Remote { session })`

This means the shared registry (`AppState.tool_registry`) and each agent's private registry (`Agent.tool_registry`) are separate instances. See the "Dual Tool Registry" section in [Architecture Overview](../architecture.md) for implications.

```rust
impl Tool for RemoteTool {
    fn name(&self) -> &str { &self.spec.name }
    fn description(&self) -> &str { &self.spec.description }
    fn parameters_schema(&self) -> Value { self.spec.parameters.clone() }

    async fn execute(&self, args: Value, _ctx: &dyn ToolContext) -> Result<ToolResult> {
        // 1. Generate call_id
        // 2. Send tool_call_request to client
        // 3. Wait for tool_result or tool_error (30s timeout)
        // 4. Return result
    }
}
```

**Note**: Remote tools do not use `ToolContext` (no access to server-side memory, security policy, etc.).

### Session Management

- `session_backend.rs` — `SessionBackend` trait
- `session_sqlite.rs` — SQLite persistence backend (default)
- `session_queue.rs` — In-memory queue backend (fallback)

The `sessions` table gains `workspace_id`, `cwd` and `deleted_at` plus the `idx_sessions_workspace` index through an additive migration; legacy sessions with a NULL `cwd` are treated as the default workspace. All lists and queries filter tombstones, and expired tombstones are physically removed by `cleanup_stale`. Asset GC joins carry `deleted_at IS NULL`, so a deleted session's assets are reclaimed while files referenced by live sessions are never removed.

### workspace_registry.rs — Workspace Registry

Persisted to `<anchor>/gateway/workspaces.json` (atomic writes: tmp + fsync + rename; a corrupt file is logged and rebuilt). Provides `ensure_default` / `set_anchor` / `create` / `rename` / `delete` and the `resolve_session_workspace` binding resolver. The plain `Workspace` type and path helpers live in `clawseed-config/src/workspace.rs`. After `PUT /api/config` changes `workspace_dir`, `set_anchor()` syncs the default entry. See [Workspaces and path policy](workspaces.md).

### Security and Rate Limiting

- `auth_rate_limit.rs` — Sliding window rate limiting (per IP/token)
- `tls.rs` — TLS/HTTPS support

### Static Files

- `static_files.rs` — Static asset serving

## Configuration Constants

| Constant | Value | Description |
|----------|-------|-------------|
| `MAX_BODY_SIZE` | 64KB | Request body size limit |
| `REQUEST_TIMEOUT_SECS` | 30 | Request timeout constant (fallback for `gateway_request_timeout_secs()`). The router timeout layer resolves `CLAWSEED_GATEWAY_TIMEOUT_SECS` env var > `[gateway] timeout_secs` config; the config default is 300s on all platforms |
| `REMOTE_TOOL_TIMEOUT_SECS` | 30s | Remote tool execution timeout |

## Media protocol (media v2)

With session persistence enabled, `session_start` advertises `media_v2`, `media_upload_stream`, `media_range`, `media_video` and `media_max_bytes`; `/api/status` exposes `plugin_media_supported` and a flat `image_model_support`. Absence means an older gateway. Establish a WebSocket session before uploading.

- `POST /api/sessions/{id}/media`: raw byte stream (not JSON or multipart); the display name travels in `X-Media-Name` and the declared MIME in `Content-Type`, both re-validated against the content. HTTP 201 returns a `MediaRef`.
- `GET /api/sessions/{id}/media`: list this session's media, returning `{"media": [...]}`.
- `GET /api/sessions/{id}/media/{media_id}`: authenticated byte read; `ETag` is the `sha256`, with `Range` support (`206` / `304` / `416`).
- `DELETE /api/sessions/{id}/media/{media_id}`: drop this session's reference, `204`.
- `GET /api/sessions/{id}/media/{media_id}/thumb`: thumbnail.
- `GET /api/sessions/{id}/workspace-media/{wm_id}`: read workspace snapshot bytes.
- WebSocket message: `{"type":"message","content":"","media_ids":["med_..."]}`. Media allows an empty text body.
- History entries include `media` (`MediaRef`); they never contain byte content.

All media operations use gateway authentication and check session ownership. The current gateway identifies authenticated clients as the local owner; it is not a multi-user identity service. Identity is a server-generated opaque id, so clients cannot address arbitrary paths, and an id from session A cannot be read through session B. Content is validated by its detected type; a declared MIME cannot bypass the per-kind ceiling.

Bytes live in a content-addressed blob store (`<sha256[0:2]>/<sha256>`); identity and references live in `gateway/sessions.db`. Unreferenced objects are collected LRU after a grace period; objects still referenced by a message are never collected. Session deletion is transactional and retains shared blobs. Full on-disk paths for the databases and blobs are in the "Runtime filesystem layout" section of [Workspaces and path policy](workspaces.md).

Storage, limits, error mapping, presentation v2 and the plugin media contract are in [Media (media v2)](media.md); client behavior is in [Android media](../android-file-attachments.md).
