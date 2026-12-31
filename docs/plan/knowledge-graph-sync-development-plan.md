# 知识图谱与 Profile/Memory 三级同步开发计划

> 状态：设计稿（2026-12-31），未实施。  
> 范围：原始对话 → Profile/Memory → 知识图谱（召回辅助）三级架构的权威边界、写入/更新/删除同步机制、召回接入和迁移方案。  
> 相关文档：[知识图谱路线图](knowledge-graph-roadmap.md)、[Memory 模块](../zh/modules/memory.md)、[Gateway 模块](../zh/modules/gateway.md)、[Prompt Cache 优化](../zh/prompt-cache-optimization.md)。

## 背景

当前系统已有三块相关数据，但彼此没有同步关系：

| 层级 | 内容 | 存储 | 当前角色 |
|---|---|---|---|
| Tier 1 | 原始对话消息 | 会话历史 / `SessionStore` | 原始事件源，append-only |
| Tier 2 | Profile 与 Memory | `user_model/profiles.db`、`memory/brain.db` | 供对话注入和显式召回的事实 |
| Tier 3 | 知识图谱 | `memory/knowledge.db` | 目前只支持手动 capture/relate/search/expand/stats |

现状缺口：

- `knowledge_evidence` 的 `target_kind` 已声明支持 `profile` / `memory`，但写入路径只来自手动 `capture` 和 `relate`，`bind()` 还把 `target_version` 固定写成 `1`（`crates/clawseed-memory/src/knowledge.rs`）。
- Profile/Memory 的自动学习、用户编辑、拒绝、删除、undo、conflict/consolidation 和 hygiene 清理都不会通知图谱。
- 没有来源账本、投影映射、同步 outbox 和重建入口；无法判断图谱条目由哪条 Tier 2 事实产生、是否过期。
- `memories` 表只有 `updated_at`，没有单调 revision；删除路径（forget/purge/hygiene）也无法靠行扫描可靠捕获。
- Gateway 的 `forget-plan`（`crates/clawseed-gateway/src/api/memory.rs`）只覆盖 profile + memory，尚未覆盖 `knowledge.db`。
- 三库是独立 SQLite 数据库，**不存在跨库事务**；任何设计都必须能在部分失败、崩溃重放、旧库升级和多进程下收敛。

## 本文采用的设计基线

以下决策是后续开发的前提；其中前两项需要确认后再进入实现：

1. **知识图谱是 Tier 2 的派生投影，不是第三个事实源。** 派生图谱可随时清空重建，只用于召回辅助；Tier 2 永远是 Profile/Memory 的权威。图谱不反向修改 Tier 2。
2. **自动派生与手动图谱并存。** Profile/Memory 自动投影出的条目带 `origin = derived`，默认只读、可丢弃；用户手动 capture/relate 的条目保持 `origin = manual`，拥有独立证据，不受 Tier 2 更新影响。若需要用户确认后才进入“可编辑图谱”，保留现有手动流程；自动派生索引与路线图中的 `KG-I` 人工导入是两套语义，不冲突但需同步修订路线图措辞。
3. **首版不做新增 LLM 抽取或向量编码。** 投影规则为确定性的、版本化的纯函数（`extractor_version`），只读取 Profile/Memory 已有字段、keywords 和现有 `entities::extract_entities()`。后续若加入 LLM 抽取，作为新 `extractor_version` 单独评审。
4. **只有 Tier 2 变更触发图谱同步。** Tier 1 新消息不直接写图谱；Tier 1 仍通过现有空闲学习（`KnowledgeCoordinator` / user_model / auto_save）进入 Tier 2。图谱证据可记录 `session_id` 作为来源锚点，但不复制原始对话正文。
5. **Profile 是 user 级全局数据。** 现有 profile 没有 namespace，所有 persona 共用；因此 profile 派生图谱统一投影到共享 `public` namespace（现有读路径已经是 `namespace IN (?2, 'public')`），只由投影器写入，所有 persona 只读。Memory 派生图谱沿用 memory 自身的 namespace。
6. **最终一致 + 读时校验。** 写入路径用事务 outbox + 幂等投影器；召回前对图谱命中做 Tier 2 存活性/版本校验；删除和遗忘通过 tombstone/suppression 立即拦截，不依赖投影器追平。
7. **不改动系统提示词历史和拼接前缀。** 图谱召回结果只作为新用户消息或工具结果的尾块注入，遵守 prompt cache 的 append-only 前缀不变量。

## 目标与非目标

### 目标

- Tier 2 的增、删、改、拒绝、undo、冲突合并、consolidation、hygiene、导入都幂等同步到图谱，删除后不可被重放或重建复活。
- 图谱数据可全量重建；投影规则升级可后台重算；进程崩溃、事件重复、乱序都不会导致脏状态。
- 召回时只使用当前有效、通过 Tier 2 校验的图谱关系/实体，失败或超时可降级为普通召回。
- 手动图谱行为、现有 API 与 Android 页面兼容。
- 记录所有同步状态与失败原因，便于对账和诊断。
- 不增加模型调用；不增加 system prompt；环境正常时未命中图谱的回合不增加任何 token。

