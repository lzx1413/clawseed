# 多 Workspace 会话开发计划

> 状态：已评审，待实施
> 日期：2026-12-11
> 范围：gateway、agent、tools、config、Android 客户端
> 关联计划：[多媒体数据管理与插件适配开发计划](media-v2-development-plan.md)
> 说明：本计划负责 workspace 注册、会话 cwd、外部存储根和会话删除事务。媒体存储、展示协议与插件适配拆到独立计划。文中的文件与行号截至 2026-12-11，实施时以当前代码为准。

## 1. 背景与目标

当前 ClawSeed 全进程只有一个 `config.workspace_dir`，所有会话的工具 cwd 都相同。目标是在不搬迁任何内部数据的前提下，让一个 gateway 支持多个 workspace，并让每个会话绑定一个工作目录。

### 1.1 目标

1. 一个 gateway 支持多个 workspace；每个会话绑定一个 workspace（工具 cwd）。
2. 会话身份、历史、附件、删除语义清晰，不互相污染。
3. 工具按会话 cwd 工作，同时可选访问手机共享存储或宿主机额外根目录。
4. 现有单 workspace 安装零迁移成本，旧客户端行为不变。

### 1.2 非目标

- 不把历史存储改成 JSONL；继续使用 gateway SQLite。
- 不做多用户目录树隔离（当前仍是 `user_id` 逻辑隔离）。
- 不做远程 workspace 同步。
- 不复制 dsh-Go 的 AGPL 代码，只重写设计。
- 本期不把 memory / sessions / cron 移出 `config.workspace_dir`。

## 2. 设计原则

### 2.1 三层路径，职责分离

| 层 | 路径来源 | 用途 | 是否随会话变化 |
|---|---|---|---|
| 内部数据锚点 | `config.workspace_dir` | memory、knowledge、cron、sessions.db、media blobs（见 media v2 计划）、skills、plugins、SOUL、personas | 否 |
| 会话工作目录 | `session.cwd` | 文件工具、shell、git、prompt 中展示的 cwd | 是 |
| 外部存储根 | `filesystem.extra_roots` | 工具可见的额外路径（如 `/mnt/usb`、`/sdcard`） | 否 |

关键约束：**会话 cwd 不能影响内部数据锚点**。不能把会话 cwd 写进 `Agent.workspace_dir` 后复用该字段加载 skills / knowledge / identity。

### 2.2 权限模型

- 会话 cwd 只能来自服务端允许的根目录。
- 外部根默认只读；只有显式列入 `writable_roots` 的根允许写。
- shell 不是沙箱：cwd 不构成 jail，外部根只是“允许看见”。路径写入限制在文件工具层实现。
- 远程客户端只能提交 `workspace_id`（注册表校验）；`cwd` 仅用于本地/嵌入式兼容，且必须位于允许根内。

## 3. 现状与差距

| 能力 | 现状 | 目标 |
|---|---|---|
| 会话身份 | `gw_<uuid>` + SQLite | 不变 |
| 会话工作目录 | 全进程 `config.workspace_dir` | 每会话 `cwd` |
| workspace 注册表 | 无 | `workspaces.json` + API |
| 内部数据位置 | 全在 `workspace_dir` 下 | 不变（锚点） |
| 外部存储 | 未挂载 | `extra_roots` + Android phone access |
| 删除 | 只删行 + 全局图片清理 | tombstone + 事务式清理 |

关键代码位置：

- 会话 key：`crates/clawseed-gateway/src/ws.rs`（`GW_SESSION_PREFIX`、`session_key`）
- 每连接 Agent 构建：`crates/clawseed-gateway/src/ws.rs`（`from_config_with_shared_components_and_sources`）
- 全局 workspace 注入：`crates/clawseed-agent/src/agent.rs:947`
- 会话 DB：`crates/clawseed-gateway/src/session_sqlite.rs`
- 会话删除：`crates/clawseed-gateway/src/api/sessions.rs`
- 文件工具沙箱：`crates/clawseed-tools/src/util_helpers.rs:19-98`
- Linux 挂载：`crates/clawseed-tools/src/linux_exec.rs`（`run_linux_command`、`spawn_linux_plugin`）
- Android 内嵌启动：`clients/android/sdk/embedded/src/main/kotlin/dev/clawseed/sdk/embedded/EmbeddedGateway.kt`

