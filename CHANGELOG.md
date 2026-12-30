# Changelog

## 2.5.3 — 2026-12-30

### 中文

#### Android 更新

- 新增以阿里云 OSS 为主、GitHub Releases 为兜底的更新分发：打 tag 构建时校验 tag、Gradle 与 APK 版本一致，生成只保留最新版本的 `update.json`（包含 OSS 下载地址、GitHub 备用地址、实际 APK 大小和对应 CHANGELOG 段落），上传版本化 APK 到阿里云 OSS，从 `dl.clawseed.top` 校验 HTTP 200、文件大小 / SHA-256 与 Range 206，发布包含 APK 与 `update.json` 的 GitHub Release，最后用配置的缓存头覆盖 OSS 上的 `update.json`。`workflow_dispatch` 仍仅用于构建。
- 更新检查改为并行请求 OSS 与 GitHub 两个 manifest（带短超时），选择版本更高者（同版本优先 OSS）；只有 GitHub 可达时切换备用下载地址；两者都失败或无效时才回退到 GitHub Releases API。下载器按 OSS → GitHub 顺序尝试，切换来源时丢弃不完整文件，并保留按 URL 的 Range / ETag 断点续传；已有的本地更新 JSON 通过默认空的 `fallbackDownloadUrl` 保持兼容。
- Android 应用更新至 `versionCode 35` / `versionName 2.5.3`。
- 修复 APK 工作流在 ossutil v1.7.19 下使用 v2 参数导致 OSS 上传失败的问题，改用兼容的 `--meta` 设置 `Content-Type` 与 `Cache-Control`。

#### Agent

- `read_image` 现在可以读取工具结果产生的会话图片 `media_id`，成功工具的结果可纳入模型可见媒体。原生 / XML 分发器会在工具结果后追加仅对未来请求可见的合成图像消息（每批最多 4 张，受大小限制）；缺失或已卸载的图片降级为元数据文本，Android 端会过滤内部 `[Tool result images]` 块。

#### 验证

- 工作区测试：2,084 项通过，0 跳过（`fmt`、`clippy -D warnings`、全特性 / 默认特性检查、release 构建、nextest）。
- Android 单元测试：`:sdk:core:test`、`:sdk:android:testDebugUnitTest`（共 128 项）与 `:app:testDebugUnitTest`（355 项）通过；`assembleRelease` 构建 `versionCode 35` / `versionName 2.5.3`（`SDK_VERSION 0.8.0`，本地未签名、CI 签名）。
- `node tools/build-oss-update.mjs` 从 `CHANGELOG.md` 生成 2.5.3 manifest 与发布说明；工作流 YAML 与 shell 校验通过。
- 提示词 / 缓存开销：未改动系统提示词或工具 schema。`read_image` 不增加稳态上下文 token，仅在显式调用后追加合成图像消息；Android 更新改动不增加模型可见 token，也不影响已缓存前缀。

### English

#### Android updates

- Added OSS-first update distribution with GitHub Releases as fallback: tag builds verify the tag, Gradle and APK version, generate a latest-only `update.json` (OSS download URL, GitHub fallback URL, actual APK size and the matching CHANGELOG section), upload the versioned APK to Aliyun OSS, verify HTTP 200, size/SHA-256 and Range 206 from `dl.clawseed.top`, publish the GitHub Release with the APK and `update.json`, and finally overwrite OSS `update.json` with the configured cache headers. `workflow_dispatch` remains build-only.
- Update checks now fetch OSS and GitHub manifests in parallel with short timeouts, choose the higher version (OSS wins ties), switch to the fallback URL when only GitHub is reachable, and fall back to the GitHub Releases API only when both manifests fail or are invalid. The downloader tries OSS then GitHub, discards partial files when switching sources, and keeps per-URL Range/ETag resume behavior. Existing stored update JSON remains compatible through a defaulted `fallbackDownloadUrl`.
- Updated the app to `versionCode` 35 / `versionName` 2.5.3.
- Fixed the APK workflow failing to upload to OSS under ossutil v1.7.19 because it used v2-only flags; switched to the compatible `--meta` option for `Content-Type` and `Cache-Control`.

#### Agent

- `read_image` can now inspect an existing session image `media_id` produced by tool results, opting successful tools into model-visible media. Native/XML dispatchers append a request-only synthetic vision message after tool results (at most 4 images per batch, bounded size); missing or offloaded blobs degrade to metadata text, and Android strips the internal `[Tool result images]` block.

#### Verification

- `CARGO_BUILD_JOBS=2 ./tools/ci-local.sh` passed all stages (fmt, clippy `-D warnings`, all-features and no-default-features checks, release build, 2,084 workspace tests passed, 0 skipped).
- Android `:sdk:core:test`, `:sdk:android:testDebugUnitTest` (128 tests combined) and `:app:testDebugUnitTest` (355 tests) passed; `assembleRelease` builds `versionCode` 35 / `versionName` 2.5.3 with `SDK_VERSION` 0.8.0 (unsigned locally, signed by CI).
- `node tools/build-oss-update.mjs` generated the 2.5.3 manifest and release notes from `CHANGELOG.md`; workflow YAML and shell blocks validated.
- Prompt/cache cost: no system prompt or tool schema changes. `read_image` adds zero steady-state context tokens and appends synthetic image messages only on explicit calls; the Android update changes add zero model-visible tokens and leave cached prefixes unchanged.

