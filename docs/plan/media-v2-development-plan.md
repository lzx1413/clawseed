# 多媒体数据管理与插件适配开发计划（media v2）

> 状态：已评审，待实施
> 日期：2026-12-11
> 范围：gateway、agent、tools、Android 客户端、插件协议
> 关联计划：[多 Workspace 会话开发计划](multi-workspace-development-plan.md)
> 说明：本计划负责媒体字节、媒体身份、展示协议和插件适配；workspace 选择、会话 cwd、外部存储根由多 Workspace 计划负责。两者共享 session 生命周期与 tombstone 删除语义。
> 许可：dsh-Go 是 AGPL-3.0。本文只提炼设计原则，不复制其代码、协议文本、常量表或素材。

## 1. 目标与非目标

目标：

1. 所有用户附件和工具媒体都有稳定的不透明 ID，客户端和模型都不依赖文件路径。
2. 字节、元数据、模型上下文、UI 展示四层分离。
3. 历史会话里的图片/文件不受 workspace 文件被覆盖、移动或删除的影响。
4. 支持图片、文件、音频、视频；生成媒体留在 workspace，Agent 可以继续使用。
5. 删除会话时媒体引用、字节和展示记录可确定地回收。

非目标：

- 不兼容旧的 `/api/sessions/{id}/attachments`、`/assets` 和 `attachments_json` / `files_json` 展示协议。
- 不兼容旧插件：CETP 版本号保持 2，但 v2 的媒体契约原地修改；不保留 `presentation.path` / `attachments` 适配层。
- 不在本期实现媒体生成服务或供应商适配；只提供媒体承载与展示。
- 不把视频作为模型输入；视频只作为 UI 媒体。
- 不把 media 身份绑定到 workspace；workspace 只参与路径解析。

## 2. 从 dsh-Go 借鉴的原则

| 原则 | dsh-Go 的做法 | ClawSeed v2 的落法 |
|---|---|---|
| 不透明附件 ID + 字节 RPC | `attachmentId` + `session/attachment` | `media_id` + `GET /api/sessions/{id}/media/{media_id}` |
| 元数据与字节分离 | 块里只放 `attachmentId/mediaType/bytes/width/height/name` | `MediaRef` 只放元数据，字节走媒体 API |
| 模型视图与 UI 视图分离 | 工具 `output` 给模型，`presentationMeta` 给 UI | `ToolResult.output` 给模型，`Presentation` 持久化给 UI |
| 先 staging/admit 再引用 | 文件上传拿 receipt，再进 prompt | 上传拿 `media_id`，prompt 只引用 `media_id` |
| workspace 文件按内容快照 | 图片快照 content-addressed + LRU | `workspace_media` + `media_objects` 内容寻址 |
| 展示元数据有预算、不含字节 | `presentationMeta` ≤ 8 KiB | `Presentation` ≤ 16 KiB，禁止 bytes |
| 生成媒体留在 workspace | 元数据只写路径，App 读工作区文件 | 工具返回 workspace 相对路径；网关快照成 `media_id` 供 UI |
| offloaded image | `offloaded: true`，模型只看到占位文字 | `MediaRef.offloaded`，provider 投影时降级 |
| 能力协商 | `session_start` 广告能力 | `session_start` 增加 `media_v2` 等能力位；CETP v2 原地修改，不做旧媒体回落 |

## 3. 数据模型

媒体字节存放在 `<anchor>/media/blobs/<sha256[0:2]>/<sha256>`，与 workspace / session 无关；身份和引用放 SQLite。