## 4. 数据模型

### 4.1 workspaces.json

位置：`<config.workspace_dir>/gateway/workspaces.json`。该目录可能不存在，注册表初始化时必须 `create_dir_all`。

```json
{
  "version": 1,
  "workspaces": [
    {
      "id": "ws_<uuid>",
      "path": "/abs/path",
      "title": "项目 A",
      "created_at": "2026-12-11T10:00:00Z",
      "updated_at": "2026-12-11T10:00:00Z"
    }
  ]
}
```

规则：

- `path` 必须是绝对路径、存在且是目录，写入前 canonicalize。
- `path` canonical 后唯一；`title` 不要求唯一，重复 title 只影响展示。
- 原子写：临时文件 + rename。
- 启动时确保默认 workspace（`config.workspace_dir`）存在于注册表。
- `workspace_id` 只用于分组和解析路径；删除 workspace 只删注册记录，不删目录、不删会话。

### 4.2 sessions 表新增列

沿用现有 `PRAGMA table_info` 的 additive migration 方式：

```sql
ALTER TABLE sessions ADD COLUMN workspace_id TEXT;
ALTER TABLE sessions ADD COLUMN cwd TEXT;          -- canonical 绝对路径
ALTER TABLE sessions ADD COLUMN deleted_at TEXT;   -- tombstone，NULL 表示未删除
CREATE INDEX IF NOT EXISTS idx_sessions_workspace ON sessions(workspace_id);
```

### 4.3 会话绑定语义

创建/恢复解析顺序：

1. 会话行存在且 `deleted_at IS NULL` 且 `cwd` 非空 → 使用已存 `cwd`（权威）。
2. 未绑定且提供 `workspace_id` → 查注册表，取 `path`。
3. 未绑定且提供 `cwd` → canonicalize，并校验位于 `gateway.workspace_roots` 内。
4. 否则使用默认 workspace（`config.workspace_dir`）。

绑定 write-once：首次解析成功后写入 `workspace_id` / `cwd`；后续恢复忽略 query 参数。`workspace_id` 与 `cwd` 同时提供且指向不同路径时返回 400。

## 5. 配置

```toml
[gateway]
# 允许客户端创建 / 选择的 workspace 根；默认只允许内部锚点
workspace_roots = ["/home/me/projects"]

[filesystem]
# Android：挂载共享存储；其它平台忽略
phone_access = false
# 额外可见根，默认只读
extra_roots = ["/mnt/usb"]
# extra_roots 的子集，允许文件工具写入
writable_roots = []
```

环境变量：

- `CLAWSEED_GATEWAY_WORKSPACE_ROOTS`（`:` 分隔）
- `CLAWSEED_FS_PHONE_ACCESS`
- `CLAWSEED_FS_EXTRA_ROOTS`（`:` 分隔）
- `CLAWSEED_FS_WRITABLE_ROOTS`（`:` 分隔）

默认值必须保证旧安装行为不变：`workspace_roots = [config.workspace_dir]`，`extra_roots` / `writable_roots` 为空。

## 6. Phase 1 — Workspace 注册表与 API

#### 6.1 注册表

`crates/clawseed-config/src/workspace.rs` 目前是 `//! TODO`，且未在 `crates/clawseed-config/src/lib.rs` 声明。实施时：

- 在 `lib.rs` 增加 `pub mod workspace;`
- 纯类型与校验放在 `clawseed-config`：`Workspace`、路径校验、canonical 比较
- 运行时注册表 `WorkspaceRegistry` 建议放在 `clawseed-gateway`（含 I/O 与锁），避免给 config crate 引入可变状态

接口：

