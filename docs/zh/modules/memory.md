# clawseed-memory — 记忆存储与检索

## 概述

`clawseed-memory` 提供 SQLite 支持的记忆存储，具备混合搜索（BM25 关键词 + 向量嵌入）、实体匹配、时间感知排序、Reciprocal Rank Fusion (RRF) 排序、多信号冲突检测、延迟嵌入、LLM 驱动的记忆策展人、文本分块和生命周期管理（整合、卫生、快照）。

## Namespace 作用域与当前边界

SQLite 以 `(user_id, namespace, key)` 标识一条记忆。旧数据库迁移会保留 ID、会话引用和向量缓存，并将缺少消息级来源的记录标记为 `legacy_unknown`。

作用域读取使用 `MemoryScope` 和 `MemoryQuery`。SQLite 在结果截断前应用 namespace、category、session、时间范围、排除项和最低相关度，覆盖 BM25、向量和 LIKE 兜底路径。get、forget、list、export、purge、top Core 和冲突处理也遵循相同作用域。`NamespacedMemory` 只暴露自身私有 namespace 与 `public`，不会读取其他 Persona 的 namespace。

`memory.namespace` 选择全局 Agent 的记忆 namespace；`agents.<name>.memory_namespace` 为该 Persona 覆盖此值。两者都不是 session ID。

`memory.auto_save` 控制回复后静默 3 分钟的项目事实总结，与画像学习共用后台请求；每次空闲总结将上次总结后的全部 pending exchanges 放入同一请求（不再分段拆分），成功后清空 pending。摘要器同时从 user 与 assistant 消息抽取，结合观察/当前日期把相对时间解析为绝对 `event_date`，采用粗粒度合并：优先每个对话/话题输出 1 条 consolidated fact（单条最长 `memory.auto_save_fact_max_chars`，默认 260 字符），合并具体活动、数量、日期和 assistant 明确推荐；每次最多写入 `memory.auto_save_max_items`（默认 8）条；每条事实标 high / medium / low 并提供 keywords：重要性达到 `memory.auto_save_min_importance`（默认 0.7，即只有 high）的事实经冲突检测后存为 Core，其余存为 Daily。Daily 不会自动注入提示词——自动召回只取 Core——因此 medium 事实只能通过显式 `memory_recall` 取回，并在 `conversation_retention_days`（默认 30 天）到期后由 hygiene 删除。只有当这些事实值得保留该窗口时，才调低 `auto_save_min_importance`。仍返回旧版纯字符串格式的模型按 medium 处理。原始用户消息仅保存在会话历史中，不复制到 `brain.db`。长期用户属性和回答偏好属于用户画像，项目事件、决策与执行结果属于记忆。Knowledge Graph 的当前入口是独立的手动捕获 API，自动对话抽取暂未启用。

`memory.provider` 与 `memory.model` 用于后台画像推断。两者留空时跟随当前对话，指定服务商后可使用该服务商的默认模型或手动选择模型。项目记忆整合使用现有规则。Android 的“记忆管理”通过现有 Gateway 配置更新和重启流程保存设置。

## Knowledge Graph 边界

知识图谱使用工作区内的 `memory/knowledge.db`。手动捕获同时写入 Evidence、active Entity 和一条 completed 的 outbox 记录，Gateway 提供 capture、search、relate、relations、evidence 和 stats 接口。Profile 与 Memory 的自动学习仍由原有 `KnowledgeCoordinator`、Profile 推断和 consolidation 负责，知识模块不再复制会话 Evidence 或运行独立的租约 worker。`brain.db`、`knowledge.db`、快照与维护水位文件的完整落盘路径见[多 Workspace 与路径策略](workspaces.md)的「运行时文件系统布局」。

知识数据库的备份和跨设备传输设计为复用现有 `DataTransferManager`、`DataCategory`、`ExportManifest`、`ImportStrategy`、WebDAV 客户端和 CLI `BackupTool`，不另建第二套备份协议。当前 Android `DataCategory` 的 `MEMORY` 分类只导出 `brain.db`，尚未把 `knowledge.db` 纳入导出/导入路径（保留为个人知识计划中的后续步骤）。