```sql
-- 不可变媒体对象；sha256 去重
CREATE TABLE media_objects (
    id          TEXT PRIMARY KEY,      -- med_<uuid>，对外唯一 ID
    sha256      TEXT NOT NULL UNIQUE,
    kind        TEXT NOT NULL,         -- image|audio|video|document
    mime        TEXT NOT NULL,
    bytes       INTEGER NOT NULL,
    width       INTEGER,
    height      INTEGER,
    duration_ms INTEGER,
    name        TEXT,                  -- 首次上传时的展示名
    created_at  TEXT NOT NULL,
    last_access TEXT NOT NULL
);
CREATE INDEX idx_media_objects_lru ON media_objects(last_access);

-- 谁引用了哪个媒体；session 是唯一 owner
CREATE TABLE media_refs (
    media_id    TEXT NOT NULL REFERENCES media_objects(id) ON DELETE CASCADE,
    session_key TEXT NOT NULL,
    owner_kind  TEXT NOT NULL,         -- upload|user_message|tool_result|presentation
    owner_id    TEXT NOT NULL DEFAULT '', -- message id / turn id / job id
    name        TEXT,                  -- 引用级展示名，可覆盖 media_objects.name
    created_at  TEXT NOT NULL,
    PRIMARY KEY (media_id, session_key, owner_kind, owner_id)
);
CREATE INDEX idx_media_refs_session ON media_refs(session_key);

-- workspace 文件快照；小文件复制进 media_objects，大文件只记路径
CREATE TABLE workspace_media (
    id          TEXT PRIMARY KEY,      -- wm_<uuid>
    session_key TEXT NOT NULL,
    path        TEXT NOT NULL,         -- snapshot 时的 canonical 绝对路径
    sha256      TEXT,
    bytes       INTEGER,
    mime        TEXT,
    kind        TEXT NOT NULL,
    turn_id     TEXT,
    media_id    TEXT REFERENCES media_objects(id),  -- NULL = 大文件按路径流式读取
    created_at  TEXT NOT NULL
);
CREATE INDEX idx_workspace_media_session ON workspace_media(session_key);

-- 缩略图/视频封面；可选
CREATE TABLE media_derivatives (
    media_id TEXT NOT NULL REFERENCES media_objects(id) ON DELETE CASCADE,
    variant  TEXT NOT NULL,            -- thumb|poster
    mime     TEXT NOT NULL,
    bytes    INTEGER NOT NULL,
    width    INTEGER,
    height   INTEGER,
    PRIMARY KEY (media_id, variant)
);
```

规则：

- `media_objects` 不可变；同 `sha256` 复用同一行，不同会话各自建 `media_refs`。
- `media_id` / `wm_id` 都是不透明 ID；客户端和模型永远看不到磁盘路径。
- `media_refs.session_key` 是访问控制的主键；`sessions.deleted_at IS NOT NULL` 时拒绝上传、读取和新增引用。
- `workspace_media.path` 只在服务端使用；`workspace_media.media_id` 为空表示大文件按路径流式读取。

## 4. 内容块与两套视图

媒体引用结构：

```rust
pub struct MediaRef {
    pub media_id: String,          // med_* 或 wm_*
    pub kind: MediaKind,           // image|audio|video|document
    pub mime: String,
    pub bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
    pub name: Option<String>,
    pub sha256: Option<String>,
    pub offloaded: bool,           // true = 只给 UI，不把字节发给模型
}
```

消息内容块：

```rust
pub enum ContentBlock {
    Text { text: String },
    Image { media: MediaRef, alt: Option<String> },
    Audio { media: MediaRef, title: Option<String> },
    Video { media: MediaRef, title: Option<String>, poster: Option<MediaRef> },
    File { media: MediaRef, excerpt: Option<FileExcerpt> },
    ToolCall { id: String, name: String, arguments: String },
    ToolResult { tool_call_id: String, is_error: bool, text: String },
    // UI-only，不进入模型上下文
    MediaCard { status: MediaStatus, items: Vec<MediaRef>, prompt: Option<String>, error: Option<MediaError> },
}
```

两套投影必须分开：

- **模型投影**：`Image` 在支持视觉的 provider 上读取字节并转成图片输入；不支持时用 `[image: name, 1024x768]` 占位。`offloaded` 的图片永远只给占位。`File` 把 excerpt 注入 user 消息文本，不提供路径。`Audio` / `Video` 只给元数据文字。`MediaCard` 不进入模型历史。
- **UI 投影**：块里只有 `media_id` 和元数据；客户端按 ID 拉字节。`MediaCard` 只存在于 `message_presentations`，模型看不到。

工具结果：

```rust
pub struct ToolResult {
    pub output: String,                 // 模型可读文本；可含 workspace 相对路径
    pub presentation: Option<Presentation>, // UI-only，持久化到 message_presentations
    pub media: Vec<MediaRef>,           // 本次工具产生的媒体，用于建 refs / GC
}
```

硬规则：

