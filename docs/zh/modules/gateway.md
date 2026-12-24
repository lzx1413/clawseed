# clawseed-gateway — HTTP/WebSocket 网关

## 概述

`clawseed-gateway` 基于 Axum 框架，提供 HTTP/REST 和 WebSocket 端点，是外部客户端与 Agent 交互的入口。它还负责远程工具桥接——将客户端注册的工具包装为 `RemoteTool`。

## 架构

```
┌──────────────────────────────────────────────────┐
│                   Gateway                         │
│                                                   │
│  ┌────────────┐  ┌────────────┐  ┌────────────┐ │
│  │  REST API  │  │  WebSocket │  │ 静态文件   │ │
│  │  (api.rs)  │  │  (ws.rs)   │  │ (static_)  │ │
│  └─────┬──────┘  └─────┬──────┘  └────────────┘ │
│        │               │                         │
│  ┌─────┴───────────────┴──────────────────────┐ │
│  │           中间件层                           │ │
│  │  CORS · 请求体限制(64KB) · 超时(300s)      │ │
│  │  追踪 · 速率限制 · 认证                     │ │
│  └─────────────────────────────────────────────┘ │
│                                                   │
│  ┌─────────────────────────────────────────────┐ │
│  │           会话存储                           │ │
│  │  SQLite (session_sqlite.rs)                  │ │
│  │  内存队列 (session_queue.rs, 兜底)          │ │
│  └─────────────────────────────────────────────┘ │
│                                                   │
│  ┌─────────────────────────────────────────────┐ │
│  │           远程工具桥接                       │ │
│  │  RemoteTool (remote_tool.rs)                 │ │
│  └─────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────┘
```

## 核心模块

### ws.rs — WebSocket 端点

主要通信通道，支持以下消息类型：

每个 WebSocket 连接通过 `Agent::from_config_with_shared_components_and_sources()` 创建独立的 Agent 实例，复用 `AppState` 中的共享 provider、memory、observer、model、temperature 和 BuiltIn 工具实例，并保留每个工具的来源元数据（`SharedToolBundle`）。每连接组件（hooks、dispatcher、skill index）仍独立创建；BuiltIn 工具通过 `register_all_arc()` 注册共享的 `Arc<dyn Tool>` 实例。插件热重载（`POST /api/plugins/reload` 或 `plugin` create 动作钩子）会重建共享工具包并递增 `tools_epoch`；已建立的连接在下一回合开始前按 epoch 刷新插件工具（`refresh_plugin_tools`），BuiltIn/MCP/Remote 工具不受影响。运行时初始化链路详见[架构概览](../architecture.md)。

**客户端 → 服务器**：
- `{"type": "message", "content": "..."}` — 发送聊天消息；可选 `request_id`（幂等）和 `mode`（`now` / `steer` / `queue` / `interrupt`）。空闲时直接开始一轮，运行中 `steer` 在下一步注入、`queue` 排队到下一轮、`interrupt` 停止当前轮并优先处理本条；不带 `mode` 的旧客户端在运行中仍返回 `SESSION_BUSY`
- `{"type": "queue_update", "item_id": "...", "action": {"kind": "remove" | "steer"}}` — 撤回等待中的消息或把排队消息改为插话
- `{"type": "register_tools", "tools": [...]}` — 注册客户端工具
- `{"type": "tool_result", "call_id": "...", "output": "..."}` — 返回工具执行结果
- `{"type": "tool_error", "call_id": "...", "error": "..."}` — 返回工具执行错误

**服务器 → 客户端**：
- `session_start` — 会话开始（含 `workspace_id`、`cwd`、`workspace_title`，见[多 Workspace 与路径策略](workspaces.md)）
- `message_ack` — 发送确认（`request_id`、`item_id`、`status`: `started` / `queued` / `steered` / `stopping` / `failed`）
- `queue_updated` — 当前会话 inbox 快照（`next-step` 插话与 `next-turn` 排队消息）；`session_snapshot` 也携带 `inbox`
- `queue_update_ack` — 队列操作确认
- `user_message_injected` — 排队/插话消息已进入当前或下一轮（带原始文本用于客户端消去等待气泡）
- `chunk` — 流式文本块
- `thinking` — Agent 思考过程
- `tool_call` — 工具调用通知
- `tool_call_request` — 请求客户端执行远程工具
- `done` — 回合完成（provider 报告时携带 token 指标）
- `result_acknowledged` — 确认结果已收到
- `aborted` — 回合中止；若有排队消息，Gateway 自动启动下一条
- `error` — 错误通知

