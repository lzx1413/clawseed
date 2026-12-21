"""Fact-level retrieval and end-to-end question answering evaluation.

Facts are extracted with the production idle-summary prompt (or loaded from a
cached facts directory), stored in SQLite Core memory, and evaluated with the
same retrieval runtime as `eval.py`. Optional `--qa` answers each question from
the top-K retrieved facts and judges the answer against LongMemEval gold.
"""
import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import threading
import time
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path
from statistics import mean

from eval import (
    DATA, HERE, ROOT, build, convert, effective_embedding_dims, evaluate_cases,
    read_array, stratified_ids,
)

FACTS_ROOT = HERE / "fixtures" / "facts"
DATE_RE = re.compile(r"(\d{4})[/-](\d{2})[/-](\d{2})")
EXCHANGE_BUDGET = 50000


def build_fact_runtime():
    proc = subprocess.run(
        ["cargo", "build", "--locked", "-p", "clawseed-agent", "--example",
         "eval_fact_runtime", "--message-format=json-render-diagnostics"],
        cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True,
    )
    for line in proc.stdout.splitlines():
        item = json.loads(line)
        if item.get("target", {}).get("name") == "eval_fact_runtime" and item.get("executable"):
            return item["executable"]
    raise RuntimeError("Cargo did not report the eval_fact_runtime executable")


class FactHelper:
    """Persistent `eval_fact_runtime --batch` subprocess."""

    def __init__(self, binary):
        self.proc = subprocess.Popen(
            [binary, "--batch"], text=True, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )

    def call(self, request, max_retries=7):
        payload = json.dumps(request, ensure_ascii=False) + "\n"
        delay = 5
        for attempt in range(max_retries):
            self.proc.stdin.write(payload)
            self.proc.stdin.flush()
            line = self.proc.stdout.readline()
            if not line:
                error = self.proc.stderr.read()
                raise RuntimeError(f"eval_fact_runtime exited early: {error}")
            response = json.loads(line)
            if "error" not in response:
                return response
            error = str(response["error"])
            rate_limited = ("429" in error or "rate_limit" in error.lower()
                            or "too many requests" in error.lower())
            empty_response = "invalid evaluation extraction JSON" in error and "bytes=0" in error
            if empty_response:
                if attempt < 2:
                    time.sleep(2)
                    continue
                raise RuntimeError(error)
            transient = rate_limited or any(marker in error for marker in (
                "EOF while parsing",
                "expected value at line",
                "Incomplete evaluation extraction",
                "Incomplete legacy extraction",
                "invalid evaluation extraction JSON",
            ))
            if transient and attempt + 1 < max_retries:
                reason = "rate limited" if rate_limited else "transient extraction error"
                print(f"{reason}, retrying in {delay}s: {error[:160]}",
                      file=sys.stderr, flush=True)
                time.sleep(delay)
                delay = min(delay * 2, 60)
                continue
            raise RuntimeError(error)
        raise RuntimeError("request retries exhausted")

    def close(self):
        if self.proc.poll() is None:
            self.proc.stdin.close()
            self.proc.wait(timeout=30)


def parse_history_line(line):
    for role in ("user", "assistant"):
        marker = f" {role}: "
        if marker in line:
            date, content = line.split(marker, 1)
            return role, date.strip(), content
    return "user", "", line


def observation_date(date_text):
    match = DATE_RE.search(date_text)
    if not match:
        return None
    return f"{match.group(1)}-{match.group(2)}-{match.group(3)}"


