# Workspaces and path policy

## Overview

One gateway process can serve several project directories (workspaces) at the same time. Each session binds its **tool working directory** to one of them, while internal data — memory, skills, personality files, the session database — always stays in the **anchor** directory `config.workspace_dir` and never migrates when sessions switch.

This is a cross-module topic covering `clawseed-config` (types and policy), `clawseed-gateway` (registry, API, session binding and deletion), `clawseed-agent` (dual workspace fields) and `clawseed-tools` (path resolution and Linux mounts).

## Three path layers

| Layer | Source | Used for | Changes per session |
|-------|--------|----------|---------------------|
| Anchor `workspace_dir` | `config.workspace_dir` | memory/, user_model/, gateway/sessions.db, SOUL.md, .clawseed/skills/, .clawseed/plugins/ | No |
| Session cwd `tool_workspace_dir` | The workspace bound to the session | Base for relative paths in file tools, git and shell | Yes (write-once) |
| External roots `extra_roots` / `writable_roots` | `[filesystem]` and env vars | Visible/writable directories outside the session workspace | No |

```
config.workspace_dir  (anchor, fixed)
├── gateway/ · memory/ · user_model/ · cron/                  ← internal state, cannot be a workspace
├── models/ · state/ · .clawseed/skills/ · .clawseed/plugins/  ← global, shared
├── SOUL.md and other personality files · MEMORY_SNAPSHOT.md   ← global, never follows the session
└── project-a/ · project-b/                                   ← can be registered as a workspace (session cwd)

[filesystem] extra_roots / writable_roots   ← roots outside the anchor (read-only by default)
```

The full on-disk layout is in the next section.

## Runtime filesystem layout

The layout inside the anchor is identical on every platform; only its outer location differs. Every path below can be checked against the code (source in parentheses).

### The anchor directory `config.workspace_dir`

```
<anchor>/
├── SOUL.md                    personality file, optional (personality.rs)
├── MEMORY_SNAPSHOT.md         memory snapshot, cold-boot hydration when brain.db is missing (snapshot.rs)
├── gateway/                   ← internal state
│   ├── sessions.db            sessions / messages / presentations / metrics / timelines
│   └── workspaces.json        workspace registry (workspace_registry.rs)
├── media/                     media v2 store (media.rs; [media].blob_dir overrides)
│   ├── blobs/<xx>/<sha256>    content-addressed media bytes and thumbnails
│   └── tmp/<session>/         streaming upload temporary files
├── memory/                    ← internal state
│   ├── brain.db               long-term memory
│   ├── knowledge.db           knowledge base (knowledge.rs)
│   └── memory_maintenance_state.json   memory maintenance watermark (memory_maintenance.rs)
├── user_model/                ← internal state
│   └── profiles.db            user profile store (user_profile.rs)
├── cron/                      ← internal state
│   └── jobs.db                scheduled jobs (cron/store.rs)
├── models/<model_name>/       local embedding model cache (model_cache.rs, embeddings.rs)
├── state/
│   └── memory_hygiene_state.json       memory hygiene watermark (hygiene.rs)
├── .clawseed/
│   ├── skills/<name>/         skills (skill_create.rs uses ctx.home_dir())
│   └── plugins/<id>/          CETP plugins (plugin_create.rs)
└── <project dirs>/            ← can be registered as a workspace (session cwd)
```

Notes:

- The registry-level internal-state denylist contains only `gateway/`, `memory/`, `user_model/` and `cron/` (`is_internal_state_path`). `models/`, `state/` and `.clawseed/` are **not** in that denylist.
- All SQLite databases run in WAL mode and come with `-shm` / `-wal` sidecar files; backups and migrations must take them along.
- Directories are created on demand: `cron/` may be absent without scheduled jobs, `models/` is absent until an embedding model is downloaded, and `media/blobs` appears when media v2 stores its first object (`gateway/images/` from the retired image-asset pipeline is no longer used).
- Personality files are all optional and only loaded when present. `personality.rs` recognizes `SOUL.md`, `IDENTITY.md`, `USER.md`, `AGENTS.md`, `TOOLS.md`, `HEARTBEAT.md`, `BOOTSTRAP.md` and `MEMORY.md`.

