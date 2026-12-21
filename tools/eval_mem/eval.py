"""Run ClawSeed against LongMemEval-S or the bundled Chinese regression cases."""
import argparse
import hashlib
import json
import subprocess
import sys
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from itertools import islice
from pathlib import Path
from statistics import mean

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
DATA = HERE / "data/longmemeval_s_cleaned.json"


def read_array(path):
    # Each official record is one indented object. Buffer one question at a time.
    with path.open() as src:
        if next(src).strip() != "[":
            raise ValueError("Expected the official LongMemEval JSON array")
        lines = []
        for line in src:
            if line.strip() == "]" and not lines:
                return
            lines.append(line)
            if line.rstrip() in ("    },", "    }"):
                yield json.loads("".join(lines).rstrip().rstrip(","))
                lines.clear()
    raise ValueError("Incomplete LongMemEval array")


def convert(row):
    history, gold = [], []
    for s, (date, turns) in enumerate(zip(row["haystack_dates"], row["haystack_sessions"])):
        history.append([f"{date} {t['role']}: {t['content']}" for t in turns])
        gold.extend(f"{s}/{i}" for i, t in enumerate(turns) if t.get("has_answer"))
    gold_sessions = [str(i) for i, sid in enumerate(row["haystack_session_ids"])
                     if sid in row["answer_session_ids"]]
    return dict(id=row["question_id"], type=row["question_type"], query=row["question"],
                reference_date=row.get("question_date"), answer=row.get("answer"),
                history=history, gold=gold, gold_sessions=gold_sessions,
                abstention=row["question_id"].endswith("_abs"))


def _question_group(row):
    if str(row["question_id"]).endswith("_abs"):
        return "abstention"
    return row["question_type"]


DEFAULT_EMBEDDING_DIMS = 128


def effective_embedding_dims(hybrid, dims):
    """Resolve and validate the local GTE elastic dimension for a run."""
    if not hybrid:
        if dims is not None:
            raise ValueError("--embedding-dims requires --hybrid")
        return None
    value = DEFAULT_EMBEDDING_DIMS if dims is None else dims
    if not 128 <= value <= 768:
        raise ValueError("--embedding-dims must be between 128 and 768")
    return value


def stratified_ids(path, count, seed):
    """Pick a deterministic proportional sample across question types."""
    groups = defaultdict(list)
    for row in read_array(path):
        qid = str(row["question_id"])
        digest = hashlib.sha256(f"{seed}:{qid}".encode()).hexdigest()
        groups[_question_group(row)].append((digest, qid))
    total = sum(len(items) for items in groups.values())
    if count >= total:
        return [qid for items in groups.values() for _, qid in sorted(items)]
    quotas = {}
    remainders = []
    for group, items in groups.items():
        base = count * len(items) // total
        quotas[group] = base
        remainders.append((count * len(items) % total, group))
    left = count - sum(quotas.values())
    for _, group in sorted(remainders, key=lambda pair: (-pair[0], pair[1]))[:left]:
        quotas[group] += 1
    selected = []
    for group in sorted(groups):
        items = sorted(groups[group])
        selected.extend(qid for _, qid in items[:quotas[group]])
    return selected


def build(hybrid=False):
    proc = subprocess.run(["cargo", "build", "--locked", "-p", "clawseed-agent", "--example",
                           "eval_mem_runtime", "--message-format=json-render-diagnostics"]
                          + (["--features", "local-embedding"] if hybrid else []),
                          cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True)
    for line in proc.stdout.splitlines():
        item = json.loads(line)
        if item.get("target", {}).get("name") == "eval_mem_runtime" and item.get("executable"):
            return item["executable"]
    raise RuntimeError("Cargo did not report the runtime executable")


def _units(keys):
    return set(keys), {key.split("/")[0] for key in keys}


def score(case, ranked):
    metrics = {}
    for stage, keys in ranked.items():
        turns, sessions = _units(keys)
        gold = set(case.get("gold", []))
        gold_sessions = set(case.get("gold_sessions", [key.split("/")[0] for key in gold]))
        if case.get("abstention"):
            continue
        for unit, expected, found in (("turn", gold, turns), ("session", gold_sessions, sessions)):
            if not expected:
                continue
            metrics[f"{stage}.{unit}.recall"] = len(expected & found) / len(expected)
            metrics[f"{stage}.{unit}.complete"] = int(expected <= found)
            for cut in (1, 5):
                part_turns, part_sessions = _units(keys[:cut])
                part = part_turns if unit == "turn" else part_sessions
                metrics[f"{stage}.{unit}.recall@{cut}"] = len(expected & part) / len(expected)
                metrics[f"{stage}.{unit}.complete@{cut}"] = int(expected <= part)
    if case.get("negative"):
        metrics["injection.false_positive"] = int(bool(ranked["injection"]))
    return metrics


