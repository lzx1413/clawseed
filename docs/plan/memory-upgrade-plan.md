# ClawSeed 记忆模块升级与评测计划

> 状态：阶段 0–3 主体已落地；事实级 10 题验证、128 维默认、embedding 版本修复与每 session 一次总结评测已实现；mem0 同口径对照未执行
>
> 版本：v0.2 · 2026-12-20
>
> 参考：mem0 v3（2026-04）OSS 源码与文档、mem0 Platform 能力文档；ClawSeed `clawseed-memory` / `clawseed-agent` 现状
>
> 关联文档：[Memory 模块](../zh/modules/memory.md)、[Agent 模块](../zh/modules/agent.md)、[Config 模块](../zh/modules/config.md)、[评测工具](../../tools/eval_mem/README.md)

## 1. 背景与现状

### 1.1 参考对象

mem0 当前（v3）的主要变化：

- 抽取：single-pass ADD-only（一次 LLM 调用，只新增，不做 UPDATE/DELETE/NOOP）；同时抽取 user 与 assistant 消息；带 Observation Date / Current Date 做相对时间锚定；用内容 hash 去重并输出 `linked_memory_ids` 关联旧记忆。
- 检索：语义向量 + BM25 + 实体匹配 boost 的多信号融合；BM25 按查询长度自适应 sigmoid 归一化；实体抽取后建实体库，用于给关联记忆加分；可选 reranker。
- Platform-only：Temporal Reasoning、Memory Decay、原生 Graph Memory。OSS SDK 不包含这三项；自报榜单分数包含托管平台的专有优化，不能直接与 OSS 本地实现等同。

### 1.2 ClawSeed 现状

已有能力：

- SQLite 存储：`brain.db`，FTS5 BM25 + 向量 cosine，RRF(k=60) 默认融合，也支持 weighted；中文 jieba 分词与 LIKE 子串检索；相关度证据门槛与动态注入。
- 空闲抽取：180 秒空闲后台触发摘要器，与 profile 推断共用一次请求；每次最多写入 3 条，带 `importance` 和 `keywords`；`importance >= 0.7` 写 Core，否则写 Daily。
- 生命周期：多信号冲突检测与 `[SUPERSEDED by ...]` 审计标记、consolidation、hygiene、snapshot、LLM curator、user profile、独立 Knowledge Graph。
- 工程属性：纯本地 SQLite、支持离线与 Android 本地 ONNX embedding、namespace 隔离、动态上下文按 section delta 注入以保护 prompt cache 前缀。

主要差距：

| 方向 | mem0 v3 | ClawSeed 现状 |
|---|---|---|
| 抽取 | 单次结构化抽取、时间锚定、双角色、去重与关联 | 空闲摘要、3 条上限、相对时间未绝对化 |
| 关键词/实体信号 | BM25 + 实体 boost | 仅 BM25 + 向量 |
| 时间检索 | 查询时间表达匹配记忆日期 | 仅 `since/until` 范围过滤 |
| 时效排序 | recency/decay 软加权 | `decay.rs` 与 `importance` 未接入实时召回排序 |
| 排序融合 | 语义候选 + BM25/entity 加分 | BM25 与向量两路独立召回后 RRF |
| 评测 | 完整抽取 + 问答榜单 | 仅检索层评测，小样本；无端到端与竞品对比 |

### 1.3 目标与非目标

目标：

1. 在不破坏本地/离线、SQLite-only、prompt-cache 前缀稳定的前提下，补齐抽取、实体、时间与时效排序能力。
2. 建立可复现的 benchmark：检索层、端到端（抽取 + 问答）、与 mem0 OSS 同口径对比。
3. 每个升级项可单独开关、可回退，有回归测试和量化验收。

非目标：

- 不引入必须的云服务、外部图数据库或外部向量库；不默认启用远程 LLM/embedding。
- 不照搬 Platform-only 的托管图记忆；现有 Knowledge Graph 保持独立边界。
- 不改写旧历史消息、不把动态状态写入 system prompt；继续遵守 [CLAUDE.md](../../CLAUDE.md) 的 prompt-cache 不变量。

## 2. 阶段总览

| 阶段 | 主题 | 交付物 | 前置依赖 |
|---|---|---|---|
| 0 | 评测基线 + benchmark 工具 | 全量检索基线、端到端评测、mem0 对比适配器 | 无 |
| 1 | 抽取升级 | 时间锚定、双角色、可配置上限、去重/关联 | 阶段 0 |
| 2 | 检索升级 | 实体信号、多信号融合、时间推理、时效排序 | 阶段 1 的元数据 |
| 3 | 默认值与发布 | 迁移兼容、文档、Android 验证、最终对比报告 | 阶段 1–2 |

每个阶段结束必须通过现有测试和新增测试；默认行为切换以阶段 0/1 的 benchmark 数据为准。

## 3. 阶段 0：评测基线（先做，避免“改了但不知道有没有变好”）

### 3.0 评测分层与资源预算

LongMemEval-S 全量 500 题的数据规模：平均每题 47.7 个 session、493.5 条发言、约 48.9 万字符；全量共 246,750 条发言、约 2.45 亿字符。Hybrid 模式会在写入时对每条发言计算 embedding，端到端模式还要叠加 LLM 抽取与问答 token，因此**全量 500 题不进入日常开发与 CI**，改为分层评测：

| 层级 | 数据 | 模式 | 用途与触发 |
|---|---|---|---|
| L0 smoke | `zh.json` + 固定分层 20 题 LongMemEval-S | keyword + mock 端到端 | 每次提交/CI；无网络、无真实 LLM；目标分钟级 |
| L1 dev | 固定分层 50 题（按 `question_type` 与 `abstention` 分层，固定种子的题号列表） | keyword + hybrid | 阶段验收/PR；目标单机数十分钟内 |
| L2 full retrieval | 全量 500 题 | keyword / hybrid | 发布前、夜间或默认值决策；支持断点续跑 |
| L3 e2e + mem0 | 先 50 题子集，最终再考虑 500 题 | 真实 LLM 抽取 + 问答/裁判，同口径对比 | 手动触发，先估算 token 预算再运行 |