聊天输入队列保存在 `SessionActor` 内存 inbox 中（`gateway.inbox_max_depth`，默认 16）；当前轮完成或用户中止后自动启动队首，当前轮出错时队列暂停。首版不持久化 inbox，Gateway 重启后等待中的消息会丢失。插话在 Agent 迭代边界（工具批次结束后）追加为新的 user 消息，不修改 system prompt 或历史前缀。

`session_start` 还携带 `context_window_tokens`（当前所选模型/渠道的有效上下文窗口，
用于自动压缩）。客户端用它显示上下文占用；字段缺失或为 `null` 表示旧 Gateway
或未配置窗口。

连接查询参数为 `?session_id=&workspace_id=&cwd=&name=&persona=`。`workspace_id`（远程客户端）或 `cwd`（本地/嵌入式客户端）在首次连接时把会话的工具工作目录绑定到一个 workspace，绑定是 write-once：恢复连接时以已存 `cwd` 为准并忽略不同的 query 值；绑定目录已被删除时连接报 `WORKSPACE_NOT_FOUND`，不回退到其它目录。内部数据锚点不随会话 cwd 变化。

### api.rs — REST 端点

`api.rs` 是稳定的 REST API 门面，只保留 Bearer Token 认证、共享入口和处理器重导出。
具体实现位于 `api/` 目录，并按配置、身份与人格、Provider、技能、定时任务、集成、记忆与
用户画像、会话、系统状态和 Hook 等领域拆分。领域请求 DTO 与敏感配置恢复逻辑也与对应
处理器放在一起；`api/tests/` 使用共享夹具并按领域组织回归测试。路由仍统一引用
`api::handle_*`，拆分不会改变 HTTP 路径、请求/响应结构或认证行为。

#### 系统
- `GET /health` — 健康检查
- `GET /api/doctor` — 系统诊断（工具数量、记忆健康等）
- `GET /api/cost` — Token 费用指标

#### 工具与技能
- `GET /api/tools` — 列出注册的工具（通过 `tool_registry.tool_specs()` 获取）
- `GET /api/cli-tools` — 列出可用的 CLI 工具
- `POST /api/skills/reload` — 从磁盘重新读取技能索引，无需重启（返回 `{ ok, skills_count }`）
- `POST /api/plugins/reload` — 热重载插件：停止常驻会话、重建插件工具注册表，活对话下一回合刷新；可选 body `{"admit_to":["分身"]}` 批量准入（未知分身返回 400），返回 `{ status, loaded_plugins, registered_tools, admitted, stopped_sessions }`

#### MCP
- `GET /api/mcp/servers` — 列出已配置 MCP server 的连接状态（`connected` / `failed` / `disabled`）、工具数量、脱敏后的 `last_error`，以及已配置的 `env`/`headers` **名称**（不返回值）
- `POST /api/mcp/servers` — 新增一个 server（`name`、`transport`、stdio 的 `command/args/env/cwd` 或 `streamable-http` 的 `url/headers`、超时、`fail_on_startup_error`），写入配置并连接；新增启用的 server 会启用 `[mcp]`
- `PUT /api/mcp/servers/{name}` — 更新提供的字段（省略 `env`/`headers` 时保留已存值），写入并重连。错误码：`invalid-config`、`duplicate-name`、`not-found`、`write-failed`、`connect-failed`
- `DELETE /api/mcp/servers/{name}` — 删除配置并断开其工具
- `POST /api/mcp/servers/{name}/reconnect` — 只重连该 server 并返回其状态
- `POST /api/mcp/reload` — 重连全部已配置 MCP server
- `PATCH /api/mcp/servers/{name}/tools` — Body `{"tool":"mcp__<server>__<tool>","enabled":bool}`；通过 `agent.mcp_tool_filters`（`!tool` 排除）切换单个 MCP 工具，并让新会话及已有会话在下一回合边界生效
- `PUT /api/mcp/servers/{name}/tool-filters` — Body `{"filters":["pattern","!excluded"]}`；替换该 server 的原始过滤模式
- `GET /api/mcp/servers/{name}/resources` — 列出该 server 暴露的资源和资源模板（需要 `resources` 能力）
- `POST /api/mcp/servers/{name}/resources/read` — Body `{"uri":"..."}`；返回有界预览（文本上限 64 KiB，二进制以 `blob_bytes` 报告且不返回 base64）
- `GET /api/mcp/servers/{name}/prompts` — 列出提示词及其参数（需要 `prompts` 能力）
- `POST /api/mcp/servers/{name}/prompts/get` — Body `{"name":"...","arguments":{...}}`；返回有界文本形式的渲染结果