def extraction_chunks(history, budget=EXCHANGE_BUDGET):
    """Yield (exchanges, source_turns, observation_date) per session chunk."""
    chunks = []
    for session_index, lines in enumerate(history):
        exchanges = []
        pending = None
        for turn_index, line in enumerate(lines):
            role, date_text, content = parse_history_line(line)
            turn_id = f"{session_index}/{turn_index}"
            obs = observation_date(date_text)
            if role == "assistant" and pending is not None:
                exchanges.append({
                    "user": pending["user"],
                    "assistant": content,
                    "turns": pending["turns"] + [turn_id],
                    "date": pending["date"] or obs,
                })
                pending = None
            else:
                if pending is not None:
                    exchanges.append(pending)
                pending = {
                    "user": content,
                    "assistant": "",
                    "turns": [turn_id],
                    "date": obs,
                }
        if pending is not None:
            exchanges.append(pending)

        current = []
        current_turns = []
        current_size = 0
        current_date = None
        for exchange in exchanges:
            size = len(exchange["user"]) + len(exchange["assistant"]) + 64
            if current and current_size + size > budget:
                chunks.append((current, current_turns, current_date))
                current, current_turns, current_size = [], [], 0
            current.append({"user": exchange["user"], "assistant": exchange["assistant"]})
            current_turns.extend(exchange["turns"])
            current_size += size
            current_date = current_date or exchange["date"]
        if current:
            chunks.append((current, current_turns, current_date))
    return chunks


def fact_cache_path(facts_dir, suite, question_id):
    return Path(facts_dir) / suite / f"{question_id}.json"


def load_fact_file(path):
    if not path.exists():
        return None
    payload = json.loads(path.read_text())
    if isinstance(payload, list):
        return {"facts": payload}
    return payload


def save_fact_file(path, payload):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload, ensure_ascii=False, indent=2) + "\n")


_thread_local = threading.local()


def _thread_helper(binary, registry, registry_lock):
    helper = getattr(_thread_local, "fact_helper", None)
    if helper is None:
        helper = FactHelper(binary)
        _thread_local.fact_helper = helper
        if registry is not None:
            with registry_lock:
                registry.append(helper)
    return helper


def _extract_one(binary, request, budget, registry, registry_lock):
    helper = _thread_helper(binary, registry, registry_lock)
    try:
        response = helper.call(request)
    except RuntimeError as error:
        print(f"extraction chunk failed permanently: {str(error)[:240]}",
              file=sys.stderr, flush=True)
        return {"facts": [], "_error": str(error)}
    if budget is not None:
        budget.add(response.get("usage"))
    return response


def extract_facts(case, binary, model=None, max_items=8, budget=None, workers=1,
                  registry=None, registry_lock=None, legacy_prompt=False,
                  chunk_chars=EXCHANGE_BUDGET, min_importance=0.0):
    requests = []
    for exchanges, source_turns, obs in extraction_chunks(case["history"], chunk_chars):
        request = {
            "op": "extract",
            "exchanges": exchanges,
            "observation_date": obs,
            "max_items": max_items,
        }
        if model:
            request["model"] = model
        if legacy_prompt:
            request["legacy_prompt"] = True
        requests.append((request, source_turns))

    if workers > 1 and len(requests) > 1:
        registry_lock = registry_lock or threading.Lock()
        if registry is None:
            registry = []
        with ThreadPoolExecutor(max_workers=workers) as pool:
            responses = list(pool.map(
                lambda item: _extract_one(binary, item[0], budget, registry, registry_lock),
                requests,
            ))
    else:
        responses = []
        if registry is None:
            registry = []
            registry_lock = threading.Lock()
        helper = _thread_helper(binary, registry, registry_lock or threading.Lock())
        # When called from the main thread, cache the helper on the thread-local.
        for request, _ in requests:
            try:
                response = helper.call(request)
            except RuntimeError as error:
                print(f"extraction chunk failed permanently: {str(error)[:240]}",
                      file=sys.stderr, flush=True)
                response = {"facts": [], "_error": str(error)}
            if budget is not None and "usage" in response:
                budget.add(response.get("usage"))
            responses.append(response)

    facts = []
    seen = {}
    failures = []
    for (_, source_turns), response in zip(requests, responses):
        if "_error" in response:
            failures.append({"source_turns": source_turns, "error": response["_error"]})
            continue
        for fact in response.get("facts", []):
            text = fact["fact"].strip()
            if not text:
                continue
            importance = fact.get("importance")
            try:
                importance = float(importance) if importance is not None else 0.6
            except (TypeError, ValueError):
                importance = 0.6
            if importance < min_importance:
                continue
            fact = dict(fact, importance=importance)
            fingerprint = hashlib.sha256(text.lower().encode()).hexdigest()
            if fingerprint in seen:
                record = seen[fingerprint]
                for turn in source_turns:
                    if turn not in record["source_turns"]:
                        record["source_turns"].append(turn)
                continue
            record = {
                "key": f"{case['id']}:{len(facts):04d}",
                "fact": text,
                "importance": fact.get("importance"),
                "keywords": fact.get("keywords", []),
                "event_date": fact.get("event_date") or (None if legacy_prompt else obs),
                "source_sessions": sorted({turn.split("/")[0] for turn in source_turns}),
                "source_turns": list(source_turns),
            }
            seen[fingerprint] = record
            facts.append(record)
    payload = {
        "id": case["id"],
        "facts": facts,
        "extractor": {
            "kind": "llm",
            "model": model,
            "legacy_prompt": legacy_prompt,
            "chunk_chars": chunk_chars,
            "min_importance": min_importance,
            "max_items": max_items,
        },
    }
    if failures:
        payload["extraction_failures"] = failures
        print(f"{case['id']}: {len(failures)} extraction chunk(s) failed; continuing with partial facts",
              file=sys.stderr, flush=True)
    return payload