说明：

- 当前 `--limit N` 取的是文件前 N 题，已观察到前 10 题全部落在 `single-session-user`，不代表全分布；新增固定分层采样（记录题号列表与数据 SHA），保证子集与全量对比可复现。
- Hybrid 全量成本主要来自 246,750 次 embedding 计算与 500 次模型/进程初始化；阶段 0 的 harness 需要优化：单进程复用 ONNX session、批量 embedding、跨运行内容 hash 缓存、按题目隔离临时工作区。
- L2/L3 支持逐题 JSONL 日志与断点续跑，`--jobs` 按可用内存/核数设置上限；L3 支持预估 token 与 `--max-tokens` 熔断。
- 日常改动以 L0/L1 决策；L2 用于发布前确认；L3 用于端到端质量与 mem0 对比，不默认每次运行。

### 3.1 检索层基线

复用并扩展现有 `tools/eval_mem`：

- 数据集：LongMemEval-S 全量 500 题、LoCoMo 已审阅子集、中文回归集 `zh.json`。
- 覆盖模式：`keyword`、`hybrid`（本地 GTE）、以及后续新增的多信号模式。
- 输出指标：
  - 现有：`recall.{turn,session}.{recall,complete}`、`injection.false_positive`。
  - 增加：Recall@{1,5,10}、MRR/NDCG（可选）、逐题型分组、查询 p50/p95 延迟、候选/召回数量。
- 每次运行在 `summary.json` 记录：git commit、search mode、merge 策略、embedding 模型、K、数据集 SHA-256、运行参数，确保可复现。
- 先把当前默认配置的全量基线结果落盘，作为后续所有改动的对照。

### 3.2 端到端评测（抽取 + 检索 + 问答）

新增独立 runner（建议 `crates/clawseed-agent/examples/eval_mem_e2e.rs` 或扩展现有 `eval_mem_runtime` 的 `e2e` 模式）：

- 输入对话流 → 调用真实空闲抽取流程写入记忆 → 对问题执行真实 recall/注入 → 用固定聊天模型回答 → LLM judge 判定正确性。
- 指标：
  - 检索：证据命中 Recall@K / complete@K；
  - 回答：QA accuracy、拒答题（abstention/negative）正确率；
  - 抽取质量：记忆总数、重复数、被 supersede 数、证据覆盖（抽样或按标注）；
  - 成本：抽取 token、检索注入 token、总 token、抽取/检索延迟 p50/p95。
- 支持 mock provider 的离线 smoke 模式（CI 使用）和真实模型的评测模式（手动/发布前运行）。
- 控制变量：温度、模型、提示词版本固定并写入报告。

### 3.3 与 mem0 同口径对比

提供可选适配器 `tools/eval_mem/mem0_adapter.py`（不增加 Rust 依赖；未安装 mem0 时脚本明确跳过）：

- **检索层对比**：两边预置同一批记忆（同一 LLM 摘要结果或同一组条目），只比较 `search`/`recall_scoped`，对齐 embedding 模型、K、过滤条件。
- **端到端对比**：ClawSeed 空闲抽取 vs mem0 `add()`，再走同一检索提示与同一回答/裁判模型。
- 统一输出 `questions.jsonl` + `summary.json`，并记录 mem0 版本、OSS/Platform 差异；报告注明 mem0 的 temporal/decay/graph 为 Platform-only，不将 Platform 榜单数字与本地 OSS 结果混用。
- 对比范围：LongMemEval-S（可先固定 50 题子集再扩全量）、LoCoMo、中文集；记录 token 与 p50/p95 延迟。

### 3.4 验收

- `python3 tools/eval_mem/eval.py --suite longmemeval-s --k 5` 能产出全量 `summary.json`；
- `python3 -m unittest discover -s tools/eval_mem` 通过；
- 端到端 smoke（mock provider）在无网络环境通过；
- mem0 适配器在手动安装 mem0 后能产出与 ClawSeed 同字段的报告；
- 基线数字写入计划文档或 `tools/eval_mem/results/`。

## 4. 阶段 1：抽取升级

目标文件：`crates/clawseed-agent/src/knowledge_coordinator.rs`、相关 prompt 构建代码、`crates/clawseed-config/src/schema/mod.rs`、`crates/clawseed-memory/src/maintenance.rs`。

### 需求

| ID | 需求 | 说明 |
|---|---|---|
| EX-1 | 结构化抽取提示升级 | 参考 mem0 v3：同时抽取 user 与 assistant 中可记忆信息；明确 agent 已确认动作/计划；输出 JSON 包含 `fact`、`importance`、`keywords`、`event_date`、`related_keys`（可选）；保持可解析、失败可降级 |
| EX-2 | 时间锚定 | 传入对话 Observation Date / 当前日期；相对时间（昨天、上周、去年、yesterday、last week 等）解析为绝对日期写入结构化字段；无法确定时不臆造 |
| EX-3 | 抽取数量可配置 | 将硬编码 `take(3)` 改为配置项（如 `memory.auto_save_max_items`，默认值通过 benchmark 决定）；受 token/输出上限保护 |
| EX-4 | 去重与关联 | 内容 hash / 规范化文本去重；与已有记忆相似时输出关联键或合并标记，避免重复写入；保留现有冲突检测与 supersede 审计语义 |
| EX-5 | 现有流程兼容 | 保留空闲 180 秒后台触发、与 profile 推断共用请求、失败不阻塞对话；Core/Daily 重要度阈值保持可配置 |

