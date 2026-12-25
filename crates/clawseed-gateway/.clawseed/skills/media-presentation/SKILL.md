# 多媒体展示

当用户要求展示图片、播放音频、播放视频或把媒体结果返回客户端时使用这个 Skill。

显式展示当前会话已有的媒体时使用 Android 客户端提供的 `media_present` 工具，并传入
`media_ids`（`med_` 或 `wm_`）。这些 ID 必须属于当前会话，可来自用户上传或工具产物。
展示内嵌网关当前会话 workspace 里的文件时改用 `path`（相对**当前会话 workspace**，
即系统提示 `Working directory` 指向的目录）。若相对路径不在会话 workspace 中，会回退到
网关锚点 workspace（`.clawseed/workspace`）查找，因此旧的 `personas/...` 等锚点相对路径
仍可用；不能传绝对路径。客户端读取该文件并上传为会话媒体后返回 `media_id`。
`media_ids` 与 `path` 只能选一个。`path` 模式按文件内容自动识别图片、音视频和文档，
`media_type` / `mime_type` 仅作为识别失败时的提示，不会因猜测不一致而拒绝已识别的文件。
只有引用缺少元数据的 `wm_` ID 时才需要显式传 `media_type`。`path` 以 `.html` / `.htm` /
`.svg` 结尾时不上传到媒体库，而是作为自包含网页内容直接返回（上限 256 KiB，同目录外部
资源不加载、不联网），适合展示模型生成的单文件 HTML 或 SVG 图表。`path` 仅适用于内嵌网关，
远程网关请通过插件/工具产出已有 `media_id` 或 `presentation`。
插件已经返回 `presentation` 时直接使用已有结果，不要再次调用 `media_present`。

图片分析由视觉模型或图片处理插件完成。分析过程中需要展示图片时，再返回
`presentation` 或调用 `media_present`。

## 当前回合的媒体

用户上传的媒体已经由 Gateway 验证并解析。需要通过 Linux 插件处理时，插件的
`execute_tool` 请求会收到：

```json
{
  "params": {
    "context": {
      "output_dir": "/out/<call_id>",
      "media": [
        {
          "media_id": "med_...",
          "kind": "image",
          "name": "cat.png",
          "path": "/plugin/.clawseed-input/<call_id>/med_...",
          "mime_type": "image/png",
          "size_bytes": 12345,
          "width": 800,
          "height": 600,
          "excerpt": null
        }
      ]
    }
  }
}
```

直接读取 `params.context.media[*].path`。过大或已卸载的引用会带 `path: null` 与
`unavailable_reason: "too_large"`，此时只按元数据处理，不要假设字节存在；文档类引用的
`excerpt` 直接给出文本。当前回合已经提供媒体时，不要使用文件搜索工具在 workspace 中寻找
同一个文件，也不要要求用户再次提供宿主文件路径。这个路径只在本次插件调用期间有效，插件
不得保存或返回宿主绝对路径。

## 返回媒体

插件进程的当前目录是 `/plugin`，只用于插件代码，不能作为媒体输出目录。
`params.context.output_dir`（`/out/<call_id>`）是本次调用唯一的可写输出目录，
与 workspace 权限无关；生成文件写到这里，并在结果的 `media[]` 中声明。

manifest 必须显式声明 `"media_contract": 2`，并把 `permissions.media` 设为
`read` 或 `write`；两者缺一，宿主会拒绝任何媒体输出。

插件同时返回文本和媒体时，在 CETP `execute_tool` 的 `data` 中使用 `output`、`media`
和 `presentation`：

```json
{
  "output": "已生成天气图。",
  "media": [
    {
      "key": "weather",
      "kind": "image",
      "root": "out",
      "path": "weather.png",
      "mime_type": "image/png",
      "name": "weather.png"
    }
  ],
  "presentation": {
    "version": 2,
    "blocks": [
      { "type": "media", "kind": "image", "items": [{ "media_key": "weather" }] }
    ]
  }
}
```

宿主校验 `media[]` 的 root/path/MIME/大小/魔数后准入为会话媒体，把 presentation 里的
`media_key` 替换成 `media_id`，再持久化 presentation v2；模型只看到 `output`。
客户端按 `media_id` 读取字节。

声明规则：

- 每项声明恰好携带 `path`、`data_base64`、`url` 之一。
- `root` 默认 `out`。`root: "workspace"` 用于要留在项目里的产物，需要
  `permissions.media = "write"` 且 `permissions.workspace = "write"`；文件写入
  `/workspace` 下后以 workspace 相对路径声明。插件 `/workspace` 固定为网关锚点
  workspace（不是当前会话绑定的 persona/项目目录）；需要会话 workspace 内的持久产物时
  由主会话文件工具直接写入。`plugin` 目录只读，不能作为输出根。
