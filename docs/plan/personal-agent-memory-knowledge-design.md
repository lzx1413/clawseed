# ClawSeed 个人 Agent 记忆与知识系统设计开发文档

## 文档状态

本文定义 ClawSeed 面向终端、移动端和个人 Agent 场景的长期记忆系统。设计以当前 Profile、Memory、会话持久化、后台任务和 Android 数据传输实现为基础，补齐 Knowledge Graph、统一生命周期和可靠备份能力。

## 设计目标

ClawSeed 需要让下面的个人 Agent 闭环稳定运行：

```text
手机或终端捕获需求
  → 读取个人资料、长期记忆和相关关系
  → 形成即时计划并执行工具
  → 在高风险步骤请求用户确认
  → 后台完成后通知用户
  → 总结结果并沉淀为可检索知识
```

系统应满足以下要求：

- Profile、Memory、Knowledge Graph 和原始证据拥有清晰的数据责任
- 每条派生知识都能追溯到会话、工具调用、任务运行或附件
- 抽取任务可异步、可重试、可恢复，进程退出后仍可继续处理
- 去重、冲突、衰减、过期和遗忘具备统一状态模型
- 用户可以查看、确认、修正、导出和删除自己的知识
- Android 端支持离线存储和低资源运行
- 终端、Gateway 和 Android 使用同一套存储协议
- 数据隔离遵循 user、persona 和 namespace 范围

## 系统边界

Profile 保存用户属性，Memory 保存事件和事实，Knowledge Graph 保存实体关系，Evidence 保存原始来源。四层共享 ID、命名空间、时间和权限信息。

```mermaid
flowchart TD
    A[对话 / 工具调用 / 附件 / 任务运行] --> B[Evidence 原始证据]
    B --> C[抽取与合并队列]
    C --> D[Profile 用户画像]
    C --> E[Memory 长期记忆]
    C --> F[Knowledge Graph 实体关系]

    G[用户查询] --> H[查询路由器]
    H --> D
    H --> E
    H --> F
    D --> I[证据重排]
    E --> I
    F --> I
    I --> J[Agent Context]
```

### Profile

Profile 是用户属性的权威来源，包含身份、偏好、专业能力、目标、约束和无障碍需求。现有 `ProfileItem` 已支持来源、置信度、证据会话、状态、过期时间、版本、变更计划和撤销。[user_profile.rs](../../crates/clawseed-api/src/user_profile.rs)

```text
user → preference.response_style → concise
user → goal.primary → learn_rust
user → constraint.no_cloud_services → true
```

现有 Profile 以 `id` 为主键，`UNIQUE(user_id, key)` 保证每个属性只有一条当前记录。变更日志在撤销期限内保存变更前后的值。需要长期解释的知识在迁移后按属性 ID 和版本关联 Evidence。[Profile 存储](../../crates/clawseed-memory/src/user_profile.rs)

### Memory

Memory 保存跨会话可复用的事实、项目决策、任务结果、失败经验和会话摘要。现有 SQLite Memory 负责 namespace、分类、BM25、向量检索、冲突检测、记忆合并和生命周期清理。[memory 模块文档](../zh/modules/memory.md)

```text
项目使用 Rust 和 SQLite
决定通过 WebSocket 连接 Android 工具
任务 A 已完成，结果位于 workspace/reports/a.md
工具调用失败，原因是权限不足
```

### Knowledge Graph

Knowledge Graph 保存实体与实体之间的关系。它承担关系检索和多跳扩展，关系内容必须关联 Evidence。

```text
用户 → participates_in → ClawSeed
ClawSeed → uses → Rust
ClawSeed → uses → SQLite
任务 A → uses → WebSocket 工具
决策 B → influences → 任务 A
```

用户偏好和约束继续由 Profile 管理。图谱可以有用户实体，用于连接项目、设备、联系人和任务。

### Evidence

