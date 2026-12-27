import hashlib
import tempfile
import unittest
from pathlib import Path

from research.catalog import Catalog


def example(code="000001", as_of="2026-01-02", amount="12.30", body="已核对一季度"):
    raw = body.encode()
    doc_id = hashlib.sha256(raw).hexdigest()
    report = {"id": doc_id, "title": "季报", "html": f"<p>{body}</p>", "raw": raw}
    revision = {
        "code": code,
        "name": "演示股份",
        "market": "XSHE",
        "currency": "CNY",
        "as_of": as_of,
        "method": "双条件",
        "channel": "境内",
        "quote_date": "2026-01-02",
        "ask": "13.70",
        "close": "13.69",
        "summary": "扣减资本开支",
        "conditions": "跟踪回款",
        "invalidation": "客户流失",
        "reason": "更新资料",
        "eligible": True,
        "status": "review",
        "edition": "第一轮",
        "valid_until": None,
        "levels": [
            {
                "key": "base",
                "price": amount,
                "label": "双条件",
                "role": "primary",
                "direction": "buy_below",
                "note": "",
            }
        ],
        "reports": [{"id": doc_id, "title": "季报", "label": "分节", "anchor": ""}],
        "sources": [{"file": "示例.csv", "row": 2, "columns": ["代码", "价格"]}],
    }
    origin = {
        "reports": [{"path": "内部/季报.md", "modified_ns": 10000}],
        "sources": [{"path": "内部/示例.csv", "cells": [code, amount]}],
    }
    return revision, origin, {doc_id: report}


class HistoryTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "private" / "catalog.sqlite3"
        self.library = Catalog(self.path)

    def publish(self, *items, confirm=None):
        records = [(rev, origin) for rev, origin, _ in items]
        docs = {k: v for _, _, versions in items for k, v in versions.items()}
        plan = self.library.publish(records, docs, actor="reviewer")
        return self.library.publish(
            records, docs, actor="reviewer", confirm=confirm or plan["plan"]
        )

    def test_publishing_requires_review_and_preserves_each_report_and_recording_time(
        self,
    ):
        r, o, docs = example()
        plan = self.library.publish([(r, o)], docs, actor="reviewer")
        self.assertEqual(plan["added"], 1)
        self.assertEqual(self.library.feed()["head"], 0)
        self.publish(example())
        first = Catalog(self.path, readonly=True).feed()
        self.assertEqual(first["head"], 1)
        previous = first["revisions"][0]
        self.assertEqual(previous["code"], "000001")
        self.assertEqual(previous["levels"][0]["price"], "12.30")
        self.assertTrue(previous["recorded_at"].endswith("Z"))
        self.assertNotIn("内部", str(first))
        self.publish(example(amount="11.65", body="二次复核"))
        versions = self.library.feed()["revisions"]
        self.assertEqual(
            [v["levels"][0]["price"] for v in versions], ["12.30", "11.65"]
        )
        self.assertNotEqual(versions[0]["id"], versions[1]["id"])
        self.assertEqual(
            [self.library.report(v["reports"][0]["id"])["html"] for v in versions],
            ["<p>已核对一季度</p>", "<p>二次复核</p>"],
        )
        self.assertEqual(
            self.library.history("XSHE", "000001")[0]["id"], versions[1]["id"]
        )
        detail = self.library.record(versions[1]["id"])
        self.assertEqual(detail["actor"], "reviewer")
        self.assertEqual(detail["origin"]["reports"][0]["path"], "内部/季报.md")
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.path.parent.stat().st_mode & 0o777, 0o700)

    def test_cursor_stays_on_one_snapshot_and_reset_is_explicit_after_restore(self):
        for n in range(1, 5):
            self.publish(example(code=f"{n:06d}"))
        p = self.library.feed(limit=2)
        self.assertEqual((p["cursor"], p["more"], p["head"]), (2, True, 4))
        self.publish(example(code="000005"))
        q = self.library.feed(
            after=2,
            limit=3,
            library=p["library"],
            until=p["head"],
            last=p["revisions"][-1]["id"],
        )
        self.assertEqual([r["code"] for r in q["revisions"]], ["000003", "000004"])
        self.assertFalse(q["more"])
        for bad in (
            {"after": 5, "library": p["library"], "last": "different"},
            {"after": 6, "library": p["library"]},
            {"after": 2, "library": "another"},
            {"after": 1},
        ):
            with self.assertRaisesRegex(ValueError, "游标"):
                self.library.feed(**bad)
        self.assertEqual(
            self.library.feed(
                after=4, library=p["library"], last=q["revisions"][-1]["id"]
            )["revisions"][0]["code"],
            "000005",
        )
        for bad in [{"limit": 0}, {"limit": 300}, {"after": -1}, {"until": 22}]:
            with self.assertRaises(ValueError):
                self.library.feed(**bad)

    def test_backfill_keeps_the_latest_version_and_retry_is_an_exact_noop(self):
        latest = example(as_of="2026-02-03")
        old = example(as_of="2026-01-01")
        self.publish(latest)
        self.publish(old)
        self.assertEqual(self.publish(old, latest)["added"], 0)
        self.assertEqual(
            self.library.history("XSHE", "000001")[0]["as_of"], "2026-02-03"
        )
        self.assertEqual(self.library.feed()["head"], 2)
        r, o, docs = old
        stale = self.library.publish([(r, o)], docs, actor="reviewer")["plan"]
        self.publish(example(code="000002"))
        with self.assertRaisesRegex(ValueError, "预览"):
            self.publish(old, confirm=stale)
        with self.assertRaisesRegex(ValueError, "重复"):
            self.publish(example(code="000002"), example(code="000002"))
        self.assertEqual(self.library.feed()["head"], 3)

    def test_new_batch_and_prior_history_have_verifiable_provenance_and_a_consistent_backup(
        self,
    ):
        self.publish(
            example(),
            example(as_of="2026-02-28", amount="9.54"),
            example(code="000003"),
        )
        versions = self.library.history("XSHE", "000001")
        self.assertEqual(
            self.library.record(versions[0]["id"])["previous"], versions[1]["id"]
        )
        info = self.library.verify()
        self.assertEqual(
            [
                info[k]
                for k in [
                    "instruments",
                    "revisions",
                    "levels",
                    "links",
                    "reports",
                    "publications",
                ]
            ],
            [2, 3, 3, 3, 1, 1],
        )
        self.assertEqual(info["by_date"], {"2026-01-02": 2, "2026-02-28": 1})
        copy = self.path.parent / "recovery" / "test.sqlite3"
        self.library.backup(copy)
        self.assertEqual(copy.stat().st_mode & 0o777, 0o600)
        other = Catalog(copy, readonly=True)
        self.assertEqual(other.verify(), info)
        self.publish(example(code="000004"))
        self.assertEqual(other.feed()["head"], 3)
        self.assertEqual(len(self.library.audit()), 2)
        self.assertEqual(self.library.audit()[0]["count"], 1)
        with self.assertRaises(FileExistsError):
            self.library.backup(copy)
        self.assertEqual(other.verify(), info)

    def test_incomplete_document_rolls_back_every_revision_and_audit_record(self):
        bad = example(code="000003", body="新材料")
        next(iter(bad[2].values()))["raw"] = b"corrupt"
        with self.assertRaisesRegex(ValueError, "指纹"):
            self.publish(example(), bad)
        self.assertEqual(self.library.feed()["head"], 0)
        self.assertEqual(self.library.audit(), [])
        with self.assertRaises(ValueError):
            read = Catalog(self.path, readonly=True)
            rev, origin, docs = example()
            read.publish([(rev, origin)], docs, actor="operator", confirm="test")

    def test_replaying_a_historical_source_does_not_reactivate_a_withdrawal(self):
        original = example()
        retired = example()
        retired[0].update(status="withdrawn", reason="复核后撤回")
        self.publish(original)
        self.publish(retired)
        revision, origin, docs = original
        plan = self.library.publish([(revision, origin)], docs, actor="reviewer")
        self.assertEqual(plan["restorations"], 1)
        with self.assertRaisesRegex(ValueError, "恢复"):
            self.publish(original)
        self.assertEqual(
            self.library.history("XSHE", "000001")[0]["status"], "withdrawn"
        )
        self.library.publish(
            [(revision, origin)],
            docs,
            actor="reviewer",
            confirm=plan["plan"],
            allow_restore=True,
        )
        self.assertEqual(self.library.history("XSHE", "000001")[0]["status"], "review")

    def test_untouched_csv_rows_are_not_revisions_while_batch_seals_check_entire_sources(
        self,
    ):
        one, two = example(), example(code="000003")
        for item in (one, two):
            item[1]["sources"][0]["sha256"] = "old"
        self.publish(one, two)
        one = example(amount="9.75")
        for item in (one, two):
            item[1]["sources"][0]["sha256"] = "new"
        result = self.publish(one, two)
        self.assertEqual(result["added"], 1)
        self.assertEqual(self.library.verify()["revisions"], 3)

    def test_backfill_keeps_recorded_predecessor_and_computes_calendar_predecessor(
        self,
    ):
        self.publish(example(as_of="2026-01-01"), example(as_of="2026-03-01"))
        self.publish(example(as_of="2026-02-01"))
        march, feb, jan = self.library.history("XSHE", "000001")
        detail = self.library.record(march["id"])
        self.assertEqual(detail["previous"], jan["id"])
        self.assertEqual(detail["chronological_previous"], feb["id"])
        self.assertEqual(
            self.library.record(feb["id"])["chronological_previous"], jan["id"]
        )
