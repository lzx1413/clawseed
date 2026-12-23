# 多 Workspace 与路径策略

## 概述

一个 Gateway 进程可以同时服务多个项目目录（workspace）。每个会话把自己的**工具工作目录**绑定到其中一个 workspace，而记忆、技能、人格文件、会话数据库等内部数据始终留在**锚点目录** `config.workspace_dir`，不随会话切换迁移。

本文是跨模块专题，涉及 `clawseed-config`（类型与策略）、`clawseed-gateway`（注册表、API、会话绑定与删除）、`clawseed-agent`（双 workspace 字段）和 `clawseed-tools`（路径解析与 Linux 挂载）。

## 三层路径

| 层 | 来源 | 用途 | 是否随会话变化 |
|----|------|------|----------------|
| 锚点 `workspace_dir` | `config.workspace_dir` | memory/、user_model/、gateway/sessions.db、SOUL.md、.clawseed/skills/、.clawseed/plugins/ | 否 |
| 会话 cwd `tool_workspace_dir` | 会话绑定的 workspace | 文件工具、git、shell 的相对路径基准 | 是（write-once） |
| 外部根 `extra_roots` / `writable_roots` | `[filesystem]` 与环境变量 | 会话 workspace 之外的可见/可写目录 | 否 |

```
config.workspace_dir  (锚点，固定)
├── gateway/ · memory/ · user_model/ · cron/                  ← 内部状态，禁止注册为 workspace
├── models/ · state/ · .clawseed/skills/ · .clawseed/plugins/  ← 全局共享
├── SOUL.md 等人格文件 · MEMORY_SNAPSHOT.md                    ← 全局共享，不随会话变化
└── project-a/ · project-b/                                   ← 可注册为 workspace（会话 cwd）

[filesystem] extra_roots / writable_roots   ← 锚点之外的外部根（默认只读）
```

完整落盘布局见下一节。

## 运行时文件系统布局

锚点内部布局各平台一致，外层位置随平台不同。以下路径均可在代码中核对，括号内为出处。

### 锚点目录 `config.workspace_dir`

```
<锚点>/
├── SOUL.md                    人格文件，可选（personality.rs）
├── MEMORY_SNAPSHOT.md         记忆快照，brain.db 缺失时冷启动水合（snapshot.rs）
├── gateway/                   ← 内部状态
│   ├── sessions.db            会话/消息/呈现/指标/时间线
│   └── workspaces.json        workspace 注册表（workspace_registry.rs）
├── media/                     media v2 存储（media.rs；可由 [media].blob_dir 覆盖）
│   ├── blobs/<xx>/<sha256>    内容寻址媒体字节与缩略图
│   └── tmp/<session>/         流式上传临时文件
├── memory/                    ← 内部状态
│   ├── brain.db               长期记忆
│   ├── knowledge.db           知识库（knowledge.rs）
│   └── memory_maintenance_state.json   记忆维护水位（memory_maintenance.rs）
├── user_model/                ← 内部状态
│   └── profiles.db            用户画像（user_profile.rs）
├── cron/                      ← 内部状态
│   └── jobs.db                定时任务（cron/store.rs）
├── models/<model_name>/       本地嵌入模型缓存（model_cache.rs、embeddings.rs）
├── state/
│   └── memory_hygiene_state.json       记忆清理水位（hygiene.rs）
├── .clawseed/
│   ├── skills/<name>/         技能（skill_create.rs 用 ctx.home_dir()）
│   └── plugins/<id>/          CETP 插件（plugin_create.rs）
└── <项目目录>/                ← 可注册为 workspace（会话 cwd）
```

要点：

- 注册表层的内部状态 denylist 只有 `gateway/`、`memory/`、`user_model/`、`cron/` 四个（`is_internal_state_path`）；`models/`、`state/`、`.clawseed/` **不在**该 denylist 内。
- 所有 SQLite 库运行在 WAL 模式，带 `-shm`、`-wal` 伴生文件；备份或迁移需一并处理。
- 目录按需创建：无定时任务时 `cron/` 可能不存在，未下载嵌入模型时 `models/` 不存在，`media/blobs` 在 media v2 首次写入对象时出现（旧图片资产管线的 `gateway/images/` 已不再使用）。
- 人格文件全部可选，存在才加载。`personality.rs` 识别 `SOUL.md`、`IDENTITY.md`、`USER.md`、`AGENTS.md`、`TOOLS.md`、`HEARTBEAT.md`、`BOOTSTRAP.md`、`MEMORY.md`。

