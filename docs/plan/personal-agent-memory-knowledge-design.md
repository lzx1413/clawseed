# 个人 Agent 记忆与知识系统开发计划

## 当前定位

知识模块先服务于手机验证和个人工作区。用户在 Android 上手动记录一条项目知识，随后可以检索实体、查看证据、建立关系并看到统计结果。现有 Profile 与 Memory 的自动学习流程继续由各自模块负责，知识图谱暂不参与每次对话的自动抽取。

当前闭环如下：

```text
Android 抽屉 → 记忆管理 → 知识图谱
  → Gateway /api/users/me/knowledge
  → Evidence + Entity + completed Outbox row
  → search / evidence / relate / relations / stats
  → Android 图谱列表
```

## 已实现范围

### 四个核心对象

- `Evidence` 保存一次手动捕获的正文摘录、来源操作 ID、观察时间和内容哈希。
- `Entity` 保存项目、任务、设备、人物等实体。手动捕获直接产生 `active` 实体。
- `Relation` 保存两个同 namespace 实体之间的关系，并且必须绑定一条可见 Evidence。
- `knowledge_outbox` 记录手动捕获已经完成，供统计、诊断和后续兼容迁移使用。

SQLite 数据库位于工作区的 `memory/knowledge.db`。所有表带 `user_id` 和 `namespace`，Gateway 使用配置得到的默认 namespace 或 persona namespace，并拒绝未授权的 namespace。

### 当前 API

| API | 用途 |
| --- | --- |
| `POST /api/users/me/knowledge` | 手机手动创建实体和 Evidence |
| `POST /api/users/me/knowledge/search` | 按名称或类型检索实体 |
| `POST /api/users/me/knowledge/relate` | 创建幂等关系 |
| `GET /api/users/me/knowledge/entities/{id}/relations` | 查看一跳关系 |
| `GET /api/users/me/knowledge/evidence/{id}` | 查看 Evidence 摘录 |
| `GET /api/users/me/knowledge/stats` | 查看实体和关系计数 |
| `GET /api/users/me/knowledge/outbox` | 查看手动捕获完成计数 |

所有写操作使用 `operation_id` 幂等。关系写入检查两个端点和 Evidence 是否在同一可写范围内。实体和关系删除继续使用现有版本校验和 tombstone 记录。

### 手机验证对话学习

1. 打开抽屉中与“分身”并列的“记忆管理”，点击右上角齿轮，开启“从对话中学习”和“保存对话记忆”。
2. 选择已配置的服务商与模型，保存后重新打开齿轮检查回显。选择“跟随对话”并留空模型可恢复默认。
3. 发送“请记住 Atlas 使用 SQLite”，检查工具执行成功后“记忆”中已出现该事实。
4. 再发送“以后叫我小林。我们决定 Atlas 发布代号为杉木七号”。回复完成后保持 Gateway 运行，静默 3 分钟，等模型返回后刷新“关于我”和“记忆”，分别检查称呼和完整代号。
5. 在同一分身新开对话询问 Atlas 发布代号。回到原会话继续聊天，检查消息列表里只有正常对话。

两个开关分别控制写入内容，共用一次后台模型请求。缓存策略与本地实测见[记忆生成流程](https://lzx1413.github.io/clawseed/zh/modules/memory-flow/)。

### 手机验收路径

1. 启动本机 Gateway 并从抽屉进入“记忆管理 → 知识图谱”。
2. 输入项目标题和正文，点击保存。
3. 确认实体列表和统计中的实体、关系数量变化。
4. 使用搜索框检索标题，打开实体查看 Evidence 摘录。
5. 使用两个已存在实体建立 `uses` 或 `related_to` 关系，确认关系列表出现。
6. 重启 Gateway 或 Android，确认数据仍来自工作区 SQLite。

这条路径只依赖手动捕获和现有 Gateway，适合通过 adb 快速回归。测试数据应使用真实项目标题和短正文，避免把凭据写入 Evidence。

## 与现有记忆系统的边界

- Profile 继续保存用户属性、偏好和约束。
- Memory 继续保存跨会话事实、决策、任务结果以及现有 `auto_save` 产生的记忆。
- Knowledge 只保存需要实体和关系检索的手动项目知识。
- 会话自动保存仍走 `KnowledgeCoordinator`、画像校验和 Core 记忆写入，不复制一份知识 Evidence。
- `NoneMemory`、namespace 隔离、现有 SQLite 导出和清理逻辑保持原有入口。

## 明确暂缓的内容

以下内容从当前实施范围移出，等手机闭环稳定后再单独评估：

- 每轮对话自动生成 Knowledge Evidence 和实体关系。
- 候选实体、置信度晋级、冲突计划和自动合并。
- 独立的 graph maintenance、衰减、过期和后台抽取 worker。
- 跨库 change plan、source cursor、receipt 和专用恢复队列。
- 为知识模块另建一套备份格式、同步协议或远端任务系统。

数据库中已有的 `status`、`version`、有效期和 outbox 租约字段为旧数据库兼容保留，当前手动路径只使用 active 实体、可见关系和 completed 手动 outbox 记录。后续若删除兼容字段，必须提供显式 SQLite migration 和旧数据回归测试。

## 备份与跨设备计划

知识数据复用当前数据管理逻辑，不新增独立的备份实现：

1. 在 `DataTransferManager` 的现有数据分类中加入知识数据库导出条目，沿用 `ExportManifest`、版本号、校验和和范围信息。
2. 导出和导入沿用既有 `ImportStrategy` 的 preview、merge、replace 语义。导入前校验 user、namespace、operation ID 和关系端点。
3. Android 继续使用现有 data-transfer SDK 与 Gateway 接口。跨设备传输复用现有 WebDAV 客户端或已配置的同步后端。
4. CLI 的 `BackupTool` 继续作为桌面入口，知识导入导出调用同一套 manifest 和错误处理。
5. 先完成本机导出、导入和手机恢复验证，再评估跨设备同步冲突展示。

## 后续开发顺序

### 阶段一：手机闭环

- [x] 补齐 Android 的实体详情、Evidence 查看和关系创建操作。
- 增加 Gateway API 的请求错误和 namespace 回归测试。
- [x] 用 adb 验证保存和检索。
- [x] 用 adb 验证实体详情、Evidence 展示和关系创建。
- 用 adb 验证重启恢复和重复 `operation_id`。

### 阶段二：复用数据传输

- 将 `knowledge.db` 纳入现有 `DataCategory` 和 manifest。
- 实现 preview、merge、replace 的知识导入检查。
- 使用现有 WebDAV 或 BackupTool 验证同一工作区的恢复。

### 阶段三：按需增强

只有手机路径产生明确需求时，才增加单一的小功能。优先级依次为关系编辑、Evidence 删除、导入冲突提示和有限的人工确认候选。自动抽取、候选状态机和后台队列需要新的验收标准后再设计。

## 验证命令

```bash
cargo fmt --all
cargo test -p clawseed-memory
cargo check -p clawseed-agent -p clawseed-gateway -p clawseed-config
cd clients/android && ./gradlew assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

提交前运行仓库约定的 `./tools/ci-local.sh`，并在提交说明中记录 Rust、Android 和 adb 验证结果。

> AI生成