### 非目标

- 不做双向同步，不允许图谱自动改写 Profile/Memory。
- 不保留每个来源所有历史版本的完整图快照或审计链；需要时间语义时只支持事实自身的 `valid_from` / `valid_to` / `as_of`（见路线图 KG-L）。
- 首版不做多跳、社区发现、图算法摘要、跨用户/跨设备的图同步。
- 不把原始对话正文复制进 `knowledge.db`；图谱不直接删除 Tier 1 会话。
- 不在首版把自动派生图谱做成用户可编辑的事实管理界面；派生节点只读，手动节点可编辑。
- 不把 LLM 实体/关系抽取、语义合并、向量检索作为同步链路的前置条件。

## 总体架构

```text
Tier 1 原始对话（append-only）
   │ 空闲学习 / 手动编辑 / 导入（现有 Tier 2 写入口）
   ▼
Tier 2 Profile / Memory（权威事实，带 version/revision）
   │ 同事务写入 graph_sync_outbox
   ▼
Graph Projector（单写者租约 + 幂等 apply + 重建/对账）
   │ 只写 derived 投影；manual 条目独立存在
   ▼
Tier 3 Knowledge Graph（可重建索引）
   │ 召回候选（仅引用 source_kind/source_id/source_version）
   ▼
读时校验 Tier 2 当前版本/状态 → 去重合并 → 预算内尾消息注入
```

核心不变量：

- 同一条派生图谱记录必须能回答：它来自哪个 `(source_kind, source_id, source_version, content_hash)`，由哪个 `extractor_version` 生成。
- 同一来源重复投影、乱序事件、崩溃重放都收敛到同一结果。
- 来源不可见（不存在、`status` 非 active、已被删除/拒绝/遗忘、namespace 不可见）时，图谱结果在召回时一定不可见。
- 自动派生数据和手动数据在存储上按 `origin` 分区，互不删除、互不覆盖。
- Tier 2 未变时，投影器不重写图谱，不产生额外 token。

## 数据模型

### Tier 1：原始对话

不新增图谱写入路径。Tier 2 的 `evidence_session_id` / `session_id` 作为可选锚点，在图谱证据里只保存引用和少量派生摘录，不保存完整会话。

会话删除或隐私清理若需要影响记忆，仍走现有 Tier 2 forget/plan 流程；图谱作为下游随 Tier 2 删除，不单独监听 Tier 1。

### Tier 2：Profile / Memory 变更改造

#### 1. Memory 增加 revision

`memories` 增加单调递增的 `revision INTEGER NOT NULL DEFAULT 0`：

- 每次 insert/update/upsert/conflict replace/consolidation/hygiene 修改内容时递增。
- 删除前将删除事件写入 outbox，再删行；不能只靠扫描行判断删除。
- 迁移旧库时初始化为 `rowid` 或 `1` 起步；与现有 `user_version = 3` 降级兼容约束的迁移方案需按 `sqlite.rs` 的兼容测试修改，不能破坏 2.4.0 的版本检查。

#### 2. 两库各增加 source outbox

在 `user_model/profiles.db` 和 `memory/brain.db` 各建同构表（两库各自只有一个 source kind，也可加 CHECK 约束）：

```sql
CREATE TABLE IF NOT EXISTS graph_sync_outbox (
    seq             INTEGER PRIMARY KEY AUTOINCREMENT,
    source_kind     TEXT NOT NULL CHECK (source_kind IN ('profile', 'memory')),
    source_id       TEXT NOT NULL,
    namespace       TEXT NOT NULL,
    source_version  INTEGER NOT NULL,
    op              TEXT NOT NULL CHECK (op IN ('upsert', 'delete')),
    created_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS graph_sync_outbox_ready
    ON graph_sync_outbox(source_kind, seq);
```

约定：

- Profile 的 `source_version` 使用 `user_profile_items.version`（用户级单调版本）；`namespace` 固定为 `public`。Profile item 被替换、拒绝、superseded、删除、undo 或 import 时，在同事务写入 outbox。
- Memory 的 `source_version` 使用 `memories.revision`；`namespace` 取行自身的 namespace。删除事件在删行前写入，携带删除前的 source_id / namespace / revision。
- 事件只做“脏标记 + 版本提示”，不携带完整正文；投影器按 `source_id` 读取当前最新快照（已删除则视为空快照），因此同一来源的多个待处理事件可以合并成一次投影。
- 所有现有 Tier 2 写入口都必须经过统一 helper（例如 `enqueue_graph_sync(tx, ...)`）：profile 的 `store/upsert/inference/apply_change_plan/undo/import/delete/reject`，memory 的 `store/store_with_metadata/update/conflict/consolidation/forget/forget_scoped/purge_namespace/purge_session/import/hydrate`。除逐路径写入外，启动/定时对账兜底，防止漏网。
- 不把敏感/凭据文本写入图谱：投影前复用 `knowledge.rs` 的凭据检测规则；命中时跳过投影并记录 `state = 'skipped'` / `reason = 'sensitive'`，不把原文写进 evidence。

### Tier 3：Knowledge DB schema v3