## 2.5.2 — 2026-12-29

### Session history management

- Added additive session metadata migrations for `archived_at`, `pinned_at`, and `task_bound`; legacy sessions default to active, unpinned, and non-task. `GET /api/sessions` (and workspace session lists) now expose `archived`, `pinned`, and `task_bound`; new `PATCH /api/sessions/{id}` partially updates `name`, `archived`, `pinned`, and `task_bound`, rejecting `archived=true` for task-bound sessions. Existing `PUT` rename and other session APIs are unchanged, and the database writes are non-destructive.
- Reworked Android chat history from persona-only sections to a single-select filter row (`All` / personas / `Scheduled tasks` / `Archived` last) plus pinned, collapsible per-task groups (collapsed by default), and time buckets (Today / Yesterday / Previous 7 days / Older). Legacy on-device pins migrate to the server-side `pinned` flag on load; persona options stay stable while switching filters.
- Scheduled-task sessions cannot be archived manually or by auto-archive. Android syncs task-bound session IDs to the gateway (`TaskSessionSync`) on startup, drawer load, task mutations, and after task-run connect, restoring previously archived task sessions; archive icons were added to session menus and bulk selection.
- Added `[gateway].session_auto_archive_hours` (default `0`, disabled). On gateway startup, after stale-session cleanup, inactive unpinned, unarchived, and non-task sessions are archived; archived sessions are exempt from the TTL cleanup sweep. Android Session Settings now offers an auto-archive days field alongside auto cleanup and shows both in the settings summary.
- Session pin/archive/task metadata is purely organizational and never enters the provider-visible prompt: steady-state context token cost is zero and the append-only prompt prefix/cache hit rate are unaffected.

### Fixes

- Preserved long streaming responses past the total request timeout (`fix(providers): preserve long streaming responses past total timeout`).
- Generated session titles with the active session model (`fix(gateway): generate session titles with the active session model`).
- Prevented torn embedding repair status snapshots in the SQLite memory store (`fix(memory): prevent torn embedding repair status snapshots`).

### Crates and docs

- Workspace and publishable crates remain at `0.8.0` (`SDK_VERSION` 0.8.0); Android app bumped to `versionCode` 34 / `versionName` 2.5.2.
- Updated the bundled Linux runtime Termux PRoot pin to 5.1.107.106 (runtime `r6`) with refreshed per-ABI SHA-256 hashes because Termux removed 5.1.107.105 from its rolling repository.
- Documented `session_auto_archive_hours` in the gateway configuration reference.

### Verification

- `./tools/ci-local.sh` (`fmt`, `clippy -D warnings`, all-features and no-default-features `check`, `build (release)`, `test`) passed; 2,075 workspace tests passed with 0 skipped.
- Android `:app:testDebugUnitTest`, `:sdk:core:test`, and `:sdk:embedded:test` passed.
- Emulator verification: filter chips and time/task grouping, pin/unpin, archive/restore, task-session archive rejection, `task_bound` sync, auto-archive setting persistence, and server PATCH rejection for task-bound sessions.
- arm64 release APK built locally with release signing, signature verified, and overwrite-installed on a physical device.

## 2.5.1 — 2026-12-25

### Breaking / behavior changes

- **Built-in tool defaults changed:** removed the six stub `cron_*` tools (`cron_add`, `cron_list`, `cron_remove`, `cron_run`, `cron_runs`, `cron_update`); moved `csv_process`, `eval_javascript`, `backup`, and `knowledge` behind `[tools] extras` (default `false` — set `extras = true` to restore them); merged memory write/admin tools into `memory` (`action`: store/update/forget/purge/export) and plugin tools into `plugin` (`action`: list/create/validate), keeping `memory_recall`, `plugin` (default-on), and `skill_create` registered. Legacy tool names, persona `allowed_tools`/`denied_tools` (action-scoped), approval allowlists, and skill permission names are mapped for compatibility. Default tool specs drop from 38 (~27.9 KB, ~7k estimated tokens) to ≤26 (budgeted ≤17 KB, ~3.5–4k estimated tokens); upgrading invalidates the cached tool prefix once, then keeps tool definitions static and deterministic.
- **Permission modes renamed:** replaced `AutonomyLevel::Supervised` with `none` / `readonly` / `full` (None prompts for every tool call, Read-only runs read-only calls directly and asks for approval on mutating/unknown calls, Full never prompts). Legacy `"supervised"` configs and payloads normalize to `readonly`. Personas also gain a per-persona `permission_mode` (`readonly` default).

