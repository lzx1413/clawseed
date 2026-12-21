# ClawSeed 记忆召回评测

在仓库根目录运行。依赖项目 Rust 工具链、Python 3.8+、Bash、curl 和 sha256sum。首次运行自动下载约 277 MB 的 LongMemEval-S cleaned 数据，校验 SHA-256，并用 Cargo.lock 构建本地 runtime。以后复用已校验的数据和构建缓存。

## 分层运行（推荐）

全量 500 题约 24.7 万条发言、2.45 亿字符；Hybrid 还要逐条生成 embedding，端到端模式还需 LLM token，因此日常只跑 L0/L1：

```sh
# L0：中文回归 + 固定分层 20 题（keyword，CI/快速检查）
python3 tools/eval_mem/eval.py --suite zh
python3 tools/eval_mem/eval.py --sample 20 --jobs 2

# L1：固定分层 50 题（keyword / hybrid）
python3 tools/eval_mem/eval.py --sample 50 --jobs 2
python3 tools/eval_mem/eval.py --sample 50 --jobs 2 --hybrid

# 信号消融（0 关闭对应信号）
python3 tools/eval_mem/eval.py --sample 50 --jobs 2 \
  --entity-weight 0 --temporal-weight 0 --recency-weight 0

# L2：全量 500 题，仅发布前或夜间运行
python3 tools/eval_mem/eval.py --jobs 4
```