Evidence 给每次可学习的观察分配稳定 ID，粒度为一条消息、一次工具调用或结果、一次任务运行、一个附件版本或一次用户操作。同一来源更新时写入新版本。保存获准留存的摘录或带内容哈希的不可变对象引用，并记录作者角色和观察时间。按 ID 查看来源时重验权限。源对象被清除后显示“来源已删除”，停止以该对象重新抽取。

### 数据范围和旧数据

| 对象 | 读写边界 |
| --- | --- |
| Profile | 同一用户的 persona 共享已确认的属性。私有会话来源仍按原 namespace 授权。用户确认或现有画像推断策略允许时才可发布为用户级属性。 |
| Memory、Graph、Evidence | 写入当前用户和目标 namespace。persona 的私有 namespace 来自配置，显式共享 namespace 的 persona 可共享其中的数据。`public` 仅在同一用户内共享。图的两个端点和关系必须同域。 |
| 队列、计划和备份 | 保存创建者的范围。领取任务、应用计划、统计、导入导出和后台重放都再次校验范围。 |

服务端从认证身份、当前 persona 和配置生成 `KnowledgeScope`，其中包含用户、可读 namespace 和可写 namespace。CLI 与本机 Gateway 使用工作区所有者身份。工具参数只提供业务对象 ID。先限制范围，再计算命中数、排序、分页与图扩展。[Gateway 所有者](../../crates/clawseed-gateway/src/lib.rs) [现有 Memory 范围](../../crates/clawseed-api/src/memory_traits.rs)

现有 Memory 的唯一键是 `(namespace, key)`。迁移将单所有者工作区归入现有 owner，保留原 ID、namespace 和 key，将读写、缓存键、FTS 回表、导出和清理统一限定到用户。按事务校验行数、ID、唯一键和索引后启用新路径。旧记录缺少消息级来源时标记为“历史来源未知”，保留已有会话引用。[SQLite Memory](../../crates/clawseed-memory/src/sqlite.rs)

## 数据模型

在同一知识数据库内保存 Evidence、图和 Outbox。Profile 数据库、Gateway 会话、Android 任务存储继续由各模块管理。以下 DDL 给出核心身份和引用约束。每个连接开启外键，时间统一编码为定长 UTC 时间。

```sql
PRAGMA foreign_keys = ON;

CREATE TABLE evidence (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, id TEXT NOT NULL,
    source_type TEXT NOT NULL, source_id TEXT NOT NULL, source_version TEXT NOT NULL,
    author_role TEXT NOT NULL, observed_at TEXT NOT NULL, sensitivity TEXT NOT NULL,
    excerpt TEXT, object_ref TEXT, content_hash TEXT, deleted_at TEXT,
    PRIMARY KEY (user_id, namespace, id),
    UNIQUE (user_id, namespace, source_type, source_id, source_version),
    CHECK (deleted_at IS NOT NULL OR excerpt IS NOT NULL OR object_ref IS NOT NULL)
);

CREATE TABLE kg_entities (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, id TEXT NOT NULL,
    entity_type TEXT NOT NULL, canonical_name TEXT NOT NULL, name_key TEXT NOT NULL,
    aliases_json TEXT NOT NULL DEFAULT '[]', status TEXT NOT NULL DEFAULT 'candidate',
    confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    version INTEGER NOT NULL DEFAULT 1, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, namespace, id)
);
CREATE INDEX kg_entity_lookup ON kg_entities(user_id, namespace, entity_type, name_key);

CREATE TABLE kg_relations (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, id TEXT NOT NULL,
    subject_id TEXT NOT NULL, predicate TEXT NOT NULL, object_id TEXT NOT NULL,
    confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    status TEXT NOT NULL DEFAULT 'candidate', valid_from TEXT, valid_to TEXT,
    observed_at TEXT NOT NULL, superseded_by TEXT, version INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, namespace, id),
    FOREIGN KEY (user_id, namespace, subject_id) REFERENCES kg_entities,
    FOREIGN KEY (user_id, namespace, object_id) REFERENCES kg_entities,
    FOREIGN KEY (user_id, namespace, superseded_by) REFERENCES kg_relations,
    CHECK (valid_from IS NULL OR valid_from <> ''),
    CHECK (valid_to IS NULL OR valid_from IS NULL OR valid_from < valid_to)
);
CREATE UNIQUE INDEX kg_relation_identity ON kg_relations
    (user_id, namespace, subject_id, predicate, object_id, COALESCE(valid_from, ''));
CREATE INDEX kg_incoming ON kg_relations(user_id, namespace, object_id, predicate);

CREATE TABLE knowledge_evidence (
    user_id TEXT NOT NULL, namespace TEXT NOT NULL, evidence_id TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('profile','memory','entity','relation')),
    target_id TEXT NOT NULL, target_version INTEGER NOT NULL,
    PRIMARY KEY (user_id, namespace, target_kind, target_id, target_version, evidence_id),
    FOREIGN KEY (user_id, namespace, evidence_id) REFERENCES evidence
);
CREATE INDEX knowledge_by_source ON knowledge_evidence(user_id, namespace, evidence_id);
```