### Permissions and tool approval

- Added a shared conservative read-only classifier for tools, argument-sensitive operations, and shell commands; read-only mode escalates mutating/unknown calls to the approval gate instead of blanket-rejecting them.
- Added gateway `ToolApprovalGate` over WebSocket (`approval_request`/`approval_response`/`approval_decided`/`approval_policy`), with allow-once / allow-session / reject, 300s timeout, session auto-approve, safe-tool allowlist, snapshot persistence, argument-aware policies, and Android approval prompt UI with auto-approve pill. Approval traffic is runtime control messaging only and adds zero prompt tokens.

### Chat, agent, and UI

- Added queued (`queue`), steered (`steer`), and interrupted (`now`/`interrupt`) prompts in a per-session gateway inbox with idempotent `request_id`s, WebSocket ack/queue/inbox events, safe-step steering injection (appended as normal tail user messages, prefix-cache safe), and an Android pending-prompt dock with long-press send modes, withdraw, and retry.
- Added stateless `todo_write` tool and an Android conversation todo dock above the composer (expandable, restored from history/snapshots, cleared on next user turn).
- Persona tool selections covering every live tool now save as `"*"` so newly added tools stay enabled.
- Rendered closed ```` ```html ```` / ```` ```svg ```` fences and `media_present` HTML/SVG files as sandboxed WebView preview cards (`ContentBlock::Web` presentation block, 256 KiB cap, HTTPS-only external resources, no JS bridge/file/DOM storage, source/copy/fullscreen actions). Previews are created only after streaming finishes and when visible, capped at 4 concurrent WebViews with bounded memory use.
- Simplified explanatory copy across settings, permission, persona, memory, MCP, and data-transfer screens in both locales.

### Fixes

- Preserved thinking blocks and original raw user text on failed turns (regenerate no longer replays injected context tails into user bubbles; enriched history `history_version` updated on failed turns).
- Fixed Android update checks to scan the releases list (so `windows-v*` releases cannot shadow Android ones), skip drafts/prereleases, retry failed checks promptly, and persist/restore update and download state.
- Fixed a `NullPointerException` crash opening Settings, About, or Memory Management caused by `SettingsViewModel` init order.

### Crates and docs

- Workspace and publishable crates remain at `0.8.0` (`SDK_VERSION` 0.8.0); crates.io `0.8.0` artifacts predate these post-0.8.0 changes. Updated app to `versionCode` 33 / `versionName` 2.5.1.
- Cleaned up completed plan docs and aligned skill, prompt-cache, memory, plugin, Android, and Windows documentation with the implementation.

### Verification

- `./tools/ci-local.sh` (`fmt`, `clippy -D warnings`, all-features and no-default-features `check`, `build (release)`, `test`) passed on the release-prep tree; 2,063 workspace tests passed (0 skipped).
- Android `:sdk:core:test` and `:sdk:android:testDebugUnitTest` (128 tests combined) and `:app:testDebugUnitTest` (341 tests) pass; `assembleRelease` builds `versionCode` 33 / `versionName` 2.5.1 with `SDK_VERSION` 0.8.0 (unsigned locally, signed by CI).
- Provider prompt/cache: system prompt and dynamic-context formats unchanged; default tool schema block shrinks (~27.9 KB → ≤17 KB) with one-time prefix cache invalidation on upgrade and byte-stable cached prefixes afterwards. Steer/queue/todo/approval messages append as normal history items or control frames without rewriting old messages.

## 2.5.0 — 2026-12-23

### Android

- Added MCP server management under Settings → Tools and capabilities → MCP Servers: add/edit/delete, enable/disable, test connection, reconnect, connection status and sanitized errors, write-only secrets, and a per-server detail page for tools, resources, resource templates, and prompts with bounded previews.
- MCP tool availability is controlled per persona by whole server (`mcp__<server>__*`); persona tool access groups MCP tools by server, while the MCP settings pages remain read-only for tools.
- Added MCP SDK client/model APIs and unit tests, and refreshed MCP settings state after returning from server pages.
- Added embedding version repair progress UI and memory settings dialog updates.
- Updated the app to `versionCode` 32 / `versionName` 2.5.0; `SDK_VERSION` tracks `clawseed-agent` 0.8.0.

### MCP runtime and gateway

- Implemented an outbound MCP client in `clawseed-agent` for `stdio` and `streamable-http`: initialize handshake, paginated `tools/list`, `tools/call`, timeouts and cancellation, 256 KiB text output cap, image content admission into session media, lazy reconnect with exponential backoff, and `notifications/tools/list_changed` refresh.
- Added capability-gated MCP resources, resource templates, and prompts; `deferred_loading` hides MCP tools behind `tool_search` and activates matches on demand.
- Added shared gateway `McpManager` and authenticated `/api/mcp/*` management APIs (list, create, update, delete, reconnect, reload) with write-only secrets and sanitized errors. MCP tools register through both the shared registry and each connection's agent registry, going through existing hooks, approvals, and security policy.
- Android stdio MCP servers run through the Linux runtime long-lived process lane and report `runtime-not-ready` when the runtime is unavailable.