在 `crates/clawseed-memory/src/knowledge_schema.sql` 增加版本 3 迁移（旧库 v2 升级、全新创建两条路径都要有对照测试）。新增/修改如下。

#### 1. 来源账本与投影映射

```sql
CREATE TABLE knowledge_sources (
    user_id           TEXT NOT NULL,
    namespace         TEXT NOT NULL,
    source_kind       TEXT NOT NULL CHECK (source_kind IN ('profile', 'memory')),
    source_id         TEXT NOT NULL,
    source_version    INTEGER NOT NULL,
    content_hash      TEXT NOT NULL,
    extractor_version TEXT NOT NULL,
    state             TEXT NOT NULL CHECK (state IN ('active', 'removed', 'failed', 'skipped')),
    last_error        TEXT,
    updated_at        TEXT NOT NULL,
    PRIMARY KEY (user_id, namespace, source_kind, source_id)
);

CREATE TABLE knowledge_projections (
    user_id        TEXT NOT NULL,
    namespace      TEXT NOT NULL,
    source_kind    TEXT NOT NULL CHECK (source_kind IN ('profile', 'memory')),
    source_id      TEXT NOT NULL,
    target_kind    TEXT NOT NULL CHECK (target_kind IN ('entity', 'relation')),
    target_id      TEXT NOT NULL,
    target_version INTEGER NOT NULL,
    created_at     TEXT NOT NULL,
    PRIMARY KEY (user_id, namespace, source_kind, source_id, target_kind, target_id)
);

CREATE TABLE knowledge_sync_state (
    name          TEXT PRIMARY KEY,
    state         TEXT NOT NULL,
    rebuild_from  TEXT,
    updated_at    TEXT NOT NULL
);

CREATE TABLE knowledge_sync_leases (
    name       TEXT PRIMARY KEY,
    owner      TEXT NOT NULL,
    expires_at TEXT NOT NULL
);
```

`knowledge_sources` 是投影器判断“是否需要重算”的依据；`knowledge_projections` 记录某来源产出的图谱目标，用于更新/删除时精确撤回。`knowledge_sync_state` 保存 `extractor_version`、`rebuilding` 等全局状态。

#### 2. 实体/关系 origin 与规范化

现有手动行为保留，派生与手动分区：

```sql
ALTER TABLE kg_entities ADD COLUMN origin TEXT NOT NULL DEFAULT 'manual';
ALTER TABLE kg_relations ADD COLUMN origin TEXT NOT NULL DEFAULT 'manual';

CREATE UNIQUE INDEX kg_derived_entity_identity
    ON kg_entities(user_id, namespace, entity_type, name_key)
    WHERE origin = 'derived';

DROP INDEX kg_relation_identity;
CREATE UNIQUE INDEX kg_relation_identity
    ON kg_relations(
        user_id, namespace, subject_id, predicate, object_id,
        COALESCE(valid_from, ''), origin
    );
```

- 派生实体按 `(user_id, namespace, entity_type, name_key)` 归并，多个来源命中同一实体时共享实体行、`aliases_json` 合并，证据通过 `knowledge_evidence` 累积。
- 派生关系按 `(subject, predicate, object, valid_from, origin)` 归并；手动关系与派生关系各自一行，避免手动删除/派生删除互相影响。
- 所有派生实体/关系仍受现有 `live_entities` / `live_relations` 视图约束：至少存在一条当前有效证据才可见；来源撤回后无证据的条目自动不可见，后台再回收孤儿行。
- 现有的 `kg_entities` 旧手动数据 `origin` 默认 `'manual'`，不需要迁移逻辑；`kg_relation_identity` 重建时需保证唯一性约束对旧数据成立。

#### 3. Evidence 与版本绑定

复用 `evidence` 表作为**不可变来源快照**：

- `source_type`：`manual_capture`、`profile`、`memory`。
- `source_id`：profile item id / memory id / 手动 operation id。
- `source_version`：profile item version 或 memory revision。
- `content_hash`：来源快照规范化哈希。
- `excerpt`：有上限的摘录（建议 ≤ 512 UTF-8 字节），不能超长复制正文；命中凭据规则时不写入。
- `observed_at`：事实观察时间；memory 优先 `event_date`，否则 `updated_at`。
- 现有唯一约束 `(user_id, namespace, source_type, source_id, source_version)` 正好提供同版本幂等证据。

修复 `knowledge.rs::bind()`：不再固定 `target_version = 1`，改为传入当前 `target_version`（来源版本或目标版本），并在重投影时绑定当前版本；已有手动证据默认版本 1 保持兼容。

#### 4. Tombstone / suppression

保留 `knowledge_tombstones`，并新增派生抑制（或扩展 tombstone 的匹配维度）：

```sql
CREATE TABLE knowledge_suppressions (
    user_id     TEXT NOT NULL,
    namespace   TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('source', 'entity', 'relation')),
    target_key  TEXT NOT NULL,
    reason      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    PRIMARY KEY (user_id, namespace, target_kind, target_key)
);
```

用途：