`knowledge_evidence.namespace` 是来源的范围。写关联时按目标类型校验目标、版本及其归属。图写入和证据绑定在同一事务中完成，Memory 和 Profile 的跨库写入使用可恢复操作日志，成功绑定前禁止发布该版本。后台按来源反查受影响的派生对象。

实体保留原名，查找键使用 Unicode NFKC、大小写折叠和空白规范化。同名实体按类型、别名和证据消歧，无法确定时保留独立 ID。确认合并后在事务内重定向边、归并重复边的来源并保存旧 ID 映射。关系有效期使用半开区间。同一事实有效期重叠时合并证据，对互斥谓词的并发变更按版本生成冲突计划。

关系谓词第一阶段使用白名单：

```text
participates_in
uses
depends_on
owns
located_at
related_to
influences
completed_by
blocked_by
replaced_by
```

工具参数、Rust 校验和备份 manifest 使用同一版本的谓词表。旧工具 schema 中的 `replaces(A,B)` 可转换为 `replaced_by(B,A)`。其余旧谓词按显式映射导入，语义不明的条目进入预览。

## 知识生命周期

| 起始状态 | 允许的后继状态 |
| --- | --- |
| candidate | 校验通过进入 active，放弃进入 rejected，用户可删除 |
| active | 被新版本取代进入 superseded，到期进入 expired，用户可删除 |
| superseded、expired、rejected | 按保留策略归档或删除 |
| archived | 用户可删除，历史查询可查看 |
| deleted | 保留期内可由用户撤销，期满后清除正文和索引 |

该状态机用于派生知识。Evidence 独立管理保留期、访问和清除。所有变更带预期版本，只有 active 且处于有效期的记录可以自动注入上下文。读取时直接检查有效期，维护延迟不影响判断。Profile 保留现有状态 API，通过版本历史映射新状态。旧 Memory 的 `[SUPERSEDED ...]` 标记迁移成结构化状态，能定位后继记录时填写稳定 ID。

### Candidate

模型或规则抽取出的内容先进入候选状态。候选记录应包含：

- 候选类型
- 内容或实体关系
- 置信度
- 来源 Evidence
- 抽取模型和版本
- 生成时间
- 建议的过期时间

低置信度候选不进入 Agent 默认上下文。

### Active

通过确定性校验、去重和冲突处理后，候选变为 active。用户明确设置的 Profile 值可以直接进入 active，模型推断的 Profile 值继续遵循现有观察次数和置信度门槛。

### Superseded

新事实替代旧事实时，旧记录进入 superseded。旧记录仍保留来源和替代关系，默认查询隐藏。Profile、Memory 和 Graph 使用统一的 `superseded_by` 字段。

### Expired

具有明确期限的目标、约束、提醒和临时关系使用 `valid_to` 或 `expires_at`。过期记录进入 expired，用户显式查询历史时仍可查看。

### Deleted

