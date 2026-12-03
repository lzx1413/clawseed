import unittest

from eval import score


class MetricsTest(unittest.TestCase):
    def test_partial_turn_coverage_and_session_deduplication(self):
        case = {"gold": ["1/0", "1/2", "3/0"], "gold_sessions": ["1", "3"]}
        ranked = {"recall": ["1/0", "1/1"], "injection": ["1/0", "1/2", "3/0"]}
        result = score(case, ranked)
        self.assertEqual(result["recall.turn.recall"], 1 / 3)
        self.assertEqual(result["recall.session.recall"], 1 / 2)
        self.assertEqual(result["recall.turn.complete"], 0)
        self.assertEqual(result["injection.turn.complete"], 1)

    def test_abstention_with_evidence(self):
        case = {"abstention": True, "gold": ["0/0"]}
        self.assertEqual(score(case, {"recall": [], "injection": ["0/0"]}), {})

    def test_negative_uses_only_injected_entries(self):
        ranked = {"recall": ["0/0"], "injection": []}
        self.assertEqual(score({"negative": True}, ranked), {"injection.false_positive": 0})
        ranked["injection"] = ["0/0"]
        self.assertEqual(score({"negative": True}, ranked), {"injection.false_positive": 1})