```rust
pub struct Workspace {
    pub id: String,
    pub path: PathBuf,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl WorkspaceRegistry {
    pub fn load_or_init(anchor: &Path, default_workspace: &Path) -> Result<Self>;
    pub fn list(&self) -> Vec<Workspace>;
    pub fn create(&mut self, path: &Path, title: Option<&str>) -> Result<Workspace>;
    pub fn rename(&mut self, id: &str, title: &str) -> Result<Workspace>;
    pub fn delete(&mut self, id: &str) -> Result<bool>;
    pub fn get(&self, id: &str) -> Option<&Workspace>;
    pub fn resolve(&self, id: &str) -> Result<PathBuf>;
}
```

校验：

- `path` 绝对、存在、是目录、canonicalize
- canonical 后去重
- 创建时额外校验位于 `gateway.workspace_roots` 内（见 P0-1）
- 原子写临时文件 + rename

#### 6.2 AppState 与路由

`crates/clawseed-gateway/src/lib.rs`：

- `AppState` 增加 `workspaces: Arc<Mutex<WorkspaceRegistry>>`
- 启动时在 `config.workspace_dir` 完成 normalize 之后初始化注册表
- 增加路由：

```text
GET    /api/workspaces
POST   /api/workspaces            {"path":"/abs/dir","title":"可选"}
PATCH  /api/workspaces/{id}       {"title":"新标题"}
DELETE /api/workspaces/{id}       // 只注销
GET    /api/workspaces/{id}/sessions
GET    /api/directories?path=/abs // 只返回目录项
```

`/api/directories`：

- 需要 `require_auth`
- `path` canonicalize 后必须位于 `gateway.workspace_roots` 内
- 只返回目录项，不返回文件内容
- 限制返回条数，拒绝符号链接逃逸

#### 6.3 会话 DB

`crates/clawseed-gateway/src/session_sqlite.rs`：

- schema + 迁移增加 `workspace_id`、`cwd`、`deleted_at`
- `SessionMetadata`（`crates/clawseed-gateway/src/session_backend.rs:25`）增加 `workspace_id`、`cwd`
- `query_sessions_metadata` 的 SELECT 增加对应列
- `SessionBackend` 新增方法带**默认实现**，避免破坏测试 mock：

```rust
fn bind_session_workspace(&self, session_key: &str, workspace_id: Option<&str>, cwd: &Path)
    -> anyhow::Result<bool> { Ok(false) }
fn get_session_workspace(&self, session_key: &str)
    -> anyhow::Result<Option<(Option<String>, Option<PathBuf>)>> { Ok(None) }
```

#### 6.4 WS 与 webhook

`crates/clawseed-gateway/src/ws.rs`：

- `WsQuery` 增加 `workspace_id`、`cwd`
- 升级时按 §4.3 解析；解析失败发送稳定错误码并关闭：
  - `WORKSPACE_NOT_FOUND`
  - `WORKSPACE_INVALID`
  - `WORKSPACE_FORBIDDEN`（不在 `workspace_roots` 内）
- 构建 Agent 后设置 `tool_workspace_dir`（见 §7）
- `session_start` 增加 `workspace_id`、`cwd`、`workspace_title`

`crates/clawseed-gateway/src/handlers.rs`：

- webhook 支持 `X-Workspace-Id`（与 `X-Session-Id` 同风格解析）
- `run_gateway_chat_with_tools` 使用同一解析与 write-once 绑定逻辑
- 已删除会话的 `append` 必须失败，webhook 返回明确错误而不是静默写回

## 7. Phase 2 — Agent 双字段与共享工具锚点（P0）

#### 7.1 不修改 `Agent.workspace_dir` 的语义

保留 `Agent.workspace_dir = config.workspace_dir`（内部锚点）。新增：

```rust
pub struct Agent {
    // 已有：内部数据锚点
    workspace_dir: PathBuf,
    // 新增：本会话工具 cwd；None 时回落到 workspace_dir
    tool_workspace_dir: Option<PathBuf>,
}

impl Agent {
    pub fn set_tool_workspace_dir(&mut self, dir: Option<PathBuf>);
    fn effective_tool_workspace(&self) -> &Path;
}
```

只在这两处使用 `effective_tool_workspace()`：

- `crates/clawseed-agent/src/agent/tool_execution.rs:36` 构造 `AgentToolContext`
- `WorkspaceSection`（`crates/clawseed-agent/src/prompt.rs:301-315`）展示给模型的 cwd