### 外层位置：桌面/服务端与 Android

| 平台 | 配置目录 | 锚点默认值 |
|---|---|---|
| 桌面/服务端 | `$CLAWSEED_CONFIG_DIR` → `~/.clawseed/` → `./`（见 [config](config.md)） | 由 `workspace_dir` 显式配置 |
| Android | `<filesDir>/.clawseed/`（`GatewayConfigManager.configDir()`） | `<filesDir>/.clawseed/workspace`，首次启动创建并写入配置 |

Android 把 `HOME`、`XDG_CONFIG_HOME`、`XDG_DATA_HOME` 都指向 `filesDir`（`EmbeddedGateway.kt`），因此通用的 `~/.clawseed/clawseed.toml` 查找顺序在设备上落到 `<filesDir>/.clawseed/clawseed.toml`。

`<filesDir>` = `/data/user/0/dev.clawseed.demo/files`，实测布局：

```
<filesDir>/
├── .clawseed/
│   ├── clawseed.toml               网关配置
│   ├── api_key                     鉴权密钥文件（启用时）
│   ├── workspace/                  ← 锚点，即上一节的树
│   └── clawseed.background-jobs/   后台任务存储与锁（registry.rs 由 config_path 派生）
├── chat-file-attachments/          聊天附件原件（ChatFileAttachments.kt）
├── proot-runtime/                  Linux runtime（ProotRuntimeManager.kt，安装后才有）
└── datastore/ · profileInstalled   AndroidX DataStore / ProfileInstaller 产物
```

### Android 外部存储

| 宿主路径 | guest 挂载 | 条件 |
|---|---|---|
| `/storage/emulated/0` | `/sdcard` | `phone_access=true` 且已授予 `MANAGE_EXTERNAL_STORAGE` |
| `/storage/emulated/0/Android/data/dev.clawseed.demo/files` | `/external` | `CLAWSEED_FS_ANDROID_EXTERNAL_DIR`（`getExternalFilesDir(null)`）存在即可，无需授权 |

未授权共享存储时只有 `/external` 可用，`/storage` 整树不挂载。挂载与路径策略详见「外部存储与 Linux 挂载」。

## Workspace 注册表

运行时注册表 `WorkspaceRegistry`（`crates/clawseed-gateway/src/workspace_registry.rs`）持久化到 `<锚点>/gateway/workspaces.json`；纯类型 `Workspace` 与路径助手放在 `clawseed-config/src/workspace.rs`。

```json
{
  "version": 1,
  "workspaces": [
    {
      "id": "ws_<uuid>",
      "path": "/abs/canonical/dir",
      "title": "项目 A",
      "created_at": "2026-12-11T08:00:00+00:00",
      "updated_at": "2026-12-11T08:00:00+00:00"
    }
  ]
}
```

规则：

- 文件不存在时自动创建，并保证锚点作为**默认项**排在首位；重复打开不会产生重复默认项。
- 写入是原子的：临时文件 + `sync_all` + `rename`。文件损坏时记录告警并重建（只剩默认项），不阻断启动。
- `path` 必须是已存在的目录，注册时 canonicalize（解析符号链接），之后不可变；`title` 可重复、可改名（trim 后为空则拒绝）。
- canonical path 重复注册返回**已有条目**，不产生新 id。
- 默认（锚点）条目不可注销；注销普通条目只移除注册关系，磁盘文件与会话绑定都不动。
- 注册受 `gateway.workspace_roots` 白名单约束，且内部状态目录（`gateway/`、`memory/`、`user_model/`、`cron/` 及其子目录）一律拒绝。
- `PUT /api/config` 修改 `workspace_dir` 后调用 `set_anchor()` 同步默认项，不沿用启动时的旧值。

有效根 `effective_workspace_roots()` = 锚点 + `gateway.workspace_roots` 中真实存在的目录（去重）。锚点始终在列，因此空白名单等价于「只允许锚点」。

