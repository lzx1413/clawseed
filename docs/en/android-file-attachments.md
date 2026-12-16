# Android media (media v2)

> This page replaces the former "Android chat file attachments". The file lane, `attachment_read` and the legacy image-attachment protocol are fully retired; images and documents now share media v2. The filename keeps its historical path so external links stay valid. The authoritative protocol and limit reference is [Media (media v2)](modules/media.md).

## Composer and drafts

The composer attachment button opens a panel: a horizontal strip of recent images, newest first, above the Camera, Gallery and Files entries. Select recent images and tap Add to attach them. Recent images require photo access and support Android 14 partial access; the system gallery picker works without library permission. Gallery and Files support multiple selections; camera captures join the current conversation draft. Sessions with media v2 also expose an Album entry that browses the media admitted to this session.

Both images and documents are **staged locally first, then streamed up**:

- An image saves its local original and shows a preview plus "processing" immediately, then encodes and uploads in the background — drafts do not wait for a gateway status request. All picked images are scaled to a 2560px long side and re-encoded as JPEG at quality 88 (HEIC/HEIF is decoded and converted to JPEG as well, with EXIF orientation applied); results over 5 MiB are scaled down further. Raw originals total at most 50 MiB. An interrupted prepare keeps the local original for retry.
- A document copies its original bytes into App-private storage and moves through `importing` → `uploading` → `ready`, or `failed`, with removal and retry. The client **no longer parses documents**; excerpts and pagination come from the server's `media_read`.

Send media alone or together with a question; empty content is allowed.

## Formats and limits

Supported document formats: PDF, DOCX, plus MD/Markdown, TXT, CSV, TSV, LOG, JSON/JSONL, YAML/YML, TOML, INI/CONF/CFG/Properties, SQL, RST and common code files (PY, JS, TS, TSX, JSX, DART, KT, JAVA, C, CPP, H, HPP, GO, RS, SH, BASH, CSS). Legacy DOC must be saved as DOCX first; active markup (HTML/SVG/XML), other Office formats, archives, audio and video are not supported yet; unsupported extensions report an explicit error.

| Item | Ceiling | Source |
|------|---------|--------|
| Media references per message | 8 | Server `MAX_MESSAGE_MEDIA` |
| Images per message | 4 | Server `MAX_MESSAGE_IMAGES` |
| Files per message | 4 | Client staging gate |
| One document | 200 MiB (default) | Server `media.max_file_bytes`, advertised as `media_max_bytes.file` |
| One image | 20 MiB (default) | Server `media.max_image_bytes` |
| One audio/video | 300 MiB (default) | Server `media.max_video_bytes` |
| Total media bytes per message | 400 MiB (default) | Server `media.max_message_bytes` |
| Raw draft images combined | 50 MiB | Client |

Client ceilings are mirrored in the SDK's `MediaLimits` and only fail fast locally; enforcement happens server-side at upload and send. Uploads use the per-kind ceiling advertised in the handshake, so a gateway config change is picked up automatically.

The image picker requires both `media_v2` and `image_model_support == "supported"`, matching the server's `validate_image_model`: a text-only persona cannot pick images to send.

## Persistence and crash recovery

Original copies and the manifest live in App-private `filesDir/chat-file-attachments`. Filenames are display-only; copy paths are built solely from random draft ids. The atomically written manifest scopes drafts by gateway address plus the real session id. After a process restart, interrupted imports show a retryable error and send failures retain drafts and text.

References are persisted before sending; a referenced file keeps its copy after draft removal so history that depends on it stays intact. Unreferenced copies are also retained conservatively rather than garbage-collected.

Once uploaded, a draft holds a `MediaRef` (`media_id`, `kind`, `mime`, `bytes`, `name`, `sha256`). Sending submits only `media_ids`; history rebuilds cards from the server's `media` array and never depends on phone-local paths.

## Protocol

Capability bits are advertised by the WebSocket `session_start`; absence means an older Gateway and the App prompts an upgrade:

```json
{
  "type": "session_start",
  "media_v2": true,
  "media_upload_stream": true,
  "media_range": true,
  "media_video": true,
  "media_max_bytes": {"image": 20971520, "file": 209715200, "video": 314572800},
  "image_model_support": "supported"
}
```

Upload is a raw byte stream; the display name travels in `X-Media-Name` and the declared MIME in `Content-Type`:

```
POST /api/sessions/{id}/media
X-Media-Name: notes.md
Content-Type: text/markdown

<raw bytes>
```

`201` returns a `MediaRef`. Sending a message:

```json
{"type":"message","content":"summarize this","media_ids":["med_91d28a02c9464d14adbabfc53a0f0bb4"]}
```

History returns a `media` array of `MediaRef`, never byte content, and no longer a `files` array. `attachments` survives only as the server's internal vision carrier and is not part of the client protocol surface.

Document content is read by the model through `media_read`: parameters `media_id` (required), `start` (default 0), `count` (default 8000, max 200000); offsets count Unicode code points and are zero-based, end-exclusive. It returns `content`, `start`, `next`, `eof`, `total_chars`; continue with `start=next` until `eof=true`. The tool is implemented server-side, so the phone need not be online holding the original.

## Rendering and playback

- Bytes are always fetched by opaque id over authenticated HTTP; server-local paths are never handed out.
- Image previews use the App-owned disk cache `cacheDir/rich-media/images`, capped at 100 MiB, whose size can be inspected and cleared in the Data settings. It stores media previews only, never chat transcripts.
- Audio and video stream by default; the player adds `Range` headers itself when seeking, and the server supports `206` and `ETag`.
- A video may carry a `poster_media_id`; the poster shows until the user taps play.
- An `offloaded` workspace snapshot (`wm_*`, source above the 32 MiB threshold) has no retained bytes; once the source is deleted, reads return `410` and the UI shows "media unavailable".
- The session Album lists this session's media and supports saving to the system gallery.

## Sharing from other Apps

Select images or files in the system gallery or a file manager, tap Share and choose ClawSeed. Single items, multiple items and mixed image/file shares are supported. Each share opens a separate new session, attachments join the draft, accompanying text fills the composer, and the user taps send; existing session drafts are never overwritten.

The share entry reads `EXTRA_STREAM` and `ClipData`, deduplicates identical URIs, and copies temporarily granted content into private storage first. Page restoration reuses the same share identity and stable ids to avoid duplicate imports. Photo access permission is not a prerequisite for receiving a single share; the sender must grant read access to that content.

Share-side limits (client gates, more conservative than direct picking):

| Item | Ceiling |
|------|---------|
| Images / files count | 4 each |
| One raw image | 50 MiB |
| One file | 20 MiB |
| Files combined per share | 50 MiB |
| Total per share | 100 MiB |

Unreadable, damaged or unsupported files report a per-item error without affecting the rest. If the connection is not ready, share copies are retained and imported into the draft once it succeeds; the model is never invoked automatically. After import, the server's per-kind ceilings still apply.

## Verification

```bash
cargo test -p clawseed-api -p clawseed-agent -p clawseed-gateway -p clawseed-tools --lib
cd clients/android
./gradlew :sdk:core:test :sdk:android:test :sdk:embedded:test :app:testDebugUnitTest
```

On-device acceptance covers streaming upload with sha256 equality, `Range` resumes, cross-session access returning `404`, idempotent delete, history without a `files` key, `media_present` emitting v2 presentation blocks, and correct `media_read` pagination.