### Memory and runtime

- Upgraded memory extraction, ranking, entity and temporal recall, namespaced stores, and fact-level evaluation.
- Added embedding version detection and repair with recorded embedding dimensions in evals; added a configurable idle-summary delta budget, payload caps, and once-per-session pending exchange summarization.

### ACP, Windows, providers, and tools

- Expanded the ACP stdio adapter: permissions, cumulative tool progress streaming, full stop reasons and sanitized errors, session methods/replay/titles, image prompts and media admission, structured provider history for cache-consistent resume, model config options, and opt-in client filesystem/terminal bridges plus client `mcpServers`.
- Added a configurable Windows host shell backend, Windows Job Object cleanup, content-search/git/path root fixes, runtime-capability-based tool registration, `pdf_read` and Windows `content_search` fixes, and environment fallbacks including `DEEPSEEK_API_KEY` and dsh-Go model-channel overrides.
- Added a per-user NSIS installer, portable ZIP packaging, SHA-256 checksums, ClawSeed icon/version resources, and the Windows release workflow.

### Crates and docs

- Adopted independent crate versioning: `clawseed-api`, `clawseed-config`, `clawseed-providers`, `clawseed-memory`, `clawseed-tools`, `clawseed-agent`, `clawseed-gateway`, and `clawseed-acp` are explicitly versioned at 0.8.0; `clawseed-memory` and `clawseed-tools` no longer inherit the workspace package version.
- Updated `.github/workflows/crates-publish.yml` to read each crate's manifest version, publish only versions missing from crates.io in dependency order, skip unchanged crates, and support an optional manual crate filter or `crates-v*` tag trigger.
- Updated `README.md` / `README_zh.md` news, `CLAUDE.md` MCP status, and the build-and-test, MCP, memory, platform, gateway, and ACP documentation.

### Verification

- Rust formatting, Clippy (`-D warnings`), all-features and no-default-features checks, release build, and 2,011 workspace tests pass via `./tools/ci-local.sh` on the release-prep commit.
- `cargo package --locked --no-verify` succeeded for all 7 publishable crates at 0.8.0; crates-publish workflow YAML and shell script syntax validated.
- Android `:sdk:core:test`, `:sdk:android:testDebugUnitTest`, and `:app:testDebugUnitTest` pass; one initial `MediaV2ClientTest` run hit a MockWebServer shutdown timeout and passed on rerun.
- `assembleRelease` builds `versionCode` 32 / `versionName` 2.5.0 with `SDK_VERSION` 0.8.0 (unsigned locally, signed by CI).
- No provider-visible prompt changes in this release prep: no added context tokens and no prompt-cache impact.

## 2.4.8 — 2026-12-20

### Android

- Stripped `[Context]` and `[Context update]` prompt-enrichment blocks in chat UI history projection, so persisted enriched user messages for prompt-cache fidelity no longer appear as large internal context dumps in user bubbles; added unit tests for runtime-order and persisted-history stripping.
- Updated the embedded Rust runtime to 0.7.8; `versionCode` 31 / `versionName` 2.4.8.

### Agent runtime

- Hardened the turn loop to fail closed on streaming errors, missing `Final` events, truncated tool-call responses and invalid native tool arguments instead of returning partial answers or executing tools with `{}`.
- Unified streaming and non-streaming turn drivers, typed cancellation handling across streaming/fallback/compaction/tool execution, failure-path history rollback, single compaction check per iteration, usage request outside debug mode, streaming `<think>` filtering, XML tool-markup buffering, `ChunkReset` events between tool rounds, tool-wait cancellation, serialized interactive `ask_user` calls, and tool media propagation through hooks and events.
- Made the system prompt byte-stable for provider prompt caching: user profile, stable Core-memory references, skill index and active skill instructions are injected as section-aware append-only deltas with hashed markers; resume hydrates persisted markers and skips unchanged context, reducing context growth while preserving prefix-cache hits.
- Added `CLAUDE.md` context-budget and prompt-cache invariants requiring future prompt/history changes to evaluate token growth and cache-hit impact and include regression verification.

### Gateway and providers

- Updated gateway turn events for `ChunkReset` and tool-result media, adjusted cancellation outcome detection so completed turns stay complete, and kept streaming placeholder/timeline state aligned with the new events.
- Preserved raw invalid tool-call arguments from OpenAI-compatible providers so the agent can report a tool argument error instead of silently executing with an empty object.

### Crates and docs

- Bumped changed workspace crates to 0.7.8: `clawseed-api`, `clawseed-providers`, `clawseed-agent`, and `clawseed-gateway`; unchanged crates retain their existing versions.
- Updated `README.md` / `README_zh.md` release news and documented prompt-cache/context invariants in `CLAUDE.md`.

### Verification

