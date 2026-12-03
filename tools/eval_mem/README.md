# ClawSeed 记忆召回评测

在仓库根目录运行。依赖项目 Rust 工具链、Python 3.8+、Bash、curl 和 sha256sum。首次运行自动下载约 277 MB 的 LongMemEval-S cleaned 数据，校验 SHA-256，并用 Cargo.lock 构建本地 runtime。以后复用已校验的数据和构建缓存。

```sh
python3 tools/eval_mem/eval.py --limit 10
python3 tools/eval_mem/eval.py --jobs 8 --k 5
python3 tools/eval_mem/eval.py --suite zh
python3 -m unittest discover -s tools/eval_mem
```

`--limit` 取数据集前 N 题，仅供快速检查。默认跑全部 500 题，K=5，同时处理 2 题。只下载数据可运行 `tools/eval_mem/download.sh`。[数据集](https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned) · [官方标注说明](https://github.com/xiaowu0162/LongMemEval#-dataset-format)

## Runtime 路径

每题使用独立的临时工作区和 SQLite 库。按历史顺序把每条发言写为一个 Core 条目，正文带原始日期、角色和文本。条目键为从零开始的“会话序号/发言序号”。证据标签和官方会话 ID 仅用于评分。SQLite 自身记录本次写入时间。

- `recall` 来自真实的 `SqliteMemory::recall_scoped`，跨该题所有会话检索前 K 条 Core 记忆。
- `injection` 运行一次真实的 `Agent::turn`，读取本轮用户消息的动态记忆区块。Agent 自行扩大候选集、过滤和排序，两条路径分别取前 K 条。
- 基线使用无 embedding 的 SQLite 检索。聊天 provider 在本地返回固定文本。该设计衡量给定已写入记忆的检索质量和动态注入效果，记忆抽取与最终问答准确率另外评估。

## 结果与指标

每次运行产生独立的 `results/<suite>-<运行时间>/`。`questions.jsonl` 含题号、问题、标准证据、两条路径的排序结果和逐题得分。`summary.json` 在成功完成后写入，按总体和题型给出均值与分母。

| 字段 | 计算方式 |
|---|---|
| turn.recall | 前 K 条中命中的标注发言数 / 本题标注发言数，按题平均 |
| turn.complete | 找齐全部标注发言的题目比例；证据多于 K 条时本题得 0 |
| session.recall、session.complete | 将前 K 条发言映射到会话并去重，以官方证据会话为目标计算同样的两项指标 |
| injection.false_positive | 标为无需记忆的中文用例中，动态注入了任意记忆的比例 |

LongMemEval 的 30 道拒答题保留逐题结果，从证据召回指标分母中排除。中文用例只用于回归检查。指标中的 `n` 表示实际参与该项计算的题数。调整 K 后需用相同 K 的基线比较。

## 混合召回对照

运行 `python3 tools/eval_mem/eval.py --hybrid` 使用 Android assets 中的 gte-multilingual-base INT8 权重和 tokenizer。评测直接调用 ClawSeed 的 LocalOnnxEmbedding，使用 Hybrid 模式和默认 RRF(k=60)。每题验证存储的向量数量、维度和查询向量。Linux 主机需要与项目 ort 绑定兼容的 libonnxruntime.so，可通过 ORT_DYLIB_PATH 指定。模型文件直接从仓库读取。

## 总结后记忆的召回

在仓库根目录运行以下命令。ORT_DYLIB_PATH 应指向当前主机兼容的 ONNX Runtime 1.24 动态库。

```sh
mkdir -p tools/eval_mem/data
curl -fsSL https://raw.githubusercontent.com/snap-research/locomo/main/data/locomo10.json -o tools/eval_mem/data/locomo10.json
python3 tools/eval_mem/locomo.py
```

脚本校验 LoCoMo 文件哈希，读取 conv-26 和 conv-30 的全部 observation 正文。每种模式为每段对话建库一次，连续查询 25 次。两条路径均直接调用 recall_scoped，K=5。locomo_gold.json 固定选题和经核对的证据组，每组代表回答所需的一项事实，组内任一摘要命中即可。空组列表表示摘要未保留完整答案，该题仍测试延迟。Recall@1 取这次排序的首条，Recall@5 取全部五条，两者均按题平均事实覆盖率。P50/P95 使用 50 次查询的最近秩分位数，涵盖查询向量生成和 SQLite 检索。模型加载、建库及 Agent 提示词注入均在计时范围之外。结果写入 results/locomo-*/。