- `output` 不出现绝对路径、媒体字节、base64。
- `presentation` 不出现任何路径；媒体只用 `media_id`。
- workspace 相对路径可以出现在 `output`，因为模型在同一 cwd 下工作；但绝不进入 presentation 或客户端。

## 5. 上传与准入

### 5.1 配置

```toml
[media]
# 默认 <config.workspace_dir>/media
blob_dir = ""
max_image_bytes = 20971520          # 20 MiB
max_file_bytes = 209715200          # 200 MiB
max_video_bytes = 314572800         # 300 MiB
max_message_bytes = 419430400       # 400 MiB
snapshot_max_bytes = 33554432       # 32 MiB；超过则按路径模式
max_total_bytes = 2147483648        # 2 GiB；LRU
thumbnail_max_side = 512
```

环境变量：`CLAWSEED_MEDIA_BLOB_DIR`、`CLAWSEED_MEDIA_MAX_TOTAL_BYTES`。

流程：

1. 客户端选择文件，按 magic bytes 判断类型；本地先做大小和数量限制。
2. `POST /api/sessions/{id}/media`，原始字节流式上传，`X-Media-Name` 传文件名，`Content-Type` 传声明 MIME。
3. 服务端流式写入 `<anchor>/media/tmp/<session>/<uuid>`，边写边算 sha256、边校验字节上限；失败立即删除临时文件。
4. 校验 magic bytes、图片尺寸、MIME；图片默认归一化到最长边 2560、剥离 EXIF（可配置保留原图）。
5. 原子发布：`fsync` 后按 `sha256` 去重；已存在则复用 `media_objects`，否则 rename 到 `blobs/<sha[0:2]>/<sha>` 并插入行。
6. 插入 `media_refs(owner_kind='upload')`，返回 `MediaRef` + `media_id`。
7. prompt 只引用 `media_id`；客户端不再重复发送字节。
8. 未进入任何 user message 的上传在 24h 后 GC（`upload` ref 可升级为 `user_message`）。

限制建议：

| 类型 | 单文件上限 | 说明 |
|---|---:|---|
| 图片 | 20 MiB | png / jpeg / webp / gif；不接受 SVG/HTML |
| 音频 | 50 MiB | wav / mp3 / m4a / ogg / flac |
| 视频 | 300 MiB | mp4 / webm；只作为 UI 媒体 |
| 文档 | 200 MiB | pdf / docx / txt / md / csv |
| 单消息 | 400 MiB | 所有附件合计 |

错误码：`MEDIA_TOO_LARGE`、`MEDIA_UNSUPPORTED_TYPE`、`MEDIA_INVALID`、`MEDIA_STORAGE_FAILED`、`MEDIA_SESSION_GONE`。

文档 excerpt 由服务端生成，不再依赖客户端：

- txt / md / csv：存字符或记录区间。
- pdf / docx：服务端抽取文本；需要新增 `pdf-extract` / `docx-rs` 等依赖。首期可以先只存原文件并返回 `excerpt = None`，模型调用 `media_read` 读取；不要让该能力阻塞 media v2 主链路。
- `media_read(media_id, start, count)` 是服务端工具，替代旧的客户端 `attachment_read`；不再要求“原 Android 客户端在线”。

## 6. 工具媒体与 workspace 快照

工具产生媒体有两种返回方式：

1. `MediaRef::blob(media_id)`：工具直接生成或已经准入的媒体。
2. `MediaRef::workspace(path)`：工具在 cwd 下生成文件后返回相对/绝对路径，由网关快照。

快照规则：