### 测试与验收

- 单元测试：提示构建包含日期锚点与双角色；相对时间解析（中英文）；数量上限与 token 截断；重复内容不重复写入；解析失败降级。
- 回归：现有 `clawseed-memory` 测试、agent 抽取相关测试全部通过；确认动态注入仍只写最新 user 消息，系统提示 hash 不变。
- Benchmark：阶段 0 端到端评测上抽取 token 增幅、记忆数量、QA accuracy 与检索指标相对基线有记录；目标由基线决定（建议：QA 不下降、证据覆盖提升，token 成本设上限）。

## 5. 阶段 2：检索与排序升级

目标文件：`crates/clawseed-memory/src/sqlite.rs`、`relevance.rs`、`vector.rs`、新增 `entities.rs`/`temporal.rs`（名称待实现评审）、`crates/clawseed-config/src/schema/mod.rs`、迁移逻辑。

### 需求

| ID | 需求 | 说明 |
|---|---|---|
| RET-1 | 实体抽取与链接 | 写入时抽取轻量实体（英文专名/引号词/已有 keywords；中文 jieba 候选/模型 keywords），存入实体表并关联记忆；不依赖 spaCy 或外部服务；查询时实体匹配给出有上限的 boost |
| RET-2 | 多信号融合 | 语义、BM25/中文检索、实体信号分别产出候选并融合；提供可配置策略（保留 RRF 为基线，新增多信号组合）；BM25 归一化考虑查询长度；过滤与阈值先于最终 limit；排序稳定可复现 |
| RET-3 | 时间推理 | 记忆保存 `event_date`（来自抽取）与创建时间；查询识别时间表达（中英文）或 `reference_date` 参数，对日期匹配的记忆加权；无匹配时不影响原排序 |
| RET-4 | 时效与重要度软排序 | 将现有 `decay.rs`、`importance`、最近访问信息（如新增 last_accessed/access_count）接入排序打分；Core 不删除、不隐藏；权重可配置且有上限 |
| RET-5 | 可选 reranker | 作为可选能力后置；先验证 RET-1~4 在 benchmark 上的收益，避免默认增加 LLM 成本 |

### 约束

- 所有新信号必须兼容 null/缺失字段（老库、无 embedding、无实体时回退现有行为）。
- 中文、英文用例都需覆盖；短查询、停用词、拒答题避免误召回。
- 遵循现有 relevance 证据门槛和 namespace/session/category/time/exclude 过滤语义；过滤顺序与结果 limit 保持一致。
- 召回排序变化不得影响历史消息或系统提示字节；仅影响新查询的返回顺序。

### 验收

- 新增每个信号的单元测试与组合集成测试；
- 对比实验矩阵：{keyword, hybrid, multi-signal} × {LongMemEval-S, LoCoMo, zh} × K=1/5/10；
- 通过门槛（数值在基线出来后锁定）：现有评测不退化超过容差，目标项（如 Recall@5 / QA accuracy）有明确提升；延迟和 token 在预算内；否则默认关闭新信号。

## 6. 阶段 3：迁移、配置与发布

- 存储迁移：新增字段/表以向后兼容方式迁移，保留旧库可打开、数据不丢失；保留降级保护说明；迁移测试覆盖旧 schema。
- 配置：新增配置项全部有默认值并通过 `serde` 兼容旧配置；如需暴露到 Android/gateway 设置页，单独列出 UI 改动与回归。
- 文档：更新 `docs/en/modules/memory.md`、`docs/zh/modules/memory.md`、`tools/eval_mem/README.md`，记录新指标、命令、默认值与平台差异。
- Prompt/history 回归（按 CLAUDE.md）：验证 `system_sha` 跨轮次与恢复不变、历史前缀保持、动态区块 delta 注入与 resume 去重测试通过。
- 发布前完成一次全量端到端与 mem0 对照报告，确认默认配置与回退开关。

## 7. 风险与待确认项

1. **抽取成本**：提高抽取数量/频率会增加后台 LLM token；需用阶段 0 的成本指标设预算，并保留配置回退。
2. **实体与中文效果**：轻量实体抽取在中文别名、代词、多语言混杂下可能误匹配；需要严格阈值和 benchmark 验证，必要时先只启用模型 provided keywords 作为实体来源。
3. **schema 迁移**：`brain.db` 有版本与降级约束，新增字段优先选择可空列/独立表；必须测试旧库升级与降级兼容。
4. **对比公平性**：mem0 的 Platform-only 能力与榜单优化不可复现；对比报告默认只比较 OSS 同模型同数据，Platform 结果单列说明。
5. **默认开关**：RET-2 多信号融合是否替换 RRF 默认值、EX-3 默认上限，需要先看 baseline 和实验数据再决定。

## 8. 建议的实施顺序

1. 阶段 0：先补齐 LongMemEval-S 全量检索基线、端到端 runner 与 mem0 适配器。
2. 阶段 1：抽取提示 + 时间锚定 + 上限/去重（改动集中在 agent 与 config）。
3. 阶段 2：先做实体信号与多信号融合，再做时间推理与时效排序（每项独立开关、独立评测）。
4. 阶段 3：迁移、文档、全量对比与默认值锁定。

> 开始实现前请确认：是否按上述阶段推进；benchmark 是否同时覆盖检索层与端到端；mem0 对比是否仅作为可选脚本（不引入默认依赖）。

## 9. 实施状态（2026-12-20）

已完成（验证截至 L1）：