- 用户显式 forget / 删除证据或实体后，投影器重建时不得复活该对象。
- 用户手动删除 or 隐藏派生节点时写 suppression；后续来源更新或全量重建都尊重它。
- 只由显式用户操作写入；普通来源状态变化不写 suppression（来源重新变为 active 时允许重新投影）。

### Namespace 与可见性映射

| 来源 | 写入图谱 namespace | 可见读取范围 |
|---|---|---|
| Profile（user 全局） | `public` | 所有 persona / 当前 agent 的 `namespace + public` |
| Memory（某 namespace） | 该 memory 的 namespace | 该 namespace 及其 `public` 读取者 |
| 手动图谱 | 请求指定的合法 namespace | 现有 Gateway scope 授权逻辑 |

- Profile 映射到 `public` 是首版推荐，复用现有 `live_*` 查询条件，无需新增第二套读权限模型。
- 如果后续要求“按 persona 过滤 profile 内容”，再引入 profile 作用域字段，而不是复制多份图谱。
- 投影器是 `public` 下派生条目的唯一写入者；手动 `capture` 仍可写 `manual` 条目，两者通过 `origin` 隔离。

## 派生规则（extractor_version = 1）

首版采用**确定性、零模型调用**的规则，规则表随代码版本化；升级规则时递增 `extractor_version` 触发重投影。

### Profile → 图谱

| Profile 数据 | 图谱实体/关系（草案） | 说明 |
|---|---|---|
| 用户主体（可选 `identity.display_name`） | 共享 `person` 实体 `user` | 作为 profile 关系的稳定一端，不暴露其他用户 |
| `preference.*`（如 `preference.code_language`、`preference.output_format`） | 值抽取出的 technology/topic 实体 + 关系 `user --has_preference--> entity` | 值过长或非标识性字符串截断/不建实体 |
| `expertise.*` / `custom.expertise.*` | topic/technology 实体 + `user --has_expertise--> entity` |  |
| `goal.*` / `custom.goal.*` | 目标实体（新增/复用 `project` 或 `goal` 类型）+ `user --has_goal--> entity` | 需要扩展 `ENTITY_TYPES`/`PREDICATES` 时同步更新工具 schema 和 API 文档 |
| `constraint.*` | constraint/topic 实体 + `user --constrained_by--> entity` |  |
| `accessibility.*`、`identity.*` 其余字段 | 默认不建实体 | 隐私优先；若后续要索引需单独规则和开关 |

- 实体标题/别名使用确定性规范化（复用 `name_key` 的 NFKC + case fold），并保留原始值作为 `canonical_name`。
- 现有 `PREDICATES` 不含 profile 类别对应的谓语，需在 `clawseed-api/src/knowledge.rs` 增补（如 `has_preference`、`has_expertise`、`has_goal`、`constrained_by`），并在 `KnowledgeTool` schema、Gateway/Android 展示中同步。

### Memory → 图谱

- 实体来源：memory 的 `keywords` + 对 `content` 调用现有确定性 `entities::extract_entities()`；去重、限制数量（例如每条 memory 最多 8 个实体），过短/停用词过滤。
- 首版主要为每个实体生成/复用主题实体，并通过 `knowledge_evidence` 将其绑定到 memory 来源；召回时“实体命中 → 证据引用 → 回查 Tier 2 memory”即可作为索引，不强行制造低质量关系。
- 若有可靠的结构化信号（例如 `key` 明确表示项目/主题，或后续显式 relation 提取器），再通过规则生成 `(subject, predicate, object)` 三元组；不要用简单共现造边。
- 每条来源产生的实体/关系数量、摘录长度均设硬上限，防止长记忆膨胀成大量实体。所有上限和规则常量集中在一个模块并单元测试。

### 变更与历史语义

- **投影实现变化**（规则升级、内容修正、归并调整）：旧映射直接撤回并移除，不写成事实的 `valid_to` 历史。
- **事实随时间变化**（如 memory 更新了同一 key 的内容，或未来提供 `valid_from`/`valid_to`）：若 Tier 2 携带时间信息，可用旧关系的 `valid_to` + 新关系表示；首版至少保证当前视图只显示最新有效结果，不残留旧关系的派生映射。具体时间语义与路线图 KG-L 一起实现。
- **来源冲突/consolidation**：只投影 Tier 2 中当前胜出的 active 条目（如 `memories.superseded_by IS NULL`、profile `status = active`）；被 supersede、rejected、过期（`expires_at <= now`）的条目不产生当前图谱条目，并触发撤回。

## 同步写入流程

### Outbox 消费与单写者

每个 workspace 同一时刻只允许一个 Graph Projector 持有租约（`knowledge_sync_leases`，TTL 续租；Gateway 与 CLI 可能同时打开同一 workspace，必须防双写）。流程：

1. 获取/续租；若 `knowledge_sync_state` 记录的 `extractor_version` 与当前代码不一致，先进入重建流程（见下）。
2. 从 `profiles.db`、`brain.db` 分别按 `seq` 分批读取 outbox。
3. 按 `(source_kind, namespace, source_id)` 聚合，取该来源当前最大的 `source_version`；对每个来源读取 Tier 2 **当前快照**：
   - 行存在且 active → `desired = derive_projection(snapshot, extractor_version)`；
   - 行不存在 / 非 active / 过期 / superseded / 已删除 → `desired = empty`；
   - 凭据/敏感检查失败 → 跳过并记录 `state = skipped`。
