# Media (media v2)

ClawSeed's media subsystem is rewritten around **content addressing plus opaque identity**: bytes live in a content-addressed blob store, identity and references live in SQLite, and both clients and models only ever see a `media_id` — never a server-local path. Images, audio, video and documents share one pipeline; presentation v2 drives UI cards, and model projection is strictly separated from UI projection.

This page covers storage and identity, the HTTP API, message references and model projection, `media_read`, presentation v2, the plugin media contract, workspace snapshots and collection. The legacy image-attachment / asset / file lanes are fully retired; see [Retirement](#retirement).

## Design principles

- **Bytes separate from identity**: blobs are named by `sha256`, which deduplicates for free; content referenced by several sessions is stored once.
- **Identity is session-scoped**: `media_id` authorization binds to a session; no workspace dimension is introduced. An id from session A cannot be read through session B.
- **Opaque ids, no paths handed out**: clients fetch bytes by id over authenticated HTTP; server-local paths never appear in a client-visible field.
- **UI projection separate from model projection**: presentation blocks reach the UI only and are never projected into model history; the model gets bytes (vision images) or metadata text (everything else).
- **Immutable and range-readable**: once admitted, a media object is immutable; `sha256` doubles as the HTTP `ETag`, and `Range` supports resumable reads and video seeking.

## Identity and storage

| Prefix | Meaning | Byte source |
|--------|---------|-------------|
| `med_<uuid>` | Content-addressed store object | Blob store, retained durably (subject to the LRU budget) |
| `wm_<uuid>` | Workspace file snapshot | Small files copied into the blob store; large files stay in path mode |

`MediaRef` is the single metadata carrier (`clawseed-api/src/media.rs`):

```json
{
  "media_id": "med_5853ad9e576f4f1f9636981da7f2718c",
  "kind": "image",
  "mime": "image/png",
  "bytes": 388,
  "width": 160,
  "height": 120,
  "name": "smoke.png",
  "sha256": "…",
  "offloaded": false
}
```

- `kind` is one of `image` / `audio` / `video` / `document`, the stable wire and SQLite representation.
- `width` / `height` / `duration_ms` appear only when known.
- `sha256` is lowercase hex and doubles as the HTTP `ETag`.
- **`offloaded`** marks a reference whose bytes the store does not retain (large workspace files in path mode). Such a reference must **never** be expanded into model input nor treated as durable bytes; once the source file is gone it reads as `410 Gone`.
- Only `image` may reach a vision-capable model as pixels (`MediaKind::is_model_input`); audio and video are UI-only media and reach the model as metadata text.

Blobs are laid out as `<blob_dir>/<sha256[0:2]>/<sha256>`; an empty `blob_dir` resolves to `<workspace_dir>/media`. Full path policy lives in [Workspaces and path policy](workspaces.md).

## Configuration and limits

The `[media]` config section (`clawseed-config/src/schema/media.rs`):

| Key | Default | Meaning |
|-----|---------|---------|
| `blob_dir` | empty | Blob store root; empty = `<workspace_dir>/media` |
| `max_image_bytes` | 20 MiB | Per-image ceiling |
| `max_file_bytes` | 200 MiB | Per-document ceiling |
| `max_video_bytes` | 300 MiB | Per-audio/video ceiling |
| `max_message_bytes` | 400 MiB | Total media bytes one message may reference |
| `snapshot_max_bytes` | 32 MiB | Threshold for copying a workspace file into the blob store; above it stays in path mode |
| `max_total_bytes` | 2 GiB | Blob store budget; unreferenced objects are evicted LRU beyond it |
| `thumbnail_max_side` | 512 | Longest thumbnail side |
| `gc_grace_secs` | 3600 | Grace period before an unreferenced object becomes collectable |
| `image_max_side` | 2560 | Longest side uploaded images are normalized to (EXIF stripped) |
| `keep_original_image` | false | Keep the original uploaded bytes instead of normalizing |

Message-level hard caps (code constants, not config):

| Constant | Value | Location |
|----------|-------|----------|
| `MAX_MESSAGE_MEDIA` | 8 | `clawseed-api/src/media.rs` |
| `MAX_MESSAGE_IMAGES` | 4 | `clawseed-gateway/src/session_attachments.rs` |

The HTTP body ceiling is the largest per-kind limit; the store then re-checks the **detected** kind against its own tighter limit, so a declared MIME cannot bypass it.

## HTTP API

Every endpoint reuses Gateway authentication and verifies session ownership. Without session persistence they return `501 Not Implemented`. Establish a WebSocket session before uploading.

| Method and path | Meaning |
|-----------------|---------|
| `POST /api/sessions/{id}/media` | Streaming upload; `201` returns a `MediaRef` |
| `GET /api/sessions/{id}/media` | List this session's media; `200` returns `{"media": [...]}` |
| `GET /api/sessions/{id}/media/{media_id}` | Authenticated byte read with `ETag` / `Range` |
| `DELETE /api/sessions/{id}/media/{media_id}` | Drop this session's reference; `204 No Content` |
| `GET /api/sessions/{id}/media/{media_id}/thumb` | Thumbnail; `ETag` is `<sha256>-thumb` |
| `GET /api/sessions/{id}/workspace-media/{wm_id}` | Read workspace snapshot bytes |

### Upload

The body is a **raw byte stream**, not JSON or multipart. The display name travels in `X-Media-Name` (percent-encoding supported) and the declared MIME in `Content-Type`; both are re-validated against the actual content.

Body chunks are written straight to a staged file, so memory stays bounded regardless of upload size. A mid-stream error discards the staged bytes — no half object is left behind. Success returns `201` with the full `MediaRef`.

### Read

- `ETag` = `sha256` (`<sha256>-thumb` for thumbnails); a matching `If-None-Match` returns `304`.
- `Accept-Ranges: bytes`; a satisfied `Range` returns `206` with `Content-Range: bytes start-end/size`.
- An unsatisfiable range returns `416` with `Content-Range: bytes */size`.
- Objects are immutable, so they can be cached indefinitely.

### Error mapping

| Status | `MediaError` | Meaning |
|--------|--------------|---------|
| `400` | `Invalid` | Invalid argument or content |
| `404` | `NotFound` | Unknown id, or not owned by this session |
| `410` | `SessionGone` / `PathUnavailable` | Session tombstoned, or a path-mode source is unavailable |
| `413` | `TooLarge` | Above the per-kind ceiling |
| `415` | `UnsupportedType` | Unsupported content type |
| `500` | `StorageFailed` | Storage failure |
| `501` | — | Session persistence disabled |

Error bodies are uniformly `{"code": "...", "error": "..."}`, e.g. `code = MEDIA_TOO_LARGE`.

## Message references and model projection

Clients reference admitted media with `media_ids`:

```json
{"type": "message", "content": "look at this", "media_ids": ["med_…"]}
```

- At most `MAX_MESSAGE_MEDIA` (8) references per message, of which at most `MAX_MESSAGE_IMAGES` (4) are vision images.
- Total bytes are bounded by `max_message_bytes`; an object present in both channels is counted once.
- Empty content is allowed (media-only messages).
- The server runs `validate_image_model` while assembling the turn: sending images to a non-vision model is rejected.

**Model projection**:

- Vision images reach the model as pixels (`attachments` is the internal vision carrier, retained in history but not part of the client protocol surface).
- Everything else expands only `media_context_text`: metadata text labelled as untrusted source material, listing `[kind: name, WxH]` plus `media_id` per item and pointing at `media_read` for document content. This text is expanded **only while building the provider request**; durable history keeps the original question and structured metadata.
- `offloaded` references never enter model context.
- Text-only models receive placeholder text instead of bytes.

History responses include a `media` array of `MediaRef`, never byte content.

### `media_read`

The server produces document excerpts; clients no longer parse documents. Tool contract (`clawseed-tools/src/media_read.rs`):

| Parameter | Required | Default | Meaning |
|-----------|----------|---------|---------|
| `media_id` | yes | — | `med_*` or `wm_*` of an admitted text document |
| `start` | no | 0 | Zero-based character offset |
| `count` | no | 8000 | Maximum characters to return, capped at 200000 |

Offsets count **Unicode code points**; ranges are **zero-based and end-exclusive**. Returns a `MediaPage`:

```json
{"media_id": "med_…", "content": "…", "start": 0, "next": 8000, "eof": false, "total_chars": 12345}
```

A present `next` means more remains; continue with `start=next` until `eof=true`. Binary documents (pdf/docx) are text-extracted server-side and paginated under the same contract. Missing ids, unauthorized access and invalid ranges return tool errors.

## Presentation v2

`ToolPresentation` (`clawseed-api/src/tool.rs`) accepts both `version: 1` and `version: 2`, but **media blocks must be v2**.

- Still valid in v1: `markdown`, `link`, `search_results`, `profile`.
- Added in v2: `media`, `file`.
- If any tool in a turn emits v2, the whole turn presentation is upgraded to v2 (`merge_turn_presentations`).

| Constant | Value |
|----------|-------|
| `MAX_BLOCKS` | 20 |
| `MAX_MEDIA_ITEMS` | 20 |
| `MAX_SEARCH_RESULTS` | 10 |
| `MAX_PROFILE_ITEMS` | 100 |
| `MAX_V2_BYTES` | 16 KiB (plus 2× inline `web` content bytes of escaping headroom when present) |
| `MAX_WEB_BYTES` | 256 KiB (total inline content across all `web` blocks) |

A `media` block carries `kind`, optional `status` / `job_id` / `prompt` / `revised_prompt` / `error`, and `items`; a `file` block carries only `items` and renders document cards; a `web` block carries `kind` (`html` / `svg`), optional `title`, and inline `content`, rendered by the client in an isolated WebView (network and file access blocked, no JS bridge). All three are **UI-only and never projected into model history**; `web` content is persisted with the presentation and adds no HTTP endpoint serving active content.

In `PresentationMediaItem`, **exactly one of `media_id` / `media_key`** must be present:

- Plugins declare `media_key` in their result; after admitting the media, the host rewrites the key to an opaque `media_id` before the presentation is persisted or sent to a client, and backfills `mime` / `bytes` / `width` / `height` / `duration_ms` / `name` from the authoritative store record.
- Already-admitted media use `media_id` directly.
- Videos may set `poster_media_id`; the client shows the poster until the user taps play, then hands over to the Range-capable player.

Presentations can only come from tool results (`ToolResult.presentation`); the model cannot author one. There are exactly two entry points: a CETP plugin's `data.presentation`, and the client remote tool `media_present`.

### `media_present` (Android bridge)

| Parameter | Meaning |
|-----------|---------|
| `media_ids` | `med_*` / `wm_*`, at most 8 |
| `path` | Embedded gateways only: media path relative to the current session workspace (`session_start.cwd`), falling back to the gateway anchor workspace; mutually exclusive with `media_ids`. Paths ending in `.html` / `.htm` / `.svg` skip the media store and become a self-contained `web` block (256 KiB cap) |
| `media_type` | Optional `image` / `audio` / `video` / `document`; `path` mode detects from content (this is only a fallback hint), or types metadata-less `wm_*` ids |
| `mime_type` | Optional; validated against the detected or recorded session media MIME |

Output is `version: 2`: images use a `type: "media"` block, documents a `type: "file"` block (with `media_id` items), and HTML/SVG files from `path` mode produce a `type: "web"` block (inline content). The former `attachment_ids` parameter is retired.

## Plugin media contract

CETP stays at v2; the media input/output schemas are rewritten in place. **No v3 is added, and no `presentation.path` / `attachments` compatibility layer is kept.**

### Manifest gate

- The only legal `media_contract` value is `2`.
- A plugin that declares `permissions.media != none`, or returns media blocks, **must** explicitly set `media_contract: 2`; text-only plugins may omit it.
- Violation codes: `PLUGIN_MEDIA_CONTRACT_REQUIRED` (should declare but did not), `PLUGIN_MEDIA_CONTRACT_UNSUPPORTED` (value is not 2).
- `permissions.media = none` while returning media: `PLUGIN_MEDIA_PERMISSION_DENIED`.

### Input

`params.context` provides:

- `output_dir`: this call's output directory, of the form `/out/<call_id>`, independent of workspace permissions.
- `media`: the input media items admitted for this turn.

### Output

A plugin returns `{ "output": ..., "media": [...], "presentation": ... }`. Media is **declared separately** so the host can admit it before anything reaches a client.

Each `media[]` entry (`PluginMediaDeclaration`):

| Field | Required | Meaning |
|-------|----------|---------|
| `key` | yes | Reference key unique within this result, used by presentation `media_key` |
| `kind` | yes | `image` / `audio` / `video` / `document` |
| `root` | no | Byte source root, defaults to `out` |
| `path` | one of three | Path relative to `root`; `..` is forbidden |
| `data_base64` | one of three | Inline bytes, capped at **8 MiB** |
| `url` | one of three | Remote bytes; must be HTTPS |
| `mime_type` | no | Declared MIME, still re-checked against content |
| `name` | no | Display name |

Exactly one of `path` / `data_base64` / `url`.

`root` rules:

| root | Requirement |
|------|-------------|
| `out` (default) | Resolves into this call's output directory; escaping it, a missing file or a vanished directory all raise `PLUGIN_MEDIA_PATH_INVALID` |
| `workspace` | Requires `media=write` **and** `workspace=write`, plus an actual workspace mount |
| `plugin` | Rejected: the plugin directory is read-only and cannot be a media output root |
| other | `PLUGIN_MEDIA_PATH_INVALID` |

Downloading a `url` requires `network=allow` and HTTPS; the host enforces a host allowlist and SSRF checks (an address resolving to a private range is rejected) and re-checks size. Related codes: `PLUGIN_MEDIA_PERMISSION_DENIED`, `PLUGIN_MEDIA_URL_INVALID`.

Other codes: `PLUGIN_MEDIA_KIND_MISMATCH` (declared kind disagrees with content), `PLUGIN_MEDIA_TOO_LARGE` (inline above 8 MiB), `PLUGIN_MEDIA_DECLARATION_REQUIRED`.

### Legacy media usage is rejected outright

A v1 media block in the result (`ContentBlock::Image` / `Audio` / `Video` embedding media directly) is rejected by `reject_legacy_media_blocks` with `PLUGIN_MEDIA_DECLARATION_REQUIRED`, pointing at `media[]` declarations plus a v2 media block referencing `media_key` / `media_id`. **There is no compatibility branch.**

Full examples and permission rules live in the built-in skills `plugin-authoring` and `media-presentation`, and in [CETP v2](../external-tool-protocol-v2.md).

## Workspace snapshots

When a tool produces or references a workspace file, the host decides the form by `snapshot_max_bytes` (default 32 MiB):

- **At or below the threshold**: copied into the content-addressed store as `med_*`, bytes retained durably. Overwriting or deleting the source later still shows the old snapshot in old messages.
- **Above the threshold**: stays in path mode as `wm_*` with `offloaded = true`. Bytes never enter model context; once the source is deleted, reads return `410 Gone` and the client must surface the unavailability clearly.

## Collection and consistency

- Unreferenced objects become collectable after the `gc_grace_secs` grace period (default 3600s).
- Beyond `max_total_bytes` (default 2 GiB), unreferenced objects are evicted LRU.
- Session deletion is transactional: it clears that session's media references while **shared blobs are retained** (other sessions may still reference them); unreferenced blobs go through the grace period.
- Objects still referenced by a message are never collected.

## Clients

`session_start` advertises capability bits; absence means an older Gateway:

| Field | Meaning |
|-------|---------|
| `media_v2` | media v2 enabled (equivalent to session persistence being on) |
| `media_upload_stream` | Streaming upload supported |
| `media_range` | Range reads supported |
| `media_video` | Video supported |
| `media_max_bytes` | `{image, file, video}` ceilings |
| `image_model_support` | Whether the bound model accepts image pixels: `supported` / `unsupported` / `unknown` |

`/api/status` exposes `plugin_media_supported` and a flat `image_model_support`.

Client behavior:

- Uploads stream, so a large file never sits in memory twice; a local staged copy supports crash recovery and retry.
- Rendering always goes by opaque id over authenticated HTTP; the player adds `Range` headers itself when seeking.
- The image picker requires both `media_v2` and `image_model_support == "supported"`, matching the server's `validate_image_model` gate.
- Document excerpts and pagination come from the server's `media_read`; clients do not parse documents.
- Remote-tool artifacts are uploaded via `POST /api/sessions/{id}/media` first, then referenced by `media_id`; inline base64 payloads are retired.

## Retirement

The following are **removed outright**, with no compatibility branch and no data migration (legacy media data is discarded):

- Endpoints: `POST/GET /api/sessions/{id}/attachments`, `/api/sessions/{id}/assets/{asset_id}`.
- Capability bits: `session_start.file_attachments_supported`, `session_start.image_attachments_supported`, `/api/status.file_attachments_supported`, and the `/api/status.image_attachments` object.
- Storage: the legacy `media_assets` and `image_attachments` tables and columns, and the `messages.files_json` file lane.
- Client tool: `attachment_read` (replaced by `media_read`); `media_present`'s `attachment_ids` parameter (replaced by `media_ids`).
- Message fields: the user-message `files` array; `attachments` survives only as the internal vision carrier.
- SDK: `FileAttachment`, `ImageAttachment`, `FileAttachmentLimits`, `AttachmentReadResult`, and `uploadImage` / `readImage` / `imageUrl` / `assetUrl`.

Non-GET requests to unmatched paths hit the SPA fallback and return `405`, so a POST to a retired endpoint yields `405` rather than `404`.