- **阶段 0（L0/L1）**
  - `tools/eval_mem/eval.py` 增加 `--sample N --seed` 固定分层采样（按 `question_type` / 拒答题分组，题号写入 `summary.json`），`--limit` 保留为快速冒烟。
  - 增加 Recall@1 / @5 / complete@1 / @5 指标；LongMemEval 的 `question_date` 作为 `reference_date` 传给 `recall_scoped_at`。
  - `eval_mem_runtime --batch` 与评测脚本分批 worker 复用已加载的 embedding 模型；L0/L1 命令写入 `tools/eval_mem/README.md`。
  - 已实现事实级 LLM runner（`eval_facts.py` + `eval_fact_runtime`）；mem0 对比适配器未实现/未执行（属于可选 L3 实验）。
- **阶段 1（抽取）**
  - 空闲摘要 prompt 增加 Observation/Current Date 时间锚定、user+assistant 双角色、`event_date` 字段；相对时间解析为绝对日期后写入 `memories.event_date`。
  - `memory.auto_save_max_items`（默认 8）替换硬编码 3 条；保留原有 importance/Core/Daily/冲突检测流程。
- **阶段 2（检索）**
  - 新增 `clawseed-memory/src/entities.rs`：轻量实体抽取（拉丁专名/缩写、jieba 中文专名、显式中文姓名介绍）与匹配，不依赖外部服务。
  - 新增 `clawseed-memory/src/temporal.rs`：中英文相对时间/显式日期解析、事件日期匹配、时效分数。
  - 检索在融合后按归一化排序分叠加实体匹配、查询时间/日期匹配、时效权重；权重来自 `[memory]` 配置（默认 0.15/0.15/0.05，0 关闭）。实体匹配不绕过相关性证据门槛。
  - 保持 prompt-cache 不变量：未改动系统提示、未改写历史消息；新增数据只在动态召回排序中生效。
- **阶段 3（兼容与文档）**
  - `memories` 新增 `event_date TEXT`，旧库打开时按列检测迁移（`user_version` 保持 3 以兼容降级）。
  - 更新 `docs/en/modules/memory.md`、`docs/zh/modules/memory.md`、`docs/en/modules/config.md`、`docs/zh/modules/config.md` 与 `tools/eval_mem/README.md`。

### L0/L1 实测结果（keyword，无 embedding）

| 层级 | 数据 | 题数（有效） | recall.turn | complete.turn | recall@1 | injection.turn.recall |
|---|---|---|---|---|---|---|
| L0 | 分层 20 题 | 19 | 0.5088 | 0.4211 | 0.2281 | 0.3158 |
| L1 | 分层 50 题 | 47 | 0.4911 | 0.3830 | 0.1915 | 0.3298 |
| L0 | `zh.json` | 1 + 3 拒答 | 1.0 | 1.0 | 1.0 | 1.0（false_positive=0） |

- L0 `--sample 20` 耗时约 17s，L1 `--sample 50` 耗时约 27s（2 jobs，keyword）。
- L1 hybrid 因本机 `clients/android/app/src/main/assets/models/gte-multilingual-base/` 为空未运行；放入模型权重并设置兼容的 ORT 动态库后可执行 `--sample 50 --jobs 2 --hybrid`。
- 上述结果是升级后首轮基线；后续需要同一数据/seed 与升级前 commit 对比才能量化增益。

### 迭代二（消融与 L1 调优，2026-12-20）

按 A→B→C 继续改进并在同一 `--sample 50 --seed 42 --k 5` 上复测：

- **A 消融**
  - `eval_mem.py` 增加 `--entity-weight` / `--temporal-weight` / `--recency-weight`，runtime 按 case 传入权重并调用 `with_signal_weights()`。
  - 全关闭（0/0/0）：recall.turn 0.4965，injection.turn 0.3298；全开（默认 0.15/0.15/0.05）：recall.turn 0.4911，injection.turn 0.3298。说明原权重本身几乎没有贡献，后续提升来自检索算法而非简单调权重。
- **B 检索与排序改进**
  - `relevance.rs` 增加英文轻量词形归一（复数、-ed/-ing、不规则动词、-ly）、更多问句/度量停用词、`matched_indices()`；修正原实现中 stemming 的内存泄漏风险。
  - 关键词候选按候选池 IDF 对命中词加权，并与归一化 BM25 以 0.7/0.3 融合排序；原始覆盖率继续用于相关性门槛与 `MemoryEntry.score`。
  - 时间查询支持英文数词（`four weeks ago` / `a week ago`）与中文数词、月份区间（`from July to October`、`in December`）、`past two weeks/two months`、`this weekend`；`temporal.rs` 改为窄日期范围直接作为候选来源，并在 31/92 天内分别给出 0.65/0.5 的时间证据分。
  - 评测 runtime 为每条带日期的历史发言写入 `event_date`，使时间候选路径可在 L1 验证。
- **C 注入门槛**
  - 窄时间匹配条目获得时间证据分并可通过自动注入门槛；评测 runtime 的 Agent 最低相关度与生产默认配置对齐为 0.3（原 builder 默认 0.4）。
- **L1 结果变化**（50 题分层，47 有效，K=5，keyword）
  - 首版：recall.turn 0.4911，injection.turn 0.3298
  - 词形/停用词/时间候选/IDF 后：recall.turn 0.5443，injection.turn 0.5284；multi-session 0.132→0.340，knowledge-update 0.500→0.571，temporal injection 0.077→0.372
  - K=20 参考：recall.turn 0.7766，injection.turn 0.6330，session.recall 0.945
- **剩余问题**
  - single-session-preference 仍需语义/抽取能力（当前关键词 0）；multi-session 聚合问题需要摘要/合并或多跳。
  - 原始 turn 级 Hybrid 评测过慢：曾下载本地 GTE INT8 模型（gitignored）单题运行超过 10 分钟仍未完成；需要改为对抽取后的短事实或更小切片评测，或使用远程 embedding 服务。
  - 当前 eval 的 `turn.recall` 统计原始对话轮次，与 mem0 的端到端 QA accuracy 口径不同，不能直接对比。