4. 在 `knowledge.db` 的单个 `BEGIN IMMEDIATE` 事务里执行 apply：
   - 比较 `knowledge_sources` 中已有 `source_version`/`content_hash`/`extractor_version`：若来源快照与账本一致则 no-op。
   - 用 `knowledge_projections` 取出旧目标集合，与 `desired` 做 diff：
     - 新增：确定性 upsert derived entity、derived relation；写入/复用 evidence（按 source_version 唯一）；插入 `knowledge_evidence` 绑定及 `knowledge_projections`。
     - 删除：删除该来源对应的 `knowledge_evidence`/projection，并标记旧 evidence 为 `deleted_at`（或删除）；若实体/关系不再被任何 live source 支持，由 live view 自动不可见，后台回收或置 deleted。
     - 更新：同一来源同一目标只更新摘要/别名/confidence，不重复建行；`target_version` 更新为当前来源版本。
   - 更新 `knowledge_sources` 的 version/hash/extractor_version/state；提交。
5. 提交成功后删除/确认对应 outbox 行；若确认失败导致重放，账本版本号使 apply no-op，保证 at-least-once 幂等。
6. 失败处理：记录 `last_error`、按 source 隔离，不让坏来源阻塞其他来源；后续对账/重试继续。读取当前快照意味着同一来源的旧事件即使晚到也会被最新事件覆盖，不需要严格顺序队列。

### 重建与对账

- **全量重建**：将 `knowledge_sync_state.state = rebuilding`，按来源分批重新投影所有 active 来源；仅清理 `origin = 'derived'` 的数据，保留 manual 行和 suppression。完成后切换状态。重建期间派生图谱召回可暂时跳过（手动图谱仍可用），避免读到半成品。
- **规则升级**：`extractor_version` 变化触发全量重建；可用新 generation 或直接先清 derived 再批处理。必须保证中断后可继续（`knowledge_sources` 记进度/版本）。
- **对账任务**：启动时和定时执行；比较 Tier 2 当前 active 快照与 `knowledge_sources` 的 version/hash：
  - 有变更但无 outbox → 补投影；
  - 账本有来源但 Tier 2 已不存在/非 active → 撤回；
  - 孤儿 `knowledge_projections`、无 live evidence 的 derived 实体/关系 → 清理；
  - 清理过期 outbox（已被最新版本覆盖的旧事件）。
- **投标/多进程**：租约过期后其他进程可接管；apply 自身事务幂等，即使短暂双写也不会产生重复数据。

### 跨库删除与遗忘

删除是正确性最高的路径，不能只等异步投影：

1. 用户触发删除/拒绝/forget/忘记某 source 时：
   - Tier 2 事务内写 outbox（`delete`）并修改/删行；
   - 同步写入图谱 side：对匹配来源/证据写 `knowledge_tombstones`，对显式 forget 写 `knowledge_suppressions`；若图谱写失败，记失败并阻断或由启动对账立即清理（不能出现“已遗忘但仍被召回”）。实现上在 `forget-plan apply` 中把图谱清理纳入现有补偿流程，失败可回滚/重试。
2. 投影器处理期：删除来源的全部 `knowledge_projections` 和 `knowledge_evidence`，标记 evidence 删除；派生实体/关系失去 live source 后不可见。
3. 手动图谱删除：只 tombstone `origin = 'manual'` 的目标及证据；派生来源仍存在时其 derived 条目不受影响。若用户要彻底隐藏某实体，写 suppression 或走统一 forget-plan 同时删除两种 origin。
4. 幂等重放不得复活已删除对象：投影器在新增目标前检查 suppression/tombstone；被抑制的 source/key 直接跳过并记状态。

### Tier 1 会话清理

- Tier 1 删除会话本身不直接写图谱；若该会话带来的 profile/memory 需要一起清理，走统一 forget-plan（覆盖 profile、memory、knowledge）。
- 图谱不保存完整会话上下文；evidence 只存引用、哈希和有界摘录。摘录随来源删除一起清理，避免出现“对话已删但图谱仍残留正文”。

## 变更语义总表