## 架构

```
┌──────────────────────────────────────────────────────────┐
│                    Memory Trait                            │
│  store / recall / forget / purge / export / top_core / … │
└──────────────────────────┬───────────────────────────────┘
                           │
          ┌────────────────┴────────────────┐
          │                                 │
   ┌──────┴──────┐                   ┌──────┴──────┐
   │ SqliteMemory│                   │ NoneMemory  │
   │  (默认)     │                   │  (兜底)     │
   └──────┬──────┘                   └─────────────┘
          │
   ┌──────┴───────────────────────────────────────────┐
   │               检索管线 (Pipeline)                  │
   │  ┌─────────┐   ┌──────────────┐  ┌───────────┐ │
   │  │  热缓存  │   │   BM25       │  │  向量     │ │
   │  │  (LRU)  │──▶│  关键词搜索  │  │  余弦相似 │ │
   │  │         │   │  (FTS5)      │  │  度       │ │
   │  └─────────┘   └──────┬───────┘  └─────┬─────┘ │
   │                       └──────┬──────────┘       │
   │                              ↓                   │
   │                     融合策略 (Merge)             │
   │                ┌─────────┬──────────┐           │
   │                │  RRF    │ Weighted  │           │
   │                │(默认)   │ (旧版)    │           │
   │                └─────────┴──────────┘           │
   └──────────────────────────────────────────────────┘
          │
   ┌──────┴───────────────────────────────────────────┐
   │             生命周期管理                           │
   │  ┌──────────────┐ ┌─────────┐ ┌───────────────┐ │
   │  │ 记忆整合     │ │ 记忆卫生 │ │  冲突检测     │ │
   │  │ (Daily→Core) │ │(定期清理)│ │  (多信号)     │ │
   │  └──────────────┘ └─────────┘ └───────────────┘ │
   │  ┌──────────────┐ ┌─────────────────────────┐   │
   │  │  快照        │ │  延迟嵌入               │   │
   │  │ (导出/水合)  │ │  (异步回填)             │   │
   │  └──────────────┘ └─────────────────────────┘   │
   │  ┌──────────────┐ ┌─────────────────────────┐   │
   │  │  策展人      │ │  分块器                 │   │
   │  │ (LLM清理)    │ │  (Markdown拆分)         │   │
   │  └──────────────┘ └─────────────────────────┘   │
   └──────────────────────────────────────────────────┘
```

## 核心模块

### Memory trait（定义在 clawseed-api）

```rust
#[async_trait]
pub trait Memory: Send + Sync {
    fn name(&self) -> &str;
    async fn store(&self, key: &str, content: &str, category: MemoryCategory, session_id: Option<&str>) -> Result<()>;
    async fn store_with_metadata(&self, key: &str, content: &str, category: MemoryCategory,
                                  session_id: Option<&str>, namespace: Option<&str>, importance: Option<f64>) -> Result<()>;
    async fn get(&self, key: &str) -> Result<Option<MemoryEntry>>;
    async fn get_scoped(&self, scope: MemoryScope<'_>, key: &str) -> Result<Option<MemoryEntry>>;
    async fn recall(&self, query: &str, limit: usize, session_id: Option<&str>,
                    since: Option<&str>, until: Option<&str>, search_mode: Option<SearchMode>) -> Result<Vec<MemoryEntry>>;
    async fn recall_with_embeddings(&self, query: &str, limit: usize, session_id: Option<&str>,
                                     since: Option<&str>, until: Option<&str>, search_mode: Option<SearchMode>) -> Result<Vec<MemoryEntry>>;
    async fn recall_scoped(&self, query: MemoryQuery<'_>) -> Result<Vec<MemoryEntry>>;
    async fn list(&self, category: Option<&MemoryCategory>, session_id: Option<&str>) -> Result<Vec<MemoryEntry>>;
    async fn list_scoped(&self, scope: MemoryScope<'_>, category: Option<&MemoryCategory>) -> Result<Vec<MemoryEntry>>;
    async fn forget(&self, key: &str) -> Result<bool>;
    async fn forget_scoped(&self, scope: MemoryScope<'_>, key: &str) -> Result<bool>;
    async fn purge_namespace(&self, namespace: &str) -> Result<usize>;
    async fn purge_session(&self, session_id: &str) -> Result<usize>;
    async fn count(&self) -> Result<usize>;
    async fn export(&self, filter: &ExportFilter) -> Result<Vec<MemoryEntry>>;
    async fn health_check(&self) -> bool;
    // 默认实现：
    async fn top_core_memories(&self, limit: usize) -> Result<Vec<MemoryEntry>>;  // SqliteMemory 覆写
    async fn top_core_memories_scoped(&self, namespace: &str, limit: usize) -> Result<Vec<MemoryEntry>>;
    fn semantic_search_status(&self) -> &'static str;  // 默认 "keyword"
    async fn organize(&self) -> Result<MaintenanceStats>;  // 默认返回不支持错误
    fn accessible_namespaces(&self) -> Vec<String>;  // 默认 vec!["default"]
    async fn recall_scoped_with_embeddings(&self, query: MemoryQuery<'_>) -> Result<Vec<MemoryEntry>>;  // 默认委托 recall_scoped
}
```