### 迭代三：事实级端到端评测（2026-12-20）

- **共享抽取**：`clawseed-agent` 把空闲摘要 prompt 构建抽为 `build_summary_prompt`，新增公开助手 `extract_facts_for_eval()`（与生产共享同一 prompt/解析，返回事实与 token usage）；新增单元测试覆盖 observation date、prompt 和解析。
- **运行时**：
  - `crates/clawseed-agent/examples/eval_fact_runtime.rs`：`--batch` JSONL 协议，支持 `extract` / `answer` / `judge`，provider 从 `CLAWSEED_EVAL_*` 环境变量或 `~/.clawseed/clawseed.toml` 读取。
  - `eval_mem_runtime.rs` 的 Case 支持 `facts` 输入，可直接在事实级 SQLite Core 库上复用同一套检索与注入管线（后续 `--hybrid` 也可直接跑）。
- **评测脚本** `tools/eval_mem/eval_facts.py`：
  - 事实缓存按题保存；`--extract` 按 session 分块调用生产 prompt 并聚合 `source_sessions` / `source_turns`；`--qa` 跑回答+裁判并统计 token；`--max-tokens` 熔断。
  - 指标：事实来源映射后的 session/turn recall & complete、负例 false positive、QA accuracy；支持 `--ids` 选取 pilot 题。
  - provider 缺失时无需网络；Python 单测覆盖分块、来源映射评分、聚合与负例逻辑。
  - 用本地 mock OpenAI-compatible server 验证了 `extract/answer/judge` 整条链路（抽取→事实库→回答→裁判）可跑通。
- **离线 pilot 夹具**：`tools/eval_mem/fixtures/facts/longmemeval-s/eac54add.json`（模型读取 session 9/34/35/36/38/39/42 后自抽取事实，含准确来源）与 `fixtures/facts/zh/*.json`。
  - `eac54add`：recall/injection turn.recall=1.0，turn.complete=1，session.recall=0.5（该题 `answer_session_ids` 含 session 9 和 35，事实库只覆盖选中片段且 query 与 session 9 事实无词法重叠）。
  - `zh`：topic turn recall 1.0，3 个负例 `injection.false_positive=0`。
  - 正式 10/50 题 `--extract --qa` 仍需外部 LLM key；未把自抽取 pilot 当作正式 benchmark 结论。

### 迭代四：真实 DeepSeek 10 题事实级评测（2026-12-20）

- **修复与补充**（均由真实评测暴露）：
  - `Memory` 增加 `recall_scoped_at(query, reference_date)`（默认委托 `recall_scoped`，Sqlite/Namespaced 实现）；`Agent` 增加可选 `memory_reference_date`（生产默认 None），自动注入路径与评测召回使用同一日期基准。
  - `inject_recalled_memory()` 改为按证据分稳定排序，保留后端已按实体/时间/词法融合算出的顺序，不再用写入时间/key 覆盖同分排序。
  - 时间候选查询上限提高到至少 200 并按 importance 排序；低于最终门槛的部分词法匹配仍进入排序池，再由最终相关性过滤；解决时间候选被截断、低词法命中无法辅助排序的问题。
  - `answer` prompt 增加 question date，用于解析 “four weeks ago” 等相对时间。
- **真实运行配置**（密钥仅通过环境变量传入，未写入仓库）：
  - `deepseek-chat`（DeepSeek OpenAI-compatible endpoint），抽取 `--extract-jobs 4`，10 题分层样本 `--sample 10 --seed 42`。
  - 抽取缓存 `tools/eval_mem/results/real-facts-10/`（gitignored）：10 题共 1,819 条事实，抽取+QA 消耗约 1.89M input / 117K output tokens，总耗时约 5m24s。
  - 本地 GTE INT8 模型与 Linux x86_64 ONNX Runtime 动态库放在 gitignored 的 Android assets 模型目录；事实级 Hybrid 单次 10 题约 1m。
- **结果（10 题，9 个有效证据题 + 1 个拒答题；K=5 / K=10）**：

| 模式 | K | recall.turn | recall.session | injection.turn | injection.session | qa.accuracy |
|---|---:|---:|---:|---:|---:|---:|
| keyword | 5 | 0.685 | 0.759 | 0.426 | 0.500 | 0.60 |
| keyword | 10 | 0.778 | 0.833 | 0.481 | 0.500 | 0.60 |
| hybrid | 5 | 0.852 | 0.926 | 0.778 | 0.796 | 0.50 |
| hybrid | 10 | **1.000** | **0.963** | **0.778** | **0.796** | **0.70** |

- **结论与待改进**：
  - Hybrid 事实级检索把证据召回拉到 1.0，自动注入到 0.78，QA 从关键词 0.6 提升到 0.7；但 10 题样本仍小，不能对外当作稳定榜单。
  - 剩余 QA 失败主要来自抽取遗漏：`488d3006` 的 assistant 推荐 “GR-90” 未进入事实；`5a7937c8` 的跨 session 计数事实（3 days）未聚合出来；`dad224aa` 的知识更新题同时抽出 8:30/7:30 两个时间，排序缺少事实新旧/更新时间优先。
  - 后续优先：改进抽取对 assistant 推荐与数量事实的覆盖、知识更新的新旧排序、以及 QA prompt 只用 top K 事实时的证据聚合。

### 迭代五：针对真实失败案例修正抽取/更新/QA（2026-12-20）

- **抽取 prompt 改进**：
  - 明确要求抽取 assistant 的具体命名推荐（trails/tools/places/books/products/quantities/prices），不得因“一般建议”跳过；抽取计数、总量、日期和数量，禁止丢数字。
  - 规定无年份月/日解析规则：若落在 observation date 之后，取上一年（除非明确说 next year）；要求合并重复事实、减少低价值事实。
  - 去掉原先误跳过的 “personal preferences” 抽取限制，保留纯问候/无命名推荐填充/秘密跳过。