- `data_base64` 上限 8 MiB；`url` 必须 HTTPS 且 `network=allow`，宿主下载后做
  SSRF 与大小校验。
- 文档类产物用 `kind: "document"`，presentation 用 `type: "file"` 块。
- 引用会话已有媒体时直接在 v2 items 里写 `media_id`，必须属于当前会话。
- 旧版 v1 `image`/`audio`/`video` 块（在 presentation 里内嵌 `media.path` 或
  `media.url`）一律拒绝，错误码 `PLUGIN_MEDIA_DECLARATION_REQUIRED`；宿主不再
  隐式解析 presentation 里的路径。
- 插件不要返回宿主绝对路径，也不要自行生成 `media_id`。

## 非媒体块的字段形状

`presentation.blocks` 是按 `type` 区分的联合体，除 `type` 外的字段随块类型而变，
字段名是严格的。缺字段或拼错字段会让宿主拒绝整个结果，而工具输出只显示
`invalid plugin tool presentation`，不会指出具体哪个字段错了，因此必须照下面的形状写。

| `type` | 必填字段 | 可选字段 |
| --- | --- | --- |
| `markdown` | `text` | 无 |
| `link` | `title`、`url` | `description`、`source`、`thumbnail` |
| `search_results` | `query`、`items` | 无 |
| `profile` | `title`、`summary`、`profile_version`、`requires_confirmation`、`items`、`actions` | `plan_id`、`operation_id` |
| `media` | `kind`、`items` | `status`、`job_id`、`prompt`、`revised_prompt`、`error` |
| `file` | `items` | 无 |

`markdown` 用的是 **`text`**，不是 `content`，也不是 `markdown`：

```json
{ "type": "markdown", "text": "已用 Sobel 算子生成边缘图。" }
```

`search_results` 的每个 item 必填 `title` 与 `url`，可选 `id`、`description`、
`source`、`thumbnail`。`link.url` 必须 HTTPS；`thumbnail` 是媒体引用对象而不是
URL 字符串，插件产出的媒体一律走 `media[]` 声明加 v2 `media` 块。`profile` 的
item 必填 `id` 与 `key`，可选 `before`、`after`、`source`、`status`；action 必填
`id`、`label`、`command`、`destructive`。

上限：最多 20 个块、每块最多 20 个媒体 item、10 条搜索结果、100 个 profile item，
序列化后的 presentation v2 不超过 16 KiB。被直接拒绝的只有旧版 v1
`image`/`audio`/`video` 块，上表中的块都可用。

文字与媒体同时返回时，放进同一个 presentation：

```json
{
  "output": "已生成边缘图。",
  "media": [
    {
      "key": "edges",
      "kind": "image",
      "root": "out",
      "path": "edges.png",
      "mime_type": "image/png",
      "name": "edges.png"
    }
  ],
  "presentation": {
    "version": 2,
    "blocks": [
      { "type": "markdown", "text": "Sobel 边缘图，200x150。" },
      { "type": "media", "kind": "image", "items": [{ "media_key": "edges" }] }
    ]
  }
}
```

## 远程工具（Android 桥接）

远程工具先把产物上传到 Gateway：`POST /api/sessions/{id}/media` 得到 `media_id`，
再在 `tool_result` 中引用。内联 Base64（`content_base64`）已退役。

```json
{
  "type": "tool_result",
  "id": "...",
  "output": "处理完成",
  "success": true,
  "assets": [{ "path": "outputs/result.png", "media_id": "med_..." }],
  "presentation": {
    "version": 2,
    "blocks": [
      { "type": "media", "kind": "image", "items": [{ "media_id": "med_..." }] }
    ]
  }
}
```

`assets` 把 presentation 相对路径映射到已上传的 `media_id`；presentation 直接引用
`media_id` 即可。Gateway 会校验 id 属于当前会话，客户端不会读取远程工具的文件路径。

## 规则

- `output` 用简短文字说明结果，供 Agent 继续推理。
- `presentation` 只放客户端需要渲染的内容；媒体一律用 v2 `media`/`file` 块，
  块内只有 `media_id`/`media_key` 与元数据，不放字节。
- 媒体块只包含与用户请求相关的内容，避免重复展示候选媒体。
- 用户只要求一张图片时返回一个 `media` 块、一个 item；用户要求比较时再返回多个。
- 已经有 `presentation` 时不要再次调用 `media_present`。
- 块字段名必须严格匹配 schema，`markdown` 用 `text`；一个字段写错会让整个
  presentation 被拒绝，而不是只丢掉那个块。
- 图表、指标和多图切换使用 `visualize-dashboard` Skill。