`--sample N` 按 `question_type` 与拒答题分层，用 `--seed`（默认 42）计算确定性的题号选择；题号列表写入 `summary.json` 的 `sampled_ids`，相同数据与 seed 可复现。`--limit N` 仍保留，取文件前 N 题，仅供快速冒烟，不代表整体分布。[数据集](https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned) · [官方标注说明](https://github.com/xiaowu0162/LongMemEval#-dataset-format)

`--jobs` 个 worker 以 `--batch` 模式复用已加载的 embedding 模型；每批最多 `jobs * 4` 题，每题仍使用独立临时工作区和 SQLite 库。`--entity-weight`、`--temporal-weight`、`--recency-weight` 可覆盖检索排序权重（0 表示关闭），用于消融；覆盖值写入 `summary.json` 的 `signal_weights`。原始 turn 级 Hybrid 需要为每题数百条长发言逐条推理，耗时很长；模型文件缺失时桌面端会尝试自动下载（需要可用的网络与 ONNX Runtime 动态库），也可手动放入 `clients/android/app/src/main/assets/models/gte-multilingual-base/`。只下载数据可运行 `tools/eval_mem/download.sh`。单测：`python3 -m unittest discover -s tools/eval_mem`。

## Runtime 路径

每题使用独立的临时工作区和 SQLite 库。按历史顺序把每条发言写为一个 Core 条目，正文带原始日期、角色和文本。条目键为从零开始的“会话序号/发言序号”。证据标签和官方会话 ID 仅用于评分。SQLite 自身记录本次写入时间。LongMemEval 的 `question_date` 作为 `reference_date` 传给 `recall_scoped_at`，用于解析查询中的相对时间表达。

- `recall` 来自真实的 `SqliteMemory::recall_scoped_at`，跨该题所有会话检索前 K 条 Core 记忆。
- `injection` 运行一次真实的 `Agent::turn`，读取本轮用户消息的动态记忆区块。Agent 自行扩大候选集、过滤和排序，两条路径分别取前 K 条。
- 基线使用 SQLite 检索。聊天 provider 在本地返回固定文本。该设计衡量给定已写入记忆的检索质量和动态注入效果，记忆抽取与最终问答准确率另外评估。

## 结果与指标

每次运行产生独立的 `results/<suite>-<运行时间>/`。`questions.jsonl` 含题号、问题、标准证据、两条路径的排序结果和逐题得分。`summary.json` 在成功完成后写入，按总体和题型给出均值与分母，并记录 `sample`、`seed`、`sampled_ids` 与 `embedding_model`。

| 字段 | 计算方式 |
|---|---|
| turn.recall、turn.complete | 前 K 条命中的标注发言 / 全部标注发言；是否找齐全部标注发言 |
| turn.recall@1 / @5、turn.complete@1 / @5 | 按排序前 1 条或前 5 条截断后的同样指标 |
| session.recall、session.complete（及 @1/@5） | 将前 K 条发言映射到会话并去重，以官方证据会话为目标计算同样的指标 |
| injection.false_positive | 标为无需记忆的中文用例中，动态注入了任意记忆的比例 |

LongMemEval 的 30 道拒答题保留逐题结果，从证据召回指标分母中排除。中文用例只用于回归检查。指标中的 `n` 表示实际参与该项计算的题数。调整 K 后需用相同 K 的基线比较。

## 混合召回对照

运行 `--hybrid` 使用 Android assets 中的 gte-multilingual-base INT8 权重和 tokenizer。评测直接调用 ClawSeed 的 LocalOnnxEmbedding，使用 Hybrid 模式和默认 RRF(k=60)，弹性向量默认 128 维（`--embedding-dims 128`，支持 128–768）。`summary.json` 会记录 `embedding_model` 与 `embedding_dims`。每题验证存储的向量数量、维度和查询向量。Linux 主机需要与项目 ort 绑定兼容的 libonnxruntime.so，可通过 ORT_DYLIB_PATH 指定。模型文件直接从仓库读取。

## 总结后记忆的召回

在仓库根目录运行以下命令。ORT_DYLIB_PATH 应指向当前主机兼容的 ONNX Runtime 1.24 动态库。

```sh
mkdir -p tools/eval_mem/data
curl -fsSL https://raw.githubusercontent.com/snap-research/locomo/main/data/locomo10.json -o tools/eval_mem/data/locomo10.json
python3 tools/eval_mem/locomo.py
```

脚本校验 LoCoMo 文件哈希，读取 conv-26 和 conv-30 的全部 observation 正文。每种模式为每段对话建库一次，连续查询 25 次。两条路径均直接调用 `recall_scoped`，K=5。locomo_gold.json 固定选题和经核对的证据组，每组代表回答所需的一项事实，组内任一摘要命中即可。空组列表表示摘要未保留完整答案，该题仍测试延迟。Recall@1 取这次排序的首条，Recall@5 取全部五条，两者均按题平均事实覆盖率。P50/P95 使用 50 次查询的最近秩分位数，涵盖查询向量生成和 SQLite 检索。模型加载、建库及 Agent 提示词注入均在计时范围之外。结果写入 results/locomo-*/。

## 事实级端到端评测

事实级评测把原始对话先用生产空闲摘要 prompt 抽取为事实，再在事实库上检索与问答：

```sh
# 中文小用例（内置自抽取 pilot 事实）
python3 tools/eval_mem/eval_facts.py --suite zh

# 单个 LongMemEval 题的 pilot 事实（fixtures/facts/longmemeval-s/eac54add.json）
python3 tools/eval_mem/eval_facts.py --suite longmemeval-s --ids eac54add

# 实时抽取 + Hybrid 128 维检索 + 问答/裁判（需要 provider key，见下）
python3 tools/eval_mem/eval_facts.py --suite longmemeval-s --sample 10 --seed 42 \
  --extract --hybrid --embedding-dims 128 --qa --k 5 --qa-k 10 --max-tokens 500000
```

- 事实缓存位于 `--facts-dir`（默认 `tools/eval_mem/fixtures/facts/<suite>/<question-id>.json`）；`--extract` 只补缺失题目并复用已有缓存。
- 抽取调用 `eval_fact_runtime` 的 `extract` op，复用 `clawseed-agent` 的生产摘要 prompt/解析（`extract_facts_for_eval`）。
- `--qa` 把检索得到的 top-K 事实交给 `answer` op 生成答案，再用 `judge` op 与标准答案比对，输出 `qa.accuracy`。`--max-tokens` 对抽取+回答+裁判累计 token 设置硬上限。
- 指标：`recall/injection.session.recall|complete` 与 `recall/injection.turn.recall|complete`（按事实记录的 `source_sessions` / `source_turns` 映射到证据），以及可选 `qa.accuracy`。
- 事实级数据量远小于原始 turn，适合后续跑 `--hybrid` 本地 embedding。

Provider 配置放在环境变量（不要提交密钥）：

```sh
export CLAWSEED_EVAL_API_KEY=...
export CLAWSEED_EVAL_BASE_URL=https://api.deepseek.com   # OpenAI-compatible base URL
export CLAWSEED_EVAL_MODEL=deepseek-chat
export CLAWSEED_EVAL_JUDGE_MODEL=deepseek-chat            # 可省略
# 可选：CLAWSEED_EVAL_PROVIDER / CLAWSEED_EVAL_WIRE_API / CLAWSEED_EVAL_MAX_TOKENS
```

未设置 `CLAWSEED_EVAL_*` 时，`eval_fact_runtime` 会读取常规 `~/.clawseed/clawseed.toml` 的 provider/model 配置。当前 `fixtures/facts/longmemeval-s/eac54add.json` 与 `fixtures/facts/zh/*.json` 是会话内模型自抽取的离线 pilot，用于验证流程，不代表正式 LLM 抽取结果。

### 事实合并/去噪（`--consolidate`）

```sh
python3 tools/eval_mem/eval_facts.py --suite longmemeval-s --sample 10 --seed 42 \
  --facts-dir path/to/facts --consolidate --hybrid --qa --k 5
```

- 对抽取事实做 LLM 合并/去重（每批 90 条，结果缓存为同目录 `<id>.consolidated.json`），合并同事件/同属性的重复表述，保留来源 `source_sessions/source_turns` 并回填未覆盖事实。
- `--extract --consolidate --qa` 可以顺序完成：抽取 → 合并 → 检索 → 回答 → 裁判。
- 合并会改变事实文本与数量，建议与未合并缓存分开比较。

### A/B 开关

`eval_facts.py` 支持复现旧 Android 链路的对照实验：

- `--legacy-prompt`：抽取时使用升级前的空闲摘要 prompt（最多 3 条、无日期锚定、无 assistant 具体推荐/计数要求）
- `--retrieval-mode legacy`：检索时关闭新信号（实体/时间/recency）、词形归一、扩展停用词、IDF/BM25 融合，并恢复旧注入排序
- `--consolidate`：抽取后做 LLM 事实合并/去重（缓存为 `<id>.consolidated.json`）

`summary.json` 会记录 `legacy_prompt`、`retrieval_mode`、`consolidated`、`qa_k`、`signal_weights`，以及 `sample`、`seed`、`sampled_ids`、`embedding_dims`、`extraction_chunking`、`extract_min_importance`、`total_facts`，便于复现和区分实验组。旧 prompt 的抽取缓存应与新 prompt 分目录存放（例如 `--facts-dir results/real-facts-legacy`）；更换抽取参数时也应使用独立的 `--facts-dir`。

### 事实数量上限（默认 2× 旧方案）

`eval_facts.py` 的事后事实上限默认关闭（`--fact-cap-ratio` 默认 `0`）；抽取数量由抽取参数控制：默认粗粒度 consolidated prompt、每个 session 只发送一次完整的总结请求、`--extract-min-importance 0.0`。需要额外硬上限时可显式设置 `--fact-cap-ratio 2.0`（每题上限 `round(ratio × legacy_count)`）。`legacy_count` 来自 `fixtures/legacy_fact_counts.json`（旧 Android prompt 在 10 题 pilot 上抽出的事实数，合计 496，因此 10 题总上限 992）；未收录的题号按 `1.1 × session 数` 估算基线，同样受上限约束。

默认使用 **`--fact-cap-mode merge`**：按来源顺序把相邻事实合并成更长的事实条目（保留全部原文、来源与关键词），合并结果缓存为 `<id>.capped-merge.json`（有 `--consolidate` 则为 `<id>.consolidated.capped-merge.json`）。也支持 `--fact-cap-mode select`：调用 `eval_fact_runtime` 的 `select` op 让 LLM 选出高价值事实（结果缓存为 `<id>.capped-select.json`），但会丢弃部分事实，质量风险更高。`summary.json` 会记录 `fact_cap_ratio` 与 `fact_cap_mode`。

### 最新基准结果（10 题分层样本，seed 42）

口径：`--suite longmemeval-s --sample 10 --seed 42`，粗粒度 consolidated prompt，每个 session 只总结一次，`--extract-min-importance 0.0`，`--fact-cap-ratio 0`，Hybrid K=5、QA top-10。抽取阶段事实总数 **970**，对比旧 Android prompt 基线 **496**（1.96×，≤2× 上限）。已核对这 10 题的 463 个 session 最大序列化体量约 28.6k，均小于旧实现 50,000 的切块阈值，因此历史 970 条结果也是每 session 一次总结。

| 检索维度 | recall.turn | recall.session | injection.turn | injection.session | QA |
|---|---:|---:|---:|---:|---:|
| 768 维基线 | 0.852 | 0.870 | 0.889 | 0.852 | 0.80 |
| 128 维（当前默认） | 0.852 | 0.870 | 1.000 | 0.963 | 0.70 |

说明：两次运行使用相同 970 条事实与同一 QA/judge 模型；128 维的一项 QA 差异来自回答模型对同一组 top-5 事实的答题失误。完整逐迭代记录见 `docs/plan/memory-upgrade-plan.md`。

### 抽取数量控制参数（不直接截断输出）

新 prompt 默认按“粗粒度”抽取：同一 session/话题优先合并为 1 条事实，仅在不同高价值话题时拆成 2 条。评测默认参数：

- 每个 session 一次性把全部 exchanges 放入一次总结请求，不再按字符/字节拆分，也不截断单条 exchange（与生产 `KnowledgeCoordinator` 对齐）
- `--extract-min-importance 0.0`：默认保留全部重要性级别；需要过滤低价值事实时可设为 `0.5`
- `--extract-jobs 2`：默认抽取并发为 2，避免兼容端点限流（429）
- `--embedding-dims 128`：Hybrid 事实检索默认 128 维，可用 `128–768` 覆盖
- 设 `--fact-cap-ratio 0`（默认）可关闭事后 merge/select，验证抽取阶段本身是否落在 2× 基线内
