"""Paired retrieval on two LoCoMo observation banks, using reviewed fact groups."""
import hashlib
import json
import math
import subprocess
from datetime import datetime
from statistics import mean
from eval import HERE, ROOT, build


def main():
    path = HERE / "data/locomo10.json"
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != "79fa87e90f04081343b8c8debecb80a9a6842b76a7aa537dc9fdf651ea698ff4":
        raise ValueError("LoCoMo data differs from the reviewed copy")
    gold = json.loads((HERE / "locomo_gold.json").read_text())
    model = ROOT / "clients/android/app/src/main/assets/models/gte-multilingual-base"
    binary = build(True)
    out = HERE / "results" / datetime.now().strftime("locomo-%Y%m%d-%H%M%S")
    out.mkdir(parents=True)
    rows = []
    sizes = {}
    for sample in json.loads(data):
        sid = sample["sample_id"]
        if sid not in gold:
            continue
        bank = [[entry[0] for person in session.values() for entry in person]
                for session in sample["observation"].values()]
        keys = {f"{s}/{i}" for s, turns in enumerate(bank) for i in range(len(turns))}
        sizes[sid] = len(keys)
        questions = []
        for index, groups in gold[sid].items():
            qa = sample["qa"][int(index)]
            assert all(group and set(group) <= keys for group in groups)
            questions.append(dict(sample=sid, index=index, query=qa["question"], answer=qa["answer"],
                                  source=qa["evidence"], gold=groups))
        for mode in ("keyword", "hybrid"):
            payload = dict(history=bank, queries=[q["query"] for q in questions], k=5)
            if mode == "hybrid":
                payload["model_dir"] = str(model)
            run = subprocess.run([binary], input=json.dumps(payload), stdout=subprocess.PIPE,
                                 text=True, check=True)
            ranked = json.loads(run.stdout)
            assert len(ranked) == len(questions)
            for q, result in zip(questions, ranked):
                q[mode] = result
                for k in (1, 5):
                    hits = sum(bool(set(group).intersection(result["recall"][:k])) for group in q["gold"])
                    result[f"r{k}"] = hits / len(q["gold"]) if q["gold"] else None
            print(sid, mode, len(ranked), flush=True)
        rows.extend(questions)
    assert len(rows) == 50
    scored = [q for q in rows if q["gold"]]
    report = dict(banks=sizes, questions=len(rows), scored=len(scored))
    for mode in ("keyword", "hybrid"):
        times = sorted(q[mode]["ms"] for q in rows)
        report[mode] = dict(recall1=mean(q[mode]["r1"] for q in scored),
                            recall5=mean(q[mode]["r5"] for q in scored),
                            complete5=mean(q[mode]["r5"] == 1 for q in scored),
                            p50_ms=times[math.ceil(len(times)*.5)-1],
                            p95_ms=times[math.ceil(len(times)*.95)-1])
    (out / "questions.jsonl").write_text("".join(json.dumps(q) + "\n" for q in rows))
    (out / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    print(out, report)


if __name__ == "__main__":
    main()
