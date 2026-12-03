"""Run ClawSeed against LongMemEval-S or the bundled Chinese regression cases."""
import argparse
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
                history=history, gold=gold, gold_sessions=gold_sessions,
                abstention=row["question_id"].endswith("_abs"))


def evaluate(binary, case, k, model_dir=None):
    payload = {key: case[key] for key in ("query", "history")}
    if model_dir:
        payload["model_dir"] = str(model_dir)
    proc = subprocess.run([binary], input=json.dumps(dict(payload, k=k)), text=True,
                          capture_output=True)
    if proc.returncode:
        raise RuntimeError(f"{case['id']}: {proc.stderr}")
    ranked = json.loads(proc.stdout)
    row = {key: value for key, value in case.items() if key != "history"}
    return dict(row, ranked=ranked, metrics=score(case, ranked))


def score(case, ranked):
    metrics = {}
    for stage, keys in ranked.items():
        turns = set(keys)
        sessions = {key.split("/")[0] for key in turns}
        gold = set(case.get("gold", []))
        gold_sessions = set(case.get("gold_sessions", [key.split("/")[0] for key in gold]))
        for unit, expected, found in (("turn", gold, turns), ("session", gold_sessions, sessions)):
            if expected and not case.get("abstention"):
                metrics[f"{stage}.{unit}.recall"] = len(expected & found) / len(expected)
                metrics[f"{stage}.{unit}.complete"] = int(expected <= found)
    if case.get("negative"):
        metrics["injection.false_positive"] = int(bool(ranked["injection"]))
    return metrics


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


def positive(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("expected a positive integer")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", choices=["longmemeval-s", "zh"], default="longmemeval-s")
    parser.add_argument("--limit", type=positive)
    parser.add_argument("--k", type=positive, default=5)
    parser.add_argument("--jobs", type=positive, default=2)
    parser.add_argument("--hybrid", action="store_true", help="Use the bundled Android GTE INT8 model")
    args = parser.parse_args()
    model_dir = ROOT / "clients/android/app/src/main/assets/models/gte-multilingual-base" if args.hybrid else None
    if args.suite == "zh":
        cases = iter(json.loads((HERE / "zh.json").read_text()))
    else:
        subprocess.run([HERE / "download.sh"], check=True)
        cases = map(convert, read_array(HERE / "data/longmemeval_s_cleaned.json"))
    binary = build(args.hybrid)
    out = HERE / "results" / (args.suite + "-" + datetime.now().strftime("%Y%m%d-%H%M%S-%f"))
    out.mkdir(parents=True)
    print(out, flush=True)
    values = defaultdict(lambda: defaultdict(list))
    count = 0
    with (out / "questions.jsonl").open("w") as log, ThreadPoolExecutor(args.jobs) as pool:
        cases = islice(cases, args.limit)
        while batch := list(islice(cases, args.jobs)):
            for row in pool.map(lambda case: evaluate(binary, case, args.k, model_dir), batch):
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
    (out / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(scores.get("all", {}), indent=2))


if __name__ == "__main__":
    main()