## API 契约

| 方法与路径 | 请求 | 响应 |
|---|---|---|
| `GET /api/workspaces` | — | `{"workspaces":[{id,path,title,created_at,updated_at}]}`，默认项在前 |
| `POST /api/workspaces` | `{"path":"/abs/dir","title":"可选"}` | `{"workspace":{...}}`；canonical 重复返回已有条目 |
| `PATCH /api/workspaces/{id}` | `{"title":"新标题"}` | `{"workspace":{...}}` |
| `DELETE /api/workspaces/{id}` | — | `{"deleted":true}`（只注销） |
| `GET /api/workspaces/{id}/sessions` | — | `{"sessions":[...]}`，形状同 `/api/sessions` |
| `GET /api/directories?path=/abs` | — | `{"path","directories":[{"name","path"}]}` |
| `GET /api/sessions` | — | 条目新增可选 `workspace_id`、`workspace_title`、`cwd` |
| `GET /ws/chat` | `?session_id=&workspace_id=&cwd=&name=&persona=` | `session_start` 新增 `workspace_id`、`cwd`、`workspace_title` |
| `POST /webhook` | 头 `X-Session-Id`、`X-Workspace-Id` | 同原有契约 |
| `DELETE /api/sessions/{id}` | `?purge_memory=false` | `{"deleted":true,"session_id"}` |

`GET /api/directories` 只返回目录（不含文件），按名称排序，最多 500 条；符号链接会先解析，逃出允许根的条目被跳过。它服务于客户端的目录选择器，同样受白名单约束。

默认 workspace 的会话列表额外包含**没有绑定**的历史会话；其它 workspace 只列出绑定到自己的会话。

错误码：

| 错误码 | HTTP | 场景 |
|---|---|---|
| `WORKSPACE_INVALID` | 400 | 缺少/空 path、路径不存在或不是目录、空 title、删除默认 workspace |
| `WORKSPACE_FORBIDDEN` | 403 | 路径不在有效根内，或属于内部状态目录 |
| `WORKSPACE_NOT_FOUND` | 404 | workspace id 不存在；绑定的目录已被删除 |
| `WORKSPACE_CONFLICT` | 400 | 首次绑定时 `workspace_id` 与 `cwd` 指向不同目录 |
| `WORKSPACE_IO` | 500 | 注册表读写失败 |
| `SESSION_NOT_FOUND` | 404 | 会话不存在（含已删除会话的消息读取） |
| `SESSION_BUSY` | 409 | 删除时 turn 未在超时内退出，tombstone 保留可重试 |
| `SESSION_DELETING` | — | 写入被 tombstone 拒绝（后端错误文本） |

## 会话绑定语义

绑定入口是 `resolve_session_workspace()`，在 WebSocket 连接建立时执行；`session_id` 缺失时不调用，避免写入脏行。

- **write-once**：首次绑定后写入 `sessions.workspace_id` / `sessions.cwd`，之后恢复连接以**已存 cwd 为准**，忽略 query 中不同的 `workspace_id` / `cwd`。
- 首次绑定三种形式：只给 `workspace_id`（查注册表）；只给 `cwd`（必须在有效根内，命中注册表则带上 id）；两者都不给（落到默认锚点）。两者同时给出且不一致 → `WORKSPACE_CONFLICT`。
- 远程客户端只提交 `workspace_id`；`cwd` 供本地/嵌入式客户端兼容使用。
- 绑定目录被删除或移动：连接直接报 `WORKSPACE_NOT_FOUND`，**不回退**到其它目录，避免静默串数据。
- 旧会话 `cwd` 为 NULL 时按默认 workspace 处理，无需迁移。
- 绑定成功后 `Agent::set_tool_workspace_dir()` 设置会话 cwd，`session_start` 回传 `workspace_id`、`cwd`、`workspace_title`。

## 会话删除事务

`DELETE /api/sessions/{id}` 是 tombstone 事务，顺序不可颠倒：