- Rust formatting, Clippy (-D warnings), all-features and no-default-features checks, and 1,891 workspace tests pass via `./tools/ci-local.sh` in a clean worktree at the release base commit.
- Android `:sdk:core:test`, `:sdk:android:testDebugUnitTest`, and `:app:testDebugUnitTest` pass, and `assembleRelease` builds versionCode 31 / versionName 2.4.8 (unsigned locally, signed by CI).
- Emulator mock-provider checks validated cache/context behavior before release: multi-turn baseline cache hit 96%–97%, memory-delta input growth reduced from +396 to +164 tokens, and resumed turns no longer re-inject unchanged context (96.9% cache hit).

## 2.4.7 — 2026-12-19

### Android

- Added an app-level `ChatSessionStore` and session sync protocol: `ChatEvent` carries `seq`/`turn_id` metadata, the UI projects events through `ChatAccumulator`, snapshots and REST `history_version` restore state after Activity/ViewModel recreation or reconnect, sequence gaps trigger resync, pending questions and in-flight turns survive disconnects, notifications are deduplicated by `turn_id`, and connection loss no longer fails local generations.
- Unified background keep-alive through `WorkLeaseTracker`: a single non-ref-counted `PARTIAL_WAKE_LOCK` backed by multi-source leases covers chat generation, scheduled AI tasks, WebDAV backups, background commands, and ringing alarms, with TTL/watchdog expiry, renewal, and idempotent release.
- Merged background policy into Permission management: battery-optimization status and request flow, vendor background/auto-start settings routing with app-details fallback (vivo/iQOO, Xiaomi, Huawei/Honor, OPPO/realme/OnePlus, Samsung), and background network restriction status with a one-time toast when network was blocked while away.
- Made `ClawSeedAndroid.sessionManager()` a lock-protected process-wide singleton shared by the service and UI.
- Added unit tests for work leases, background policy, chat session store, cursor/chunk handling, and event sync parsing.

### Gateway and runtime

- Decoupled turns from WebSocket connections with per-session `SessionRuntime` actors: disconnects no longer cancel running turns, connections subscribe to runtime events and forward commands, and first-message/regenerate/abort/ask_user/delete are unified through the actor.
- Added snapshot and cursor sync protocol: `seq`/`turn_id`-tagged events, `epoch` and `history_version`, a recent-event ring with event/byte limits, `session_resumed` replay, chunked `session_snapshot` fallback, `resync_required` for slow subscribers, and bounded per-subscriber queues that never block a running turn. **Protocol change:** Android clients and the gateway must be upgraded together.
- Exposed live turn state (text, thinking, timeline, pending question, metrics, notices) through runtime snapshots and REST `/state`, moved `ask_user` pending state into the live turn, and updated REST session endpoints to prefer runtime authority with message metadata.
- Persisted per-message `turn_id`/status, committed final turns atomically, surfaced `PERSISTENCE_FAILED` instead of broadcasting done on persistence failure, and recovered stale running/streaming rows at gateway startup.
- Routed remote tools through a session `RemoteToolHub` bound to connection identity: multi-provider routing prefers the turn initiator, disconnecting removes only that connection's registrations, dispatched calls fail with `client_disconnected` without replay, and missing providers time out with `client_not_connected`.
- Added gateway config fields `event_ring_max_events`, `event_ring_max_bytes`, `subscriber_queue_capacity`, and `snapshot_chunk_bytes`.
- Added integration tests for disconnected turns, REST abort/delete during a turn, concurrent regenerate, `ask_user` broadcast, cursor replay/overflow, chunked snapshots, and remote-tool isolation.

### Crates and docs

- Bumped only the changed workspace crates to 0.7.7: `clawseed-config`, `clawseed-agent`, and `clawseed-gateway`; all other crates remain at 0.7.6.
- Added the revised Android background/reconnect design document and a personal agent A2A architecture draft.

### Verification

- Rust formatting, Clippy (-D warnings), all-features and no-default-features checks, and 1,874 workspace tests pass via `./tools/ci-local.sh`.
- Android `:sdk:core:test`, `:sdk:android:testDebugUnitTest`, and `:app:testDebugUnitTest` pass, and `assembleRelease` builds versionCode 30 / versionName 2.4.7 (unsigned locally, signed by CI).

## 2.4.6 — 2026-12-18

### Android