以下保持使用 `workspace_dir`（锚点），不做修改：

- `crates/clawseed-agent/src/agent/state.rs:345` 加载技能
- `crates/clawseed-agent/src/agent/state.rs:648` 刷新技能索引
- `crates/clawseed-agent/src/agent/state.rs:524` `KnowledgeCoordinator`
- `prompt.rs:257/268/291` SOUL / persona / personality
- memory、user profile、cron、backup

理由：gateway 走的是 `from_config_with_shared_components_and_sources`，不是 `from_config`；用 setter 可避免穿透多个构造函数，也避免 skills / knowledge 随会话漂移。

#### 7.2 ToolContext 增加锚点与根

`crates/clawseed-api/src/tool_context.rs`：

```rust
fn home_dir(&self) -> &Path { self.workspace_dir() }
fn allowed_roots(&self) -> &[PathBuf] { &[] }
```

`crates/clawseed-agent/src/context.rs`：

- `AgentToolContext` 增加 `home_dir` 与 `allowed_roots`
- `workspace_dir` 传入 effective tool cwd
- `home_dir` 传入内部锚点

#### 7.3 工具适配

| 工具 | 处理 |
|---|---|
| `file_read` / `file_write` / `file_edit` | 统一走 `resolve_tool_path` |
| `glob_search` / `content_search` / `csv_process` / `pdf_read` | 同上 |
| `git_operations` | 改为执行期读取 `ctx.workspace_dir()`；当前 `execute` 无视 ctx（`git_operations.rs:574-577`） |
| `skill_create` | 改为写入 `ctx.home_dir()`（当前用 `ctx.workspace_dir()`，`skill_create.rs:148`） |
| `plugin_create` | 改为写入 `ctx.home_dir()`（当前优先 `ctx.workspace_dir()`，`plugin_create.rs:216-221`、`:310-313`） |
| `backup_tool` / `knowledge_tool` / `plugin_list` | 保持构造期锚点 |
| `shell` / `linux_exec` | 使用 `ctx.workspace_dir()`，不改构造 |

#### 7.4 路径解析器

`crates/clawseed-tools/src/util_helpers.rs` 新增：

```rust
pub enum Access { Read, Write }

pub fn resolve_tool_path(
    workspace: &Path,
    roots: &[PathBuf],
    writable_roots: &[PathBuf],
    path: &str,
    access: Access,
) -> Result<PathBuf, String>;
```

规则：

- 相对路径 → `workspace`
- 绝对路径 → canonicalize 后必须位于 `workspace` 或某个 `root` 内
- `Write` 时，若目标不在 `workspace`，必须位于 `writable_roots`
- 目标不存在时逐级 canonicalize 祖先，拒绝符号链接逃逸（沿用 `resolve_workspace_write_path` 逻辑）
- 错误文案保持兼容，新增细分错误码可选

## 8. Phase 3 — 外部存储与 Linux 挂载

#### 8.1 工具层

- `filesystem.extra_roots` 进入 `Agent` / `AgentToolContext`
- `resolve_tool_path` 按 §7.4 校验
- 读 `/mnt/usb/a.txt` 通过；读 `/etc/passwd` 仍拒绝
- 未列入 `writable_roots` 的外部根，`file_write` / `file_edit` 拒绝

#### 8.2 Linux 后端

`crates/clawseed-tools/src/linux_exec.rs`：

- `run_linux_command` / `spawn_linux_plugin` 增加 mounts 参数
- workspace 继续挂到 `/workspace`
- 每个 extra root 增加 `-b host:guest`
- 桌面/服务器：`guest == host`（`-b /mnt/usb:/mnt/usb`）
- Android phone access：
  - `/storage/emulated/0:/sdcard`
  - app 专属外部目录 → `/external`
  - 不建议整棵 `/storage:/storage`，避免多用户设备暴露其它用户目录

风险：proot / tawcroot 的 `-b` 是否为只读绑定、是否支持读写绑定，必须先在真机 spike 验证。若后端不支持只读/读写区分，不要宣称 shell 层只读，写限制只在文件工具层成立。