- 用 `ctx.workspace_dir()` 解析相对路径，canonicalize，必须位于会话 cwd（或允许根）内；拒绝 symlink 逃逸和内部状态目录（`gateway/`、`memory/`）。
- 计算 sha256 和尺寸；`bytes <= media.snapshot_max_bytes`（默认 32 MiB，可配置）时复制进 `media_objects`，写 `workspace_media.media_id`。
- 超过阈值的大文件（典型是视频）写 `workspace_media.media_id = NULL`，保存 canonical path、sha256、bytes；读取时校验文件大小/哈希，缺失返回 `MEDIA_PATH_UNAVAILABLE`（410）。
- 同一路径同一内容重复快照复用 `media_objects`；同一路径内容变化生成新的 `wm_id`，旧消息仍指向旧快照。
- 生成媒体建议落在 `<session cwd>/generated/<UTC 日期>/`，模型 `output` 可写相对路径，presentation 只写 `media_id`。
- 插件本地媒体：`PluginMediaStore` 改为把插件输出路径准入到新 media 服务；snapshot root 必须等于插件进程 workspace（锚点），不能只把 `ctx.workspace_dir()` 传进去。插件的 `/out` 根、`media` 权限和输入物化约定见 §14。
- 远程工具：协议 v2 要求客户端先上传到 `/api/sessions/{id}/media`，在 `tool_result.assets[]` 里返回 `media_id`；base64 内联只作为旧客户端兼容路径（本期可移除）。
- `read_image` 返回 `Image` 块并附带 `media_id`；是否 `offloaded` 由工具参数决定，默认不 offload 以免模型看不到图。

## 7. 展示协议

`Presentation` v2 持久化到 `message_presentations.presentation_json`，不超过 16 KiB，不含字节：

```json
{
  "version": 2,
  "blocks": [
    {
      "type": "media",
      "kind": "image",
      "status": "done",
      "job_id": null,
      "items": [
        {
          "media_id": "med_...",
          "mime": "image/png",
          "bytes": 3145728,
          "width": 2048,
          "height": 2048,
          "duration_ms": null,
          "poster_media_id": null,
          "name": "cat.png"
        }
      ],
      "prompt": "画一只在窗台上打盹的橘猫",
      "revised_prompt": "午后逆光……",
      "error": null
    },
    {
      "type": "file",
      "items": [
        { "media_id": "med_...", "name": "report.pdf", "bytes": 102400, "mime": "application/pdf" }
      ]
    },
    { "type": "markdown", "text": "生成完成。" }
  ]
}
```

状态：`running | done | failed`。视频任务用 `job_id` 关联后台任务；完成/失败/取消更新同一条 presentation。客户端只按 `media_id` 拉字节；`poster_media_id` 也必须是媒体 ID。

`session_start` 增加能力位：

```json
{
  "media_v2": true,
  "media_upload_stream": true,
  "media_range": true,
  "media_video": true,
  "media_max_bytes": { "image": 20971520, "file": 209715200, "video": 314572800 }
}
```

旧客户端不广告 `media_v2` 时，服务端可以把媒体卡降级成 markdown 文字；本期也可以直接要求客户端升级。

## 8. API

```text
POST   /api/sessions/{id}/media                     # 流式上传，返回 MediaRef
GET    /api/sessions/{id}/media/{media_id}          # 字节；Range / ETag=sha256 / immutable
GET    /api/sessions/{id}/media/{media_id}/thumb    # 可选缩略图
GET    /api/sessions/{id}/workspace-media/{wm_id}   # 大文件按路径流式读取
GET    /api/sessions/{id}/media                     # 会话媒体列表（相册）
DELETE /api/sessions/{id}/media/{media_id}          # 删除本会话引用
```

鉴权：`require_auth` + `media_refs JOIN sessions ON session_key` + `sessions.deleted_at IS NULL`。跨会话读取返回 404 / 403；tombstone 会话返回 410 / `MEDIA_SESSION_GONE`。

响应头：`ETag: "<sha256>"`、`Cache-Control: private, max-age=31536000, immutable`、`Content-Disposition` 用清理后的文件名、`X-Content-Type-Options: nosniff`。

## 9. 与多 Workspace 的关系

- media 身份以 `session_key` 为 owner，不引入 `workspace_id`；workspace 只参与 `workspace_media.path` 的解析。
- `workspace_media` 保存 snapshot 时的 canonical 绝对路径和 session_key，不保存 workspace_id。
- 会话 cwd 是 write-once 的，因此快照路径在会话生命周期内稳定。
- workspace 被删除/移动时：已复制进 `media_objects` 的图片/音频继续可用；路径模式的大视频返回 410 `MEDIA_PATH_UNAVAILABLE`，客户端显示“源文件不可用”。
- 插件 workspace 仍固定为锚点；插件媒体快照使用插件进程 workspace，不跟随会话 cwd。
- 任何媒体路径都不进入客户端、模型 prompt、presentation 或日志。

## 10. 删除与 GC