复用 Gateway 的遗忘预览、确认、版本校验和跨库补偿，扩展到图、Evidence、待处理任务和索引。预览列出影响范围，允许只忘记派生事实或同时清除其来源。共享证据仍支撑其他事实时，单独列出影响。删除提交时先写删除标记（tombstone），记录范围、目标 ID 和已关联来源 ID，立即从所有读取路径屏蔽，再逐库清理。抽取重试、索引重建和旧备份导入均检查标记，避免相同来源以新 ID 重建已忘记的事实。硬删除清除正文、摘录、向量与不再引用的附件，保留防重放所需的最小标记。撤销仅覆盖仍在保留期内的内容。[现有遗忘计划](../../crates/clawseed-gateway/src/api/memory.rs)

## 信息抽取时机

抽取不依赖单一的空闲计时器，使用事件驱动和延迟合并结合的方式。

| 触发点 | 处理内容 |
| --- | --- |
| 普通对话成功完成 | 保存原始事件，提交候选抽取 |
| 连续对话空闲约 30 秒 | 生成会话级摘要并合并 Daily |
| 工具调用完成 | 保存工具结果、错误和 Evidence |
| 任务完成 | 立即提取结果、决策、经验和关系 |
| 用户说“记住” | 立即处理并提高重要性 |
| 用户修改 Profile | 立即执行变更计划 |
| 应用进入后台或服务停止 | 刷新待处理 Outbox |
| 每日维护 | 合并、晋升、冲突处理和索引更新 |

现有 `complete_turn()` 在启用自动保存或画像推断时，把成功对话提交到容量为 16 的内存队列，满载会丢弃新任务。设计中仅为已启用的学习目标采集证据，手动 capture 可独立使用。[提交入口](../../crates/clawseed-agent/src/agent/state.rs) [学习队列](../../crates/clawseed-agent/src/knowledge_coordinator.rs)

会话消息、工具结果、附件和任务运行在各自持久化的位置生成稳定事件 ID。跨库来源在本地提交时一并保存待投递记录或可重放的事件序号，收到知识库确认后推进游标。CLI 手动输入直接写入知识库。知识库用同一事务保存 Evidence 和 Outbox 任务。进入后台只唤醒 worker，耐久性由提交事务保证。

Outbox 以 `(user_id, namespace, evidence_id, job_kind, extractor_version)` 去重。worker 在短事务中领取到期任务，记录尝试次数、租约到期时间和领取令牌，模型调用在事务外执行。提交结果时校验令牌、来源版本和删除标记。租约过期可重新领取，暂时性故障退避重试，达到上限转为可查看、可手动重试的失败记录。在每个目标库以同一操作 ID 事务性写入结果与处理回执，全部回执齐全并绑定证据后发布并确认任务。进程在写入与确认之间退出时，重放复用已有结果。

### 记忆处理模型

拟新增一个可选项 `memory.processing_model`。值为已有 `providers.models` 条目的名称，例如工作区已定义 `[providers.models.groq]` 时可使用下例。CLI、Gateway 和 Android 本机 Gateway 按同一规则解析。[Provider 配置](../../crates/clawseed-config/src/schema/providers.rs)

```toml
[memory]
processing_model = "groq"
```

抽取事实和关系、生成长期摘要、推断 Profile、生成策展计划，共用该条目的 Provider 和模型。省略时使用产生任务的 Agent 在当时实际使用的 Provider 和模型，定时任务使用其绑定 persona 的有效配置。显式引用缺失或缺少模型名时报告配置错误。任务记录解析后的模型身份、提示词和输出格式版本，以便重启、审计和重新抽取。凭据由运行时读取，发送前重新检查数据出站权限。

现有 Daily/Core 规则整理继续在本地执行。向量检索沿用 `memory.embedding_provider` 和 `memory.embedding_model`。向量和缓存按模型标识、版本与维度区分，更换模型后重建索引，完成前可使用关键词检索。[规则整理](../../crates/clawseed-memory/src/consolidation.rs) [Embedding 配置](../../crates/clawseed-config/src/schema/mod.rs)

## 抽取流程

```text
保存 Evidence
  → 生成 Profile 候选
  → 生成 Memory 候选
  → 生成 Entity 候选
  → 生成 Relation 候选
  → 规范化和去重
  → 冲突判断
  → 写入派生存储
  → 更新检索索引
```