server 视图同时返回 `tools`（`name`、`description`、`enabled`）、`tool_filters`、`supports_resources` 与 `supports_prompts`。MCP 工具定义属于静态工具前缀：重载只影响新连接，已建立会话保留原 MCP 工具代际。`/api/tools` 中 MCP 工具显示 `source_type: "mcp"`，`source` 为 server 名称。

#### 会话
- `GET /api/sessions` — 列出所有会话
- `GET /api/sessions/running` — 获取运行中的会话
- `GET /api/sessions/{id}/messages` — 获取会话消息
- `GET /api/sessions/{id}/state` — 获取会话状态
- `PUT /api/sessions/{id}` — 重命名会话
- `DELETE /api/sessions/{id}` — 删除会话（tombstone 事务，支持 `?purge_memory=true`）
- `POST /api/sessions/{id}/abort` — 中止运行中的会话

会话删除按固定顺序执行：写 tombstone → 取消运行中的 turn → 等待会话 actor 队列 → 清理消息/分身绑定/压缩摘要（可选清理该会话长期记忆）→ 回收孤儿图片。tombstone 写入后所有写入被拒（`SESSION_DELETING`），重复删除幂等；turn 未在超时内退出返回 409 `SESSION_BUSY` 且保留 tombstone 供重试。默认保留长期记忆，`?purge_memory=true` 才清理。详见[多 Workspace 与路径策略](workspaces.md)。

#### Workspace 与目录
- `GET /api/workspaces` — 列出已注册 workspace（默认锚点项在前）
- `POST /api/workspaces` — 注册目录 `{"path","title"?}`；canonical 重复返回已有条目
- `PATCH /api/workspaces/{id}` — 重命名（只改 title，path 不可变）
- `DELETE /api/workspaces/{id}` — 注销（磁盘文件与会话绑定不动；默认项不可注销）
- `GET /api/workspaces/{id}/sessions` — 该 workspace 下的会话；默认 workspace 额外包含无绑定的历史会话
- `GET /api/directories?path=` — 目录选择器浏览，只返回目录、按名排序、最多 500 条

注册、`?cwd=` 与目录浏览都受 `gateway.workspace_roots` 白名单约束（锚点始终允许）；内部状态目录 `gateway/`、`memory/`、`user_model/`、`cron/` 一律拒绝。错误码：`WORKSPACE_INVALID`(400)、`WORKSPACE_FORBIDDEN`(403)、`WORKSPACE_NOT_FOUND`(404)、`WORKSPACE_CONFLICT`(400)。完整契约见[多 Workspace 与路径策略](workspaces.md)。

#### 记忆
- `GET /api/memory` — 列出记忆
- `POST /api/memory` — 存储新记忆
- `DELETE /api/memory/{key}` — 删除记忆
- `POST /api/memory/organize` — 对已持久化记忆执行本地维护（organize）
- `POST /api/memory/embeddings/repair` — 启动后台任务，重算缺失或版本不匹配的记忆向量，返回进度快照（`state/processed/total/failed/pending/error`）
- `GET /api/status` — 包含 `memory.embedding_repair` 进度、`memory.semantic_search_status` 与 embedding 配置

#### 用户画像
- `GET /api/users/me/profile` — 获取当前已认证本地用户的画像
- `POST /api/users/me/profile` — 创建或替换一个画像键
- `PATCH /api/users/me/profile/items/{id}` — 更新画像条目，或将 `status` 设为 `rejected`
- `DELETE /api/users/me/profile/items/{id}` — 删除画像条目
- `DELETE /api/users/me/profile` — 删除全部画像条目
- `PUT /api/users/me/profile/import` — 使用 `replace`、`merge` 或 `append` 原子导入画像条目
- `POST /api/users/me/profile/search` — 只读搜索画像并提供总结数据
- `POST /api/users/me/profile/change-plans` — 创建带版本和过期时间的变更预览
- `POST /api/users/me/profile/change-plans/{id}/apply` — 单次应用计划
- `POST /api/users/me/profile/operations/{id}/undo` — 撤销保留期内的操作
- `POST /api/users/me/knowledge/forget-plans` — 预览画像与记忆中的明确和可能匹配
- `POST /api/users/me/knowledge/forget-plans/{id}/apply` — 执行显式跨库遗忘计划
- `GET /api/users/me/knowledge/legacy-report` — 只读生成画像/Core 重复报告