### Outer location: desktop/server vs Android

| Platform | Config directory | Default anchor |
|---|---|---|
| Desktop / server | `$CLAWSEED_CONFIG_DIR` → `~/.clawseed/` → `./` (see [config](config.md)) | Set explicitly via `workspace_dir` |
| Android | `<filesDir>/.clawseed/` (`GatewayConfigManager.configDir()`) | `<filesDir>/.clawseed/workspace`, created and written into the config on first launch |

Android points `HOME`, `XDG_CONFIG_HOME` and `XDG_DATA_HOME` at `filesDir` (`EmbeddedGateway.kt`), so the generic `~/.clawseed/clawseed.toml` lookup order resolves to `<filesDir>/.clawseed/clawseed.toml` on device.

`<filesDir>` = `/data/user/0/dev.clawseed.demo/files`. Observed layout:

```
<filesDir>/
├── .clawseed/
│   ├── clawseed.toml               gateway config
│   ├── api_key                     auth key file (when enabled)
│   ├── workspace/                  ← the anchor, i.e. the tree above
│   └── clawseed.background-jobs/   background job store and lock (registry.rs derives it from config_path)
├── chat-file-attachments/          original chat attachments (ChatFileAttachments.kt)
├── proot-runtime/                  Linux runtime (ProotRuntimeManager.kt, only after installation)
└── datastore/ · profileInstalled   AndroidX DataStore / ProfileInstaller artifacts
```

### Android external storage

| Host path | Guest mount | Condition |
|---|---|---|
| `/storage/emulated/0` | `/sdcard` | `phone_access=true` and `MANAGE_EXTERNAL_STORAGE` granted |
| `/storage/emulated/0/Android/data/dev.clawseed.demo/files` | `/external` | `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` (`getExternalFilesDir(null)`) exists; no grant needed |

Without the shared-storage grant only `/external` is available, and `/storage` is never mounted as a whole tree. See "External storage and Linux mounts" for mounts and path policy.

## Workspace registry

The runtime `WorkspaceRegistry` (`crates/clawseed-gateway/src/workspace_registry.rs`) persists to `<anchor>/gateway/workspaces.json`; the plain `Workspace` type and path helpers live in `clawseed-config/src/workspace.rs`.

```json
{
  "version": 1,
  "workspaces": [
    {
      "id": "ws_<uuid>",
      "path": "/abs/canonical/dir",
      "title": "Project A",
      "created_at": "2026-12-11T08:00:00+00:00",
      "updated_at": "2026-12-11T08:00:00+00:00"
    }
  ]
}
```

Rules:

- The file is created when missing and always contains the anchor as the **default entry**, listed first. Reopening never duplicates it.
- Writes are atomic: tmp file + `sync_all` + `rename`. A corrupt file is logged and rebuilt (default entry only) instead of failing startup.
- `path` must be an existing directory, canonicalized at registration (symlinks resolved) and immutable afterwards. `title` may repeat and may be renamed (empty after trim is rejected).
- Registering a duplicate canonical path returns the **existing entry** rather than a new id.
- The default (anchor) entry cannot be unregistered. Unregistering a regular entry only removes the registration; files on disk and session bindings are untouched.
- Registration is constrained by the `gateway.workspace_roots` allowlist, and internal state directories (`gateway/`, `memory/`, `user_model/`, `cron/` and anything beneath them) are always rejected.
- After `PUT /api/config` changes `workspace_dir`, `set_anchor()` syncs the default entry instead of keeping the startup value.

Effective roots (`effective_workspace_roots()`) = the anchor plus the entries of `gateway.workspace_roots` that exist (deduplicated). The anchor is always included, so an empty allowlist means "anchor only".