#### 8.3 Android

`clients/android/app/src/main/AndroidManifest.xml`：

- targetSdk 37（`clients/android/app/build.gradle.kts:57`）下 legacy 存储权限不可用
- 新增 `MANAGE_EXTERNAL_STORAGE`
- 设置页引导 `Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION`

`EmbeddedGateway.kt` / `GatewayConfigManager.kt`：

- `phone_access` 写入 TOML
- 传入 `CLAWSEED_FS_PHONE_ACCESS=1`
- 开关变更后重启 gateway
- `/external` 使用 `context.getExternalFilesDir(null)`，不是 `filesDir/external`

未授权时：

- 不挂载 `/sdcard`
- `/external` 仍可用
- 设置页明确提示

## 9. Phase 4 — 会话删除事务（可独立先做）

现状问题：

- `append` 先调用 `ensure_session`（`session_sqlite.rs:407-409`），`ensure_session` 是 `INSERT OR IGNORE`（`:182-190`）
- 当前 DELETE 只删 sessions 行（`:530-538`），运行中的 turn 会把会话重新插回来

目标流程（顺序不可颠倒）：

1. 写 tombstone（`deleted_at`），此后 `ensure_session` / `append` / `update_last` / `set_session_state` / `set_session_name` 全部拒绝
2. cancel `cancel_tokens` 中的 token；取消 `ask_user_manager` 中对应请求
3. 带超时获取 `SessionActorQueue` 的 guard，等待当前 turn 退出；超时返回 `SESSION_BUSY`
4. 清理：
   - `messages`（FK cascade）
   - `message_presentations`（随 message FK cascade）
   - `session_personas`（无 FK，必须显式删除）
   - `session_compactions`（FK cascade）
   - 媒体 `media_refs` / `workspace_media` / blob GC 由 [media v2 计划](media-v2-development-plan.md) §10 负责
5. 可选 `?purge_memory=true` 调用 `memory.purge_session(id)`；默认 `false`
6. tombstone 保留，重复 DELETE 幂等

其他要求：

- `GET /api/sessions`、`/api/sessions/running`、`/api/sessions/{id}/messages`、`/api/sessions/{id}/state` 过滤 tombstone
- 稳定错误码：`SESSION_DELETING`、`SESSION_NOT_FOUND`、`SESSION_BUSY`
- Android 删除成功后清理本地会话缓存；媒体缓存清理见 media v2 计划

### 9.1 与媒体删除的关系

本计划只约定顺序：tombstone 必须先于媒体清理写入；媒体层所有存在性检查使用 `sessions.deleted_at IS NULL`。具体的 `media_refs`、`workspace_media`、`media_objects` GC 和插件媒体清理见 [media v2 计划](media-v2-development-plan.md) §10。

## 10. Phase 5 — Android 客户端

- 新建对话时选择 workspace：
  - `GET /api/workspaces` 拉列表
  - 默认选中上次使用（DataStore 新 key）
  - 选择器通过 `GET /api/directories` 浏览服务端目录
  - 连接 WS 时带 `workspace_id`
- 会话抽屉显示 workspace 标题/分组
- 设置页新增「存储」：手机文件访问开关、权限跳转、路径说明
- 远程 gateway 模式同样可用；workspace 是服务端概念，客户端只显示
- 不使用 SAF URI 作为 workspace 路径：POSIX 工具无法直接使用 content URI
- 媒体上传、相册、视频播放和文件卡见 [media v2 计划](media-v2-development-plan.md) §12

## 11. Phase 6 — 文档

- 新增 `docs/en/modules/workspaces.md`、`docs/zh/modules/workspaces.md`
- 更新 `docs/en|zh/modules/{gateway,agent,tools,config}.md`
- 更新 README 的 Workspace 说明
- 媒体与插件适配文档见 [media v2 计划](media-v2-development-plan.md)

## 12. API 契约