def evaluate_chunk(binary, cases, k, model_dir, weights=None, embedding_dims=None):
    payload = []
    for case in cases:
        item = {key: case[key] for key in ("query", "queries", "history", "facts", "reference_date", "legacy_retrieval", "embedding_dims") if key in case}
        item["k"] = k
        if model_dir:
            item["model_dir"] = str(model_dir)
        if weights:
            item.update({key: value for key, value in weights.items() if value is not None})
        if embedding_dims is not None:
            item["embedding_dims"] = embedding_dims
        payload.append(json.dumps(item))
    proc = subprocess.run([binary, "--batch"], input="\n".join(payload) + "\n",
                          text=True, capture_output=True)
    if proc.returncode:
        raise RuntimeError(proc.stderr)
    lines = [line for line in proc.stdout.splitlines() if line.strip()]
    if len(lines) != len(cases):
        raise RuntimeError(f"expected {len(cases)} results, got {len(lines)}: {proc.stderr}")
    rows = []
    for case, line in zip(cases, lines):
        ranked = json.loads(line)
        row = {key: value for key, value in case.items() if key != "history"}
        rows.append(dict(row, ranked=ranked, metrics=score(case, ranked)))
    return rows


def evaluate_cases(binary, cases, k, model_dir, jobs, weights=None, embedding_dims=None):
    results = [None] * len(cases)
    chunks = [cases[index::jobs] for index in range(jobs) if cases[index::jobs]]
    with ThreadPoolExecutor(max_workers=len(chunks)) as pool:
        parts = list(
            pool.map(
                lambda chunk: evaluate_chunk(
                    binary, chunk, k, model_dir, weights, embedding_dims
                ),
                chunks,
            )
        )
    for offset, chunk_rows in enumerate(parts):
        for position, row in enumerate(chunk_rows):
            results[offset + position * jobs] = row
    return results


def positive(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("expected a positive integer")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", choices=["longmemeval-s", "zh"], default="longmemeval-s")
    size = parser.add_mutually_exclusive_group()
    size.add_argument("--limit", type=positive)
    size.add_argument("--sample", type=positive,
                      help="Deterministic stratified sample of LongMemEval-S")
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--k", type=positive, default=5)
    parser.add_argument("--jobs", type=positive, default=2)
    parser.add_argument("--hybrid", action="store_true", help="Use the bundled Android GTE INT8 model")
    parser.add_argument("--embedding-dims", type=int, default=None,
                        help="Elastic dense dimension for local GTE, 128-768 (default 128)")
    parser.add_argument("--entity-weight", type=float, default=None,
                        help="Override entity boost weight (0 disables)")
    parser.add_argument("--temporal-weight", type=float, default=None,
                        help="Override temporal boost weight (0 disables)")
    parser.add_argument("--recency-weight", type=float, default=None,
                        help="Override recency boost weight (0 disables)")
    args = parser.parse_args()
    try:
        embedding_dims = effective_embedding_dims(args.hybrid, args.embedding_dims)
    except ValueError as error:
        parser.error(str(error))
    weights = {
        "entity_boost_weight": args.entity_weight,
        "temporal_boost_weight": args.temporal_weight,
        "recency_boost_weight": args.recency_weight,
    }
    model_dir = ROOT / "clients/android/app/src/main/assets/models/gte-multilingual-base" if args.hybrid else None
    sampled_ids = None
    if args.suite == "zh":
        if args.sample:
            parser.error("--sample applies only to longmemeval-s")
        cases = iter(json.loads((HERE / "zh.json").read_text()))
    else:
        subprocess.run([HERE / "download.sh"], check=True)
        if args.sample:
            sampled_ids = stratified_ids(DATA, args.sample, args.seed)
            selected = set(sampled_ids)
            cases = (convert(row) for row in read_array(DATA) if row["question_id"] in selected)
        else:
            cases = map(convert, read_array(DATA))
    binary = build(args.hybrid)
    out = HERE / "results" / (args.suite + "-" + datetime.now().strftime("%Y%m%d-%H%M%S-%f"))
    out.mkdir(parents=True)
    print(out, flush=True)
    values = defaultdict(lambda: defaultdict(list))
    count = 0
    chunk_size = args.jobs * 4
    with (out / "questions.jsonl").open("w") as log:
        cases = islice(cases, args.limit) if args.limit else cases
        while batch := list(islice(cases, chunk_size)):
            for row in evaluate_cases(
                binary, batch, args.k, model_dir, args.jobs, weights,
                embedding_dims=embedding_dims,
            ):
                print(json.dumps(row, ensure_ascii=False), file=log, flush=True)
                group = "abstention" if row.get("abstention") else row.get("type", "zh")
                for key, value in row["metrics"].items():
                    for name in ("all", group):
                        values[name][key].append(value)
                count += 1
                if count % 50 == 0:
                    print(f"{count} questions", file=sys.stderr)
    scores = {group: {key: dict(mean=mean(v), n=len(v)) for key, v in metrics.items()}
              for group, metrics in values.items()}
    report = dict(suite=args.suite, k=args.k, questions=count, scores=scores)
    report["embedding_model"] = str(model_dir) if args.hybrid else None
    report["embedding_dims"] = embedding_dims
    report["sample"] = args.sample
    report["seed"] = args.seed
    report["sampled_ids"] = sampled_ids
    report["signal_weights"] = {
        key: value for key, value in weights.items() if value is not None
    }
    (out / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(scores.get("all", {}), indent=2))


if __name__ == "__main__":
    main()
