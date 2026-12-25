# 媒体（media v2）

ClawSeed 的媒体子系统按**内容寻址 + 不透明身份**重写：字节存于内容寻址 blob store，身份与引用存于 SQLite，客户端与模型都只看到 `media_id`，永远看不到服务端本地路径。图片、音频、视频、文档走同一条管线；展示协议 v2 负责 UI 卡片，模型投影与 UI 投影严格分离。

本文覆盖存储与身份、HTTP API、消息引用与模型投影、`media_read`、展示协议 v2、插件媒体契约、workspace 快照与回收。旧图片附件 / asset / 文件 lane 已整体退役，见文末[退役说明](#retirement)。

## 设计原则

- **字节与身份分离**：blob 以 `sha256` 命名，天然去重；同一份内容被多个会话引用时只存一份。
- **身份是 session 级**：`media_id` 的鉴权绑定到会话，不引入 workspace 维度。A 会话的 id 不能通过 B 会话读取。
- **不透明 id，不下发路径**：客户端按 id 走鉴权 HTTP 取字节；服务端本地路径不出现在任何客户端可见字段里。
- **UI 与模型投影分离**：展示块只进 UI，绝不投影进模型历史；模型只拿到字节（视觉图片）或元数据文本（其余）。
- **不可变 + 可范围读取**：媒体对象一经准入即不可变，`sha256` 直接充当 HTTP `ETag`，支持 `Range` 续传与视频拖动。

## 身份与存储

| 前缀 | 含义 | 字节来源 |
|------|------|----------|
| `med_<uuid>` | 内容寻址存储对象 | blob store，永久保留（受 LRU 预算约束） |
| `wm_<uuid>` | workspace 文件快照 | 小文件复制进 blob store；大文件留在 path 模式 |

`MediaRef` 是统一的元数据载体（`clawseed-api/src/media.rs`）：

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

- `kind` 取值 `image` / `audio` / `video` / `document`，是稳定的 wire 与 SQLite 表示。
- `width` / `height` / `duration_ms` 按需出现。
- `sha256` 为小写十六进制，同时作为 HTTP `ETag`。
- **`offloaded`** 标记字节未被存储保留的引用（path 模式的大 workspace 文件）。此类引用**不得**展开进模型输入，也不得当作持久字节去取；源文件被删除后按 `410 Gone` 处理。
- 只有 `image` 可作为像素送进视觉模型（`MediaKind::is_model_input`）；音频与视频是纯 UI 媒体，对模型只呈现元数据文本。

blob 落盘布局为 `<blob_dir>/<sha256[0:2]>/<sha256>`；`blob_dir` 留空时解析为 `<workspace_dir>/media`。完整路径策略见[多 Workspace 与路径策略](workspaces.md)。

## 配置与限额

`[media]` 配置段（`clawseed-config/src/schema/media.rs`）：

| 键 | 默认值 | 说明 |
|----|--------|------|
| `blob_dir` | 空 | blob store 根；空 = `<workspace_dir>/media` |
| `max_image_bytes` | 20 MiB | 单张图片上限 |
| `max_file_bytes` | 200 MiB | 单个文档上限 |
| `max_video_bytes` | 300 MiB | 单个音频/视频上限 |
| `max_message_bytes` | 400 MiB | 单条消息引用的媒体总字节上限 |
| `snapshot_max_bytes` | 32 MiB | workspace 文件复制进 blob store 的阈值；超过则留 path 模式 |
| `max_total_bytes` | 2 GiB | blob store 总预算，超出按 LRU 淘汰无引用对象 |
| `thumbnail_max_side` | 512 | 缩略图最长边 |
| `gc_grace_secs` | 3600 | 无引用对象变为可回收前的宽限期 |
| `image_max_side` | 2560 | 上传图片归一化到的最长边（并剥离 EXIF） |
| `keep_original_image` | false | 保留上传原图字节而不归一化 |

消息级硬上限（代码常量，非配置）：

| 常量 | 值 | 位置 |
|------|-----|------|
| `MAX_MESSAGE_MEDIA` | 8 | `clawseed-api/src/media.rs` |
| `MAX_MESSAGE_IMAGES` | 4 | `clawseed-gateway/src/session_attachments.rs` |

HTTP 请求体上限取三类 per-kind 上限的最大值；存储层再按**实际探测出的 kind** 用更紧的上限复检，因此声明 MIME 无法绕过限制。

## HTTP API

全部端点复用 Gateway 认证并校验会话归属。未启用会话持久化时返回 `501 Not Implemented`。上传前需先建立 WebSocket 会话。

| 方法与路径 | 说明 |
|------------|------|
| `POST /api/sessions/{id}/media` | 流式上传，`201` 返回 `MediaRef` |
| `GET /api/sessions/{id}/media` | 列出本会话媒体，`200` 返回 `{"media": [...]}` |
| `GET /api/sessions/{id}/media/{media_id}` | 鉴权读取字节，支持 `ETag` / `Range` |
| `DELETE /api/sessions/{id}/media/{media_id}` | 解除本会话引用，`204 No Content` |
| `GET /api/sessions/{id}/media/{media_id}/thumb` | 缩略图，`ETag` 为 `<sha256>-thumb` |
| `GET /api/sessions/{id}/workspace-media/{wm_id}` | 读取 workspace 快照字节 |

### 上传

请求体是**原始字节流**，不使用 JSON 或 multipart。显示名由 `X-Media-Name` 头携带（支持百分号编码），声明 MIME 由 `Content-Type` 携带；两者都会对照实际内容重新校验。

body 分块直接写入暂存文件，内存占用与上传大小无关。中途出错会丢弃暂存字节，不留半个对象。成功返回 `201` 与完整 `MediaRef`。

### 读取

- `ETag` = `sha256`（缩略图为 `<sha256>-thumb`），配合 `If-None-Match` 命中返回 `304`。
- `Accept-Ranges: bytes`；`Range` 命中返回 `206` 与 `Content-Range: bytes start-end/size`。
- 不可满足的范围返回 `416` 与 `Content-Range: bytes */size`。
- 对象不可变，因此可长期缓存。

### 错误映射

| 状态码 | `MediaError` | 含义 |
|--------|--------------|------|
| `400` | `Invalid` | 参数或内容非法 |
| `404` | `NotFound` | id 不存在或不属于本会话 |
| `410` | `SessionGone` / `PathUnavailable` | 会话已 tombstone，或 path 模式源文件已不可用 |
| `413` | `TooLarge` | 超过 per-kind 上限 |
| `415` | `UnsupportedType` | 内容类型不支持 |
| `500` | `StorageFailed` | 存储失败 |
| `501` | — | 未启用会话持久化 |

错误体统一为 `{"code": "...", "error": "..."}`，`code` 例如 `MEDIA_TOO_LARGE`。

## 消息引用与模型投影

客户端发送消息时用 `media_ids` 引用已准入的媒体：

```json
{"type": "message", "content": "看看这张图", "media_ids": ["med_…"]}
```

- 单条消息最多 `MAX_MESSAGE_MEDIA`（8）个引用，其中视觉图片最多 `MAX_MESSAGE_IMAGES`（4）张。
- 总字节受 `max_message_bytes` 约束；同一对象若同时出现在两个通道只计一次。
- 正文允许为空（纯媒体消息）。
- 服务端在组装回合时执行 `validate_image_model`：向非视觉模型发送图片会被拒绝。

**模型投影**：

- 视觉图片以像素送达模型（`attachments` 是视觉内部载体，保留在历史里，不作为客户端协议面）。
- 其余媒体只展开 `media_context_text`：一段标注为不可信来源材料的元数据文本，逐条给出 `[kind: name, WxH]` 与 `media_id`，并提示用 `media_read` 读取文档内容。该文本**只在构造 provider 请求时展开**，持久历史保留原始问题与结构化元数据。
- `offloaded` 引用不进模型上下文。
- 纯文本模型收到占位文字而非字节。

历史消息响应包含 `media` 数组（`MediaRef`），不含字节内容。

### `media_read`

服务端生成文档 excerpt，客户端不再解析文档。工具契约（`clawseed-tools/src/media_read.rs`）：

| 参数 | 必填 | 默认 | 说明 |
|------|------|------|------|
| `media_id` | 是 | — | 已准入文本文档的 `med_*` 或 `wm_*` |
| `start` | 否 | 0 | 零基字符偏移 |
| `count` | 否 | 8000 | 最大返回字符数，上限 200000 |

偏移按 **Unicode 码点**计数，区间**零基、右开**。返回 `MediaPage`：

```json
{"media_id": "med_…", "content": "…", "start": 0, "next": 8000, "eof": false, "total_chars": 12345}
```

`next` 存在即表示还有内容，用 `start=next` 续读直到 `eof=true`。二进制文档（pdf/docx）由服务端提取文本后按同一契约分页。缺失 id、越权、非法区间返回工具错误。

## 展示协议 v2

`ToolPresentation`（`clawseed-api/src/tool.rs`）同时接受 `version: 1` 与 `version: 2`，但**媒体块必须 v2**。

- v1 仍可用：`markdown`、`link`、`search_results`、`profile`。
- v2 新增：`media`、`file`。
- 一个回合内任一工具产出 v2，整体展示升为 v2（`merge_turn_presentations`）。

| 常量 | 值 |
|------|-----|
| `MAX_BLOCKS` | 20 |
| `MAX_MEDIA_ITEMS` | 20 |
| `MAX_SEARCH_RESULTS` | 10 |
| `MAX_PROFILE_ITEMS` | 100 |
| `MAX_V2_BYTES` | 16 KiB（含 `web` 块时另按 2× 内联内容字节放宽转义余量） |
| `MAX_WEB_BYTES` | 256 KiB（所有 `web` 块内联内容合计上限） |

`media` 块携带 `kind`、可选 `status` / `job_id` / `prompt` / `revised_prompt` / `error`，以及 `items`；`file` 块只携带 `items`，用于文档卡片；`web` 块携带 `kind`（`html` / `svg`）、可选 `title` 和内联 `content`，客户端在隔离 WebView 中渲染（禁网、禁文件访问、无 JS 桥）。三者都是 **UI-only，绝不投影进模型历史**；`web` 内容随 presentation 持久化，不新增可访问的主动内容 HTTP 端点。

`PresentationMediaItem` 中 **`media_id` 与 `media_key` 恰选其一**：

- 插件在结果里声明 `media_key`；宿主准入媒体后，在持久化与下发客户端之前把 key 改写为不透明 `media_id`，并从权威存储记录回填 `mime` / `bytes` / `width` / `height` / `duration_ms` / `name` 等元数据。
- 已准入媒体直接用 `media_id`。
- 视频可用 `poster_media_id` 指定封面，客户端点击播放后才交给支持 Range 的播放器。

展示只能来自工具结果（`ToolResult.presentation`），模型无法直接撰写。产出入口只有两个：CETP 插件的 `data.presentation`，以及客户端远程工具 `media_present`。

### `media_present`（Android 桥接）

| 参数 | 说明 |
|------|------|
| `media_ids` | `med_*` / `wm_*`，最多 8 个 |
| `path` | 仅内嵌网关：相对当前会话 workspace（`session_start.cwd`）的媒体路径，找不到时回退到网关锚点 workspace；与 `media_ids` 互斥。`path` 以 `.html` / `.htm` / `.svg` 结尾时不进入媒体库，而是读取为自包含 `web` 块（上限 256 KiB） |
| `media_type` | 可选，`image` / `audio` / `video` / `document`；`path` 模式按内容自动识别（此参数作为识别失败时的提示），`wm_*` 缺少元数据时用于指定类型 |
| `mime_type` | 可选，与检测到或会话记录的 MIME 校验 |

输出 `version: 2`，图片走 `type: "media"` 块、文档走 `type: "file"` 块（items 内为 `media_id`），`path` 的 HTML/SVG 文件走 `type: "web"` 块（内联内容）。旧的 `attachment_ids` 参数已退役。

## 插件媒体契约

CETP 保持 v2，媒体输入/输出 schema 原地重写，**不新增 v3，不保留 `presentation.path` / `attachments` 适配层**。

### manifest 门禁

- `media_contract` 唯一合法值是 `2`。
- 声明了 `permissions.media != none`，或返回媒体块的插件，**必须**显式写 `media_contract: 2`；纯文本插件可省略。
- 违规错误码：`PLUGIN_MEDIA_CONTRACT_REQUIRED`（应声明而未声明）、`PLUGIN_MEDIA_CONTRACT_UNSUPPORTED`（值不是 2）。
- `permissions.media = none` 却返回媒体：`PLUGIN_MEDIA_PERMISSION_DENIED`。

### 输入

`params.context` 提供：

- `output_dir`：本次调用的产出目录，形如 `/out/<call_id>`，与 workspace 权限无关。
- `media`：本回合已准入的输入媒体项。

### 输出

插件返回 `{ "output": ..., "media": [...], "presentation": ... }`。媒体**单独声明**，宿主先准入再让任何东西到达客户端。

`media[]` 每项（`PluginMediaDeclaration`）：

| 字段 | 必填 | 说明 |
|------|------|------|
| `key` | 是 | 本次结果内唯一的引用键，供 presentation 的 `media_key` 使用 |
| `kind` | 是 | `image` / `audio` / `video` / `document` |
| `root` | 否 | 字节来源根，默认 `out` |
| `path` | 三选一 | 相对 `root` 的路径，禁止 `..` |
| `data_base64` | 三选一 | 内联字节，上限 **8 MiB** |
| `url` | 三选一 | 远程字节，必须 HTTPS |
| `mime_type` | 否 | 声明 MIME，仍按内容复检 |
| `name` | 否 | 显示名 |

`path` / `data_base64` / `url` **恰选其一**。

`root` 规则：

| root | 要求 |
|------|------|
| `out`（默认） | 解析到本次调用产出目录；越界、缺失、目录已消失均报 `PLUGIN_MEDIA_PATH_INVALID` |
| `workspace` | 需 `media=write` **且** `workspace=write`，且插件确有 workspace 挂载 |
| `plugin` | 拒绝：插件目录只读，不能作为媒体产出根 |
| 其他 | `PLUGIN_MEDIA_PATH_INVALID` |

`url` 下载需 `network=allow`，且必须 HTTPS；宿主做主机白名单与 SSRF 校验（解析到私网地址即拒绝），并复检大小。相关错误码：`PLUGIN_MEDIA_PERMISSION_DENIED`、`PLUGIN_MEDIA_URL_INVALID`。

其余错误码：`PLUGIN_MEDIA_KIND_MISMATCH`（声明 kind 与实际内容不符）、`PLUGIN_MEDIA_TOO_LARGE`（内联超 8 MiB）、`PLUGIN_MEDIA_DECLARATION_REQUIRED`。

### 旧媒体用法一律拒绝

结果里出现 v1 媒体块（`ContentBlock::Image` / `Audio` / `Video` 直接内嵌媒体）会被 `reject_legacy_media_blocks` 拒绝，报 `PLUGIN_MEDIA_DECLARATION_REQUIRED`，提示改用 `media[]` 声明 + v2 媒体块引用 `media_key` / `media_id`。**没有兼容分支**。

完整示例与权限规则见内置 skill `plugin-authoring` 与 `media-presentation`，以及 [CETP v2](../external-tool-protocol-v2.md)。

## workspace 快照

工具产出或引用 workspace 文件时，宿主按 `snapshot_max_bytes`（默认 32 MiB）决定形态：

- **小于等于阈值**：复制进内容寻址 store，得到 `med_*`，字节永久保留。源文件之后被覆盖或删除，旧消息仍显示旧快照。
- **大于阈值**：留在 path 模式，得到 `wm_*` 且 `offloaded = true`。字节不进模型上下文；源文件被删除后读取返回 `410 Gone`，客户端需明确展示不可用。

## 回收与一致性

- 无引用对象在 `gc_grace_secs`（默认 3600s）宽限期后变为可回收。
- blob store 超出 `max_total_bytes`（默认 2 GiB）时按 LRU 淘汰无引用对象。
- 删除会话是事务操作：清除该会话的媒体引用，**共享 blob 保留**（其他会话可能仍引用），无引用 blob 走宽限期回收。
- 仍被消息引用的对象不会被清理。

## 客户端

`session_start` 声明能力位，缺失即视为旧 Gateway：

| 字段 | 含义 |
|------|------|
| `media_v2` | 是否启用 media v2（等价于启用了会话持久化） |
| `media_upload_stream` | 支持流式上传 |
| `media_range` | 支持 Range 读取 |
| `media_video` | 支持视频 |
| `media_max_bytes` | `{image, file, video}` 三类上限 |
| `image_model_support` | 绑定模型是否接受图片像素：`supported` / `unsupported` / `unknown` |

`/api/status` 提供 `plugin_media_supported` 与扁平的 `image_model_support`。

客户端行为：

- 上传走流式，避免大文件在内存里存两份；本地暂存副本用于崩溃恢复与重试。
- 渲染一律按不透明 id 走鉴权 HTTP；播放器自行加 `Range` 头实现拖动。
- 图片选择器同时要求 `media_v2` 与 `image_model_support == "supported"`，与服务端 `validate_image_model` 门禁一致。
- 文档 excerpt 与分页由服务端 `media_read` 提供，客户端不解析文档。
- 远程工具产物先 `POST /api/sessions/{id}/media` 上传，再用 `media_id` 引用；内联 base64 载荷已退役。

## 退役说明 {#retirement}

以下内容已**整体移除**，不保留兼容分支，也不做数据迁移（旧媒体数据直接丢弃）：

- 端点：`POST/GET /api/sessions/{id}/attachments`、`/api/sessions/{id}/assets/{asset_id}`。
- 能力位：`session_start.file_attachments_supported`、`session_start.image_attachments_supported`、`/api/status.file_attachments_supported`、`/api/status.image_attachments` 对象。
- 存储：`media_assets`、`image_attachments` 旧表与旧列，`messages.files_json` 文件 lane。
- 客户端工具：`attachment_read`（由 `media_read` 取代）；`media_present` 的 `attachment_ids` 参数（由 `media_ids` 取代）。
- 消息字段：用户消息的 `files` 数组；`attachments` 仅作为视觉内部载体保留。
- SDK：`FileAttachment`、`ImageAttachment`、`FileAttachmentLimits`、`AttachmentReadResult` 及 `uploadImage` / `readImage` / `imageUrl` / `assetUrl`。

未匹配路径的非 GET 请求由 SPA fallback 统一返回 `405`，因此旧端点的 POST 会得到 `405` 而非 `404`。