1. **写 tombstone**（`deleted_at`）：此后所有 mutator 经 `ensure_not_deleted` 拒绝写入，报 `SESSION_DELETING`，防止进行中的 turn 把会话写回。
2. **取消运行中的 turn**：触发 cancel token，并取消该 turn 的 ask-user 等待。
3. **等待会话 actor 队列**：确保没有 turn 正在写；超时返回 409 `SESSION_BUSY`，tombstone 保留，客户端可重试。
4. **清理持久数据**：messages（级联 presentations/metrics/timelines）、`session_personas`、`session_compactions`；`?purge_memory=true` 时额外清理该会话的长期记忆（记忆行按**裸 session id** 作用域，无 `gw_` 前缀）。默认保留长期记忆。
5. **回收孤儿图片**：`cleanup_images()`。

其它语义：

- 重复删除幂等（tombstone 保留，仍返回 `{"deleted":true}`）；不存在的会话返回 404 `SESSION_NOT_FOUND`。
- 所有会话列表/查询过滤 tombstone；过期 tombstone 由 `cleanup_stale` 物理清除。
- 资产 GC 是 tombstone 感知的：`collect_assets` / `collect_images` 的 join 与 `NOT EXISTS` 都带 `deleted_at IS NULL`，因此删除会话后其资产会被判为孤儿并回收，而仍被活会话引用的文件不会误删。

## 文件工具路径策略

文件工具统一走 `resolve_tool_path(workspace, allowed_roots, writable_roots, path, access)`（`crates/clawseed-tools/src/util_helpers.rs`），`access` 为 `PathAccess::Read` 或 `Write`：

- **相对路径**保持原有 workspace 语义（读用 `resolve_existing_workspace_path`，写用 `resolve_workspace_write_path`），`..` 穿越被拒绝。
- **绝对路径**必须 canonicalize 后落在会话 workspace 或 `allowed_roots` 内；写入还要求落在 workspace 或 `writable_roots` 内，否则报 `Path ... is not writable`。
- 尚不存在的路径用 `canonicalize_lenient`：canonicalize 最近的存在祖先，再拼接剩余组件，剩余组件中出现 `..` 直接拒绝。符号链接逐级解析，不能借链接绕过包含性检查。

接入的工具：`file_read`、`file_write`、`file_edit`、`csv_process`（append 视为写）、`pdf_read`、`content_search`、`glob_search`、`git_operations`。

两处特殊处理：

- `content_search` 的 `path` 默认 `"."`，此时直接 canonicalize 会话 workspace（空路径会被解析器拒绝）。
- `glob_search` 的输入是 **glob pattern 而非路径**：相对 pattern 保持 workspace 语义；绝对 pattern 用 `split_literal_prefix` 拆出「首个含通配符组件之前的字面目录前缀」，前缀走 `resolve_tool_path(Read)`，再拼回剩余 glob；结果过滤扩展到 workspace + allowed roots，输出能相对化则相对化，否则给绝对路径。
- `git_operations` 使用**执行期** `ctx.workspace_dir()`（`resolve_working_dir_in`），而不是构造期捕获的目录。

## 外部存储与 Linux 挂载

```toml
[gateway]
# 允许注册/选择的 workspace 根；默认只允许锚点
workspace_roots = ["/home/user/projects"]

[filesystem]
# Android：用户显式授权共享存储后置 true；其它平台忽略
phone_access = false
# 额外可见根，默认只读
extra_roots = ["/sdcard/Download"]
# extra_roots 的子集，允许文件工具写入
writable_roots = ["/sdcard/Download/ClawSeed"]
```

环境变量覆盖（路径列表用 `:` 分隔）：

| 环境变量 | 作用 |
|---|---|
| `CLAWSEED_GATEWAY_WORKSPACE_ROOTS` | 覆盖 `gateway.workspace_roots` |
| `CLAWSEED_FS_EXTRA_ROOTS` | 覆盖 `filesystem.extra_roots` |
| `CLAWSEED_FS_WRITABLE_ROOTS` | 覆盖 `filesystem.writable_roots` |
| `CLAWSEED_FS_PHONE_ACCESS` | `1`/`true` 覆盖 Android 适配器的 `phone_access` |
| `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` | Android 应用私有外部目录（`getExternalFilesDir(null)`），挂为 `/external` |