- Scheduled tasks now support selecting an execution persona (分身) in the add/edit dialog, including a default-persona option that follows the app's current default. Existing-chat tasks stay bound to their chat's persona, and changing the persona of a dedicated task rebinds it to a fresh session.
- "Run now" on an AI scheduled task now opens the target session directly and executes the message there with live streaming: existing mode opens the bound chat, dedicated mode reuses or creates its task chat, and new-session mode creates a fresh chat. Run results are recorded on the task, and manual runs no longer disable one-shot tasks or cancel their pending alarm.
- Hardened scheduled-task scheduling and persistence: one-time per-process bootstrap, atomic default task seeding, persisted `nextTriggerAt` for stale-trigger rejection, partial-JSON store protection, sanitized task import with immediate rescheduling, and resilient task editing.
- Improved alarm reliability: reschedule on app update, time/timezone changes, and exact-alarm permission changes; declare full-screen intent permission; avoid duplicate alarm sound/vibration from the notification channel; clean up interrupted runs under coroutine cancellation and register the next repeating alarm as soon as a run is claimed.
- MiMo TTS retries transient failures up to three times with exponential backoff before falling back to the system voice engine, and in-flight TTS synthesis requests are cancellable.
- Local ONNX embedding models now load lazily on the first semantic-memory operation instead of at gateway startup, and are skipped entirely in BM25-only search mode, reducing cold-start time and idle memory use.

### Runtime and tools

- Introduced platform adapter boundaries across crates: platform-neutral `BindMount` naming, filesystem access adapters owning Android storage/extra-root policy, local embedding provisioners, command/runtime and plugin runtime adapters with capability-driven tool registration, injected platform prompt info and cron shell selection, credential-file writes through provider fs helpers, and a gateway safe file opener.
- Added English and Chinese platform adapter documentation and updated module docs for the new boundaries.
- Switched scripted Rust checks, builds, tests, and coverage to the release profile, and added release unit-test variants for the Android app and SDK modules.
- Bumped the Rust workspace and embedded SDK version to 0.7.6.

### Verification

- Rust formatting, Clippy (-D warnings), and 1,856 workspace tests pass.
- Android app unit tests, debug build, and local emulator checks for scheduled-task editing, persona selection, and Run Now session navigation pass; the signed release APK is produced by the Android APK workflow.

## 2.4.5 — 2026-12-16

### Android

- Added automatic update checks (enabled by default, throttled to once per 24 hours) and a red dot next to About when a newer release is available and not skipped.
- Reasoning effort controls now follow the channel protocol and known model families, clamp stored/inherited values when models or protocols change, and hide the slider for non-reasoning models. Custom channels gain a "Supports reasoning effort" switch that disables reasoning parameters when off.
- Fixed the chat attachment panel staying open when tapping the input box after selecting an image, including when the input was already focused; the panel also hides after sending.
- Persona views now show inherited provider/model details, hide the save action after auto-saved choices, and derive reasoning controls from the channel's `wire_api` and reasoning capabilities.
- Completed Anthropic protocol support and fixed OpenCode Go Anthropic request routing.
- Added image input support for the OpenAI Responses protocol.

### Runtime and tools

- Added per-channel `reasoning_levels` configuration: absent auto-detects, an empty list disables reasoning parameters, and a non-empty list restricts allowed effort values.
- Normalized and clamped reasoning effort in OpenAI-compatible providers (filtering non-reasoning model families and clamping `minimal`/`xhigh` aliases), Gemini `thinkingConfig`, and Anthropic `thinking` payloads.
- Provider catalog now exposes `wire_api` and `reasoning_levels`.
- Bumped the Rust workspace and embedded SDK version to 0.7.5.

### Verification

- Rust formatting, Clippy (-D warnings), and 1,838 workspace tests pass.
- Android app unit tests and debug build pass; the signed release APK is produced by the Android APK workflow.
- Emulator checks covered the reasoning effort controls in a channel editor, auto-check update preferences/badge behavior, and attachment panel dismissal.

## 2.4.4 — 2026-12-16

### Android

- Chat attachments now align with dsh-Go: picked images are scaled to a 2560px long side and re-encoded as JPEG quality 88 (HEIC/HEIF decode and convert to JPEG, and PNG screenshots are no longer kept lossless). The file picker accepts all file types and the client opens up to common text, config, and code formats (Markdown, JSON/JSONL, YAML, TOML, INI, TSV, LOG, SQL, RST, and common source files) while still rejecting active markup, legacy DOC, office binaries, archives, and audio/video.
- Added Settings > Permission management, unifying status, purpose, request actions, and system-settings fallbacks for location, photos and media, notifications, exact alarms, all-files access, installing unknown apps, and Android 16 nearby Wi-Fi/local network. The duplicate Storage access page was removed and the phone-wide storage switch moved into the all-files access card.
- Removed the automatic location request when opening chat and the automatic notification request when opening scheduled tasks; the get_location tool now points to Permission management, and exact-alarm state refreshes when returning to the scheduled task screen.
- User messages render Markdown, tables, and LaTeX formulas.
- Reply duration appears beside message actions, and the session history shows a pulsing indicator for running sessions.
- The chat attachment panel docks under the composer, the media album has its own label and icon, persona icons lose the white ring, persona avatars match the title glass surface, and chat image cards size from their aspect ratio.
- TTS replies stream audio while text is generated and play MiMo segments gaplessly.
- App update downloads resume after interruption and downloaded APK files are versioned in the cache.

### Runtime and tools