Profile 抽取继续使用现有安全规则，不读取助手生成内容作为用户事实，不保存凭据、联系方式、健康、金融和其他敏感数据。[user_model.rs](../../crates/clawseed-agent/src/user_model.rs)

采集前按来源和目的筛选内容，凭据与密钥在落盘前剔除。敏感内容默认跳过自动学习。保留、模型出站及导出分别检查权限，覆盖工具结果、附件、Embedding 和重试任务。助手总结可用于定位来源，Profile 推断只接受用户陈述。

Graph 抽取使用结构化 JSON。每条关系必须包含 subject、predicate、object、confidence 和 evidence_id。关系类型、实体类型和字段长度由 Rust 代码校验。

## 查询时机与路由

每轮 Agent turn 开始时执行查询路由。

```text
用户属性问题
  → Profile 精确查询

项目事实问题
  → Memory 混合检索

关系问题
  → 实体识别
  → Knowledge Graph 一到两跳扩展
  → 按权限解析 Evidence，必要时补充 Memory 摘要

复杂问题
  → Profile + Memory + Graph 联合检索
```

Profile 在会话连接或 turn 开始时按版本刷新。Memory 继续使用现有自动召回。Graph 只在查询包含实体、关系、时间、多跳表达，或普通 Memory 结果不足时执行。

图查询需要限制：

- 最大深度默认 2
- 最大实体数
- 最大关系数
- user、persona 和 namespace 过滤
- valid_from 和 valid_to 过滤
- 关系置信度和 Evidence 质量重排

图谱返回关系及来源 ID，Memory 提供任务上下文，Evidence 提供授权摘录。注入时按剩余 token 预算选取事实、来源和时间，相关实体按稳定 ID 去重。预算不足时先缩短摘录，再丢弃低排名候选。

## 总结、去重和冲突

### 总结

会话摘要至少保留：

- 用户目标
- 已确认决策
- 关键约束
- 已完成任务
- 工具执行结果
- 文件路径和资源 ID
- 未解决问题
- 后续行动
- 重要实体和关系变化

摘要作为检索索引，原始 Evidence 继续用于审计和重新抽取。

### 去重

去重分为三层：

1. Profile 使用规范化 key 精确去重
2. Memory 使用 namespace、分类、key、BM25 和向量相似度去重
3. Graph 使用实体、谓词、对象和有效时间去重

重复记录合并时，先写入新的合并结果，再将原记录标记为 superseded。合并结果必须保存所有来源 Evidence ID。

### 冲突

相似内容不代表重复内容。偏好变化、技术替换和项目迁移都属于时间冲突。

```text
用户喜欢简洁回答
用户现在要求详细解释
```

一次要求“详细解释”只作用于当前回答。用户明确修改长期偏好，或画像推断满足观察门槛后，才替换旧版本。Memory 的相似度、否定和时间信号用于找出待审核冲突，缺少向量时沿用 Jaccard 回退。[conflict.rs](../../crates/clawseed-memory/src/conflict.rs)

LLM 策展生成变更计划，确定性代码负责校验、事务写入和可撤销记录。

## 重要性、衰减和遗忘

先按现有 Memory 的查询相关性门槛筛选，再对入选结果重排。RRF 是排名信号，不能直接代入下面的相关性项。以下为待离线评估的重排权重，semantic_relevance 取归一化的词法覆盖或向量相关性，其他三项也在 0 到 1 之间。结合来源类型、用户确认和独立观察计算证据质量。相关性按查询计算，重要性与时间单独记录。

```text
final_score =
    semantic_relevance * 0.55
  + importance * 0.25
  + evidence_quality * 0.10
  + recency_factor * 0.10
```

建议的默认半衰期如下：

| 类型 | 半衰期 |
| --- | ---: |
| 用户明确偏好和约束 | 直到被修改或过期 |
| 项目架构决策 | 180 天 |
| 任务结果 | 30 天 |
| Daily 摘要 | 7 天 |
| 普通 Conversation | 2 到 7 天 |
| 临时提醒 | 使用 expires_at |

