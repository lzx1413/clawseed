---
title: 插件媒体资源与 asset_id 开发计划
description: 验证插件能读取当前回合的图片，让生成的媒体在会话历史里稳定可读。
---

# 插件媒体资源与 `asset_id` 开发计划

> **已被取代（历史记录）**：本文描述的 `att_...` 附件、`params.attachments[].path`、会话资产存储与 `asset_id` 重写均已退役。现行契约是 media v2：不透明 `media_id`、`media[]` 声明与展示协议 v2，见[媒体（media v2）](modules/media.md)。本文仅保留当时的设计推演过程。

首版要让用户发给插件的图片可以直接处理，并能在聊天或定时任务的独立执行会话中重新打开当时生成的结果。

## 第一步　验证插件能读到用户上传的图片

Android 将图片上传到当前会话，发送消息时在 `attachments[].id` 中引用网关返回的 `att_...`。网关检查会话归属，Rust 插件宿主从 `ToolContext.image_attachments()` 取得本回合图片，为每次调用创建临时副本。插件在 `execute_tool` 期间读取 `params.attachments[].path` 即可。`params.context.attachments` 提供相同内容。详见[图片附件协议](modules/gateway.md)和[插件宿主实现](https://github.com/lzx1413/clawseed/blob/main/crates/clawseed-tools/src/plugins.rs)。

用一张已知尺寸的图片验证整条链路。让插件实际解码并返回宽高，确认调用结束后临时副本被清理，再从另一个会话引用同一附件，预期网关拒绝。若后续由 App 独立托管插件，可由 App 提供本次调用的临时副本，沿用同一插件接口。

## 第二步　让生成结果在会话历史中稳定可读

插件继续返回工作区相对路径和 MIME，例如 `{"path":"outputs/result.png","mime_type":"image/png"}`。执行宿主在工具返回时校验文件位于获准的工作区内，并检查文件类型、大小与 MIME。首版单个生成文件上限为 512 MiB。宿主为每次输出生成独立 ID，将文件复制到所属会话的持久目录。复制成功后才发布带 `asset_id` 的展示块。这样下次运行覆盖同名文件时，历史消息仍指向自己的副本。

首版沿用 `MediaReference.asset_id`，用 ID 前缀选择读取方式。App URI 和网关地址在打开媒体时解析。

| 历史中的引用 | Android 读取方式 |
| --- | --- |
| 现有上传图片 `att_...` | 走原有会话图片附件接口，兼容旧展示记录 |
| App 托管的 `app_asset_...` | App 在本机按网关、会话和 ID 找到持久副本，提供本地 URI |
| 网关托管的 `gateway_asset_...` | 通过带鉴权的 `GET /api/sessions/{session_id}/assets/{asset_id}` 读取 |
| 已有 HTTPS `url` | 沿用现有 URL 展示方式 |

复用 `message_presentations` 保存展示引用。定时任务的输出归属本次执行会话，资源副本随所属会话删除。旧 `path` 记录只在能确定原宿主和工作区时解析，文件缺失或本机没有对应副本时显示“资源不可用”。

**先验收网关，再接 Android 播放器。** 以下用例作为首版的完成条件。

| 验证对象 | 通过条件 |
| --- | --- |
| 网关登记与读取 | 合法文件返回正确的 MIME、长度和内容。越界路径及指向工作区外的符号链接登记失败。未认证请求和其他会话均无法读取。 |
| 大视频 | 对超过 5 MiB 的视频发送 Range 请求，返回 `206`、正确的 `Content-Range` 和对应字节。 |
| 历史稳定性 | 两次运行向同一 `output.png` 写入不同图片。重启后分别打开两条记录，各自显示当时的图片。删除一个会话只清理该会话的副本。 |
| Android 展示 | 普通聊天和定时任务历史均可重新打开结果。图片能显示，音视频通过本地 URI 或网关流式接口播放和拖动进度，避免整文件载入内存。 |

网关回归测试运行 `cargo test -p clawseed-gateway --lib session_assets`。安装含 Python 的 PRoot 并设置 `CLAWSEED_PROOT_RUNTIME_DIR` 后，运行 `cargo test -p clawseed-gateway --lib uploaded_png_is_read -- --ignored`，可验证上传图片、插件读取、生成资源和临时文件清理。

跨会话共享、哈希去重、缩略图服务、按工具调用检索和远程插件上传，留到出现对应需求时再设计。