| 事件 | Tier 2 动作 | Tier 3 同步动作 | 备注 |
|---|---|---|---|
| 新对话消息 | 空闲学习后新增/更新 profile/memory | 仅当 Tier 2 写入时投影 | 不直接从 Tier 1 建图 |
| 新增 profile/memory | 插入、写 outbox | 新建/合并实体、关系、证据 | 版本=source_version |
| 修改值/内容/key | version/revision 递增、写 outbox | 全量重算该来源并 diff，旧投影撤回、新投影写入 | 不残留旧目标 |
| 拒绝 profile / 显式删除 | status rejected 或删行 + outbox | 来源视为空，撤回全部投影 | 拒绝即不可召回 |
| 删除 memory / forget / hygiene | 写 delete outbox 后删行/标失效 | 撤回证据与投影；孤儿节点不可见 | 重放不复活 |
| undo / change-plan 回滚 | 恢复条目并产生新 version + outbox | 按新版本重新投影 | 显式 forget 的 suppression 优先，不能被 undo 复活 |
| conflict / consolidation | 旧条目 `superseded_by`，新条目胜出 | 只投影胜出条目；旧条目撤回 | 同一事实不出现双边 |
| 多来源映射同一实体/关系 | 各自版本独立 | 共享实体/关系行，证据取并集；来源删除只撤自己证据 | 手动/派生按 origin 分区 |
| 用户手动 capture/relate | 不涉及 Tier 2 | 直接写 manual 图谱，独立 operation_id 幂等 | 现有行为不变 |
| 手动删除图谱条目 | 不涉及 Tier 2 | 只 tombstone manual 目标 | 不影响派生条目 |
| 导入/同步 profile/memory | 走现有 import 写入口 | 同新增/修改 | 导入后由 outbox/对账收敛 |
| 规则升级 / schema 升级 | 无 | `extractor_version` 变化触发全量重建 | 只清 derived |
| 会话删除 | 若需清理则走 forget-plan | 随 Tier 2 来源删除 | 不直接监听 Tier 1 消息表 |

## 召回接入

### 开关与配置

建议在 `MemoryConfig` 下增加 `[memory.knowledge]`（路线图已预留 `enabled` / `visualization_enabled`）：

```toml
[memory.knowledge]
sync_enabled = false       # 是否运行派生投影器；默认关闭，灰度开启
enabled = false            # 是否启用图谱自动召回与 knowledge 工具（沿用路线图 KG-C）
visualization_enabled = false
```

- 关闭 `sync_enabled`：不消费 outbox、不写 derived 节点；手动图谱接口保持原有行为。
- 关闭 `enabled`：聊天不查询图谱；`knowledge` 工具按路线图返回未启用；已有手动接口是否需要单独开关需与路线图确认，默认保持手动接口可用。

### 召回流程

1. 用户问题 + 本轮直接召回得到的 memory/profile 作为查询实体种子；用规范化名称/别名匹配图谱实体与当前关系（不新增 LLM 调用或向量编码）。
2. 图谱查询返回候选实体/关系及其来源引用（`source_kind`、`source_id`、`source_version`、`content_hash`、evidence id），按名称匹配级别、置信度、观察时间、关系 ID 确定性排序去重；受硬上限约束（首版沿用路线图：≤8 条关系、≤4096 UTF-8 字节、查询等待 ≤300ms，超时/失败只省略图谱块）。
3. **读时校验**（关键安全边界）：按引用批量读取 Tier 2 当前记录：
   - 来源不存在、`source_version` 不匹配、status 非 active、已过期、已被 superseded、被 tombstone/suppression 命中 → 丢弃该候选；
   - 通过校验 → 作为辅助候选，与直接 memory recall/profile 去重合并；
   - 不把图谱中保存的摘录当权威，优先使用 Tier 2 当前内容。
4. 图谱只增加“关联线索/扩展来源”，不替代普通记忆召回；图谱不可用或超时不影响聊天。

### Prompt 注入与缓存不变量

- 若本轮有通过校验的图谱结果，将其作为新的动态上下文 section（如 `graph_refs`）放入现有 `inject_turn_context()` 的 `[Context update]` / `[Context]` 尾块中：
  - 只注入到最新一条 user message，不重写历史消息；
  - section 内容使用稳定顺序和确定性序列化（无时间戳、无随机 ID 顺序）；
  - 内容为空时不输出该 section，不产生空块；每条命中严格按预算截断；
  - marker 记录 section hash，resume 时从历史 marker 恢复，未变化不重复注入。
- 现有 Android `stripEnrichmentPrefixes()` 已剥离 `[Context]` / `[Context update]` 包裹；若复用现有包裹，无需新增顶层 delimiter，但仍需补充包含 `graph_refs` 的剥离测试，确保内部引用不进入用户气泡。
- 上下文成本评估（实现报告及提交说明中必须记录）：
  - **稳态成本**：无图谱命中的普通回合 0 token；命中时仅新增有界 section（首版上限 4096 字节，约 1–2K token 量级，具体按模型词表测）。
  - **每次变化成本**：同一会话只有 `graph_refs` hash 变化时才追加 delta，且只追加到新消息，不修改旧前缀。
  - **resume 成本**：marker 命中时 0 额外注入；只有图谱内容确实变化才追加。
  - **缓存影响**：历史消息字节不变，append-only 前缀缓存保持命中；不得把图谱结果放入 system prompt 或重写 `history[0]`。

## 代码改动范围