衰减只影响检索排序，不直接删除数据。删除需要同时考虑年龄、重要性、最近使用次数、是否存在新版本、Evidence 数量、关联关系和用户是否明确保存。

当前 Memory 已有重要性评分、非 Core 时间衰减和保留量守卫。[importance.rs](../../crates/clawseed-memory/src/importance.rs) [decay.rs](../../crates/clawseed-memory/src/decay.rs) [hygiene.rs](../../crates/clawseed-memory/src/hygiene.rs)

### 定期维护节奏

```text
每轮完成
  保存原始事件和候选知识

会话空闲
  生成摘要和初步去重

每天
  合并、晋升、冲突处理和索引更新

每周
  LLM 策展、关系清理和低质量记录检查

每月
  备份后执行过期记录硬删除
```

现有 Memory 初始化会调用 Hygiene，Android 也会创建默认策展定时任务。迁移到统一维护任务时切换这两个入口。每个工作区按范围、任务类型与周期生成唯一运行 ID，由持租约的 worker 执行。分批限制行数、token 和运行时间，保存进度，失败后从已提交批次继续。设备只维护本地工作区。硬删除前检查保留期与备份策略，已销毁的正文无法撤销。[Hygiene](../../crates/clawseed-memory/src/hygiene.rs) [Android 任务存储](../../clients/android/app/src/main/kotlin/dev/clawseed/demo/scheduled/ScheduledTaskStore.kt)

## KnowledgeStore 接口

建议在 `clawseed-api` 增加 `KnowledgeStore` trait，在 `clawseed-memory` 实现 SQLite 后端。

```rust
#[async_trait]
pub trait KnowledgeStore: Send + Sync {
    async fn capture(&self, scope: &KnowledgeScope, cmd: Capture) -> Result<MutationResult>;
    async fn relate(&self, scope: &KnowledgeScope, cmd: Relate) -> Result<MutationResult>;
    async fn search(&self, scope: &KnowledgeScope, query: EntityQuery) -> Result<Page<Entity>>;
    async fn expand(&self, scope: &KnowledgeScope, query: RelationQuery) -> Result<Page<Relation>>;
    async fn stats(&self, scope: &KnowledgeScope) -> Result<GraphStats>;
    async fn explain(&self, scope: &KnowledgeScope, target: TargetVersion) -> Result<Explanation>;
    async fn create_change_plan(&self, scope: &KnowledgeScope, cmd: Change) -> Result<ChangePlan>;
    async fn apply_change_plan(&self, scope: &KnowledgeScope, cmd: Apply) -> Result<MutationResult>;
    async fn undo(&self, scope: &KnowledgeScope, cmd: Undo) -> Result<MutationResult>;
    async fn export(&self, scope: &KnowledgeScope, filter: ExportFilter) -> Result<ExportPage>;
}
```

`KnowledgeTool` 通过依赖注入获得 `Arc<dyn KnowledgeStore>`。当前工具使用 `KnowledgeTool::new()` 且没有后端，因此始终返回 unavailable。实现后改为共享 Gateway 和 Agent 的 SQLite KnowledgeStore。[knowledge_tool.rs](../../crates/clawseed-tools/src/knowledge_tool.rs)

CLI 装配同工作区的 store。Gateway 将同一后端绑定到共享工具注册表和每连接 Agent 的实际执行工具，从调用上下文解析权限。写命令带操作 ID，更新已有对象时校验预期版本。重复请求返回前次结果，相同 ID 的不同请求报冲突。`capture` 把正文或摘录保存为 Evidence、标题作为实体名，并返回两者的 ID。`relate` 在同一事务内校验端点、谓词和来源，写入关系及关联。搜索和导出使用有界分页，统计沿用相同可见性规则。删除通过变更计划执行。

第一阶段启用以下四个工具动作。

- `capture`
- `search`
- `relate`
- `graph_stats`

`suggest`、`expert_find` 和 `lessons_extract` 等动作在关系存储和证据链稳定后再启用。

