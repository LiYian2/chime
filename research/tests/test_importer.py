"""Import behaviour, reported facts and private provenance."""

import json
import sqlite3
import tempfile
import unittest
from copy import deepcopy
from datetime import datetime
from hashlib import sha256
from pathlib import Path

from research.catalog import Catalog
from research.importer import load_batch
from research.tests.test_catalog import example


def source():
    rev = example()[0]
    rev["reports"] = [
        {
            "path": "原件/研报.md",
            "anchor": "r1",
            "heading": "演示股份",
            "label": "本轮复核",
        }
    ]
    rev["sources"] = [{"path": "原件/对照.csv", "row": 2, "columns": ["代码", "档位"]}]
    return rev


class ImportTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.d = self.root / "原件"
        self.d.mkdir()
        self.md = self.d / "研报.md"
        self.md.write_text(
            '# 联合复核\n\n<a id="r1"></a>\n## 演示股份\n\n**重新核对**见正文。'
        )
        self.csv = self.d / "对照.csv"
        self.csv.write_text(
            '\ufeff代码,档位,手记\n000001,12.30,"内部\n笔记"\n000002,,暂无\n'
        )
        self.source = self.root / "draft.json"
        self.lib = Catalog(self.root / "data" / "catalog.sqlite3")

    def batch(self, items):
        self.source.write_text(json.dumps(items, ensure_ascii=False))
        return load_batch(self.source, root=self.root)

    def test_revision_follows_csv_row_and_frozen_section_without_publishing_private_cells(
        self,
    ):
        rev = source()
        records, docs = self.batch([rev])
        plan = self.lib.publish(records, docs, actor="operator")
        self.lib.publish(records, docs, actor="operator", confirm=plan["plan"])
        rid = self.lib.feed()["revisions"][0]["id"]
        origin = self.lib.record(rid)["origin"]
        self.assertEqual(
            origin["sources"][0]["cells"], {"代码": "000001", "档位": "12.30"}
        )
        self.assertEqual(
            origin["sources"][0]["sha256"], sha256(self.csv.read_bytes()).hexdigest()
        )
        page = self.lib.feed()
        self.assertNotIn("原件", str(page))
        self.assertNotIn("cells", str(page))
        link = page["revisions"][0]["reports"][0]
        self.assertEqual((link["anchor"], link["title"]), ("r1", "联合复核"))
        self.assertEqual(link["file"], "研报.md")
        self.assertAlmostEqual(
            datetime.fromisoformat(link["file_modified_at"]).timestamp(),
            self.md.stat().st_mtime,
            places=4,
        )
        self.assertEqual(self.lib.history("XSHE", "000001")[0]["reports"], [link])
        self.md.write_text("## 演示股份\n下一轮")
        self.assertIn('id="r1"', self.lib.report(link["id"])["html"])
        self.assertIn("重新核对", self.lib.report(link["id"])["html"])
        new = self.batch([rev])[0][0][0]
        self.assertNotEqual(link["id"], new["reports"][0]["id"])
        self.assertTrue(new["reports"][0]["anchor"].startswith("section-"))

    def staging(self, amount="12.30"):
        path = self.root / "source.sqlite3"
        db = sqlite3.connect(path)
        with db:
            db.executescript("""
                CREATE TABLE files(id INTEGER PRIMARY KEY,path TEXT UNIQUE,sha256 TEXT);
                CREATE TABLE export_rows(seq INTEGER PRIMARY KEY,payload TEXT);
                CREATE TABLE levels(seq INTEGER,key TEXT,file_id INTEGER,row_num INTEGER,column_name TEXT,price TEXT);
            """)
            db.executemany(
                "INSERT INTO files(path,sha256) VALUES(?,?)",
                [
                    (str(p.relative_to(self.root)), sha256(p.read_bytes()).hexdigest())
                    for p in (self.csv, self.md)
                ],
            )
            db.execute("INSERT INTO export_rows VALUES(1,?)", (json.dumps(source()),))
            db.execute("INSERT INTO levels VALUES(1,'base',1,2,'档位',?)", (amount,))
        db.close()
        path.chmod(0o600)
        return path

    def test_staging_database_proves_which_column_each_price_used_and_detects_post_build_changes(
        self,
    ):
        db = self.staging()
        items, _docs = load_batch(db, root=self.root)
        level = items[0][0]["levels"][0]
        self.assertEqual(
            level["source"], {"file": "对照.csv", "row": 2, "column": "档位"}
        )
        self.md.write_text("# 别的版本")
        with self.assertRaisesRegex(ValueError, "版本不符"):
            load_batch(db, root=self.root)

    def test_inconsistent_level_and_exported_record_aborts_the_import(self):
        db = self.staging("33")
        with self.assertRaisesRegex(ValueError, "档位"):
            load_batch(db, root=self.root)

    def test_mismatched_security_illegal_prices_hidden_paths_and_ambiguous_records_are_rejected(
        self,
    ):
        for change in [
            {"code": "000002"},
            {"code": "00001"},
            {"code": "000001", "currency": "HKD"},
            {"ask": True},
            {"quote_date": None},
            {"quote_date": "2026-03-01"},
            {"eligible": 1},
            {"close": "0"},
            {"close": "1.000000001"},
            {"close": "1e3"},
            {"status": "suggested"},
            {"secret": "never publish"},
            {"reason": "/home/author/project"},
            {"valid_until": "2025-01-01"},
            {
                "levels": [
                    source()["levels"][0],
                    dict(source()["levels"][0], key="second"),
                ]
            },
            {"sources": [dict(source()["sources"][0], row=3)]},
            {"sources": [dict(source()["sources"][0], columns=["代码", "不存在"])]},
            {"reports": [dict(source()["reports"][0], path="../原件/研报.md")]},
            {"reports": [dict(source()["reports"][0], anchor="无", heading="找不到")]},
        ]:
            with self.subTest(list(change)), self.assertRaises(ValueError):
                self.batch([dict(source(), **change)])
        self.csv.rename(self.d / "原版.csv")
        self.csv.symlink_to(self.d / "原版.csv")
        with self.assertRaises(ValueError):
            self.batch([source()])
        self.assertEqual(self.lib.feed()["head"], 0)

    def test_unknown_or_missing_levels_remain_empty(self):
        record = deepcopy(source())
        record.update(code="000002", eligible=None, levels=[])
        record["sources"][0]["row"] = 3
        self.assertEqual(self.batch([record])[0][0][0]["levels"], [])

    def test_manual_json_needs_exact_unambiguous_numeric_source_column(self):
        wrong = source()
        wrong["levels"][0]["price"] = "99.10"
        with self.assertRaisesRegex(ValueError, "档位"):
            self.batch([wrong])
        self.csv.write_text("代码,档位,低档\n000001,12.30,12.30\n")
        mixed = source()
        mixed["sources"][0]["columns"].append("低档")
        with self.assertRaisesRegex(ValueError, "档位"):
            self.batch([mixed])
        pick = {"path": "原件/对照.csv", "row": 2, "column": "低档"}
        mixed["levels"][0]["source"] = pick
        processed = self.batch([mixed])[0][0][0]
        self.assertEqual(processed["levels"][0]["source"]["column"], "低档")
        pick["column"] = "缺列"
        with self.assertRaisesRegex(ValueError, "档位"):
            self.batch([mixed])

    def test_a_future_typo_must_not_block_following_reviews(self):
        with self.assertRaisesRegex(ValueError, "未来"):
            self.batch([dict(source(), as_of="2099-01-02")])

    def test_same_file_basename_and_value_still_identify_the_exact_price_source(self):
        from research.importer import write_draft

        (self.root / "次轮").mkdir()
        (self.root / "次轮" / "对照.csv").write_bytes(self.csv.read_bytes())
        r = source()
        r["sources"].append({**r["sources"][0], "path": "次轮/对照.csv"})
        r["levels"][0]["source"] = {"path": "原件/对照.csv", "row": 2, "column": "档位"}
        for number, label in enumerate(("原件", "次轮")):
            price_ref = r["levels"][0]["source"]
            price_ref["path"] = label + "/对照.csv"
            rows, docs = self.batch([r])
            plan = self.lib.publish(rows, docs, actor="test")
            self.assertEqual(plan["added"], 1)
            self.lib.publish(rows, docs, actor="test", confirm=plan["plan"])
            latest = self.lib.history("XSHE", "000001")[0]
            self.assertNotIn("次轮/", str(latest))
            draft = self.root / f"draft-{number}.json"
            write_draft(self.lib.record(latest["id"]), draft)
            self.assertEqual(
                json.loads(draft.read_bytes())[0]["levels"][0]["source"], price_ref
            )
            again, files = load_batch(draft, root=self.root)
            self.assertEqual(self.lib.publish(again, files, actor="test")["added"], 0)

    def test_quotes_or_stock_codes_cannot_silently_become_targets(self):
        r = source()
        self.csv.write_text(
            "代码,档位,收盘价,卖一,收入\n000001,12.30,13.69,13.70,43.60\n"
        )
        r["sources"][0]["columns"].extend(["收盘价", "卖一", "收入"])
        for column, price in [
            ("收盘价", "13.69"),
            ("卖一", "13.70"),
            ("收入", "43.60"),
        ]:
            r["levels"][0]["price"] = price
            with self.subTest(column), self.assertRaisesRegex(ValueError, "档位"):
                self.batch([r])
        r["levels"][0].update(
            price="13.69",
            source={"path": "原件/对照.csv", "row": 2, "column": "收盘价"},
        )
        with self.assertRaisesRegex(ValueError, "档位"):
            self.batch([r])
        path = self.staging("000001")
        db = sqlite3.connect(path)
        with db:
            new = source()
            new["levels"][0]["price"] = "000001"
            db.execute("UPDATE export_rows SET payload=?", (json.dumps(new),))
            db.execute("UPDATE levels SET column_name='代码'")
        db.close()
        with self.assertRaisesRegex(ValueError, "档位"):
            load_batch(path, root=self.root)