- Context compaction is now model-aware and recoverable from interrupted runs, with added agent state/history coverage.
- Gateway media handling detects text MIME types case-insensitively, recognizes `.markdown`, tolerates a truncated multi-byte UTF-8 character in the detection window, and re-encodes normalized JPEG uploads at quality 88.
- Bumped the Rust workspace and embedded SDK version to 0.7.4.

### Verification

- Rust formatting, Clippy (-D warnings), and 1,820 workspace tests pass.
- Android app unit tests and debug build pass; the signed release APK is produced by the Android APK workflow.
- Emulator smoke tests covered JSON/YAML/PY/TSV/Markdown attachment uploads, HTML rejection, 4000×3000 JPEG and 128×64 PNG normalization to JPEG, permission management status refresh, and the notification request flow.

## 2.4.3 — 2026-12-13

### Android

- Each persona now owns a generated workspace under `<anchor>/personas/<slug-hash>`. Creating or discovering a persona creates and registers it; deleting the persona unregisters it while keeping its files. New conversations bind to it automatically, resumed conversations keep their stored binding, and the default persona continues to use the anchor.
- The new-chat screen no longer shows a workspace picker; workspace choice is persona-owned.
- Data export/import gains a Workspaces category that backs up persona workspace trees and custom workspaces registered inside the app workspace. Restore merges by default (replace optional), rejects paths that escape the workspace, skips symlinks, and re-registers custom workspaces afterwards. Workspaces outside the app workspace are reported and never read.
- Media v2 replaces the legacy attachment surface with content-addressed storage, projection blocks, streamed uploads, and range reads; the old attachment SDK and UI are retired.
- Settings now exposes storage-access controls for the multi-workspace runtime.
- Persona settings own tool, skill, and plugin admission; plugin changes hot-reload into the calling persona, and `workspace=fetch` stages files for a single call. Per-persona tool-loop caps are configurable.
- Persona avatars fill their touch target, and the drawer no longer shows a collapsed-group preview hint.

### Runtime and tools

- Added a persistent workspace registry with stable ids and session workspace binding; file tools resolve paths against the configured policy, pass external mounts through the tool context, and never follow the session directory for internal state.
- Session deletion is tombstone-aware, and workspace columns migrate additively for existing databases.
- Added x86_64 Linux runtime bundles and documented the runtime filesystem layout.
- Tool and skill access is reported against the live catalog; task directories abandoned by killed processes are reclaimed.
- Media path ancestors are opened with `O_PATH`, so plugin media admission works on Android.

### Verification

- Rust formatting, Clippy (-D warnings), and 1,808 workspace tests pass.
- Android app unit tests pass; the signed release APK is produced by the Android APK workflow.
- Persona workspace binding, resume semantics, and a Workspaces export/import round trip with custom workspace re-registration were exercised on an Android emulator.

## 2.4.2 — 2026-12-10

### Android

- The chat composer shows a context-pressure ring with a usage sheet for context-window use, cumulative input/output tokens, cache hit rate, and decoding speed. It appears only when the provider reports exact usage; the ring yields to the send button while the composer has text or attachments.
- Assistant replies render LaTeX inline and display math, including formulas that are still streaming.
- Landscape tablets use a persistent two-pane layout with the session list beside the chat; secondary pages use floating glass bars.
- Theme settings add six color presets and a live custom hue picker; every accent keeps the contrast ratios of the tested palette.
- Opt-in haptic feedback adds a small rhythm vocabulary for taps, send, completion, failure, and waiting prompts.
- Chat streaming rendering follows dsh-Go: unfinished-markdown tail repair, tables, chunked code highlighting, folded turn summaries, typed tool details, and quote actions.
- Chat errors open in a centred glass dialog with the full diagnostic chain and Retry.
- Fresh installs enable all built-in tools and offer the Linux runtime setup once; existing configs and tool choices are preserved.
- Removed the redundant assistant-reply overflow menu.

### Runtime and tools

- `session_start` reports `context_window_tokens`, and finished turns always emit response metrics (previously debug-only), so exact usage reaches the client and persisted history.
- Bumped the Rust workspace and embedded SDK version to 0.7.2.

### Verification

- Rust formatting, Clippy (-D warnings), and 1,639 workspace tests pass.
- The Android app builds as versionCode 25 / versionName 2.4.2; app and SDK unit tests pass, and the context usage device tests pass on the emulator.
- The signed release APK builds with `assembleRelease`.

## 2.4.1 — 2026-12-08

### Runtime and tools

- `brain.db` keeps `PRAGMA user_version = 3` while adding the keyword-bearing memory schema, so a 2.4.0 build can still open a database created by 2.4.1 after a downgrade. The `keywords` shape is detected from the table columns instead of the version pragma.
- Memory recall now gates results on lexical evidence: queries are segmented with jieba, filler words are ignored, coverage is scored over key/content/keywords, and an empty match no longer falls back to listing every stored memory. Model-provided keywords are persisted and searchable.
- Idle summaries are routed into Core or Daily by importance; threshold candidate scans are bounded; auto-save no longer fails silently on reasoning models.
- Added OpenCode and OpenCode Go providers with session and agent headers, known-provider inference from `base_url`, and a corrected model catalog URL.
- Bumped the Rust workspace and embedded SDK version to 0.7.1.