| 模块/文件 | 改动 |
|---|---|
| `crates/clawseed-api/src/knowledge.rs` | 扩展 `KnowledgeScope`/查询结果字段（`origin`、source 引用）；补充 profile 相关 predicates/entity types；必要时增加来源校验/召回接口类型 |
| `crates/clawseed-api/src/memory_traits.rs` | 如需批量读校验接口，补充 scoped 查询方法或不改 trait 由 memory crate 提供 |
| `crates/clawseed-config/src/schema/mod.rs` | 增加 `[memory.knowledge]` 配置项及校验/默认值 |
| `crates/clawseed-memory/src/sqlite.rs` | `memories.revision` 列与迁移；所有写/删/清理路径写 outbox；按 id 批量取快照用于校验 |
| `crates/clawseed-memory/src/user_profile.rs` | 所有写/删/拒绝/undo/import 路径写 outbox；profile 批量读取/校验；映射公共 namespace |
| `crates/clawseed-memory/src/knowledge.rs` | schema v3 迁移；origin/projection/ledger/suppression；修复 `bind` 版本；手动路径兼容 |
| `crates/clawseed-memory/src/knowledge_sync.rs`（新增） | 确定性派生规则、投影器、diff apply、租约、重建、对账、读时校验 |
| `crates/clawseed-memory/src/lib.rs` | 导出同步模块/初始化入口 |
| `crates/clawseed-agent/src/agent/turn.rs` | 召回结果装配与 `graph_refs` 动态 section；开关判断；预算与降级 |
| `crates/clawseed-agent/src/agent.rs` / `knowledge_coordinator.rs` | 后台学习完成后触发同步（或仅通知投影器唤醒） |
| `crates/clawseed-tools/src/knowledge_tool.rs` | 开关门控；返回来源与 origin；避免把派生节点当手动可编辑对象 |
| `crates/clawseed-gateway/src/lib.rs` | 启动投影器后台任务/定时对账；统计返回派生与手动信息；如需 rebuild 运维入口 |
| `crates/clawseed-gateway/src/api/knowledge.rs` | 只读派生过滤、统计/outbox 状态；保持现有手动 API 兼容 |
| `crates/clawseed-gateway/src/api/memory.rs` | forget-plan 覆盖 `knowledge.db`，删除/补偿顺序纳入图谱 suppression/tombstone |
| `clients/android/.../UserProfileViewModel.kt`、`UserProfileScreen.kt` | 图谱页区分/过滤 derived 与 manual，派生条目只读；同步状态提示（阶段 2 起） |
| `clients/android/.../ChatViewModel.kt` | 验证 `stripEnrichmentPrefixes()` 对图谱 section 的剥离 |
| 文档 | 更新 `docs/zh/modules/memory.md`、`docs/en/modules/memory.md`、`gateway.md`、`architecture.md`、路线图与 `open-items.md` |

## 测试与验证

### 迁移与 schema

- 全新创建 `knowledge.db` v3 与旧 v2 升级结果等价；升级保留所有手动实体/关系/证据/操作回执。
- 旧 `brain.db` 加 `revision`/outbox、旧 `profiles.db` 加 outbox 后现有行为与数据不变；保持 2.4.0 对 `brain.db` `user_version` 的降级兼容测试通过（按现有兼容策略处理版本号）。
- `kg_relation_identity` 重建、derived 唯一索引、旧手动重复数据迁移不报错。

### 同步正确性

- 新增/修改/删除 profile item、memory entry 后投影结果正确；删除事件在源行已删情况下仍能撤回。
- 同一 outbox 事件重放、图库提交后 outbox 未确认、乱序事件、旧版本事件晚到、worker 中途崩溃后重启，结果收敛且幂等。
- 同一事实多来源合并：共享实体/关系、证据并集；删一个来源保留另一个来源的可见性。
- 删除最后一条证据后关系/实体从 live 视图消失；孤儿回收；重建后不复活。
- 拒绝 profile、过期、`superseded_by`、consolidation、hygiene 清理都驱动图谱撤回。
- undo / change plan 回滚按新版本重投影；显式 forget 的 suppression 不被 undo 或重投影绕过。
- 手动图谱与派生图谱并存：手动删除不删派生，规则升级重投影不覆盖手动；suppression 生效。
- 凭据/敏感内容不进入图谱 evidence；长文本/大量关键词按上限截断。
- 多 workspace、多 persona、不同 namespace 隔离；profile 只出现在共享可见范围且不被当作可写手动图谱。
- 规则升级：`extractor_version` 变化触发重建，重建前后结果符合预期，重建中断可恢复。

### 召回与安全

- 读时校验拒绝已删除/已拒绝/版本过期/namespace 不可见的候选；伪造/损坏引用被丢弃。
- 图谱超时、查询失败、派生数据损坏或 `sync_enabled=false` 时，普通 memory/profile 召回和聊天不受影响。
- 命中预算限制（8 条关系 / 4096 字节 / 300ms）与确定性排序、去重；无命中时不注入任何块。
- 统一 forget-plan：删除 profile/memory 后立即不召回，并覆盖 `knowledge.db` 的手动/派生数据；失败补偿后不产生半删除状态。
- 自动派生不调用 provider/embedding；测试中断言无模型请求。

### Prompt cache / context 回归（凡影响提示词的阶段必须执行）

