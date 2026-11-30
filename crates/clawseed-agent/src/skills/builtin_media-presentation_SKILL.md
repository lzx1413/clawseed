# 多媒体展示

当用户要求展示图片、播放音频、播放视频或把媒体结果返回客户端时使用这个 Skill。

显式展示当前会话上传的图片时使用 Android 客户端提供的 `media_present` 工具，并传入
`attachment_ids`。`attachment_ids` 只用于图片，必须来自当前会话已经上传的图片。
插件已经返回 `presentation` 时直接使用已有结果，不要再次调用 `media_present`。
插件生成的文件由启用会话持久化的 Gateway 保存为会话资源后交给客户端读取。

图片分析由视觉模型或图片处理插件完成。分析过程中需要展示图片时，再返回
`presentation` 或调用 `media_present`。

## 当前回合的图片

用户上传的图片已经由 Gateway 验证并解析。需要通过 Linux 插件处理图片时，插件的
`execute_tool` 请求会收到：

```json
{
  "params": {
    "attachments": [
      {
        "id": "att_...",
        "path": "/plugin/.clawseed-input/images-.../att_...",
        "mime_type": "image/png",
        "size_bytes": 12345,
        "width": 800,
        "height": 600
      }
    ]
  }
}
```

直接读取 `params.attachments[*].path`。当前回合已经提供图片时，不要使用文件搜索工具在
workspace 中寻找同一张图片，也不要要求用户再次提供宿主文件路径。这个路径只在本次插件
调用期间有效，插件不得保存或返回宿主绝对路径。

## 返回媒体

插件进程的当前目录是 `/plugin`。这个目录用于插件代码，不能作为 App 媒体目录。
需要返回本地媒体时，插件必须声明 `workspace=write`，把文件写入 `/workspace` 下，
再把同一个文件转换为 workspace 相对路径返回。例如插件 `weather` 应写入
`/workspace/.clawseed/plugins/weather/media/weather.png`，返回
`.clawseed/plugins/weather/media/weather.png`。

插件或工具需要同时返回文本和媒体时，在 CETP `execute_tool` 的 `data` 中使用
`output` 和 `presentation`：

```json
{
  "output": "这是图片中的天气图。",
  "presentation": {
    "version": 1,
    "blocks": [
      {
        "type": "image",
        "media": {
          "url": "https://cdn.example.com/weather.png",
          "mime_type": "image/png"
        },
        "alt": "天气图"
      }
    ]
  }
}
```

插件生成本地媒体时，把文件写入 workspace 下的插件目录后，在工具结果的
`presentation` 中直接返回相对路径：

```json
{
  "type": "image",
  "media": {
    "path": ".clawseed/plugins/weather/data/weather.png",
    "mime_type": "image/png"
  }
}
```

执行宿主会校验这个相对路径，将文件保存为当前会话的独立副本并生成 `asset_id`。Android
客户端按 `asset_id` 读取文件。已经有 `presentation` 时不要再次调用 `media_present`。
插件不要返回宿主绝对路径，也不要生成 `asset_id`。

远程工具需要先把产物传回 Gateway，再返回 presentation。`tool_result.assets` 中提供产物的
相对名称、MIME 类型和 Base64 内容，presentation 中使用相同的相对路径：

```json
{
  "assets": [
    {
      "path": "outputs/result.png",
      "mime_type": "image/png",
      "content_base64": "..."
    }
  ],
  "presentation": {
    "version": 1,
    "blocks": [
      {
        "type": "image",
        "media": {"path": "outputs/result.png"},
        "alt": "处理结果"
      }
    ]
  }
}
```

Gateway 会先保存远程产物，再把相对路径转换为会话 `asset_id`。客户端不会读取远程
工具的文件路径。

规则如下：

- `output` 用简短文字说明结果，供 Agent 继续推理。
- `presentation` 只放客户端需要渲染的图片、音频、视频或链接。
- 远程媒体 URL 必须使用 HTTPS。本地插件媒体使用相对 `path`，由执行宿主转换为 `asset_id`。
- 远程工具的本地媒体必须通过 `tool_result.assets` 传回 Gateway，再由 Gateway 转换为 `asset_id`。
- 媒体 block 只包含与用户请求相关的内容，避免重复展示候选媒体。
- 用户只要求一张图片时返回一个 `image` block。用户要求比较时再返回多个 block。
- 图表、指标和多图切换使用 `visualize-dashboard` Skill。