```text
GET    /api/workspaces
POST   /api/workspaces               {"path":"/abs/dir","title":"可选"}
PATCH  /api/workspaces/{id}          {"title":"新标题"}
DELETE /api/workspaces/{id}
GET    /api/workspaces/{id}/sessions
GET    /api/directories?path=/abs

GET    /ws/chat?session_id=&workspace_id=&cwd=&name=&persona=
POST   /webhook                       X-Session-Id, X-Workspace-Id
DELETE /api/sessions/{id}?purge_memory=false

# 媒体 v2 API 见 [media v2 计划](media-v2-development-plan.md) §8。
```

`session_start` 新增字段：

```json
{
  "workspace_id": "ws_...",
  "cwd": "/abs/dir",
  "workspace_title": "项目 A"
}
```

错误码：

| 错误码 | 场景 |
|---|---|
| `WORKSPACE_NOT_FOUND` | workspace_id 不存在 |
| `WORKSPACE_INVALID` | 路径非法、不是目录 |
| `WORKSPACE_FORBIDDEN` | 不在 `workspace_roots` 内 |
| `WORKSPACE_CONFLICT` | workspace_id 与 cwd 不一致 |
| `SESSION_DELETING` | tombstone 已写入 |
| `SESSION_NOT_FOUND` | 会话不存在 |
| `SESSION_BUSY` | 删除时 turn 未在超时内退出 |
| `MEDIA_TOO_LARGE` | 超过单文件或单消息上限 |
| `MEDIA_UNSUPPORTED_TYPE` | MIME / magic bytes 不允许 |
| `MEDIA_INVALID` | 图片/文档解析失败或尺寸越界 |
| `MEDIA_STORAGE_FAILED` | 临时文件、rename、fsync 失败 |
| `MEDIA_SESSION_GONE` | 会话已 tombstone，拒绝上传/读取 |
| `MEDIA_PATH_UNAVAILABLE` | 路径模式的大文件已不存在/被修改 |

## 13. 兼容与迁移

- workspace 维度不迁移任何现有文件；默认 workspace 仍是 `config.workspace_dir`。
- 旧会话 `cwd` 为 NULL 时按默认 workspace 处理。
- `sessions` 表使用 additive migration。
- `workspaces.json` 不存在时自动创建，默认包含一条 `config.workspace_dir`。
- workspace 参数对旧客户端保持兼容。
- 媒体协议、旧客户端/旧插件的兼容性与迁移见 [media v2 计划](media-v2-development-plan.md) §11。
- `PUT /api/config` 修改 `workspace_dir` 后，默认 workspace 必须动态读取或同步注册表，不能沿用启动时的旧值。
- 会话恢复时若绑定目录已被删除或移动：以已存 `cwd` 为准；连接失败返回 `WORKSPACE_NOT_FOUND`（不回退到别的目录，避免静默串数据）。

## 14. 安全边界

1. 文件工具统一走 `resolve_tool_path`；相对 workspace，绝对仅限允许根；符号链接逐级解析。
2. 外部根默认只读；`writable_roots` 显式授权。
3. `POST /api/workspaces`、`?cwd=`、`/api/directories` 都受 `gateway.workspace_roots` 约束。
4. 远程客户端只提交 `workspace_id`；`cwd` 仅本地/嵌入式兼容。
5. Android 共享存储需要 `MANAGE_EXTERNAL_STORAGE`，属于用户显式授权；未授权只挂 `/external`。
6. shell / linux_exec 不是沙箱，不要宣称 cwd jail；真正的路径写入约束在文件工具层。
7. 删除先 tombstone 后清理，避免删除过程中被写回。
8. `SecurityPolicy::from_config` 继续忽略 workspace（`crates/clawseed-agent/src/security/mod.rs:42`），不要在本期假装做路径隔离。
9. 内部状态目录（`gateway/`、`memory/`、`user_model/`、`cron/`）不能被注册为 workspace，也不应被文件工具直接读写；资产与会话 DB 的访问必须经过 session 鉴权。

## 15. 测试与验收

### 15.1 自动化

```bash
cargo fmt
cargo clippy --workspace --all-targets
cargo test
cargo test -p clawseed-gateway
cargo test -p clawseed-tools
./tools/ci-local.sh
cd clients/android && ./gradlew :app:assembleDebug
```