def _importance_value(raw, fallback=None):
    if isinstance(raw, (int, float)):
        return float(raw)
    if isinstance(raw, str):
        return {"high": 0.9, "medium": 0.6, "low": 0.3}.get(raw.strip().lower(), fallback)
    return fallback


LEGACY_COUNTS_PATH = HERE / "fixtures" / "legacy_fact_counts.json"


def load_legacy_counts(path):
    if path and Path(path).exists():
        return json.loads(Path(path).read_text())
    return {}


def fact_budget(case, legacy_counts, ratio):
    base = legacy_counts.get(case["id"])
    if base is None:
        base = max(1, round(1.1 * len(case.get("history", []))))
    return max(1, int(round(base * ratio)))


def select_facts_by_ids(facts, ids, max_facts):
    by_key = {fact["key"]: fact for fact in facts}
    selected = []
    seen = set()
    for key in ids:
        key = str(key)
        if key in seen or key not in by_key:
            continue
        seen.add(key)
        selected.append(by_key[key])
        if len(selected) >= max_facts:
            break
    return selected


def _fact_turn_order(fact):
    turns = fact.get("source_turns") or []
    for turn in turns:
        try:
            session, item = turn.split("/", 1)
            return (int(session), int(item), fact["key"])
        except (ValueError, AttributeError):
            continue
    return (10**9, 10**9, fact["key"])


def merge_facts_to_budget(facts, max_facts):
    """Deterministically merge adjacent facts into at most max_facts entries.

    All original fact texts and source attribution are preserved; this reduces
    the fact entry count without LLM-based dropping.
    """
    if len(facts) <= max_facts:
        return facts
    max_facts = max(1, max_facts)
    question_id = facts[0]["key"].split(":")[0]
    ordered = sorted(facts, key=_fact_turn_order)
    total = len(ordered)
    base, extra = divmod(total, max_facts)
    merged = []
    index = 0
    for group_index in range(max_facts):
        size = base + (1 if group_index < extra else 0)
        group = ordered[index:index + size]
        index += size
        if not group:
            continue
        if len(group) == 1:
            merged.append(group[0])
            continue
        text = " ".join(fact["fact"].strip() for fact in group if fact.get("fact", "").strip())
        keywords = []
        for fact in group:
            for keyword in fact.get("keywords", []):
                if keyword not in keywords:
                    keywords.append(keyword)
        dates = [fact.get("event_date") for fact in group if fact.get("event_date")]
        sessions = sorted({str(session) for fact in group
                           for session in fact.get("source_sessions", [])})
        turns = []
        for fact in group:
            for turn in fact.get("source_turns", []):
                if turn not in turns:
                    turns.append(turn)
        merged.append({
            "key": f"{question_id}:m{group_index:04d}",
            "fact": text,
            "importance": max((fact.get("importance") or 0.5) for fact in group),
            "keywords": keywords[:12],
            "event_date": dates[0] if dates else None,
            "source_sessions": sessions,
            "source_turns": turns,
        })
    return merged