### Android

- Removed the duplicate model picker for OpenCode Go.
- The update dialog shows release notes and allows skipping a specific version.
- Custom HTTP model channels can use cleartext traffic.

### Verification

- Rust formatting, Clippy (-D warnings), and workspace tests pass.
- The Android app builds as versionCode 24 / versionName 2.4.1, and its unit tests pass.

## 2.4.0 — 2026-12-05

### Android

- The embedding model is no longer bundled in the APK. The app downloads it from ModelScope with SHA-256 verification, atomic installation, and HTTP Range resume, shows download status in memory settings, and prompts when the local model is missing.
- Added the knowledge graph memory flow: knowledge store browsing, acceptance flow, and mobile validation.
- Memory management: idle conversations are summarized automatically, memories are organized incrementally and grouped by persona and category, and the memory tab supports swiping.
- Added custom model channels and ChatGPT sign-in. Chat and settings show the effective reasoning and vision settings, and personas can define model defaults and overrides.
- Settings are grouped with a dedicated about screen. Refined themes, glass surfaces, and persona cards; improved the light theme and voice settings layout.
- Chat shows live reasoning and tool progress, summarizes tool calls, and draws the streaming cursor inline. Scheduled task sessions are grouped.
- Config backups preserve credentials and schedules; masked api_keys arrays from older backups are repaired before gateway startup.

### Runtime and tools

- Bumped the Rust workspace and embedded SDK version to 0.7.0.
- Added the phase-one knowledge store with persisted outbox leases and learning-event recovery.
- Unified reasoning effort controls and mapped them to model request parameters.
- Bundled Git in the arm64 Linux runtime and exposed Linux tool availability.
- Persisted remote tool artifacts and plugin assets locally, streamed rich media, and hardened scheduled runs and rich media delivery.
- Security review fixes across config, gateway, memory, and security: public gateway binds now require explicit pairing or a public-bind allowance to start.

### Verification

- Rust formatting, Clippy (-D warnings), and 1,597 workspace tests pass.
- Android app and embedded SDK unit tests pass. The release APK builds as versionCode 23 / versionName 2.4.0 and contains no bundled embedding model assets.

## 2.3.0 — 2026-11-26

- Android now bundles a Linux environment with Python and Node.js on arm64 devices. The Rust runtime 0.6.0 discovers and loads local CETP plugins.
- Manage Linux plugins in settings and back up their files and enabled states locally or through WebDAV.
- Plugins can receive image inputs and present media in chat.
- Android settings save individual choices on selection. Persona editing includes an avatar picker and grouped tool permissions, and context compaction uses sliders.

## 2.2.0 — 2026-11-10

### Android

- Refreshed the interface with shared glass surfaces, updated chat controls, and consistent navigation and settings components.
- Added persona-specific new-chat shortcuts with customizable prompts, ordering, icons, and visibility.
- Added long-press selection and confirmed batch deletion for conversation history.
- Added MiMo cloud voice playback and persistent turn activity presentation.
- Improved persona chat creation, data management navigation, profile deletion confirmations, keyboard insets, and foreground-service notification navigation.
- Fixed an update-install crash and validate cached APKs against the selected release before reuse or installation.

### Runtime and tools

- Added a CSV processing tool with validation and safer file writes.
- Added gateway support for MiMo text-to-speech and persisted session activity metadata.

### Verification

- Local CI and Android unit tests pass; release APK builds successfully.
- The Android app was tested on a physical device.

## 2.1.0 — 2026-10-22

### Android

- Added local and WebDAV backup destinations, scheduled automatic backups, retention cleanup, connection diagnostics, and historical restore selection.
- Kept active conversations running while the app is in the background, with progress persistence, notifications, cancellation, timeout cleanup, and foreground-service execution.
- Added voice engine settings, interactive dashboard skills, chart rendering, and improved persona-based session organization.
- Added local backup folder permissions and persisted automatic-backup configuration.

### Runtime and tools

- Added DeepSeek web search provider routing.
- Added token-aware context compaction and surfaced compaction progress in the Android client.
- Added structured user interactions, managed background commands, and a sandboxed QuickJS evaluator.
- Improved web fetch extraction, memory updates, provider/persona routing, CETP session handling, and streamed ask-user events.
- Bumped the Rust workspace and embedded SDK version to 0.5.0.

### Verification

- Rust formatting, Clippy, feature checks, CI build, and 1,506 workspace tests pass.
- Android native gateway, Debug unit tests, and Release APK build pass.

## 2.0.0 — 2026-09-11

- Added image and file conversations for Android, including PDF, DOCX, Markdown, text, and CSV attachments.

> AI生成