1. 先写 tombstone；此后上传、读取、新增引用都检查 `sessions.deleted_at IS NULL`。
2. 删除 `media_refs WHERE session_key = ?`；删除 `workspace_media WHERE session_key = ?`。
3. `message_presentations` 随 message FK cascade 删除。
4. `media_objects` 按引用计数 GC：`NOT EXISTS (SELECT 1 FROM media_refs WHERE media_id = ?)` 且超过 grace period（默认 1h）才删文件与行。
5. 容量上限：`media.max_total_bytes`（默认 2 GiB），超限按 `last_access` LRU 回收无引用对象；有引用的对象不回收。
6. 重复 DELETE 幂等；已 tombstone 的会话再删返回成功或 `SESSION_NOT_FOUND`，不复活。
7. 不再需要旧 `collect_images` 的 24h cutoff；GC 以 refs 为准。

## 11. 迁移与兼容

不保留旧展示协议，但建议做一次数据迁移，避免用户历史图片直接消失：

- `image_attachments` → `media_objects` + `media_refs`；把消息里的 `att_<id>` 重写成 `med_<id>` 引用。
- `media_assets` → `media_objects` + `media_refs`；把 presentation 里的 `asset_id` 重写成 `media_id`。
- `messages.files_json` → `File` 块；服务端从未保存原文件字节，只能保留 excerpt，标记 `legacy_excerpt_only = true`，客户端显示只读文件卡。
- 旧端点 `/api/sessions/{id}/attachments`、`/assets` 迁移完成后返回 410 并指向新端点；不保留双写。
- 旧客户端：不再支持媒体上传/展示；文本对话仍可用。新客户端在 `session_start` 看到 `media_v2` 才启用新媒体 UI。

如果确认可以接受旧媒体丢失，也可以跳过迁移，直接删旧表和旧端点；默认建议迁移图片/资产，文件保留只读 excerpt。

## 12. Android 客户端

- 上传：选图/选文件后直接流式上传到 `/api/sessions/{id}/media`，拿到 `media_id`；composer 先显示本地字节，上传完成后切换到 `media_id`。
- 渲染：所有图片/视频/文件卡都按 `media_id` 从 `/api/sessions/{id}/media/{media_id}` 拉取；缓存键是不可变 `media_id`，不需要失效逻辑。
- 相册：`GET /api/sessions/{id}/media` 列会话媒体；全屏查看、左右滑、保存到系统相册。
- 视频：`Range` 流式播放，`poster_media_id` 做首帧；播放/暂停/拖动/后台恢复。
- 文件卡：显示 name/size/mime；预览走服务端 excerpt 或原文件字节；不再依赖客户端 `attachment_read`。
- 删除会话：清理本地 `media_id` 缓存和草稿目录。
- 离线：按 `media_id` 缓存；媒体不可变，除会话删除外无需失效。

## 13. 安全

- 媒体 ID 不可猜；访问必须经过 session + user 鉴权。
- magic bytes 校验，不信任 `Content-Type` 和文件名；拒绝 SVG、HTML、可执行文件。
- 图片解码限制尺寸和内存；剥离 EXIF；可选重新编码。
- 快照路径 canonicalize + `starts_with(session cwd)`；拒绝 symlink、`..`、内部状态目录。
- Range 请求做边界检查；`Content-Disposition` 文件名做安全化。
- `Presentation` 限制 16 KiB，禁止 bytes；`media_read` 限制 offset/count。
- blob 文件 `0600`、目录 `0700`；不使用符号链接。

## 14. 插件适配（CETP v2 原地修改）

插件仍然通过 CETP over stdio 工作，版本号保持 **CETP v2**，但 v2 的媒体契约原地修改：`execute_tool` 的媒体输入/输出 schema 直接替换，不保留旧字段，也不提供兼容层。变化集中在 **execute_tool 的输入 `context.media`、输出 `media[]`、manifest 的 `media_contract` / `permissions.media`**。宿主负责把路径/字节准入成 `media_id`，插件不直接接触 blob store。

### 14.1 输出根

插件生成媒体时，必须声明文件来自哪个根：