## API contract

| Method and path | Request | Response |
|---|---|---|
| `GET /api/workspaces` | — | `{"workspaces":[{id,path,title,created_at,updated_at}]}`, default first |
| `POST /api/workspaces` | `{"path":"/abs/dir","title":"optional"}` | `{"workspace":{...}}`; canonical duplicates return the existing entry |
| `PATCH /api/workspaces/{id}` | `{"title":"New title"}` | `{"workspace":{...}}` |
| `DELETE /api/workspaces/{id}` | — | `{"deleted":true}` (unregister only) |
| `GET /api/workspaces/{id}/sessions` | — | `{"sessions":[...]}`, same shape as `/api/sessions` |
| `GET /api/directories?path=/abs` | — | `{"path","directories":[{"name","path"}]}` |
| `GET /api/sessions` | — | Entries gain optional `workspace_id`, `workspace_title`, `cwd` |
| `GET /ws/chat` | `?session_id=&workspace_id=&cwd=&name=&persona=` | `session_start` gains `workspace_id`, `cwd`, `workspace_title` |
| `POST /webhook` | Headers `X-Session-Id`, `X-Workspace-Id` | Unchanged contract |
| `DELETE /api/sessions/{id}` | `?purge_memory=false` | `{"deleted":true,"session_id"}` |

`GET /api/directories` returns directories only (no files), sorted by name, capped at 500 entries. Symlinks are resolved first and entries escaping the allowed roots are skipped. It backs the client directory picker and is constrained by the same allowlist.

The default workspace's session list also includes legacy sessions **without** a binding; other workspaces list only their own sessions.

Error codes:

| Code | HTTP | When |
|---|---|---|
| `WORKSPACE_INVALID` | 400 | Missing/empty path, path does not exist or is not a directory, empty title, deleting the default workspace |
| `WORKSPACE_FORBIDDEN` | 403 | Path outside the effective roots, or inside internal state |
| `WORKSPACE_NOT_FOUND` | 404 | Unknown workspace id; the bound directory no longer exists |
| `WORKSPACE_CONFLICT` | 400 | `workspace_id` and `cwd` disagree on first bind |
| `WORKSPACE_IO` | 500 | Registry read/write failure |
| `SESSION_NOT_FOUND` | 404 | Unknown session (including message reads of a deleted session) |
| `SESSION_BUSY` | 409 | A turn did not exit in time during deletion; the tombstone is retained so the client can retry |
| `SESSION_DELETING` | — | A write was rejected by the tombstone (backend error text) |

## Session binding semantics

Binding happens in `resolve_session_workspace()` when a WebSocket connection is established. It is not called when `session_id` is missing, so no dirty row is created.

- **Write-once**: the first bind stores `sessions.workspace_id` / `sessions.cwd`. On resume the **stored cwd wins** and different `workspace_id` / `cwd` query values are ignored.
- Three first-bind forms: `workspace_id` only (registry lookup); `cwd` only (must be inside the effective roots, picks up the registry id when registered); neither (falls back to the default anchor). Both given but disagreeing → `WORKSPACE_CONFLICT`.
- Remote clients submit `workspace_id` only; `cwd` exists for local/embedded compatibility.
- If the bound directory was deleted or moved, the connection fails with `WORKSPACE_NOT_FOUND` and does **not** fall back to another directory, which would silently mix data.
- Legacy sessions with a NULL `cwd` are treated as the default workspace; no migration is needed.
- After a successful bind, `Agent::set_tool_workspace_dir()` sets the session cwd and `session_start` reports `workspace_id`, `cwd` and `workspace_title`.

## Session deletion transaction

`DELETE /api/sessions/{id}` is a tombstone transaction; the order must not be rearranged:

1. **Write the tombstone** (`deleted_at`). Every later mutator goes through `ensure_not_deleted` and fails with `SESSION_DELETING`, so an in-flight turn cannot resurrect the session.
2. **Cancel the running turn**: fire the cancel token and cancel that turn's ask-user wait.
3. **Wait for the session actor queue** so no turn is mid-write. On timeout return 409 `SESSION_BUSY` with the tombstone retained for retry.
4. **Purge persisted data**: messages (cascading presentations/metrics/timelines), `session_personas`, `session_compactions`. With `?purge_memory=true`, also purge long-term memories scoped to the session (memory rows use the **raw session id**, without the `gw_` prefix). Long-term memory is kept by default.
5. **Reclaim orphaned images** via `cleanup_images()`.

Other semantics:

- Repeated deletes are idempotent (the tombstone stays, still `{"deleted":true}`); an unknown session returns 404 `SESSION_NOT_FOUND`.
- All session lists/queries filter tombstones; expired tombstones are physically removed by `cleanup_stale`.
- Asset GC is tombstone-aware: the joins in `collect_assets` and the `NOT EXISTS` in `collect_images` both carry `deleted_at IS NULL`, so a deleted session's assets become orphans and are reclaimed while files still referenced by live sessions are never removed.

## File-tool path policy

File tools resolve paths through `resolve_tool_path(workspace, allowed_roots, writable_roots, path, access)` (`crates/clawseed-tools/src/util_helpers.rs`), where `access` is `PathAccess::Read` or `Write`:

- **Relative paths** keep the existing workspace-only semantics (`resolve_existing_workspace_path` for reads, `resolve_workspace_write_path` for writes); `..` traversal is rejected.
- **Absolute paths** must canonicalize inside the session workspace or `allowed_roots`. Writes additionally require the workspace or a `writable_roots` entry, otherwise `Path ... is not writable`.
- Paths that do not exist yet use `canonicalize_lenient`: canonicalize the nearest existing ancestor, then append the remaining components, rejecting any `..` among them. Symlinks are resolved step by step so a link cannot bypass the containment check.

Tools wired up: `file_read`, `file_write`, `file_edit`, `csv_process` (append counts as a write), `pdf_read`, `content_search`, `glob_search`, `git_operations`.

Three special cases:

- `content_search` defaults `path` to `"."`, which canonicalizes the session workspace directly (the resolver rejects empty paths).
- `glob_search` takes a **glob pattern, not a path**. Relative patterns keep workspace semantics. For absolute patterns, `split_literal_prefix` splits off the literal directory prefix before the first wildcard component; that prefix goes through `resolve_tool_path(Read)` and the remaining glob is joined back. Result filtering extends to the workspace plus allowed roots, and output is relativized when possible, absolute otherwise.
- `git_operations` uses the **execution-time** `ctx.workspace_dir()` (`resolve_working_dir_in`) rather than a directory captured at construction.

## External storage and Linux mounts

```toml
[gateway]
# Roots clients may register/select as workspaces; anchor only by default
workspace_roots = ["/home/user/projects"]

[filesystem]
# Android: set after the user explicitly grants shared storage; ignored elsewhere
phone_access = false
# Additional readable roots, read-only by default
extra_roots = ["/sdcard/Download"]
# Subset of extra_roots where file tools may write
writable_roots = ["/sdcard/Download/ClawSeed"]
```

Environment overrides (path lists are `:`-separated):

| Variable | Effect |
|---|---|
| `CLAWSEED_GATEWAY_WORKSPACE_ROOTS` | Overrides `gateway.workspace_roots` |
| `CLAWSEED_FS_EXTRA_ROOTS` | Overrides `filesystem.extra_roots` |
| `CLAWSEED_FS_WRITABLE_ROOTS` | Overrides `filesystem.writable_roots` |
| `CLAWSEED_FS_PHONE_ACCESS` | `1`/`true` overrides Android adapter `phone_access` |
| `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` | Android app-private external dir (`getExternalFilesDir(null)`), mounted as `/external` |

`clawseed_config::workspace::filesystem_policy()` is the single computation entry shared by the agent and the gateway. It merges configured roots with additions from the active platform adapter and returns `(extra_roots, writable_roots, mounts)`:

- Configured roots are canonicalized and non-existent ones skipped; on desktop/server extra roots mount with `guest == host`.
- The Android `FilesystemAccessAdapter` reads `filesystem.phone_access` from the `[filesystem]` platform extension table (or `CLAWSEED_FS_PHONE_ACCESS`); when enabled and `/storage/emulated/0` exists, it joins both root lists and mounts as `/sdcard`.
- When `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` exists the Android adapter joins it to both root lists and mounts as `/external` (the fallback when shared storage is not granted).
- Mounts reach `linux_exec`, `command`, `background` and the plugin client through `ToolContext::bind_mounts()`; both the main path and the PRoot fallback append `-b host:guest`.
- Non-existent hosts and the seven reserved guests are skipped: `/workspace`, `/tmp`, `/plugin`, `/dev`, `/proc`, `/system`, `/apex`.

Android shared storage requires `MANAGE_EXTERNAL_STORAGE`, an explicit user grant. Without it only `/external` is mounted, `/sdcard` is absent and the UI says so. `/storage` is never mounted as a whole tree.

## Agent dual fields and the shared tool anchor

`Agent` holds both `workspace_dir` (anchor) and `tool_workspace_dir: Option<PathBuf>` (session cwd):

- `set_tool_workspace_dir()` sets the session cwd; `effective_tool_workspace()` returns the effective directory (falling back to the anchor when unset).
- The tool execution context is built with the effective directory and injects `home_dir()` (anchor), `allowed_roots()`, `writable_roots()` and `bind_mounts()`.
- Read paths for skills, knowledge, SOUL.md, identity and memory are **unchanged** and still use the anchor.
- `skill_create` / `plugin_create` (including `PluginListTool`) explicitly use `ctx.home_dir()` so skills and plugins are never written into a session directory; plugin tools keep the anchor as their workspace.
- The `WorkspaceSection` system prompt section shows the session cwd (the anchor when unbound).

## Compatibility and migration

- No existing files are migrated; the default workspace remains `config.workspace_dir`.
- The `sessions` table uses an additive migration for `workspace_id`, `cwd`, `deleted_at` plus the `idx_sessions_workspace` index; old databases keep all messages.
- `workspaces.json` is created when missing.
- Old clients that send no workspace parameters behave exactly as before (default anchor).

## Security boundaries and current limits

1. Path constraints for file tools live in the tool layer. `SecurityPolicy::from_config` still ignores the workspace; no path isolation is claimed in this iteration.
2. **shell / `linux_exec` is not a sandbox**: cwd and mounts only describe exposure, not a cwd jail. Real write constraints exist only in the file-tool layer.
3. External roots are read-only by default; writes require explicit `writable_roots`.
4. `POST /api/workspaces`, `?cwd=` and `/api/directories` are all constrained by `gateway.workspace_roots`.
5. Internal state directories cannot be registered as workspaces. **The file-tool internal-state denylist is deferred in this iteration** (its scope must weigh manual skill/plugin editing); today the check exists only at the registry layer. Access to the session DB and assets must go through session authentication.
6. Deletion writes the tombstone before purging so nothing can be written back mid-delete.

## Related tests

- `crates/clawseed-config/src/workspace.rs` — path helpers and `filesystem_policy`
- `crates/clawseed-gateway/src/workspace_registry.rs` — persistence, dedupe, root constraints, default-entry protection
- `crates/clawseed-gateway/src/api/tests/workspaces.rs` — workspace CRUD, directory browsing, write-once binding and error codes, idempotent deletion and rejected late writes
- `crates/clawseed-gateway/src/session_sqlite.rs` — write-once binding surviving reopen, tombstone filtering
- `crates/clawseed-tools/src/util_helpers.rs` and per-tool tests — traversal / symlink / read-only roots / out-of-root absolute paths
- `crates/clawseed-tools/tests/tool_integration.rs` — tool-level path policy regressions