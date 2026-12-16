# Android 媒体（media v2）

> 本文取代原「Android 对话文件附件」。文件 lane、`attachment_read` 与旧图片附件协议已整体退役，图片与文档统一走 media v2；文件名沿用历史路径以免外部链接失效。协议与限额的权威说明见[媒体（media v2）](modules/media.md)。

## 输入框与草稿

点击输入框的附件按钮展开面板：上层按新到旧横向显示最近图片，可勾选后添加；下层是「拍照」「相册」「文件」入口。最近图片需要照片访问授权，支持 Android 14 的部分照片授权；未授权时仍可通过系统相册选择图片。相册与文件入口支持多选，拍照结果加入当前会话草稿。启用 media v2 的会话另有「相册」入口，浏览本会话已准入的媒体。

图片和文档都是**先本地暂存、再流式上传**：

- 图片先保存本地原图并显示预览与「处理中」，再在后台编码和上传，不等待网关状态请求才显示草稿。所有所选图片统一缩到最长边 2560、以 JPEG 质量 88 重新编码（HEIC/HEIF 同样解码后转成 JPEG，并应用 EXIF 方向）；结果超过 5 MiB 时继续缩小。原始图片合计不超过 50 MiB。处理中断后保留本地原图供重试。
- 文档把原始字节复制到 App 私有目录，状态依次为 `importing` → `uploading` → `ready`，失败为 `failed`，支持移除与重试。客户端**不再解析文档**，excerpt 与分页由服务端 `media_read` 提供。

可以只发送媒体，也可以与问题一起发送；正文允许为空。

## 格式与限额

支持的文档格式：PDF、DOCX，以及 MD/Markdown、TXT、CSV、TSV、LOG、JSON/JSONL、YAML/YML、TOML、INI/CONF/CFG/Properties、SQL、RST 和常见代码文件（PY、JS、TS、TSX、JSX、DART、KT、JAVA、C、CPP、H、HPP、GO、RS、SH、BASH、CSS）。旧 DOC 须先另存为 DOCX；HTML/SVG/XML 等主动标记内容、其他 Office 格式、压缩包和音视频暂不支持；不支持的扩展名明确报错。

| 项 | 上限 | 来源 |
|----|------|------|
| 每条消息媒体引用数 | 8 | 服务端 `MAX_MESSAGE_MEDIA` |
| 每条消息图片数 | 4 | 服务端 `MAX_MESSAGE_IMAGES` |
| 每条消息文件数 | 4 | 客户端暂存门禁 |
| 单个文档 | 200 MiB（默认） | 服务端 `media.max_file_bytes`，握手 `media_max_bytes.file` 下发 |
| 单张图片 | 20 MiB（默认） | 服务端 `media.max_image_bytes` |
| 单个音频/视频 | 300 MiB（默认） | 服务端 `media.max_video_bytes` |
| 单条消息媒体总字节 | 400 MiB（默认） | 服务端 `media.max_message_bytes` |
| 草稿原始图片合计 | 50 MiB | 客户端 |

客户端上限镜像在 SDK `MediaLimits`，只用于本地快速失败；真正的强制点是服务端上传与发送时的复检。上传使用握手声明的 per-kind 上限，因此网关改配置后客户端自动跟随。

图片选择器同时要求 `media_v2` 与 `image_model_support == "supported"`，与服务端 `validate_image_model` 一致：纯文本分身不允许选图发送。

## 持久化与崩溃恢复

原始副本与清单保存在 App 私有 `filesDir/chat-file-attachments`。文件名只作显示用途，副本路径只由随机草稿 ID 构建。原子写入的清单按网关地址与真实会话 ID 隔离草稿；进程重启后中断的导入显示可重试错误，发送失败保留草稿及文字。

发送前持久化引用关系；已引用文件移除草稿后仍保留副本，避免删除历史会话依赖的内容。未引用副本目前也保守保留，不自动做磁盘回收。

上传成功后草稿持有 `MediaRef`（`media_id`、`kind`、`mime`、`bytes`、`name`、`sha256`）。发送时只提交 `media_ids`，历史恢复按服务端返回的 `media` 数组重建卡片，不依赖手机本地路径。

## 协议

能力位由 WebSocket `session_start` 声明，缺失即视为旧 Gateway，App 提示升级：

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

上传是原始字节流，显示名走 `X-Media-Name`，声明 MIME 走 `Content-Type`：

```
POST /api/sessions/{id}/media
X-Media-Name: notes.md
Content-Type: text/markdown

<原始字节>
```

`201` 返回 `MediaRef`。发送消息：

```json
{"type":"message","content":"总结一下","media_ids":["med_91d28a02c9464d14adbabfc53a0f0bb4"]}
```

历史消息返回 `media` 数组（`MediaRef`），不含字节内容，也不再有 `files` 数组。`attachments` 仅作为服务端视觉内部载体保留，不是客户端协议面。

文档内容由模型调用 `media_read` 读取：参数 `media_id`（必填）、`start`（默认 0）、`count`（默认 8000，上限 200000）；偏移按 Unicode 码点、零基右开；返回 `content`、`start`、`next`、`eof`、`total_chars`，用 `start=next` 续读直到 `eof=true`。该工具由服务端实现，不需要手机在线持有原文件。

## 渲染与播放

- 一律按不透明 id 走鉴权 HTTP 取字节，服务端本地路径不下发。
- 图片预览走 App 自有磁盘缓存 `cacheDir/rich-media/images`，上限 100 MiB，可在「数据」设置里查看占用并清除；该缓存只存媒体预览，不存对话记录。
- 音频与视频默认流式播放；播放器自行加 `Range` 头实现拖动，服务端支持 `206` 与 `ETag`。
- 视频可带 `poster_media_id` 封面，点击播放后才交给播放器。
- `offloaded` 的 workspace 快照（`wm_*`，源文件大于 32 MiB 阈值）字节不被存储保留；源文件删除后读取返回 `410`，UI 显示「媒体不可用」。
- 会话「相册」列出本会话媒体，支持保存到系统相册。

## 从其他 App 分享

在系统相册或文件管理器中选择图片、文件，点击分享并选择「爪籽」。支持单项、多项与图片/文件混合分享；每次分享打开独立的新会话，附件加入草稿，附带文字填入输入框，由用户点击发送，已有会话草稿不会被覆盖。

分享入口读取 `EXTRA_STREAM` 与 `ClipData`，去重相同 URI，临时授权内容先复制到私有目录；页面恢复使用同一次分享的标识与稳定 ID，避免重复导入。照片访问权限不是接收单次分享的前提，发送方需提供该内容的读取授权。

分享侧限额（客户端门禁，比直接选择更保守）：

| 项 | 上限 |
|----|------|
| 图片 / 文件各自数量 | 各 4 |
| 单张原始图片 | 50 MiB |
| 单个文件 | 20 MiB |
| 本次分享文件合计 | 50 MiB |
| 本次分享总量 | 100 MiB |

无法读取、损坏或不支持的文件逐项提示错误，不影响其余项。连接尚未就绪时分享副本保留，连接成功后再导入草稿，不会自动调用模型。导入后仍受服务端 per-kind 上限约束。

## 验证

```bash
cargo test -p clawseed-api -p clawseed-agent -p clawseed-gateway -p clawseed-tools --lib
cd clients/android
./gradlew :sdk:core:test :sdk:android:test :sdk:embedded:test :app:testDebugUnitTest
```

设备端验收覆盖：流式上传与 sha256 一致性、`Range` 续传、跨会话越权返回 `404`、删除幂等、历史无 `files` 键、`media_present` 产出 v2 展示块、`media_read` 分页正确。