`clawseed_config::workspace::filesystem_policy()` 是 agent 与 gateway 共用的唯一计算入口，将配置根与当前平台适配器追加项合并后返回 `(extra_roots, writable_roots, mounts)`：

- 配置的根 canonicalize，不存在的跳过；桌面/服务端额外根的挂载 `guest == host`。
- Android `FilesystemAccessAdapter` 从 `[filesystem]` 平台扩展表读取 `phone_access`（或由 `CLAWSEED_FS_PHONE_ACCESS` 覆盖）；为真且 `/storage/emulated/0` 存在时，加入两个根并挂载为 `/sdcard`。
- `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` 存在时由 Android 适配器加入两个根并挂载为 `/external`（未授权共享存储时的兜底）。
- 挂载通过 `ToolContext::bind_mounts()` 传到 `linux_exec`、`command`、`background` 与插件客户端，主路径与 PRoot fallback 都追加 `-b host:guest`。
- 跳过不存在的 host，以及 7 个保留 guest：`/workspace`、`/tmp`、`/plugin`、`/dev`、`/proc`、`/system`、`/apex`。

Android 共享存储需要 `MANAGE_EXTERNAL_STORAGE`，属于用户显式授权；未授权时只挂 `/external`，`/sdcard` 不存在并给出明确提示。`/storage` 不做整树挂载。

## Agent 双字段与共享工具锚点

`Agent` 同时持有 `workspace_dir`（锚点）与 `tool_workspace_dir: Option<PathBuf>`（会话 cwd）：

- `set_tool_workspace_dir()` 设置会话 cwd，`effective_tool_workspace()` 返回生效目录（未设置时回落锚点）。
- 工具执行上下文用生效目录构造，并注入 `home_dir()`（锚点）、`allowed_roots()`、`writable_roots()`、`bind_mounts()`。
- skills、knowledge、SOUL.md、identity、记忆读取路径**不变**，仍走锚点。
- `skill_create` / `plugin_create`（含 `PluginListTool`）显式使用 `ctx.home_dir()`，避免把技能/插件写进会话目录；插件工具的 workspace 固定为锚点。
- 系统提示的 `WorkspaceSection` 显示会话 cwd（未绑定时显示锚点）。

## 兼容与迁移

- 不迁移任何现有文件；默认 workspace 仍是 `config.workspace_dir`。
- `sessions` 表使用 additive migration 增加 `workspace_id`、`cwd`、`deleted_at` 三列与 `idx_sessions_workspace` 索引，旧数据库保留全部消息。
- `workspaces.json` 不存在时自动创建。
- 不带 workspace 参数的旧客户端行为不变（落到默认锚点）。

## 安全边界与当前限制

1. 文件工具的路径约束在工具层；`SecurityPolicy::from_config` 仍忽略 workspace，本期不做路径隔离。
2. **shell / `linux_exec` 不是沙箱**：cwd 与挂载只是暴露范围，不能宣称 cwd jail；真正的写入约束只在文件工具层。
3. 外部根默认只读，写入需 `writable_roots` 显式授权。
4. `POST /api/workspaces`、`?cwd=`、`/api/directories` 都受 `gateway.workspace_roots` 约束。
5. 内部状态目录不能被注册为 workspace。**文件工具层的内部状态 denylist 本期暂缓**（范围需权衡技能/插件的手工编辑需求），当前只在注册表层拦截；会话 DB 与资产的访问必须经过 session 鉴权。
6. 删除先 tombstone 后清理，避免删除过程中被写回。

## 相关测试

- `crates/clawseed-config/src/workspace.rs` — 路径助手与 `filesystem_policy`
- `crates/clawseed-gateway/src/workspace_registry.rs` — 注册表持久化、去重、根约束、默认项保护
- `crates/clawseed-gateway/src/api/tests/workspaces.rs` — workspace CRUD、目录浏览、绑定 write-once 与错误码、删除事务幂等与晚写拒绝
- `crates/clawseed-gateway/src/session_sqlite.rs` — 绑定 write-once 与重开保持、tombstone 过滤
- `crates/clawseed-tools/src/util_helpers.rs` 与各工具测试 — traversal / symlink / 只读根 / 越界绝对路径
- `crates/clawseed-tools/tests/tool_integration.rs` — 工具级路径策略回归