新增测试：

- config：注册表校验、原子写、重复 canonical path、title 可重复
- gateway：
  - workspace CRUD
  - `workspace_roots` 外的 POST / `?cwd=` 被拒
  - 会话绑定 write-once，恢复时忽略不同 query
  - 删除后 `append` 被拒
  - 运行中删除、重复删除幂等
  - `session_personas` 立即清理；tombstone 过滤
- agent：
  - 设置 tool cwd 后，skills / knowledge / SOUL 仍在锚点
  - `WorkspaceSection` 显示会话 cwd
- tools：
  - `resolve_tool_path` 的 traversal / symlink / 只读根 / 越界绝对路径
  - git 工具使用执行期 cwd
- Android：workspace 选择与权限开关

媒体存储、展示和插件适配的测试见 [media v2 计划](media-v2-development-plan.md) §15。

### 15.2 真机

- `/sdcard` 挂载与 `Download/ClawSeed/` 写入
- 未授权降级：`/sdcard` 不存在且有明确提示，`/external` 可写
- tawcroot 的 `-b` 只读/读写行为
- 删除运行中的会话立即断流
- 媒体真机验证（大图上传、视频播放、保存到相册）见 media v2 计划

## 16. 提交拆分

1. `fix(gateway): make session deletion transactional with tombstones`
2. `feat(config): add workspace types and filesystem root policy`
3. `feat(gateway): add workspace registry, roots allowlist and workspace API`
4. `feat(agent): add per-session tool workspace without moving the data anchor`
5. `feat(tools): resolve absolute paths through allowed roots`
6. `feat(android): add workspace selection and phone storage access`
7. `docs: document workspaces, path policy and storage access`

每条 commit 按仓库约定带 body：改了什么、为什么、怎么验证。媒体与插件适配的提交拆分见 [media v2 计划](media-v2-development-plan.md) §15。

## 17. 已确认决策

1. 内部数据锚点保持 `config.workspace_dir`，本期不迁移。
2. Android 使用 `MANAGE_EXTERNAL_STORAGE` + `getExternalFilesDir` 兜底，不采用 targetSdk 28 legacy 方案。
3. SOUL / skills / plugins 保持全局锚点，不随会话 workspace 变化。
4. 删除默认只删会话与附件，长期记忆保留；`?purge_memory=true` 才清理。
5. 插件工具 workspace 固定为内部锚点，不随会话 cwd 变化。

媒体身份、media v2 和插件适配的决策见 [media v2 计划](media-v2-development-plan.md) §16。

## 18. 评审后调整（相对初版方案）

1. 新增 `gateway.workspace_roots` 白名单，覆盖 POST、`?cwd=`、`/api/directories`。
2. 删除流程改为 tombstone 优先，`ensure_session` 必须拒绝已删会话。
3. Agent 采用双字段：`workspace_dir` 锚点 + `tool_workspace_dir` 会话 cwd，不改 skills / knowledge / identity 的读取路径。
4. `skill_create` / `plugin_create` 显式使用 `home_dir()`，避免写入会话目录。
5. 外部根区分 `extra_roots` 与 `writable_roots`，工具层与 Linux 挂载共用同一语义。
6. Android `/external` 使用 `getExternalFilesDir(null)`；`/storage` 不做整树挂载。
7. 注册表纯类型放 config，运行时 `WorkspaceRegistry` 放 gateway。
8. 媒体相关调整（media v2、插件适配、旧媒体迁移）移至 [media v2 计划](media-v2-development-plan.md) §16。

## 19. 待实施时确认

- proot / tawcroot 的 `-b` 是否支持只读与读写区分；不支持时的降级策略。
- 会话绑定目录被删除时，是“连接报错”还是“允许客户端重新选择”；本文默认连接报错。
- 文件工具的内部状态 denylist 范围（至少 `gateway/`、`memory/`；是否包含 `.clawseed/` 需权衡技能/插件的手工编辑需求）。
- 媒体与插件适配的待确认项见 [media v2 计划](media-v2-development-plan.md) §17。
- 本文件已加入 `docs/zh/index.md` 的快速链接（2026-12-11）。