- `system_sha` 在连续回合、工具轮次、后台学习、resume、Gateway 重启后保持不变。
- 历史请求消息保持前缀一致；`TurnEvent::Metrics` 的 `cache_hit_ratio` / `cached_input_tokens` 无回归。
- 未变化回合不重复注入 `graph_refs`；只有图谱 section 变化时只追加该 section 的 delta（不是全量快照）；resume 命中 marker 不重复注入。
- 注入预算内且无命中时 `input_tokens` 无额外增长；`last_user_len` 变化符合预期。
- Android `stripEnrichmentPrefixes()` 对含 `graph_refs` 的 enriched user content 输出干净用户文本，不把内部标记显示在聊天气泡。
- 现有 `dynamic_context_uses_section_deltas_and_resume_marker_dedup` 及新增图谱 section 测试通过。

### UI / 手工验收

- Android 图谱页能查看手动图谱（现有功能回归）和派生图谱（只读、来源/同步状态可见）；筛选/搜索不混淆两种 origin。
- 删除/遗忘后立即搜索不到相关派生/手动条目；重启后仍不可见。
- 全量重建后 UI 与重建前一致（规则未变时）。

## 分阶段落地

每个阶段独立可交付、可回滚；后续阶段不得提前引入未验收语义。

### 阶段 0：基础契约（KG-S0）

- Memory 增加 `revision`；`profiles.db` / `brain.db` 增加 `graph_sync_outbox`；所有写入口接入事件（灰度可按 `sync_enabled` 决定是否写入/消费）。
- `knowledge.db` v3：source/projection ledger、origin、suppression、租约表；修复 `bind` 的 `target_version`。
- 默认关闭 `sync_enabled`；现有手动图谱行为与 API 不变。
- 验收：迁移测试、写入口覆盖测试、手动功能回归、幂等重放基础测试。

### 阶段 1：派生投影器（KG-S1）

- 确定性 `extractor_version = 1` 规则；单写者投影器、diff apply、失败隔离、对账、全量重建和运维状态/日志。
- 不进入聊天提示词；不改变召回和 system prompt。
- 验收：同步正确性矩阵、重建等价、崩溃恢复、性能/批量上限；记录图谱更新延迟指标。

### 阶段 2：图谱辅助召回（KG-C / KG-S2）

- `[memory.knowledge] enabled` 开关、读时 Tier 2 校验、图谱召回查询、预算与降级、动态 `graph_refs` section（cache-safe 注入）。
- Android 基础展示/剥离测试；统一 forget-plan 纳入图谱清理（可与阶段 1 后半并行，但删除安全必须先于开启召回）。
- 验收：prompt cache/context 回归、隐私删除不可召回、超时降级、Android 气泡无泄露。

### 阶段 3：时间语义与拓扑展示（KG-L / KG-V）

- 结合 `event_date`/`valid_from`/`valid_to` 支持当前事实与 `as_of`；旧关系保留与 superseded 语义；事件来源撤销。
- 拓扑 API 与 Android 单实体一跳 3D 视图，遵循路线图既有上限；与派生/手动来源标识兼容。

### 阶段 4：治理与扩展

- 手动/派生冲突与 suppression 的 UI 管理；`knowledge.db` 纳入 Android `DataCategory` / 备份导出导入（手动数据必须持久化，派生数据可在恢复后重建）；可选 LLM/结构化抽取器（新 `extractor_version`）、统一 forget-plan 的完整补偿审计。
- 更新路线图与 `open-items.md` 状态。

## 风险与开放问题

1. **自动派生与路线图“未经用户确认不自动写入”的冲突**：本文假设自动派生是只读召回索引、不是用户可编辑知识；若要默认禁用或要求确认，需要调整阶段 2 的开关和 UI。实现前请确认。
2. **Profile 映射到 `public`**：复用现有可见性最简单，但 `public` 当前也是可写的 memory namespace；需要明确派生条目只由投影器写、手动 public 条目通过 origin 隔离，或改名为保留 namespace。
3. **三库 SQLite 锁与并发**：投影器写 `knowledge.db` 时读取两个源库；要避免长事务锁库。建议按小批量 source 事务处理，不在 `knowledge.db` 事务里跨库长时间持锁。
4. **Evidence 摘录复制**：保存有界摘录方便证据查看与离线展示，但会增加少量内容和删除清理要求；如果更重视最小化复制，可只存引用并在读取时回源，需调整 `Evidence` 返回类型。
5. **备份范围**：`knowledge.db` 不纳入备份时派生图可重建但手动图会丢失；建议至少导出 manual + suppression + 账本，或整库导出并接受体积。与 Android 数据分类联动。
6. **`memory.knowledge.enabled` 与工具开关**：路线图把自动召回和工具统一到 `enabled`；若后续需要“工具可用但自动召回关闭”或“派生同步但召回关闭”，应拆分配置项，避免误开行为。

## 实现前确认清单

- [ ] 确认自动派生图谱作为只读召回索引（不替代手动/确认图谱），并同步修订路线图。
- [ ] 确认 `profile → public` namespace 映射及只读写入约束。
- [ ] 确认 `[memory.knowledge]` 配置项命名与默认关闭策略。
- [ ] 确认首版 deterministic `extractor_version = 1` 的规则范围（profile 键映射、memory 实体上限、不造共现关系）。
- [ ] 确认阶段 0/1 是否先不接入聊天，待删除/遗忘覆盖 `knowledge.db` 后再开启召回。