def cap_facts(facts, max_facts, helper=None, model=None, budget=None, mode="merge"):
    if len(facts) <= max_facts:
        return facts, {"kind": "none"}
    if mode == "merge":
        merged = merge_facts_to_budget(facts, max_facts)
        return merged, {"kind": "merge", "requested_budget": max_facts,
                        "before": len(facts), "after": len(merged)}
    if helper is None:
        raise RuntimeError("select cap mode requires helper")
    request = {
        "op": "select",
        "max_facts": max_facts,
        "facts": [
            {
                "id": fact["key"],
                "fact": fact["fact"],
                "keywords": fact.get("keywords", []),
                "event_date": fact.get("event_date"),
                "importance": fact.get("importance"),
            }
            for fact in facts
        ],
    }
    if model:
        request["model"] = model
    fallback = False
    try:
        response = helper.call(request)
        if budget is not None:
            budget.add(response.get("usage"))
        selected = select_facts_by_ids(facts, response.get("ids", []), max_facts)
    except RuntimeError:
        selected = []
    if not selected:
        fallback = True
        selected = sorted(
            facts,
            key=lambda fact: (
                -(fact.get("importance") or 0.5),
                fact.get("event_date") or "",
                fact["key"],
            ),
            reverse=True,
        )[:max_facts]
    return selected, {"kind": "llm-select" if not fallback else "importance-fallback",
                      "requested_budget": max_facts, "before": len(facts), "after": len(selected)}


def merge_consolidated_facts(question_id, original_facts, response_facts):
    """Map consolidated output ids back to original sources without losing facts."""
    by_key = {fact["key"]: fact for fact in original_facts}
    consolidated = []
    assigned = set()
    seen_text = {}
    for item in response_facts:
        ids = item.get("ids") or []
        originals = [by_key[str(key)] for key in ids if str(key) in by_key]
        if not originals:
            continue
        text = str(item.get("fact") or "").strip()
        if not text:
            text = " ".join(original["fact"].strip() for original in originals)
        fingerprint = text.lower()
        if fingerprint in seen_text:
            existing = seen_text[fingerprint]
            for original in originals:
                assigned.add(original["key"])
                for turn in original.get("source_turns", []):
                    if turn not in existing["source_turns"]:
                        existing["source_turns"].append(turn)
                existing["source_sessions"] = sorted(
                    set(existing["source_sessions"]) | set(original.get("source_sessions", []))
                )
            continue
        keywords = item.get("keywords")
        if not isinstance(keywords, list) or not keywords:
            keywords = []
            for original in originals:
                for keyword in original.get("keywords", []):
                    if keyword not in keywords:
                        keywords.append(keyword)
        date = item.get("event_date")
        if not isinstance(date, str) or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date):
            date = next(
                (original.get("event_date") for original in originals if original.get("event_date")),
                None,
            )
        importance = _importance_value(
            item.get("importance"),
            max((original.get("importance") or 0.5) for original in originals),
        )
        sessions = sorted({str(s) for original in originals for s in original.get("source_sessions", [])})
        turns = []
        for original in originals:
            for turn in original.get("source_turns", []):
                if turn not in turns:
                    turns.append(turn)
        record = {
            "key": f"{question_id}:c{len(consolidated):04d}",
            "fact": text,
            "importance": importance,
            "keywords": keywords[:12],
            "event_date": date,
            "source_sessions": sessions,
            "source_turns": turns,
        }
        seen_text[fingerprint] = record
        consolidated.append(record)
        for original in originals:
            assigned.add(original["key"])
    # Keep any facts the model omitted from its output.
    for original in original_facts:
        if original["key"] not in assigned:
            fingerprint = original["fact"].strip().lower()
            if fingerprint in seen_text:
                continue
            consolidated.append(original)
            seen_text[fingerprint] = original
    return {
        "id": question_id,
        "facts": consolidated,
        "extractor": {"kind": "consolidated", "model": None},
    }