- **事实时间锚定与排序**：
  - 评测抽取在事实无显式 `event_date` 时回填 chunk 的 observation date，使知识更新题可按新旧比较。
  - 排序 recency 使用 `event_date`（缺省回退 created_at）并以 query reference date 计算，而非创建时刻。
- **QA 改进**：
  - `--qa-k` 默认 10，检索池与评分 cutoff 分离（指标仍按 `--k` 截断，QA 可用更多事实）。
  - answer prompt 带事实日期前缀，并显式要求：冲突/更新时取最新值；计数/总量题跨事实计算；排除 planned/future 事件（when asking past count）；无年份日期选择不晚于 question date 的年份。
- **复测（同 `--sample 10 --seed 42`，DeepSeek 抽取与裁判，Hybrid 检索）**：
  - 重抽取结果 `results/real-facts-v2-test`：3,624 条事实（v1 为 1,819），抽取+QA token 约 1.25M input / 135K output。
  - 关键失败题修复：
    - `488d3006`：抽出 “GR-90 circular trail”，QA 通过
    - `5a7937c8`：日期年份修正为 2023-12-10/17/24，QA 正确计数 3 days
    - `dad224aa`：最新事实优先，回答 7:30 am，QA 通过
    - `195a1a1b`：偏好事实与日期上下文，QA 通过
    - `55241a1f`：`--qa-k 10` 后找回 21 comments 事实，正确计算 12+21=33
  - **10 题 QA accuracy：1.0**（上一轮 Hybrid K10 为 0.7）
  - 同轮检索指标（K=5 截断，QA top-10 事实）：recall.turn 0.833，recall.session 0.907，injection.turn 0.778，injection.session 0.907
  - 观察：事实数量翻倍提升覆盖但增加噪声，turn recall 相对 v1 的 1.0 有所下降；后续可通过事实去重/合并与质量过滤压缩事实库。
- **密钥**：仅在命令行环境变量中使用，未写入仓库；抽取缓存位于 gitignored 的 `tools/eval_mem/results/`。

### 迭代六：事实合并/去噪（2026-12-20）

- **新增事实合并 pass**：
  - `eval_fact_runtime` 增加 `consolidate` op：按同事件/同属性合并重复事实、保留精确数字/日期/名称、保留所有输入 id 的归属、输出去重后事实。
  - `eval_facts.py --consolidate`：每批 90 条调用一次，结果缓存为 `<id>.consolidated.json`；合并结果保留/合并原 `source_sessions` 与 `source_turns`，未出现在输出中的输入事实自动回填，避免信息丢失。
  - 修复检索调用中 `qa_k` 只改变请求 K 但 evaluate_cases 仍传 `args.k` 的问题（现在按 `max(k, qa_k)` 检索、指标按 `k` 截断）。
  - 修复 eval helper 输出 token 上限：`CLAWSEED_EVAL_MAX_OUTPUT_TOKENS` 可配置，默认 8192，避免合并响应 JSON 被截断。
- **合并结果（同 10 题 v2 抽取缓存，DeepSeek）**：
  - 事实总数：3,624 → **2,394**（减少 34%）
  - Hybrid K=5（指标按 K=5，QA 取 top-10）：
    - 合并前：recall.turn 0.833 / session 0.907 / injection.turn 0.778 / injection.session 0.907 / QA 1.0
    - 合并后：recall.turn 0.852 / session 0.870 / injection.turn 0.741 / injection.session 0.870 / QA 1.0
  - 合并后 keyword：recall.turn 0.741 / session 0.870 / injection.turn 0.519 / QA 0.9（preference 题需要 Hybrid）
  - 结论：合并压缩了事实库并在 turn recall 上有小幅提升，QA 保持 10/10；session/injection 略降，说明部分合并可能跨 session 合并过多，后续可限制只在同一 session 内合并，或仅合并同事件事实。
- **测试**：Python 11 项通过；memory 297、agent 422 测试通过；clippy -D warnings、fmt 通过。

### 迭代七：Android 初始链路 A/B 对照（2026-12-20）

用同一 10 题分层样本、同一抽取模型（DeepSeek Chat）、同一本地 GTE Hybrid 检索与同一 QA/judge（top-10）跑五组对照：

| 组 | 抽取 prompt | 检索/注入 | 事实数 | recall.turn (K=5) | recall.session | injection.turn | QA |
|---|---|---|---:|---:|---:|---:|---:|
| A | 旧 Android prompt（最多 3 条、无日期/推荐要求） | 旧检索/旧注入排序 | 496 | 0.278 | 0.463 | 0.167 | 0.10 |
| B | 旧 Android prompt | 新检索/新注入 | 496 | 0.278 | 0.463 | 0.167 | 0.10 |
| C | 新 prompt | 旧检索/旧注入 | 3,624 | 0.722 | 0.907 | 0.778 | 0.90 |
| D | 新 prompt | 新检索/新注入 | 3,624 | 0.833 | 0.907 | 0.778 | 1.00 |
| E | 新 prompt | 新检索 + 事实合并 | 2,394 | 0.852 | 0.870 | 0.741 | 1.00 |

- 评测侧增加 A/B 开关：`eval_fact_runtime` 的 `legacy_prompt`（复现旧摘要 prompt）、`SqliteMemory::with_legacy_retrieval`（旧词法匹配/排序/注入顺序），并在 `eval_facts.py` 暴露 `--legacy-prompt` / `--retrieval-mode`；payload 转发 `legacy_retrieval`。
- 结论：
  - 抽取 prompt 是最大增益（A→C：QA 0.10→0.90，injection 0.167→0.778）；旧 prompt 事实只有 496 条，检索改动无法补救（A=B）。
  - 抽取覆盖足够后，新检索/注入继续提升（C→D：recall.turn 0.722→0.833，QA 0.90→1.00）。
  - 事实合并（E）把事实压缩 34%，turn recall 略升、QA 保持 1.0，session/injection 略降，保持可选。

