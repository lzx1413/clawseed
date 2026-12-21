import unittest

from eval_facts import EXCHANGE_BUDGET, aggregate_rows, extraction_chunks, fact_budget, merge_consolidated_facts, merge_facts_to_budget, observation_date, parse_history_line, score_fact_ranking, select_facts_by_ids


class FactsTest(unittest.TestCase):
    def test_parse_history_line_and_observation_date(self):
        role, date, content = parse_history_line(
            "2023/05/20 (Sat) 02:21 user: I stayed at a cozy Airbnb."
        )
        self.assertEqual(role, "user")
        self.assertEqual(content, "I stayed at a cozy Airbnb.")
        self.assertEqual(observation_date(date), "2023-05-20")

    def test_extraction_chunks_pair_exchanges_and_track_turns(self):
        history = [[
            "2023/03/01 (Wed) 02:43 user: I signed a contract today.",
            "2023/03/01 (Wed) 02:43 assistant: Congratulations!",
            "2023/03/01 (Wed) 02:45 user: I use QuickBooks.",
            "2023/03/01 (Wed) 02:46 assistant: Nice.",
        ]]
        chunks = extraction_chunks(history)
        self.assertEqual(len(chunks), 1)
        exchanges, turns, date = chunks[0]
        self.assertEqual(date, "2023-03-01")
        self.assertEqual(len(exchanges), 2)
        self.assertEqual(exchanges[0]["user"], "I signed a contract today.")
        self.assertEqual(exchanges[0]["assistant"], "Congratulations!")
        self.assertEqual(turns, ["0/0", "0/1", "0/2", "0/3"])

    def test_extraction_chunk_default_is_session_scale(self):
        self.assertEqual(EXCHANGE_BUDGET, 50000)
        lines = [
            "2023/03/01 (Wed) 02:43 user: " + ("long note " * 20),
            "2023/03/01 (Wed) 02:43 assistant: acknowledged",
        ]
        chunks = extraction_chunks([lines])
        self.assertEqual(len(chunks), 1)
        self.assertEqual(len(chunks[0][0]), 1)

    def test_extraction_chunks_respect_custom_budget(self):
        lines = []
        for index in range(6):
            lines.append(f"2023/03/01 (Wed) 02:4{index} user: " + ("x " * 40))
            lines.append(f"2023/03/01 (Wed) 02:4{index} assistant: ok")
        chunks = extraction_chunks([lines], budget=200)
        self.assertGreater(len(chunks), 1)
        self.assertEqual(
            sum(len(exchanges) for exchanges, _, _ in chunks),
            6,
        )

    def test_score_fact_ranking_maps_sources_to_sessions_and_turns(self):
        case = {"gold": ["35/0"], "gold_sessions": ["35", "9"]}
        facts = {
            "f1": {"source_sessions": ["35"], "source_turns": ["35/0"]},
            "f2": {"source_sessions": ["38"], "source_turns": ["38/0"]},
        }
        ranked = {"recall": ["f1", "f2"], "injection": ["f1"]}
        metrics = score_fact_ranking(case, ranked, facts)
        self.assertEqual(metrics["recall.turn.recall"], 1.0)
        self.assertEqual(metrics["recall.turn.complete"], 1)
        self.assertEqual(metrics["recall.session.recall"], 0.5)
        self.assertEqual(metrics["injection.session.recall"], 0.5)

    def test_score_fact_ranking_skips_abstention_and_scores_negative(self):
        self.assertEqual(
            score_fact_ranking({"abstention": True, "gold": ["0/0"]}, {"recall": ["f1"]}, {}),
            {},
        )
        metrics = score_fact_ranking(
            {"negative": True}, {"recall": ["f1"], "injection": []}, {}
        )
        self.assertEqual(metrics, {"injection.false_positive": 0})

    def test_merge_consolidated_facts_preserves_sources_and_unassigned(self):
        original = [
            {"key": "q:0000", "fact": "User wakes at 8:30 am on Saturdays.", "importance": 0.6,
             "keywords": ["wake"], "event_date": "2023-05-23", "source_sessions": ["2"],
             "source_turns": ["2/0"]},
            {"key": "q:0001", "fact": "User likes 7:30 am on Saturdays.", "importance": 0.6,
             "keywords": ["wake"], "event_date": "2023-05-27", "source_sessions": ["47"],
             "source_turns": ["47/0"]},
            {"key": "q:0002", "fact": "User owns a red bike.", "importance": 0.6,
             "keywords": ["bike"], "event_date": None, "source_sessions": ["9"],
             "source_turns": ["9/0"]},
        ]
        merged = merge_consolidated_facts("q", original, [{
            "ids": ["q:0000", "q:0001"],
            "fact": "User wakes up at 7:30 am on Saturdays.",
            "importance": "high",
            "keywords": ["wake", "saturday"],
            "event_date": None,
        }])
        self.assertEqual(len(merged["facts"]), 2)
        first = merged["facts"][0]
        self.assertEqual(first["importance"], 0.9)
        self.assertEqual(first["event_date"], "2023-05-23")
        self.assertEqual(first["source_turns"], ["2/0", "47/0"])
        self.assertEqual(first["source_sessions"], ["2", "47"])
        self.assertEqual(merged["facts"][1]["key"], "q:0002")

    def test_fact_budget_uses_legacy_counts_and_ratio(self):
        case = {"id": "q1", "history": [["a"], ["b"]]}
        self.assertEqual(fact_budget(case, {"q1": 40}, 2.0), 80)
        self.assertEqual(fact_budget(case, {}, 2.0), 4)

    def test_select_facts_by_ids_dedupes_and_caps(self):
        facts = [
            {"key": "a", "fact": "A", "source_sessions": [], "source_turns": []},
            {"key": "b", "fact": "B", "source_sessions": [], "source_turns": []},
            {"key": "c", "fact": "C", "source_sessions": [], "source_turns": []},
        ]
        selected = select_facts_by_ids(facts, ["c", "x", "c", "a", "b"], 2)
        self.assertEqual([fact["key"] for fact in selected], ["c", "a"])

    def test_merge_facts_to_budget_preserves_text_and_sources(self):
        facts = [
            {"key": "q:0000", "fact": "Fact A.", "importance": 0.6, "keywords": ["a"],
             "event_date": "2023-01-01", "source_sessions": ["0"], "source_turns": ["0/0"]},
            {"key": "q:0001", "fact": "Fact B.", "importance": 0.9, "keywords": ["b"],
             "event_date": None, "source_sessions": ["0"], "source_turns": ["0/1"]},
            {"key": "q:0002", "fact": "Fact C.", "importance": 0.3, "keywords": ["a", "c"],
             "event_date": "2023-01-02", "source_sessions": ["1"], "source_turns": ["1/0"]},
        ]
        merged = merge_facts_to_budget(facts, 2)
        self.assertEqual(len(merged), 2)
        combined_text = " ".join(fact["fact"] for fact in merged)
        for needle in ("Fact A.", "Fact B.", "Fact C."):
            self.assertIn(needle, combined_text)
        self.assertEqual(merged[0]["importance"], 0.9)
        self.assertEqual(merged[0]["keywords"], ["a", "b"])
        self.assertEqual(merged[0]["source_turns"], ["0/0", "0/1"])
        self.assertEqual(merged[1]["source_sessions"], ["1"])

    def test_aggregate_rows_groups_by_type(self):
        rows = [
            {"type": "multi-session", "metrics": {"recall.turn.recall": 0.5}},
            {"type": "multi-session", "metrics": {"recall.turn.recall": 1.0}},
        ]
        scores = aggregate_rows(rows)
        self.assertEqual(scores["all"]["recall.turn.recall"], {"mean": 0.75, "n": 2})
        self.assertEqual(scores["multi-session"]["recall.turn.recall"]["n"], 2)


if __name__ == "__main__":
    unittest.main()