CONSOLIDATE_BATCH = 90


def _consolidate_batch(question_id, facts, helper, model=None, budget=None):
    request = {
        "op": "consolidate",
        "facts": [
            {
                "id": fact["key"],
                "fact": fact["fact"],
                "keywords": fact.get("keywords", []),
                "event_date": fact.get("event_date"),
                "importance": fact.get("importance"),
            }
            for fact in facts
        ],
    }
    if model:
        request["model"] = model
    response = helper.call(request)
    if budget is not None:
        budget.add(response.get("usage"))
    return merge_consolidated_facts(question_id, facts, response.get("facts", []))


def consolidate_facts(facts, helper, model=None, budget=None, batch_size=CONSOLIDATE_BATCH):
    if not facts:
        return {"facts": [], "extractor": {"kind": "consolidated", "model": model}}
    question_id = facts[0]["key"].split(":")[0]
    merged = []
    seen = {}
    for start in range(0, len(facts), batch_size):
        batch = facts[start:start + batch_size]
        result = _consolidate_batch(question_id, batch, helper, model=model, budget=budget)
        for fact in result["facts"]:
            fingerprint = fact["fact"].strip().lower()
            if fingerprint in seen:
                existing = seen[fingerprint]
                for turn in fact.get("source_turns", []):
                    if turn not in existing["source_turns"]:
                        existing["source_turns"].append(turn)
                existing["source_sessions"] = sorted(
                    set(existing["source_sessions"]) | set(fact.get("source_sessions", []))
                )
                continue
            record = dict(fact)
            record["key"] = f"{question_id}:c{len(merged):04d}"
            seen[fingerprint] = record
            merged.append(record)
    return {
        "id": question_id,
        "facts": merged,
        "extractor": {"kind": "consolidated", "model": model, "batch_size": batch_size},
    }


class TokenBudget:
    def __init__(self, limit):
        self.limit = limit
        self.input = 0
        self.output = 0
        self.cached = 0
        self.lock = threading.Lock()

    def add(self, usage):
        if not usage:
            return
        with self.lock:
            self.input += usage.get("input_tokens") or 0
            self.output += usage.get("output_tokens") or 0
            self.cached += usage.get("cached_input_tokens") or 0
            total = self.input + self.output
            limit = self.limit
        if limit and total > limit:
            raise RuntimeError(
                f"token budget exceeded: input={self.input} output={self.output} limit={self.limit}"
            )

    def report(self):
        return {"input_tokens": self.input, "output_tokens": self.output,
                "cached_input_tokens": self.cached}


def score_fact_ranking(case, ranked, fact_map, cutoff=None):
    metrics = {}
    for stage, keys in ranked.items():
        if stage not in ("recall", "injection"):
            continue
        if cutoff is not None:
            keys = keys[:cutoff]
        facts = [fact_map[key] for key in keys if key in fact_map]
        got_sessions = set()
        got_turns = set()
        for fact in facts:
            got_sessions.update(str(session) for session in fact.get("source_sessions", []))
            got_turns.update(fact.get("source_turns", []))
        gold_sessions = set(case.get("gold_sessions", []))
        gold_turns = set(case.get("gold", []))
        if not case.get("abstention"):
            if gold_sessions:
                metrics[f"{stage}.session.recall"] = len(gold_sessions & got_sessions) / len(gold_sessions)
                metrics[f"{stage}.session.complete"] = int(gold_sessions <= got_sessions)
            if gold_turns:
                metrics[f"{stage}.turn.recall"] = len(gold_turns & got_turns) / len(gold_turns)
                metrics[f"{stage}.turn.complete"] = int(gold_turns <= got_turns)
    if case.get("negative"):
        metrics["injection.false_positive"] = int(bool(ranked.get("injection")))
    return metrics