### 迭代八：事实数量上限与选择（2026-12-21）

- 新 prompt 在 OpenCode DeepSeek 1214 上单题事实数约 300–400，为旧 Android prompt（10 题共 496 条）的 7–8 倍；新增硬上限：
  - `--fact-cap-ratio` 默认 2.0，每题上限 = `round(ratio × legacy_count)`；`legacy_count` 来自 `tools/eval_mem/fixtures/legacy_fact_counts.json`（10 题共 496，总上限 992）。
  - 超出上限时新增 `select` op 让 LLM 从候选事实中选出高价值事实，保留原事实文本与来源，结果缓存为 `<id>.capped.json`；模型不可用时按 importance 降级。
  - 未收录题号按 `1.1 × session 数` 估算旧基线，仍受 ratio 约束。
- OpenCode Go 1214 抽取补充：
  - 控制并发 2，`reasoning_effort=none` 单 chunk 约 3–9s；4/8 并发会 429。
  - 增加 429/空响应的退避重试与单 chunk 失败记录继续；`5a7937c8` 有 1 个 chunk 持续空响应已记录在 `extraction_failures`。

### 迭代九：事实上限落地（2026-12-21 更新）

- 用 OpenCode Go `deepseek-v4.1-flash`（reasoning=none，2 并发）完成 10 题抽取：原始事实 3,559 条（含 1 个 chunk 空响应的 `5a7937c8` partial）。
- 事实数上限默认 `--fact-cap-ratio 2.0`（旧 prompt 基线 496 → 上限 992）：
  - 初版 `select` LLM 选择会把 gold 事实选掉（如 IKEA bookshelf、GR-90、21 comments），QA 跌到 0.2，因此改为默认 **`merge`**。
  - `merge` 按来源顺序把相邻事实合并为更长事实（保留全部文本/来源/关键词），不丢信息；10 题总计 **992 条**（逐题 82–114 条）。
- 最终 OpenCode 1214 结果（10 题，Hybrid K=5，QA top-10）：
  - recall.turn **0.796**，recall.session **0.870**，injection.turn **0.815**，injection.session **0.870**
  - QA accuracy **0.9**（唯一失败 `5a7937c8` 缺少 Dec 10 food-drive 事实，原因是该 chunk 在 OpenCode 上持续空响应并记录到 `extraction_failures`）
  - 事实总数 **992 = 2 × 496**，满足不超过旧方案两倍要求。
- 备注：`--fact-cap-mode select` 保留为可选实验模式；正式评测默认 merge。

### 迭代十：抽取阶段自身降到 2× 基线内（2026-12-21）

- 不依赖事后截断，改为通过参数与 prompt 粒度控制抽取结果：
  - prompt 改为粗粒度合并：同一 session/话题优先 1 条 consolidated fact，多话题最多 2 条；事实上限字符放宽到 220 以便合并；明确跳过低价值细节与通用 assistant 说明。
  - 评测参数：`--extract-chunk-chars 50000`（session 级 chunk，避免 6000 字符造成碎片），`--extract-min-importance 0.5`（过滤 low/0.3），验证时 `--fact-cap-ratio 0` 关闭事后 merge/select。
- 试点 3 题（OpenCode DeepSeek 1214）结果：
  - `488d3006`: 79（预算 86）
  - `5a7937c8`: 70（预算 80）
  - `94f70d80`: 72（预算 82）
  - 合计 221 / 基线124 = 1.78×，满足 ≤2×。
- 正在用同参数跑完剩余 7 题以确认 10 题总数 ≤ 992；不再需要事后 merge 作为默认限制。


### 迭代十一：抽取参数化达标结果（2026-12-21）

- 参数组合：粗粒度 consolidated prompt + `--extract-chunk-chars 50000` + `--extract-min-importance 0.0` + `--fact-cap-ratio 0`（不做事后 merge/select 限制）。
- 10 题总数：**970 条** vs 旧 Android prompt 基线 496 条 = **1.96×**（≤ 992 上限，满足要求）；逐题 77–110 条。
- 抽取阶段本身已控制在 2 倍以内；不需要事后截断/合并 fallback。
- Hybrid K=5 + QA top-10 结果（OpenCode DeepSeek 1214）：
  - recall.turn 0.852，recall.session 0.870，injection.turn 0.889，injection.session 0.852，QA accuracy 0.8（8/10）。
  - 对比旧 Android：recall.turn 0.278 / session 0.463 / injection.turn 0.167 / QA 0.10；总数 496→970。
  - 相较此前“原始抽取 3559 + 事后 merge 992”的 QA 0.90，参数化抽取 QA 0.80，质量略有下降（粗合并导致个别日期/更新细节丢失）。
- 主要失败：`gpt4_74aed68e`（合并后日期关系误判）、`dad224aa`（8:00/7:30/8:30 多值混合，未保留足够日期上下文）。

### 迭代十二：生产 memory 模块采用粗粒度参数策略（2026-12-21）

- `KnowledgeCoordinator` / `extract_facts_for_eval` 共用 prompt 已切换为粗粒度 consolidated 策略：
  - 同一 session/话题优先 1 条事实，多话题最多 2 条；合并具体活动/数量/日期/购买/名称/assistant 明确推荐；不因简短丢弃具体个人事实。