## 导出、导入和备份

建议使用版本化的 `.clawseed-backup` 压缩包。

```text
manifest.json
profiles.jsonl
memories.jsonl
entities.jsonl
relations.jsonl
evidence.jsonl
knowledge_evidence.jsonl
tombstones.jsonl
id_mappings.jsonl
sessions.jsonl
tasks.jsonl
attachments/
checksums.json
```

Manifest 记录包 ID、格式和各模块 schema 版本、来源工作区与设备、用户范围、所选分类、依赖项、各来源快照版本和事件游标。附件按内容哈希去重。分类导出包含所需的证据关联和删除标记，超出权限或未选择的来源仅导出允许公开的引用和缺失原因。

1. 导出协调器短暂暂停参与存储的写入和维护任务，等待在途操作结束，取得各 SQLite 读快照、Android DataStore 的不可变副本，并固定附件版本。无法取得一致边界时重试。快照建立后恢复写入。
2. 从快照导出记录、关联和附件。为每个文件生成校验和，写入 manifest。按用户选择进行认证加密，仅在验证临时包后原子重命名，再上传 WebDAV。密钥和配对凭据排除在普通备份之外。[Android 数据导出](../../clients/android/app/src/main/kotlin/dev/clawseed/demo/datatransfer/DataTransferManager.kt)
3. 导入时先识别外层格式，加密包先验证并解密，再读取 manifest、验证内部校验和和附件哈希。生成按范围和分类的变更预览，列出冲突及缺少的依赖。
4. 从目标现状建立暂存副本，先合并双方的删除标记，再迁移数据、恢复来源映射并重建索引。保留来源稳定 ID。新设备已有同一业务对象时记录来源 ID 到目标 ID 的映射，按映射重写边、证据和附件引用。Profile 和 Memory 的并发编辑进入预览，设备本地版本号和时钟只能辅助判断。
5. 切换时暂停读写并核对目标版本仍与预览一致。协调器先持久化包 ID、旧版本、暂存位置和每个模块的应用进度，再逐项替换数据库、任务和附件引用。启动时先恢复这份日志，全部校验后才开放工作区。失败时从保留副本回滚，重复应用同一包和操作不会新增记录。

Android 离线时以本机 Gateway 工作区的 SQLite 为知识写入入口，任务仍由 DataStore 管理。可本地完成捕获、关键词检索和图查询，需要远程模型的任务留在 Outbox。连接远端 Gateway 时采用远端工作区的权限和存储。首版跨设备交换使用显式备份导入，双端编辑走合并预览，删除标记随包传播。恢复到空设备只能反映备份时刻已知的删除记录。[Android 分类](../../clients/android/app/src/main/kotlin/dev/clawseed/demo/datatransfer/DataCategory.kt) [任务存储](../../clients/android/app/src/main/kotlin/dev/clawseed/demo/scheduled/ScheduledTaskStore.kt)

## Rust crate 改造边界

### `clawseed-config`

- 在 `MemoryConfig` 增加可选的 `processing_model`，校验显式引用并保留旧配置的默认行为

### `clawseed-api`

- 增加 `KnowledgeStore` trait
- 增加 Entity、Relation、Evidence 和 ChangePlan 类型
- 统一状态、来源、置信度和时间字段
- 扩展导出和导入类型

### `clawseed-memory`

- 实现 SQLite KnowledgeStore
- 增加表结构和迁移
- 增加实体归一化和关系去重
- 增加一到两跳关系查询
- 增加 Evidence 关联
- 增加维护任务和索引重建

### `clawseed-agent`

- 将学习队列改为持久化 Outbox
- 扩展 `KnowledgeRouter`
- 统一 Profile、Memory 和 Graph 抽取
- 加入查询路由器
- 将 LLM 策展改成变更计划

### `clawseed-tools`

- 注入 `KnowledgeStore`
- 实现 `knowledge` 的第一阶段动作
- 增加来源解释入口，遗忘工具与现有 Gateway 遗忘 API 复用计划服务
- 保留现有 Profile 和 Memory 工具边界