记忆接口接受 `namespace` 或 `persona` 查询字段。默认视图合并已配置的私有 namespace 与 `public`；任意未配置 namespace 返回 403。跨库遗忘使用本地 operation journal：中断在 `applying` 的操作会依据快照重试，记忆删除失败会补偿恢复，画像删除作为最后一次原子提交。

画像计划绑定认证本地用户、预期画像版本、TTL 和单次执行状态。版本冲突返回 409，计划过期返回 410。

当前本地 Gateway 将已认证连接映射到稳定的 `owner` 主体。会话首次使用时绑定所有者，
之后不能重新分配。
拒绝推断条目会保留其来源信息，并阻止自动推断再次覆盖相同键；手动编辑条目会将其标记为
显式设置并恢复为生效状态。
导入条目的来源统一标记为 `imported`，并保留置信度、状态、证据会话和过期时间元数据。

#### 知识图谱
- `POST /api/users/me/knowledge` — 手动捕获实体和证据
- `POST /api/users/me/knowledge/search` — 检索实体
- `POST /api/users/me/knowledge/relate` — 关联实体
- `GET /api/users/me/knowledge/stats` — 统计可见图谱
- `GET /api/users/me/knowledge/entities/{entity_id}/relations` — 展开实体的一跳关系
- `GET /api/users/me/knowledge/evidence/{evidence_id}` — 读取单条证据
- `GET /api/users/me/knowledge/outbox` — outbox 记录统计

#### 定时任务
- `GET /api/cron` — 列出任务
- `POST /api/cron` — 添加任务
- `PATCH /api/cron/{id}` — 更新任务
- `DELETE /api/cron/{id}` — 删除任务
- `GET /api/cron/{id}/runs` — 任务执行历史
- `GET /api/cron/settings` — 定时任务设置
- `PATCH /api/cron/settings` — 更新定时任务设置

#### 人格与配置
- `GET /api/personality` — 读取工作区的人格文件（SOUL.md 等）
- `PUT /api/personality` — 写入人格文件（白名单验证）
- `GET /api/config` — 获取 TOML 配置
- `PUT /api/config` — 更新配置（返回警告：provider/model/memory 变更需要重启网关）
- `GET /api/provider/models` — 通过网关代理获取可用模型列表
- `GET /api/personas` — 列出分身（命名 Agent 克隆）
- `GET /api/personas/{name}` — 读取单个分身
- `PUT /api/personas/{name}` — 创建或更新分身（保留已有 API 密钥；可选 `max_tool_iterations` 覆盖全局工具循环上限，`null`/缺省继承全局默认 25，`0` 返回 400，对新连接生效）
- `DELETE /api/personas/{name}` — 删除分身

#### Webhook
- `POST /webhook` — Webhook 接收（消息持久化到会话存储，返回 session_id）

### remote_tool.rs — 远程工具桥接

将客户端注册的工具包装为 `RemoteTool`，实现 `Tool` trait。远程工具注册是三步流程：

1. **注册到共享注册表** — `state.tool_registry.register_or_replace(tool, ToolSource::Remote { session })`，使 `/api/tools` 全局可见
2. **注入到当前连接的 Agent** — `agent.add_remote_tools(tools, session)`，在处理每条消息前注入
3. **断连清理** — `state.tool_registry.unregister_by_source(&ToolSource::Remote { session })`

这意味着共享注册表（`AppState.tool_registry`）和每个 Agent 的私有注册表（`Agent.tool_registry`）是独立实例。影响详见[架构概览](../architecture.md)中的"双重工具注册表"一节。

```rust
impl Tool for RemoteTool {
    fn name(&self) -> &str { &self.spec.name }
    fn description(&self) -> &str { &self.spec.description }
    fn parameters_schema(&self) -> Value { self.spec.parameters.clone() }

    async fn execute(&self, args: Value, _ctx: &dyn ToolContext) -> Result<ToolResult> {
        // 1. 生成 call_id
        // 2. 发送 tool_call_request 到客户端
        // 3. 等待 tool_result 或 tool_error（30s 超时）
        // 4. 返回结果
    }
}
```

**注意**：远程工具不使用 `ToolContext`（无法访问服务端记忆、安全策略等）。

