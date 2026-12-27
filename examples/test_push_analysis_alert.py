import json
import tempfile
import unittest
from pathlib import Path

if __package__:
    from .push_analysis_alert import upsert_alert
else:
    from push_analysis_alert import upsert_alert


class AnalysisFile(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "rules.json"

    def put(self, price, **kwargs):
        upsert_alert(self.path, "510300", "Example", "buy_below", price, "Note", "", **kwargs)
        return json.loads(self.path.read_text(encoding="utf-8"))

    def test_two_levels_keep_independent_triggers_and_other_data(self):
        first = self.put(3.95)
        rule = first["stock_alerts"][0]
        self.assertEqual(rule["id"], "alert-510300-buy_below")
        rule.update(
            triggered_at_ms=100,
            acknowledged_at_ms=150,
            last_price=3.97,
            last_quote_at_ms=98,
            is_enabled=False,
            thesis="Old note",
        )
        first["todos"] = [{"id": "todo", "title": "Read", "updated_at_ms": 40}]
        self.path.write_text(json.dumps(first), encoding="utf-8")
        self.put(3.85, rule_id="level-two")
        result = self.put(3.95)
        levels = {r["id"]: r for r in result["stock_alerts"]}
        self.assertEqual(result["todos"], first["todos"])
        self.assertEqual(len(levels), 2)
        self.assertEqual(levels["level-two"]["target_price"], 3.85)
        updated = levels[rule["id"]]
        self.assertEqual(updated["thesis"], "Note")
        self.assertEqual(updated["triggered_at_ms"], 100)
        self.assertEqual(updated["acknowledged_at_ms"], 150)
        self.assertEqual(updated["last_price"], 3.97)
        self.assertFalse(updated["is_enabled"])
        different = self.put(3.91)
        changed = next(r for r in different["stock_alerts"] if r["id"] == rule["id"])
        self.assertIsNone(changed["triggered_at_ms"])
        self.assertIsNone(changed["acknowledged_at_ms"])

    def test_broken_or_unrelated_documents_remain_byte_identical(self):
        valid = self.put(3.95)
        levels = valid["stock_alerts"]
        for content in [
            "not json",
            "{}",
            '{"local_format":1,"device_id":"machine","data":{}}',
            '{"schema_version":1,"device_id":"x","exported_at_ms":0,"data":{}}',
            '{"schema_version":2,"schema_version":1,"device_id":"x","exported_at_ms":0}',
            json.dumps({**valid, "schema_version": 2}),
            json.dumps({**valid, "stock_alerts": [None]}),
            json.dumps({**valid, "stock_alerts": [{"id": "broken"}]}),
            json.dumps({**valid, "stock_alerts": levels + levels}),
            json.dumps({**valid, "stock_alerts": [{**levels[0], "repeat_policy": "other"}]}),
            json.dumps({**valid, "stock_alerts": [{**levels[0], "tags": [1]}]}),
            json.dumps({**valid, "stock_alerts": [{**levels[0], "name": None}]}),
            json.dumps(
                {
                    **valid,
                    "todos": [
                        {"id": "task", "title": "Read", "updated_at_ms": 40, "is_completed": 3}
                    ],
                }
            ),
            json.dumps({**valid, "todos": [1]}),
            json.dumps({**valid, "stock_alerts": [{**levels[0], "deleted": True}]}),
        ]:
            with self.subTest(document=content):
                self.path.write_text(content, encoding="utf-8")
                with self.assertRaises(ValueError):
                    self.put(3.99)
                self.assertEqual(self.path.read_text(encoding="utf-8"), content)

    def test_arguments_are_validated_before_creating_a_file(self):
        for price, extra in [
            (0, {}),
            (float("nan"), {}),
            (float("inf"), {}),
            (3.95, {"rule_id": "   "}),
            (3.95, {"source_device": ""}),
        ]:
            with self.assertRaises(ValueError):
                self.put(price, **extra)
            self.assertFalse(self.path.exists())
        self.path = self.path.with_name("workspace.json")
        with self.assertRaises(ValueError):
            self.put(3.95)
        self.assertFalse(self.path.exists())

    def test_same_input_keeps_existing_record_version(self):
        original = self.put(3.95)
        self.assertEqual(self.put(3.95), original)


if __name__ == "__main__":
    unittest.main()