| `root` | 宿主解析到 | 允许条件 |
|---|---|---|
| `out` | 本次调用的 `/out/<call_id>/`（宿主临时目录） | `permissions.media` 为 `read` 或 `write`；推荐所有生成媒体使用 |
| `workspace` | 真实 workspace（锚点） | 仅 `permissions.workspace = "write"`；用于要留在项目里的产物 |
| `plugin` | 插件包目录（只读资源） | 只能读，不能作为生成输出 |

`/out` 由宿主在 `spawn_linux_plugin` 时挂载，和 workspace 权限无关；`workspace=read` / `none` 的插件也能生成媒体，不会再出现“写到只读快照、宿主却去锚点找文件”的问题。宿主在每次 `execute_tool` 前创建 `/out/<call_id>/`，并通过 `context.output_dir` 告诉插件本次调用的可写目录。

`out` 路径必须是相对路径、普通文件、无 `..`、无符号链接；宿主在调用结束、释放插件进程锁之前完成准入并清理，避免下一次调用覆盖同名文件。

### 14.2 插件结果 v2

插件返回：

```json
{
  "output": "已生成 cat.png",
  "media": [
    {
      "key": "cat",
      "kind": "image",
      "root": "out",
      "path": "cat.png",
      "mime_type": "image/png",
      "name": "cat.png"
    }
  ],
  "presentation": {
    "version": 2,
    "blocks": [
      { "type": "media", "kind": "image", "items": [{ "media_key": "cat" }] }
    ]
  }
}
```

宿主处理顺序：

1. 校验 `media[]` 的 `root/path/mime/大小/magic`。
2. 准入为 `media_id`，写入 `media_objects` + `media_refs(session, owner_kind='tool_result')`。
3. 把 presentation 里的 `media_key` 替换成 `media_id`，清空 `path` / `url`。
4. 持久化 presentation v2；模型只看到 `output`。

也允许 `media[]` 直接给 `data_base64`（≤ 8 MiB）或 `url`（HTTPS，需 `network=allow`，宿主下载后准入并做 SSRF/大小校验）；不允许把绝对路径、`file://`、`data:` 以外的内联形式交给客户端。

`presentation` 里的媒体块必须引用本次 `media[]` 的 `media_key`，或引用已有的 `media_id`。没有 `media[]` 声明的路径块一律拒绝，错误码 `PLUGIN_MEDIA_DECLARATION_REQUIRED`；不再接受 `presentation.path` 的隐式 workspace 解析。

### 14.3 输入媒体

宿主在 `execute_tool` 的 `params.context` 里提供：

```json
{
  "output_dir": "/out/<call_id>",
  "media": [
    {
      "media_id": "med_...",
      "kind": "image",
      "name": "cat.png",
      "mime_type": "image/png",
      "size_bytes": 12345,
      "width": 640,
      "height": 480,
      "path": "/plugin/.clawseed-input/<call_id>/med_...",
      "excerpt": null
    }
  ]
}
```

- `output_dir` 是本次调用唯一的可写输出目录；插件把生成文件写到这里，并在 `media[]` 里用 `root: "out"` + 相对 path 声明。
- `media` 来自当前用户消息的媒体块，以及工具参数里出现、且属于当前 session 的 `media_id`。
- 文件/图片复制到插件目录的 `.clawseed-input/<call_id>/`，调用结束即清理；插件只读取临时副本。
- 不再提供 `params.attachments` / `context.attachments`；插件只读 `context.media`。
- 单个输入默认最多物化 32 MiB；超过时只给元数据、`path = null`、`unavailable_reason = "too_large"`，避免把大视频复制进插件目录。需要处理大文件时，优先让插件用 `workspace=write/read` 读取项目文件，或后续增加宿主 `media_read` 请求。
- 文档可附带服务端生成的 `excerpt`；插件不需要自己解析 PDF/DOCX。

### 14.4 manifest 权限

新增：

```json
"schema_version": 1,
"media_contract": 2,
"protocol": { "versions": [2], "transport": "stdio" },
"permissions": {
  "workspace": "write",
  "media": "read",
  "network": "deny",
  "environment": []
}
```

`media_contract` 规则：

- 可选，唯一合法值是 `2`。
- 声明 `permissions.media` 为 `read` / `write`，或返回任何媒体块，必须显式写 `"media_contract": 2`。
- 缺失时按“纯文本旧插件”加载：可以继续使用，但媒体输入/输出会在运行时被拒，错误码 `PLUGIN_MEDIA_CONTRACT_REQUIRED`。
- 出现但不是 `2`：加载阶段拒绝，错误码 `PLUGIN_MEDIA_CONTRACT_UNSUPPORTED`。
- 纯文本插件可以同时省略 `media_contract` 和 `permissions.media`。