### 会话管理

- `session_backend.rs` — `SessionBackend` trait
- `session_sqlite.rs` — SQLite 持久化后端（默认）
- `session_queue.rs` — 内存队列后端（兜底）

`sessions` 表以 additive migration 增加 `workspace_id`、`cwd`、`deleted_at` 三列与 `idx_sessions_workspace` 索引；旧会话 `cwd` 为 NULL 时按默认 workspace 处理。所有列表与查询过滤 tombstone，过期 tombstone 由 `cleanup_stale` 物理清除；资产 GC 的 join 带 `deleted_at IS NULL`，因此已删会话的资产会被回收而活会话引用的文件不会误删。

### workspace_registry.rs — Workspace 注册表

持久化到 `<锚点>/gateway/workspaces.json`（原子写：tmp + fsync + rename；损坏时告警重建）。提供 `ensure_default` / `set_anchor` / `create` / `rename` / `delete` 与 `resolve_session_workspace` 会话绑定解析。纯类型 `Workspace` 与路径助手在 `clawseed-config/src/workspace.rs`。`PUT /api/config` 修改 `workspace_dir` 后调用 `set_anchor()` 同步默认项。详见[多 Workspace 与路径策略](workspaces.md)。

### 安全与限流

- `auth_rate_limit.rs` — 滑动窗口速率限制（per IP/token）
- `tls.rs` — TLS/HTTPS 支持

### 静态文件

- `static_files.rs` — 静态资源服务

## 配置常量

| 常量 | 值 | 说明 |
|------|-----|------|
| `MAX_BODY_SIZE` | 64KB | 请求体大小限制 |
| `REQUEST_TIMEOUT_SECS` | 30 | 请求超时常量（`gateway_request_timeout_secs()` 的兜底值）。路由超时层按 `CLAWSEED_GATEWAY_TIMEOUT_SECS` 环境变量 > `[gateway] timeout_secs` 配置解析；配置默认 300s，全平台生效 |
| `REMOTE_TOOL_TIMEOUT_SECS` | 30s | 远程工具执行超时 |

## 媒体协议（media v2）

启用会话持久化后，`session_start` 声明 `media_v2`、`media_upload_stream`、`media_range`、`media_video` 与 `media_max_bytes`；`/api/status` 提供 `plugin_media_supported` 与扁平的 `image_model_support`。缺少字段表示旧 Gateway。上传前先建立 WebSocket 会话。

- `POST /api/sessions/{id}/media`：请求体为原始字节流，不使用 JSON 或 multipart；显示名走 `X-Media-Name`，声明 MIME 走 `Content-Type`，两者都对照实际内容复检。HTTP 201 返回 `MediaRef`。
- `GET /api/sessions/{id}/media`：列出本会话媒体，返回 `{"media": [...]}`。
- `GET /api/sessions/{id}/media/{media_id}`：鉴权读取字节，`ETag` 为 `sha256`，支持 `Range`（`206` / `304` / `416`）。
- `DELETE /api/sessions/{id}/media/{media_id}`：解除本会话引用，`204`。
- `GET /api/sessions/{id}/media/{media_id}/thumb`：缩略图。
- `GET /api/sessions/{id}/workspace-media/{wm_id}`：读取 workspace 快照字节。
- WebSocket：`{"type":"message","content":"","media_ids":["med_..."]}`；有媒体时正文允许为空。
- 历史消息包含 `media`（`MediaRef`），不包含字节内容。

上传、引用和读取均复用 Gateway 认证并校验会话归属。当前 Gateway 将认证客户端映射到本地 owner，并非多用户身份服务。身份是服务端生成的不透明 id，客户端不能通过路径读取任意文件；A 会话的 id 不能通过 B 会话读取。内容按实际探测出的类型校验，声明 MIME 无法绕过 per-kind 上限。

字节存于内容寻址 blob store（`<sha256[0:2]>/<sha256>`），身份与引用存于 `gateway/sessions.db`。无引用对象在宽限期后按 LRU 回收；仍被消息引用的对象不会被清理。删除会话是事务操作，共享 blob 保留。数据库与 blob 的完整落盘路径见[多 Workspace 与路径策略](workspaces.md)的「运行时文件系统布局」。

存储、限额、错误映射、展示协议 v2 与插件媒体契约见[媒体（media v2）](media.md)；客户端行为见 [Android 媒体](../android-file-attachments.md)。