`reindex()` 与 `backfill_embeddings(batch_size)` 不是 Memory trait 方法，而是 `SqliteMemory` 的固有方法（[sqlite.rs](https://github.com/lzx1413/clawseed/blob/main/crates/clawseed-memory/src/sqlite.rs)）。

### sqlite.rs — SQLite 后端

**数据库 Schema**：

| 表 | 字段 | 说明 |
|----|------|------|
| `memories` | user_id, id, key, content, category, embedding (BLOB), created_at, updated_at, session_id, namespace, importance, superseded_by, source_status, embedding_content_hash, keywords（JSON 数组）, event_date | 记忆存储（嵌入内联存储） |
| `memories_fts` | key, content, keywords（FTS5 虚拟表，基于 `memories`） | 全文搜索索引 |
| `embedding_cache` | user_id, content_hash, embedding (BLOB), created_at, accessed_at | LRU 淘汰嵌入缓存 |

**PRAGMA 调优**：WAL 模式（并发读）、`synchronous=NORMAL`（2× 写速度）、`mmap_size=8MB`、`cache_size=-2000`、`temp_store=MEMORY`。

迁移事务提交前会核对行数、ID、namespace 和 key，重建 FTS 索引并校验索引与正文的一致性。

`brain.db` 的 `PRAGMA user_version` 保持为 3 以兼容降级：2.4.0 会拒绝更高的值。`keywords` 结构通过表列检测判断，因此 2.4.1 创建的数据库仍可被 2.4.0 打开，只是旧版无法使用基于 keywords 的召回。

### retrieval.rs — 多阶段检索管线

三阶段管线，支持提前返回优化：

1. **缓存阶段** — LRU 内存缓存（256 条目，5 分钟 TTL），键为 `query:limit:session:namespace`。缓存命中 → 立即返回。
2. **FTS/向量阶段** — BM25 关键词搜索（FTS5），然后向量余弦相似度。若 BM25 最高分 > `fts_early_return_score`（0.85） → 跳过向量阶段。
3. **融合阶段** — 根据配置的 `MergeStrategy` 合并结果。

**查询词提取**（`relevance.rs`）：先按非字母数字切分，中文连续段用 jieba 精确模式分词，再过滤：少于 2 个字符的词、英文虚词，以及中文助词、代词、轻动词和口语填充词都会被丢弃，最后去重。向量路径仍然对整条 query 计算 embedding。

**相关性与排序**：`MemoryEntry.score` 和 `min_relevance_score` 使用 0–1 范围的查询相关性，与 BM25、RRF、加权融合的排序分数分离。关键词相关性按 key、content 和模型提供的 keywords 覆盖的查询词比例计算；拉丁词要求完整词匹配，中文词允许子串匹配。混合搜索取关键词覆盖率、向量余弦相似度和实体匹配信号（`entities.rs`：拉丁大写专名/缩写、jieba 标注的中文专名以及显式中文姓名介绍）中的较大值。融合后先归一化，再叠加有上限的排序权重：实体匹配（`entity_boost_weight`）、查询时间表达与日期匹配（`temporal_boost_weight`，由 `temporal.rs` 对照 `event_date` 或正文/时间戳日期）、时效（`recency_boost_weight`）。默认权重 0.15 / 0.15 / 0.05，设为 0 即关闭。这些是启发式相关性指标，并非概率。先过滤相关性，再截取最终结果数。

**候选阶段**：拉丁词走 FTS5 索引。FTS5 的 unicode61 分词把中文整段当成一个 token，所以中文词改用 `LIKE '%词%'` 在 key、content 和 keywords 上扫描。两个阶段共用同一套词法过滤。keywords 由 `store_with_keywords()` 写入（`memory_store`、`memory_update` 工具和空闲摘要）；不带 keywords 的写入会保留该键已有的 keywords。

**兜底机制**：Hybrid/Bm25 返回空结果时，可对完整查询做字面量 LIKE 搜索（content/key/keywords 列），转义 `%`、`_` 和反斜杠。兜底结果仍经过同一关键词相关性过滤，不再统一赋予满分。Embedding 模式不会回退到关键词搜索。带相关性阈值的空查询返回空结果；显式、不带阈值的浏览仍可列出最近记忆。

**自动上下文**：“你好”“您好”“Hello”“好的”“嗯嗯”“OK”等独立问候或确认语句跳过动态召回。候选扩大到最终条数的 4 倍后再次过滤：无关键词支持时，语义相关性至少达到 max(配置阈值, 0.65) 才自动注入。0.65 是保守过滤门槛，不是相关概率保证。显式 `memory_recall` 检索范围更宽（全部类别、可见空间以及时间范围），但使用同一套证据门槛：关键词覆盖至少 0.5，或在没有关键词命中时相关性得分至少 0.65。它不会回退为列出全部记忆，因此结果为空表示没有存下相关内容。没有合格结果时，不新增 `[Memory context]` 区块。历史区块保留在原消息中，维持提示前缀稳定。Android Debug 分别标注系统提示、历史消息和本轮消息，保留原始内容和顺序。

**搜索模式配置**：

| 模式 | 说明 |
|------|------|
| `Hybrid` | BM25 关键词 + 向量余弦，按策略融合（默认） |
| `Embedding` | 仅向量余弦相似度搜索 |
| `Bm25` | 仅 BM25 关键词搜索（跳过向量阶段） |

### vector.rs — 融合策略

两种合并 BM25 和向量搜索结果的策略：

| 策略 | 说明 | 默认值 |
|------|------|--------|
| `Rrf { k }` | Reciprocal Rank Fusion——使用排名位置而非原始分数。分数 = `1/(k + rank + 1)`，两列表共现项累加。消除 BM25-向量尺度不匹配。 | `k=60`（论文推荐），**当前默认** |
| `Weighted { vector_weight, keyword_weight }` | 加权平均融合——BM25 按最大值归一化，然后 `vector_weight × v_score + keyword_weight × kw_score`。旧版行为。 | `vector=0.7, keyword=0.3` |

### embeddings.rs — 嵌入提供者

四种嵌入提供者实现：

| 提供者 | 说明 | 适用场景 |
|--------|------|----------|
| `NoopEmbedding` | 零维，空操作嵌入 | 未配置提供者时的纯关键词模式 |
| `OpenAiEmbedding` | HTTP 客户端，兼容 OpenAI API（OpenAI、OpenRouter、自定义端点） | 有 API 访问的远程嵌入 |
| `LazyOnnxEmbedding` | 延迟到首次真实嵌入调用时才检查/加载模型文件、tokenizer 和 ONNX Runtime session（`local-embedding` feature 门控） | 移动端/离线场景，降低启动与空闲内存 |
| `LocalOnnxEmbedding` | 由 `LazyOnnxEmbedding` 内部按需创建的 ONNX Runtime session | 端侧 INT8 推理 |

**嵌入缓存**：SHA-256 内容哈希（前 8 字节 → 16 hex 字符）+ embedding 版本作为缓存键。LRU 淘汰的 `embedding_cache` 表避免冗余 API 调用。缓存命中 → 跳过嵌入计算；旧维度/旧版本的缓存条目会被忽略并删除，下一次写入用当前模型重算。

**延迟嵌入**（`defer_embedding=true`）：存储时立即写入元数据 + FTS（毫秒级）；缓存命中时同步写入向量，缓存未命中时后台异步计算（任务完成后同时回填缓存）。内容哈希守卫防止过期更新——若内容在嵌入完成前变更，更新静默丢弃。用 `AtomicUsize` 计数器追踪待处理任务，关闭时超时等待排空。

**Embedding 版本与修复**：每个 embedding provider 提供版本标识（`provider:model:dims`），持久化到 `memories.embedding_version` 和 `embedding_cache.version`（可空增量迁移，兼容旧库）。打开数据库时清空长度或显式版本不匹配的向量（置 `NULL`），关键字/BM25 检索保持可用，同时删除过期缓存；无版本但长度匹配的旧向量保留并计入待修复。检测到过期数据时会自动 arm lazy backfill（即使 `backfill_on_startup=false`），在首次非空非 BM25 检索时后台回填。`Memory::embedding_repair_status()` / `repair_embeddings()` 提供后台完整修复任务及 `state/processed/total/failed/pending/error` 进度；`POST /api/memory/embeddings/repair` 启动，`GET /api/status` 的 `memory.embedding_repair` 返回进度。Android 记忆设置有常驻“修复记忆向量”按钮和进度条；修复期间 Hybrid 临时降级 BM25，并拒绝重复并发启动。

**嵌入提供者解析**（`resolve_embedding_provider`）：

优先级顺序：
1. `memory.embedding_provider = "local"` → `LazyOnnxEmbedding`（需 `local-embedding` feature）。解析阶段只记录模型路径和维度，不访问模型文件、不初始化 ONNX Runtime；模型校验/下载、tokenizer 加载和 session 创建都在首次真实嵌入调用时发生。此时若模型文件缺失，默认 INT8 `gte-multilingual-base` 自动从 ModelScope 下载；仅 FP32 `gte-multilingual-base-full` 变体走 HuggingFace。Android 上 Rust 侧不自动下载，而是报错引导在应用内“记忆管理”下载。`bm25` 搜索模式下本地提供者直接解析为 `NoopEmbedding`，不会加载模型。
2. `memory.embedding_provider = "openai" | "openrouter" | "custom:URL"` → `OpenAiEmbedding` 远程 API。默认模型：`text-embedding-3-small`，默认维度：1536。
3. `providers.embedding_routes` 非空（旧版路径） → 从第一条路由创建 `OpenAiEmbedding`。
4. 以上均无 → `NoopEmbedding`（纯关键词模式，向后兼容）。

### consolidation.rs — 记忆整合

该模块提供旧版启发式整合方法。当前聊天走会话静默总结，见[记忆生成流程](memory-flow.md)。旧方法的行为如下。

1. **Daily 历史** — 从对话上下文自动创建带时间戳的 Daily 条目。键格式：`daily_{date}_{uuid}`。内容在词边界截断至 50 字符。
2. **Core 晋升** — 当重要性评分 ≥ **0.8**（`CORE_PROMOTION_THRESHOLD`）且内容长度 ≥ 10 字符时，将高重要性内容晋升为 Core 记忆。存储前调用冲突检测——冲突通过取代标记解决。

### hygiene.rs — 记忆卫生

基于节奏控制的定期清理，每 **12 小时**运行一次（`HYGIENE_INTERVAL_HOURS`）。**Core 记忆永不被修剪。**

**保留量守卫（Retention Floor）**：每个分类有可配置的 `retention_floor`（最小保留条目数）。算法：
1. 统计分类中非取代条目总数
2. 若总数 ≤ floor → 不修剪
3. 计算 `allowed_to_delete = max(0, total - floor)`
4. 按允许数量删除最旧的过期条目（使用 rowid 子查询，兼容 Android SQLite）

**取代条目**：仅非取代条目计入 floor。取代条目若足够旧仍可修剪。

**状态追踪**：`memory_hygiene_state.json` 记录上次运行时间戳和清理报告。

### snapshot.rs — 记忆快照与水合

- **快照** — 将所有 Core 记忆导出到工作区根目录的 `MEMORY_SNAPSHOT.md`，保留时间戳和元数据的结构化 Markdown 格式
- **自动水合** — 冷启动时，若 `brain.db` 不存在或 < 4KB 但 `MEMORY_SNAPSHOT.md` 存在，解析条目并以新 UUID 重新索引回 SQLite。使用 `INSERT OR IGNORE` 防止重复

### conflict.rs — 多信号冲突检测

两种冲突检测模式：

| 模式 | 说明 |
|------|------|
| `Jaccard` | 仅词集重叠（`|交集| / |并集|`）。旧版行为。 |
| `Combined { jaccard_w, cosine_w, bm25_w }` | Jaccard + 余弦相似度 + BM25 overlap 加权融合。**当前默认**（0.4/0.4/0.2）。 |

**退化规则**：若任一侧缺少嵌入 → 自动回退到纯 Jaccard（不做权重重分配）。

**矛盾信号检测**（在相似度基础上增强，×0.3 权重）：

| 信号 | 增强 | 检测方式 |
|------|------|----------|
| 否定翻转 | 0.4 | 一方含否定词（`not`、`doesn't`、`never`、`no`…），另一方不含，且 Jaccard 重叠 >0.3 |
| 偏好变更 | 0.3 | 双方均含偏好词（`prefers`、`likes`、`favorite`…）但内容不同 |
| 时间矛盾 | 0.3 | 绝对词（`always`、`forever`）对时间转变词（`now`、`recently`、`switched`），且 Jaccard 重叠 >0.2 |

**解决机制**：`total_score = combined_similarity + contradiction_boost × 0.3`。若 `total_score > threshold` 且内容不同 → 冲突。旧条目标记为 `[SUPERSEDED by 'newer_key'] {original_content}`（保留审计轨迹）。

### curator.rs — LLM 驱动的记忆策展人

使用配置的 Provider 智能分析记忆的定期清理：

1. **收集** — 收集所有 Core + Daily 记忆
2. **分析** — 将记忆列表发送给 LLM，要求识别重复、冲突和低价值条目
3. **执行** — 删除低价值条目，将重复条目合并为简洁摘要（在词边界截断至 50 字符）

设计为定时任务运行（如每晚 9 点）。返回 `CurateReport`，包含删除的键和合并的分组。

**报告结构**：

```rust
pub struct CurateReport {
    pub deleted: Vec<String>,       // 已删除条目的键
    pub merged: Vec<MergeGroup>,    // 合并为摘要的分组
    pub total_before: usize,
    pub total_after: usize,
}
```

### chunker.rs — Markdown 文本分块器

基于行的 Markdown 分块器，将文档拆分为语义块，用于整合和嵌入准备：

1. 按 `## ` 和 `# ` 标题拆分（标题与内容保持在一起）
2. 若章节超过 `max_tokens`（约 4 字符/token），按空行（段落）拆分
3. 若段落仍超限，按行边界拆分

每个块保留标题上下文（`Rc<str>` 用于子块间共享标题字符串）。

### model_cache.rs — ONNX 模型下载与缓存

Feature 门控模块（`local-embedding`），管理本地嵌入模型文件：

- **模型目录**：`{workspace_dir}/models/{model_name}/`
- **自动下载**：模型文件缺失时，默认 INT8 `gte-multilingual-base` 从 ModelScope 下载；仅 FP32 `gte-multilingual-base-full` 变体从 HuggingFace 下载。Android 上不自动下载，而是报错引导在应用内“记忆管理”下载
- **支持的模型**：`gte-multilingual-base`（INT8 量化，默认）、`gte-multilingual-base-full`（FP32）
- **ONNX Runtime**：桌面端将 `libonnxruntime.so` 下载到模型目录并通过 `ort::util::preload_dylib()` 预加载。Android 端将 .so 打包在 `jniLibs/` 中，gateway 设置 `ORT_DYLIB_PATH` 环境变量。
- **幂等性**：仅在文件缺失时下载；已存在时跳过

### importance.rs — 重要性评分

启发式（非 LLM）重要性计算：

| 分类 | 基础分数 |
|------|----------|
| Core | 0.7 |
| Custom | 0.4 |
| Daily | 0.3 |
| Conversation | 0.2 |

**关键词增强**：高信号关键词（`decision`、`always`、`never`、`important`、`critical`、`must`、`requirement`、`policy`、`rule`、`principle`）——每次匹配 +0.1，上限 +0.2。最终：`min(1.0, base + boost)`。

### decay.rs — 时间衰减

非 Core 记忆的指数衰减：

- **Core**：永不衰减（常青）
- **其他分类**：半衰期默认 7 天。公式：`score × 2^(-age_days / half_life_days)`
- 半衰期：分数 → 50%；2× 半衰期：分数 → 25%

### namespaced.rs — 命名空间隔离

支持按命名空间隔离记忆（如不同用户/会话）。默认命名空间：`"default"`。

### none.rs — NoneMemory

当 SQLite 初始化失败时的优雅降级后端，所有操作返回空结果。

## 数据结构

### MemoryEntry

```rust
pub struct MemoryEntry {
    pub id: String,
    pub key: String,
    pub content: String,
    pub category: MemoryCategory,
    pub timestamp: String,           // RFC3339
    pub session_id: Option<String>,
    pub score: Option<f64>,          // 检索分数
    pub namespace: String,           // 默认："default"
    pub importance: Option<f64>,     // 0.0–1.0
    pub superseded_by: Option<String>, // 取代条目的键
    pub embedding: Option<Vec<f32>>,   // 通过 recall_with_embeddings() 填充
    pub keywords: Vec<String>,        // 模型提供的关键词，没有则为空
}
```

### 核心枚举

```rust
pub enum MemoryCategory {
    Core,                      // 持久化、高信号事实
    Daily,                     // 会话范围历史
    Conversation,              // 临时对话上下文
    Custom(String),            // 用户自定义分类
}

pub enum SearchMode {
    Bm25,        // 仅关键词
    Embedding,   // 仅向量
    Hybrid,      // 两者（默认）
}

pub enum MergeStrategy {
    Weighted { vector_weight: f32, keyword_weight: f32 },  // 旧版：0.7/0.3
    Rrf { k: u32 },                                       // 默认：k=60
}

pub enum ConflictMode {
    Jaccard,                                                 // 旧版
    Combined { jaccard_w: f32, cosine_w: f32, bm25_w: f32 }, // 默认：0.4/0.4/0.2
}
```

## 记忆分类

| 分类 | 说明 | 衰减 | 卫生清理 |
|------|------|------|----------|
| `Core` | 持久化知识（偏好、规则、事实） | 永不衰减 | 永不修剪 |
| `Daily` | 会话范围历史条目 | 7 天半衰期 | 保留期后修剪（有 floor 守卫） |
| `Conversation` | 临时对话上下文 | 7 天半衰期 | 保留期后修剪（有 floor 守卫） |
| `Custom(String)` | 用户自定义分类 | 7 天半衰期 | 默认卫生不修剪 |

## 工厂函数

```rust
// CLI / 简单使用 — 无嵌入提供者（纯关键词搜索）
pub fn create_memory(
    config: &MemoryConfig,
    workspace_dir: &Path,
    api_key: Option<&str>,
) -> anyhow::Result<Arc<dyn Memory>>

// Gateway / 带嵌入提供者解析的完整初始化
pub async fn create_memory_with_storage_and_routes(
    config: &MemoryConfig,
    providers_config: &ProvidersConfig,
    storage_config: Option<&StorageConfig>,
    workspace_dir: &Path,
    api_key: Option<&str>,
) -> anyhow::Result<Arc<dyn Memory>>
```

- 默认创建 `SqliteMemory`，失败时降级为 `NoneMemory`
- 初始化顺序：卫生清理 → 快照导出 → 自动水合 → 懒加载嵌入提供者解析 → SqliteMemory 构建（embedding 版本检测/迁移）→ 配置开启或检测到过期向量时 arm lazy backfill，等待首次语义召回或显式修复
- `create_memory` 使用 `NoopEmbedding`（纯关键词）；`create_memory_with_storage_and_routes` 解析配置的提供者

### 自动保存内容过滤

`should_skip_autosave_content()` 过滤来自自动化任务和系统生成内容的噪音，防止污染记忆：

- 空内容
- 以 `[cron:` 开头的行（定时任务消息）
- 以 `[heartbeat` 开头的行（健康检查消息）
- 以 `[distilled_` 开头的行（整合产物）
- 以 `[memory context]` 开头的行（记忆注入标记）

## 配置示例

```toml
[memory]
backend = "sqlite"
auto_save = true
auto_save_min_importance = 0.7            # 摘要事实进入 Core 的最低重要性（默认：0.7），低于此值存为 Daily
auto_save_max_items = 8                   # 单次空闲摘要最多写入事实数（默认：8）
auto_save_fact_max_chars = 260            # 单条合并事实最大字符数（默认：260，范围 120-1000）
entity_boost_weight = 0.15                # 实体匹配排序权重，0 关闭（默认：0.15）
temporal_boost_weight = 0.15              # 时间表达/日期匹配排序权重，0 关闭（默认：0.15）
recency_boost_weight = 0.05               # 时效排序权重，0 关闭（默认：0.05）
hygiene_enabled = true                    # 启用定期清理（默认：true）
conversation_retention_days = 30          # 修剪保留天数（默认：30）
snapshot_enabled = false                  # 导出 Core 记忆到 MEMORY_SNAPSHOT.md（默认：false）
auto_hydrate = true                       # brain.db 缺失时从快照重新索引（默认：true）
conflict_threshold = 0.6                  # 冲突检测相似度阈值（默认：0.6）
conflict_mode = "combined"                # "jaccard" 或 "combined"（默认："combined")
search_mode = "hybrid"                    # "hybrid"、"embedding" 或 "bm25"（默认："hybrid")
merge_strategy = "rrf"                    # "rrf" 或 "weighted"（默认："rrf")
defer_embedding = true                    # 异步嵌入回填（默认：有提供者时 true）
embedding_provider = "local"              # "local"、"openai"、"openrouter"、"custom:<url>" 或 None
embedding_model = "gte-multilingual-base" # 嵌入模型名称（默认：local 用 gte-multilingual-base，openai 用 text-embedding-3-small）
embedding_dims = 128                      # 本地 GTE 弹性维度，128-768（默认：128）
embedding_cache_max = 10000               # 嵌入缓存大小（默认：10000）
backfill_on_startup = false               # 首次语义召回时再回填 NULL 嵌入（默认：false）
auto_recall = true                        # 每轮自动召回相关记忆（默认：true）
auto_recall_limit = 3                     # 每轮最大召回条目数（默认：3）
stable_memory_in_system_prompt = true     # 将 Core 查询键注入回合动态上下文（配置键为历史名称；默认：auto_recall 时 true）
# 分类保留量守卫（默认：无守卫）
# min_retention_floor = 50                # 全分类 floor
# conversation_retention_floor = 30       # Conversation 分类 floor
# daily_retention_floor = 20              # Daily 分类 floor
```

**常驻记忆索引**：启用 `stable_memory_in_system_prompt`（历史配置键名）时，排序后的 Core 查询键及历史记录说明在变化时作为 `memory_refs` 动态上下文节注入最新用户消息，不进入系统提示。该节不包含完整事件正文；索引中的条目仍可在相关问题中召回。历史对话中的正文不改写。