| `media` | 能力 |
|---|---|
| `none`（默认） | 不能接收输入媒体，不能返回路径/字节媒体；只能返回文本 |
| `read` | 可接收输入媒体；可向 `/out` 生成媒体；不能写 `root=workspace` |
| `write` | 在 `read` 基础上允许 `root=workspace`（还需 `workspace=write`） |

`media=write` 不等于任意文件写权限；它只表示“允许把 workspace 里的文件准入为会话媒体”。真正的写权限仍由 `workspace` 和文件工具沙箱控制。

### 14.5 实现位置

- `crates/clawseed-tools/src/plugins.rs`
  - `PluginManifest.media_contract` 与 `permissions.media` 解析、校验
  - 声明媒体权限但缺少 `media_contract: 2` 时在加载阶段拒绝
  - `PluginMediaAdmitter`（替代 `PluginMediaStore::snapshot`）
  - `plugin_tool_result` 解析 `media[]`，改写 presentation
  - `materialize_media` 生成 `context.media`；移除 `attachments`
  - 原地修改 CETP v2 的 `execute_tool` / response schema；`PROTOCOL_VERSION` 保持 2
- `crates/clawseed-tools/src/linux_exec.rs`
  - `spawn_linux_plugin` 增加 `/out` 挂载
  - `LinuxPluginGuard` 暴露 `out_dir` / `workspace_mount`
- `crates/clawseed-gateway/src/session_assets.rs`
  - 用新的 `MediaAdmitter` 实现替换 `snapshot`；准入到 `media_objects` / `media_refs`
- `crates/clawseed-gateway/src/remote_tool.rs`
  - 远程工具 `assets[]` 改为 `media_id` 或宿主准入 base64；不再把客户端 `path` 当服务端路径
- `crates/clawseed-agent/src/context.rs`
  - `ToolContext` 增加 `admit_media_path` / `admit_media_bytes` / `resolve_media`，插件宿主和内置工具共用

### 14.6 不兼容旧插件

这是刻意的破坏性变更，不写兼容层：

- CETP 版本号保持 2，但 v2 的 media schema 原地修改；不新增 v3，不保留兼容分支。
- manifest 增加 `media_contract: 2`。声明 `permissions.media` 为 `read` / `write` 但缺少该字段时，加载阶段就拒绝 `PLUGIN_MEDIA_CONTRACT_REQUIRED`；值不是 `2` 拒绝 `PLUGIN_MEDIA_CONTRACT_UNSUPPORTED`。
- 由于版本号不变，不能仅靠版本号区分新旧插件；宿主同时检查 `media_contract`、`permissions.media` 和运行时 schema。没有 `media_contract` 的纯文本旧插件仍可加载；一旦返回媒体块，运行时同样按 `PLUGIN_MEDIA_CONTRACT_REQUIRED` 拒绝。
- 不再接受 `presentation.path` 的隐式解析；插件必须返回 `media[]`，并在 presentation 里引用 `media_key` / `media_id`。
- 不再提供 `attachments` 别名；插件只读 `context.media`。
- `plugin_create` 脚手架、插件文档、示例插件统一生成修改后的 CETP v2 媒体契约。
- 不做“路径属于哪个根”的猜测，避免把旧插件的不确定性带进新存储；旧插件需要显式迁移。

### 14.7 安全与验收

安全：

- 所有 `root` 路径 canonicalize、拒绝 symlink/`..`/绝对路径；`out` 只能指向本次调用的临时目录。
- `workspace` 根必须等于插件进程 workspace（锚点），不能使用 `ctx.workspace_dir()` 冒充；插件仍按启动期 workspace 运行。
- 准入前校验 magic bytes、尺寸、文件大小和 MIME；`data_base64` / URL 同样走校验。
- 插件不能选择任意 `media_id` 读取；只物化当前 session 的引用，且 `permissions.media != none`。
- 会话已 tombstone 时准入失败 `MEDIA_SESSION_GONE`；不写入任何 blob/ref。