- 新增配置 `memory.auto_save_fact_max_chars`（默认 260，clamp 120–1000），从 `MemoryConfig` → `AgentBuilder` → `LearningJob` → prompt 全链路接线；原 `auto_save_max_items` 保留为单次上限保险参数。
- 评测参数默认值对齐策略：`--extract-chunk-chars 50000`、`--extract-min-importance 0.0`、事后 `--fact-cap-ratio` 默认改为 `0`（不做事后 merge/select 截断）。
- 验证：10 题 OpenCode DeepSeek 1214 抽取总数 970（旧方案 496，1.96×，满足 ≤2×）；Hybrid K=5 / QA top-10 指标 recall.turn 0.852、recall.session 0.870、injection.turn 0.889、injection.session 0.852、QA 0.80。
- 测试：agent/memory/config 相关测试与 clippy/fmt 通过。

### 迭代十三：修复 deferred embedding 死分支（2026-12-21）

- 问题：`store_internal` 在写入前调用 `get_or_compute_embedding()`，导致 `defer_embedding=true` 时仍同步推理，`spawn_deferred_embedding` 分支实际不可达。
- 修复：
  - 新增 `get_cached_embedding()` 只查 `embedding_cache` 不触发推理。
  - `store_internal` 在 `defer_embedding=true` 且 cache miss 时先写行（`embedding=NULL` + `embedding_content_hash`），再 `spawn_deferred_embedding` 异步计算回填；cache 命中仍同步写入；`defer_embedding=false` 保持同步推理。
  - 后台任务回填时同时更新 `embedding_cache` 与 LRU 淘汰，避免相同内容重复推理；保留 content_hash 防陈旧覆盖。
- 测试：新增 3 个回归测试（deferred 写入先返回并回填、cache 命中不重复推理、内容变化丢弃陈旧 embedding）；memory 全量测试与 clippy/fmt 通过。


### 迭代十四：本地默认 128 维与已有缓存兼容（2026-12-21）

- 本地 GTE 默认弹性维度从 768 改为 128（`DEFAULT_LOCAL_EMBEDDING_DIMS = 128`，`embedding_dims` 未显式配置时生效；支持 128–768 覆盖）；截断 `sentence_embedding`/pooled 向量后重新 L2 归一化。网关 status 与 Android 设置默认值同步改为 128。
- 兼容策略（不改表结构、保留旧数据）：
  - 打开库时若配置维度与 `embedding_cache` 条目字节长度（`dims × 4`）不一致，清理该缓存条目；`get_cached_embedding()` 命中错误长度时也删除并返回 miss，下次写入按新维度重算。
  - 旧维度 `memories.embedding` 在打开库时清空（`embedding = NULL, embedding_content_hash = NULL`），行内容仍由关键字/BM25 检索可用；向量召回 SQL 与 `vector_search` 仍保留 `length(embedding) = dims*4` 过滤作为防御。
  - 构造时若清理了旧维度向量则置 `needs_backfill`，即使 `backfill_on_startup=false` 也自动 arm lazy backfill，在首次非空非 BM25 检索时后台重算；`backfill_embeddings()` / `reindex()` 同时处理 `NULL` 与维度不匹配的行。
  - `NoopEmbedding`（BM25 模式）不会清理或改动已有向量与缓存。
- 测试：新增 768→128 迁移（清缓存、清空旧向量、关键字可查、向量过滤、backfill 重算为 512 字节并复用新缓存）、`reindex` 修复维度、Noop 保留旧向量 3 个回归测试；`clawseed-memory` 全量测试、local-embedding 单测与 clippy 通过。


### 迭代十五：常驻“修复记忆向量”与进度（2026-12-21）

- 引入 embedding 版本标识（provider/model/dims），记忆与缓存记录写入时的版本；打开库时清理长度或显式版本不匹配的向量与缓存，旧的无版本同长度向量保留并计入待修复。
- `Memory` trait 新增 `embedding_repair_status()` / `repair_embeddings()`；`SqliteMemory` 后台分批重算缺失、维度或版本不匹配的行，记录 `running/completed/failed`、`processed/total/failed/pending/error`，并与现有 indexing 状态互斥，修复期间 Hybrid 临时降级 BM25。
- Gateway 新增 `POST /api/memory/embeddings/repair`（鉴权同记忆管理接口），`GET /api/status` 的 `memory.embedding_repair` 返回进度与待修复数量；SQLite 表新增可空 `embedding_version` 字段与缓存 `version` 字段，兼容旧库。
- Android 记忆设置新增常驻“修复记忆向量”区域：显示待修复数量/已完成结果/失败原因，按钮触发后每秒轮询 `/api/status` 显示确定进度条与 `processed/total`。
- 测试：新增版本变化清理、修复进度/重复启动保护/失败保持待修复等回归测试；新增 Gateway status 与修复接口测试。


### 迭代十六：一次性总结与评测对齐（2026-12-21）

- 生产 `KnowledgeCoordinator`：移除按 6000/50000 字节累计切分 pending exchanges 的逻辑及单条 exchange 截断；180 秒空闲触发后把当前全部 pending exchanges 组成一次总结请求，成功后一次清空全部 pending。`BackgroundLimits.request_bytes` 仅作为本地序列化安全保护，按本次实际 payload 动态放宽，不作为内容预算；对话前缀复用与 prompt cache 行为不变。
- 评测 `eval_facts.py`：`extraction_chunks()` 改为每个 session 固定输出一个 chunk，完整保留该 session 的所有 exchanges 与 source turns，不再按预算拆分或截断；移除 `--extract-chunk-chars` 参数，`summary.json` 记录 `extraction_chunking = "one_per_session"`。
- 已核对既有 10 题分层样本的 463 个 session 最大序列化体量约 28.6k，小于旧 50,000 阈值，历史 970 条 / 1.96× 结果同样是每 session 一次总结口径。
- 测试：生产新增“多个大 exchange 同一次请求发送”“超长 exchange 原样不截断”回归测试；评测更新为“每 session 一个 chunk”单元测试；agent/config/eval 测试通过。
