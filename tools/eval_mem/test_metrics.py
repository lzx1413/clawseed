import json
import tempfile
import textwrap
import unittest
from pathlib import Path

from eval import effective_embedding_dims, score, stratified_ids


class MetricsTest(unittest.TestCase):
    def test_effective_embedding_dims_defaults_and_validation(self):
        self.assertEqual(effective_embedding_dims(True, None), 128)
        self.assertEqual(effective_embedding_dims(True, 768), 768)
        self.assertIsNone(effective_embedding_dims(False, None))
        with self.assertRaises(ValueError):
            effective_embedding_dims(True, 64)
        with self.assertRaises(ValueError):
            effective_embedding_dims(False, 128)

    def test_partial_turn_coverage_and_session_deduplication(self):
        case = {"gold": ["1/0", "1/2", "3/0"], "gold_sessions": ["1", "3"]}
        ranked = {"recall": ["1/0", "1/1"], "injection": ["1/0", "1/2", "3/0"]}
        result = score(case, ranked)
        self.assertEqual(result["recall.turn.recall"], 1 / 3)
        self.assertEqual(result["recall.session.recall"], 1 / 2)
        self.assertEqual(result["recall.turn.complete"], 0)
        self.assertEqual(result["injection.turn.complete"], 1)

    def test_recall_at_cutoffs(self):
        case = {"gold": ["0/0", "1/0"], "gold_sessions": ["0", "1"]}
        ranked = {"recall": ["2/0", "0/0", "1/0"]}
        result = score(case, ranked)
        self.assertEqual(result["recall.turn.recall@1"], 0.0)
        self.assertEqual(result["recall.turn.recall@5"], 1.0)
        self.assertEqual(result["recall.turn.complete@1"], 0)
        self.assertEqual(result["recall.turn.complete@5"], 1)
        self.assertEqual(result["recall.session.recall@5"], 1.0)

    def test_abstention_with_evidence(self):
        case = {"abstention": True, "gold": ["0/0"]}
        self.assertEqual(score(case, {"recall": [], "injection": ["0/0"]}), {})

    def test_negative_uses_only_injected_entries(self):
        ranked = {"recall": ["0/0"], "injection": []}
        self.assertEqual(score({"negative": True}, ranked), {"injection.false_positive": 0})
        ranked["injection"] = ["0/0"]
        self.assertEqual(score({"negative": True}, ranked), {"injection.false_positive": 1})

    def test_stratified_sample_is_deterministic_and_covers_types(self):
        rows = []
        for group, size in (("a", 10), ("b", 6), ("c", 4)):
            for index in range(size):
                qid = f"{group}{index}" + ("_abs" if group == "c" else "")
                rows.append({"question_id": qid, "question_type": group})
        text = "[\n" + ",\n".join(
            textwrap.indent(json.dumps(row, indent=4), "    ") for row in rows
        ) + "\n]\n"
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "data.json"
            path.write_text(text)
            first = stratified_ids(path, 10, 42)
            second = stratified_ids(path, 10, 42)
            self.assertEqual(first, second)
            self.assertEqual(len(first), 10)
            groups = {"a": 0, "b": 0, "abstention": 0}
            for qid in first:
                if qid.endswith("_abs"):
                    groups["abstention"] += 1
                else:
                    groups[qid[0]] += 1
            self.assertEqual(groups, {"a": 5, "b": 3, "abstention": 2})
            self.assertNotEqual(first, stratified_ids(path, 10, 7))


if __name__ == "__main__":
    unittest.main()
