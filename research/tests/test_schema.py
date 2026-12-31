"""The published SQL must be usable on its own, with no host files."""

import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

from research.access import Devices
from research.catalog import Catalog
from research.rights import Rights
from research.tests.test_catalog import example


class PublicSchema(unittest.TestCase):
    def test_empty_sql_databases_accept_a_publication_but_no_preexisting_grants(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)

        def create(name):
            sql = Path(__file__).resolve().parents[1] / (name + ".sql")
            path = Path(tmp.name) / (name + ".sqlite3")
            path.touch(mode=0o600)
            with closing(sqlite3.connect(path)) as db:
                db.executescript(sql.read_text(encoding="utf-8"))
                self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])
            return path

        catalog = Catalog(create("catalog"))
        self.assertEqual(catalog.feed()["head"], 0)
        devices = Devices(create("access"))
        rights = Rights(create("rights"))
        self.assertEqual(devices.list(), [])
        self.assertEqual(rights.devices(devices), [])

        item, origin, reports = example()
        records = [(item, origin)]
        preview = catalog.publish(records, reports, actor="test")
        catalog.publish(records, reports, actor="test", confirm=preview["plan"])
        self.assertEqual(catalog.verify()["revisions"], 1)
        with closing(sqlite3.connect(catalog.path)) as db:
            self.assertEqual(
                db.execute("SELECT code, price FROM current_levels").fetchall(),
                [("000001", "12.30")],
            )
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("DELETE FROM revisions")
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("UPDATE reports SET title = 'changed'")