验收：

- `workspace=read` 插件向 `/out` 写图片，宿主准入成功，presentation 只有 `media_id`。
- `workspace=write` 插件返回 `root=workspace` 的项目产物，准入成功；覆盖同名文件后旧消息仍显示旧快照。
- `media=none` 插件返回路径媒体被拒；返回文本正常。
- 插件读取当前回合图片/文档，`context.media[].path` 可读，调用结束后临时目录被清理。
- 超过 32 MiB 的输入只给元数据，不复制；插件收到 `unavailable_reason`。
- 声明 `permissions.media` 但缺 `media_contract` → `PLUGIN_MEDIA_CONTRACT_REQUIRED`；`media_contract` 非 2 → `PLUGIN_MEDIA_CONTRACT_UNSUPPORTED`。
- 纯文本插件省略 `media_contract` 可以加载；返回媒体时按 `PLUGIN_MEDIA_CONTRACT_REQUIRED` 拒绝。
- presentation 里的 `path` 没有 `media[]` 时返回 `PLUGIN_MEDIA_DECLARATION_REQUIRED`；`context.attachments` 不存在，插件必须读 `context.media`。
- 会话删除期间插件返回媒体 → `MEDIA_SESSION_GONE`，无残留 ref/blob。

## 15. 实施拆分与验收

实施拆分：

1. `feat(media): add content-addressed media store and media API`
2. `feat(agent): add media content blocks and model/UI projections`
3. `feat(tools): admit tool media and snapshot workspace files`
4. `feat(tools): rewrite CETP v2 media contract and add plugin media admission`
5. `feat(gateway): persist media presentations and enforce session-scoped media auth`
6. `fix(gateway): collect session media refs and blobs on deletion`
7. `feat(android): stream media upload and render media by id`
8. `chore(media): migrate legacy image/asset rows and retire old endpoints`
9. `docs: document media v2 and plugin media contract`

验收：

- 上传 png/jpeg/webp/gif、pdf/docx/txt/csv、mp4；大小/类型/尺寸/EXIF 校验；sha256 去重。
- A 会话的 `media_id` 不能通过 B 会话读取；tombstone 会话上传/读取返回 410。
- `Range` 请求、`ETag`、缩略图、文件名安全化。
- 覆盖 workspace 文件后，旧消息仍显示旧快照；删除源文件后路径模式视频返回 410。
- 视觉模型收到图片字节；纯文本模型收到占位文字；`offloaded` 图片不进模型上下文。
- 文件 excerpt 由服务端生成；`media_read` 分页正确。
- 删除会话后 refs 清除、共享 blob 保留、无引用 blob 在 grace period 后回收。
- Android：流式上传、相册、视频播放、保存到相册、离线缓存、删除会话清理。
- 插件适配：`/out` 准入、`media_contract` 校验、输入物化与清理、旧媒体用法拒绝；详见 §14.7。

## 16. 已确认决策

1. 媒体管理与展示不兼容旧方案，按 dsh-Go 的附件服务 / 内容块 / workspace 快照思路重写为 media v2；旧客户端升级后使用。
2. 媒体身份保持 session 级，不引入 workspace 维度；workspace 只参与 `workspace_media.path` 解析。
3. 插件协议保持 CETP v2，原地修改媒体输入/输出 schema；不新增 v3，不保留 `presentation.path` / `attachments` 适配层。
4. manifest 增加 `media_contract: 2`；声明媒体权限或返回媒体块的插件必须显式声明，纯文本插件可省略。
5. 旧媒体数据做一次性迁移：图片/资产迁入新表，文件保留只读 excerpt；旧端点退役。

## 17. 待确认

- 旧媒体数据：默认迁移图片/资产、文件保留只读 excerpt；是否接受直接丢弃旧媒体需确认。
- media v2 的容量参数：单文件上限、单消息上限、workspace 快照复制阈值（默认 32 MiB）、全局 LRU 上限（默认 2 GiB）。
- 视频是否纳入 media v2 首发；若纳入，路径模式大文件的 410 语义需在客户端明确展示。
- `permissions.media=read` 是否包含向 `/out` 产出（本文按包含设计）。
- 是否把 `media_contract: 2` 设为所有插件必填（本文按仅媒体插件必填，纯文本插件可省略）。