def aggregate_rows(rows):
    values = defaultdict(lambda: defaultdict(list))
    for row in rows:
        group = "abstention" if row.get("abstention") else row.get("type", "zh")
        for key, value in row.get("metrics", {}).items():
            if value is None:
                continue
            values["all"][key].append(value)
            values[group][key].append(value)
    return {
        group: {key: {"mean": mean(vals), "n": len(vals)} for key, vals in metrics.items()}
        for group, metrics in values.items()
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", choices=["longmemeval-s", "zh"], default="longmemeval-s")
    size = parser.add_mutually_exclusive_group()
    size.add_argument("--limit", type=int)
    size.add_argument("--sample", type=int)
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--ids", nargs="*", help="Evaluate only these question ids (pilot fixtures)")
    parser.add_argument("--k", type=int, default=5)
    parser.add_argument("--qa-k", type=int, default=10,
                        help="Facts given to the answerer/judge (default 10)")
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--facts-dir", type=Path, default=FACTS_ROOT)
    parser.add_argument("--extract", action="store_true",
                        help="Extract missing facts with the LLM helper (requires provider config)")
    parser.add_argument("--extract-jobs", type=int, default=2,
                        help="Parallel extraction requests per question (default 2)")
    parser.add_argument("--extract-chunk-chars", type=int, default=50000,
                        help="Soft chunk budget in characters for extraction (default 50000)")
    parser.add_argument("--extract-min-importance", type=float, default=0.0,
                        help="Drop extracted facts below this importance (default 0.0; keep all levels)")
    parser.add_argument("--qa", action="store_true", help="Answer questions from retrieved facts and judge them")
    parser.add_argument("--consolidate", action="store_true",
                        help="LLM-merge/deduplicate extracted facts before retrieval (cached separately)")
    parser.add_argument("--legacy-prompt", action="store_true",
                        help="Extract with the pre-upgrade Android idle-summary prompt (A/B)")
    parser.add_argument("--retrieval-mode", choices=["current", "legacy"], default="current",
                        help="Retrieval pipeline for A/B (legacy disables new signals/matching)")
    parser.add_argument("--fact-cap-ratio", type=float, default=0.0,
                        help="Optional post-hoc cap multiple of legacy baseline (0 disables; default 0)")
    parser.add_argument("--fact-cap-mode", choices=["merge", "select"], default="merge",
                        help="How to enforce the fact cap: deterministic merge (default) or LLM select")
    parser.add_argument("--legacy-counts", type=Path, default=LEGACY_COUNTS_PATH,
                        help="JSON map of question id to legacy-prompt fact count")
    parser.add_argument("--model", default=os.environ.get("CLAWSEED_EVAL_MODEL"))
    parser.add_argument("--judge-model", default=os.environ.get("CLAWSEED_EVAL_JUDGE_MODEL"))
    parser.add_argument("--max-tokens", type=int, default=int(os.environ.get("CLAWSEED_EVAL_MAX_TOKENS", "0")))
    parser.add_argument("--hybrid", action="store_true", help="Use local embedding model for fact retrieval")
    parser.add_argument("--embedding-dims", type=int, default=None,
                        help="Elastic dense embedding dimension for local GTE (128-768, default 128)")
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

    sampled_ids = None
    if args.suite == "zh":
        if args.sample:
            parser.error("--sample applies only to longmemeval-s")
        cases = json.loads((HERE / "zh.json").read_text())
    else:
        subprocess.run([HERE / "download.sh"], check=True)
        if args.sample:
            sampled_ids = stratified_ids(DATA, args.sample, args.seed)
            selected = set(sampled_ids)
            cases = [convert(row) for row in read_array(DATA) if row["question_id"] in selected]
        else:
            cases = [convert(row) for row in read_array(DATA)]
    if args.ids:
        selected_ids = set(args.ids)
        cases = [case for case in cases if case["id"] in selected_ids]
    if args.limit:
        cases = cases[: args.limit]

    budget = TokenBudget(args.max_tokens) if args.max_tokens else None
    model_dir = ROOT / "clients/android/app/src/main/assets/models/gte-multilingual-base" if args.hybrid else None
    retrieval_binary = build(args.hybrid)
    need_select = args.fact_cap_ratio > 0 and args.fact_cap_mode == "select"
    fact_runtime_binary = build_fact_runtime() if (
        args.extract or args.qa or args.consolidate or need_select
    ) else None
    helper = FactHelper(fact_runtime_binary) if (
        args.qa or args.consolidate or need_select
    ) else None
    legacy_counts = load_legacy_counts(args.legacy_counts) if args.fact_cap_ratio > 0 else {}
    extract_helpers = []
    extract_lock = threading.Lock()

    try:
        facts_by_case = {}
        for case in cases:
            path = fact_cache_path(args.facts_dir, args.suite, case["id"])
            payload = load_fact_file(path)
            if payload is None and args.extract:
                if fact_runtime_binary is None:
                    raise RuntimeError("extract helper unavailable")
                payload = extract_facts(
                    case, fact_runtime_binary, model=args.model, budget=budget,
                    workers=args.extract_jobs, registry=extract_helpers,
                    registry_lock=extract_lock, legacy_prompt=args.legacy_prompt,
                    chunk_chars=args.extract_chunk_chars,
                    min_importance=args.extract_min_importance,
                )
                save_fact_file(path, payload)
            if args.consolidate and payload:
                consolidated_path = path.parent / f"{case['id']}.consolidated.json"
                consolidated_payload = load_fact_file(consolidated_path)
                if consolidated_payload is None:
                    if helper is None:
                        raise RuntimeError("consolidate helper unavailable")
                    consolidated_payload = consolidate_facts(
                        payload["facts"], helper, model=args.model, budget=budget
                    )
                    save_fact_file(consolidated_path, consolidated_payload)
                payload = consolidated_payload
            if payload and args.fact_cap_ratio > 0:
                budget_limit = fact_budget(case, legacy_counts, args.fact_cap_ratio)
                if len(payload["facts"]) > budget_limit:
                    suffix = (f"consolidated.capped-{args.fact_cap_mode}"
                              if args.consolidate else f"capped-{args.fact_cap_mode}")
                    cap_path = path.parent / f"{case['id']}.{suffix}.json"
                    capped_payload = load_fact_file(cap_path)
                    if (
                        capped_payload is None
                        or capped_payload.get("fact_cap_budget") != budget_limit
                        or capped_payload.get("fact_cap_ratio") != args.fact_cap_ratio
                        or capped_payload.get("fact_cap_mode") != args.fact_cap_mode
                    ):
                        capped_facts, cap_meta = cap_facts(
                            payload["facts"], budget_limit, helper,
                            model=args.model, budget=budget,
                            mode=args.fact_cap_mode,
                        )
                        capped_payload = {
                            "id": case["id"],
                            "facts": capped_facts,
                            "extractor": {"kind": f"capped-{args.fact_cap_mode}", "model": args.model},
                            "fact_cap_ratio": args.fact_cap_ratio,
                            "fact_cap_mode": args.fact_cap_mode,
                            "fact_cap_budget": budget_limit,
                            "fact_cap_meta": cap_meta,
                        }
                        save_fact_file(cap_path, capped_payload)
                    payload = capped_payload
            facts_by_case[case["id"]] = payload["facts"] if payload else []

        retrieval_cases = []
        for case in cases:
            facts = facts_by_case[case["id"]]
            item = {
                "id": case["id"],
                "type": case.get("type"),
                "abstention": case.get("abstention", False),
                "gold": case.get("gold", []),
                "gold_sessions": case.get("gold_sessions", []),
                "negative": case.get("negative", False),
                "query": case["query"],
                "reference_date": case.get("reference_date"),
                "k": max(args.k, args.qa_k if args.qa else args.k),
                "legacy_retrieval": args.retrieval_mode == "legacy",
                "embedding_dims": embedding_dims,
                "facts": [
                    {key: fact.get(key) for key in ("key", "fact", "keywords", "event_date", "importance")}
                    for fact in facts
                ],
            }
            retrieval_cases.append(item)

        retrieval_k = max(args.k, args.qa_k if args.qa else args.k)
        evaluated = evaluate_cases(
            retrieval_binary, retrieval_cases, retrieval_k, model_dir, args.jobs,
            weights=weights,
        )

        out = HERE / "results" / f"facts-{args.suite}-{datetime.now().strftime('%Y%m%d-%H%M%S-%f')}"
        out.mkdir(parents=True)
        rows = []
        for case, ranked_row in zip(cases, evaluated):
            facts = facts_by_case[case["id"]]
            fact_map = {fact["key"]: fact for fact in facts}
            ranked = ranked_row["ranked"]
            metrics = score_fact_ranking(case, ranked, fact_map, cutoff=args.k)
            row = {
                "id": case["id"],
                "type": case.get("type"),
                "abstention": case.get("abstention", False),
                "query": case["query"],
                "gold": case.get("gold", []),
                "gold_sessions": case.get("gold_sessions", []),
                "fact_count": len(facts),
                "ranked": ranked,
                "retrieved_sources": {
                    stage: [
                        {
                            "key": key,
                            "fact": fact_map[key]["fact"],
                            "sessions": fact_map[key].get("source_sessions", []),
                            "turns": fact_map[key].get("source_turns", []),
                        }
                        for key in keys if key in fact_map
                    ]
                    for stage, keys in ranked.items()
                },
                "metrics": metrics,
            }
            if args.qa and case.get("answer"):
                if helper is None:
                    raise RuntimeError("QA helper unavailable")
                memory_texts = []
                for key in ranked.get("recall", [])[: args.qa_k]:
                    if key not in fact_map:
                        continue
                    fact = fact_map[key]
                    date = fact.get("event_date")
                    prefix = f"[{date}] " if date else ""
                    memory_texts.append(prefix + fact["fact"])
                answer_request = {
                    "op": "answer", "query": case["query"],
                    "reference_date": case.get("reference_date"),
                    "memories": memory_texts,
                }
                if args.model:
                    answer_request["model"] = args.model
                answer_response = helper.call(answer_request)
                if budget is not None:
                    budget.add(answer_response.get("usage"))
                judge_request = {
                    "op": "judge", "query": case["query"],
                    "gold_answer": case["answer"],
                    "predicted": answer_response.get("answer", ""),
                }
                judge_model = args.judge_model or args.model
                if judge_model:
                    judge_request["model"] = judge_model
                judge_response = helper.call(judge_request)
                if budget is not None:
                    budget.add(judge_response.get("usage"))
                row["answer"] = answer_response.get("answer")
                row["judge"] = judge_response
                row["metrics"]["qa.accuracy"] = int(bool(judge_response.get("correct")))
            rows.append(row)

        scores = aggregate_rows(rows)
        report = {
            "suite": args.suite,
            "mode": "facts",
            "k": args.k,
            "qa_k": args.qa_k if args.qa else None,
            "questions": len(rows),
            "hybrid": args.hybrid,
            "consolidated": args.consolidate,
            "legacy_prompt": args.legacy_prompt,
            "retrieval_mode": args.retrieval_mode,
            "fact_cap_ratio": args.fact_cap_ratio,
            "fact_cap_mode": args.fact_cap_mode,
            "sample": args.sample,
            "seed": args.seed,
            "sampled_ids": sampled_ids,
            "extract_chunk_chars": args.extract_chunk_chars,
            "extract_min_importance": args.extract_min_importance,
            "extract_jobs": args.extract_jobs,
            "embedding_model": str(model_dir) if args.hybrid else None,
            "embedding_dims": embedding_dims,
            "signal_weights": {
                key: value for key, value in weights.items() if value is not None
            },
            "total_facts": sum(len(facts) for facts in facts_by_case.values()),
            "scores": scores,
        }
        if budget is not None:
            report["tokens"] = budget.report()
        (out / "questions.jsonl").write_text(
            "".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows)
        )
        (out / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
        print(out, flush=True)
        print(json.dumps(scores.get("all", {}), indent=2))
    finally:
        for thread_helper in extract_helpers:
            thread_helper.close()
        if helper is not None:
            helper.close()


if __name__ == "__main__":
    main()