### `clawseed-gateway`

- 初始化共享 KnowledgeStore
- 增加 Knowledge API
- 增加导入导出接口
- 增加维护任务状态和报告
- 处理跨连接的会话、用户和 Persona 隔离

### Android

- 增加知识维护状态和失败通知
- 增加 Profile、Memory、Graph 分类备份
- 增加知识解释、纠错和删除入口
- 支持后台 Outbox 刷新
- 支持从通知打开任务和知识来源

## 分阶段开发计划

### 阶段一

目标是让 `knowledge` 工具真正可用。

- 实现 `KnowledgeStore` trait
- 完成范围迁移、Evidence、图、删除标记和持久化 Outbox 的事务写入，先接入手动 capture
- 实现 capture、search、relate、graph_stats
- 实现一跳查询
- 完成 user、persona 和 namespace 隔离
- 更新工具集成测试

验收时在 CLI、Gateway 和 Android 本机 Gateway 执行四个动作，重启后能查到同一 ID 及证据。用同名 namespace 的两个用户验证隔离，跨域端点写入失败。重复 capture 和相同开放起始时间的 relate 只产生一条结果。

### 阶段二

目标是接入可靠的自动沉淀。

- 接入 Outbox worker、来源游标和跨库回执，启用统一记忆处理模型
- 抽取 Profile、Memory、Entity 和 Relation 候选
- 增加 Evidence 绑定
- 增加候选去重和冲突变更计划
- 接入会话空闲和任务完成触发
- 增加失败重试和队列恢复

验收标准是服务重启、网络失败和模型错误后，已保存的原始事件仍可读取，抽取任务可以继续处理。分别在来源提交后、领取任务后和目标写入后中断，验证重放只产生一份结果。验证省略模型配置时继承当前 Agent、显式配置时四类语言任务共用指定模型、无效引用时报错。

### 阶段三

目标是实现长期记忆治理。

- 接入每日和每周维护任务
- 合并会话摘要
- 增加重要性重算和分类半衰期
- 接入全量版本历史、到期归档与硬删除维护，复用阶段一的删除标记
- 将 LLM curator 改为预览、确认、事务应用和撤销
- 清理孤立实体、失效关系和过期 embedding

验收时并发触发两次维护，只应用一次计划。软删除和合并可追溯且在保留期内可撤销。重放旧证据不能恢复已忘记的事实，硬删除后验证正文和向量清理结果。

### 阶段四

目标是实现可迁移的个人知识系统。

- 将 Graph、Evidence 和任务加入统一备份包
- 支持分类选择和合并预览
- 支持 WebDAV 定期备份
- 增加跨设备导入和幂等合并
- 增加知识解释和关系浏览
- 评估服务器端图数据库适配器

验收标准是备份包可以在另一台设备完成校验、预览、导入、索引重建和会话恢复。重复导入验证 ID 和引用稳定，导入旧包验证本地删除优先，切换中途退出后验证恢复日志能完成或回滚整个操作。

## 观测指标

系统需要记录以下非敏感指标：

- Outbox 待处理数量
- 抽取成功率和重试次数
- 单轮抽取延迟
- 候选到 active 的比例
- 去重合并数量
- 冲突数量
- 过期和删除数量
- Profile、Memory 和 Graph 查询命中率
- Evidence 缺失率
- 备份生成、校验和恢复耗时

日志仅记录非敏感运行指标，不记录 API Key、凭据、完整用户消息和完整附件内容。

## 开发原则

- 优先保存获准留存的 Evidence，重建派生知识时遵循当前权限与删除标记
- Profile 负责用户属性，Memory 负责事件和事实，Graph 负责关系
- 所有自动推断都带来源、置信度和时间
- 自动删除先软删除，硬删除需要保留期和备份策略
- LLM 只能提出变更计划，确定性代码负责校验和提交
- 移动端优先使用 SQLite、FTS5 和现有向量能力
- 图查询限制深度、数量、命名空间和权限
- 所有跨设备导入都必须幂等并可回滚
