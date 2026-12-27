"""Exercise the author interface without using any default Chime directories."""

import io
import json
import os
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from research.__main__ import main
from research.access import Devices
from research.tests.test_importer import source


class CliTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.store = self.root / "test-store"
        docs = self.root / "原件"
        docs.mkdir()
        (docs / "研报.md").write_text("# 示例\n\n## 演示股份\n")
        (docs / "对照.csv").write_text("代码,档位\n000001,12.30\n")
        self.draft = self.root / "input.json"
        self.draft.write_text(json.dumps([source()]))

    def run_cmd(self, *args, status=0):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            result = main(["--data", str(self.store), *map(str, args)])
        self.assertEqual(result, status, err.getvalue())
        return json.loads((out if not result else err).getvalue())

    def test_publish_review_revise_withdraw_backup_and_audit_through_cli(self):
        cmd = [
            "publish",
            "--input",
            self.draft,
            "--root",
            self.root,
            "--actor",
            "tester",
        ]
        p = self.run_cmd(*cmd)
        self.assertEqual(p["added"], 1)
        self.assertEqual(self.run_cmd("history", "XSHE", "000001"), [])
        self.run_cmd(*cmd, "--confirm", p["plan"])
        preview = self.run_cmd("preview", "XSHE", "000001", "base")
        self.assertEqual(preview["params"]["target_price"], 12.3)
        rid = preview["revision"]
        self.assertEqual(self.run_cmd("detail", rid)["actor"], "tester")
        self.assertEqual(self.run_cmd(*cmd)["added"], 0)
        self.draft.write_text(
            json.dumps([dict(source(), reason="先撤回", status="withdrawn")])
        )
        p = self.run_cmd(*cmd)
        self.assertEqual(p["same_day_corrections"], 1)
        self.run_cmd(*cmd, "--confirm", p["plan"])
        self.run_cmd("preview", "XSHE", "000001", "base", status=1)
        self.assertEqual(len(self.run_cmd("history", "XSHE", "000001")), 2)
        self.assertEqual(len(self.run_cmd("audit")["publications"]), 2)
        self.assertEqual(
            self.run_cmd("backup", self.root / "backup" / "lib.sqlite3"),
            self.run_cmd("verify"),
        )
        self.assertFalse((self.root / "workspace.json").exists())

    def test_authorization_cli_never_displays_an_existing_secret(self):
        invite = self.run_cmd("pair", "阅读器")
        self.assertNotIn(invite["code"], str(self.run_cmd("devices")))
        self.assertTrue(self.run_cmd("revoke", invite["device"])["revoked"])
        self.assertEqual(self.run_cmd("devices")[0]["state"], "revoked")

    @unittest.skipUnless(os.environ.get("CHIME_TEST_BIN"), "requires Chime")
    def test_host_can_preview_and_try_a_hong_kong_level_in_an_isolated_folder(self):
        draft = source()
        draft.update(market="XHKG", code="00386", currency="HKD")
        draft["levels"][0]["price"] = "4.645"
        self.draft.write_text(json.dumps([draft]))
        (self.root / "原件/对照.csv").write_text("代码,档位\n00386,4.645\n")
        cmd = [
            "publish",
            "--input",
            self.draft,
            "--root",
            self.root,
            "--actor",
            "tester",
        ]
        self.run_cmd(*cmd, "--confirm", self.run_cmd(*cmd)["plan"])
        level = ["XHKG", "00386", "base"]
        preview = self.run_cmd("preview", *level)
        self.assertEqual(preview["params"]["market_symbol"], "hk00386")
        self.assertEqual(preview["params"]["target_price"], 4.645)
        trial = [
            "simulate",
            *level,
            "--binary",
            os.environ["CHIME_TEST_BIN"],
            "--profile",
            self.root / "trial",
            "--revision",
            preview["revision"],
        ]
        self.assertTrue(self.run_cmd(*trial)["changed"])
        self.assertTrue(self.run_cmd(*trial)["replayed"])

    def test_host_grants_one_active_device_additions_only_and_can_return_it_to_read_only(
        self,
    ):
        mac = self.run_cmd("pair", "Mac")
        phone = self.run_cmd("pair", "Phone")
        self.run_cmd("watch-grant", mac["device"], status=1)
        devices = Devices(self.store / "access.sqlite3")
        paired = devices.pair(mac["code"])
        devices.pair(phone["code"])
        self.assertEqual(
            [r["can_add"] for r in self.run_cmd("watch-devices")], [False, False]
        )
        self.run_cmd("watch-grant", mac["device"][:8], status=1)
        self.assertTrue(self.run_cmd("watch-grant", mac["device"])["can_add"])
        self.assertEqual(
            [r["can_add"] for r in self.run_cmd("watch-devices")], [True, False]
        )
        self.assertFalse(self.run_cmd("watch-revoke", mac["device"])["can_add"])
        self.assertIsNotNone(devices.authenticate(paired["token"]))
        events = self.run_cmd("watch-audit")
        self.assertEqual([r["event"] for r in events], ["grant", "revoke"])
        self.assertNotIn(paired["token"], str(events))
        self.run_cmd("revoke", mac["device"])
        self.run_cmd("watch-grant", mac["device"], status=1)
        self.assertEqual([r["label"] for r in self.run_cmd("watch-devices")], ["Phone"])

    def test_saving_a_draft_from_a_revision_can_be_reviewed_and_republished_without_losing_its_sources(
        self,
    ):
        args = [
            "publish",
            "--input",
            self.draft,
            "--root",
            self.root,
            "--actor",
            "analyst",
        ]
        self.run_cmd(*args, "--confirm", self.run_cmd(*args)["plan"])
        target = self.root / "staging" / "editing.json"
        result = self.run_cmd("draft", "XSHE", "000001", "--out", target)
        self.assertEqual(
            result["revision"], self.run_cmd("history", "XSHE", "000001")[0]["id"]
        )
        self.assertEqual(target.stat().st_mode & 0o777, 0o600)
        self.run_cmd("draft", "XSHE", "000001", "--out", target, status=1)
        edit = json.loads(target.read_text())[0]
        self.assertNotIn("actor", edit)
        self.assertNotIn("cells", str(edit))
        self.assertEqual(edit["levels"][0]["source"]["path"], "原件/对照.csv")
        args[2] = target
        self.assertEqual(self.run_cmd(*args)["added"], 0)
        edit.update(as_of="2026-01-03", reason="更新来源数据")
        edit["levels"][0]["price"] = "12.20"
        target.write_text(json.dumps([edit]))
        self.run_cmd(*args, status=1)
        (self.root / "原件" / "对照.csv").write_text("代码,档位\n000001,12.20\n")
        self.run_cmd(*args, "--confirm", self.run_cmd(*args)["plan"])
        self.assertEqual(
            [
                i["levels"][0]["price"]
                for i in self.run_cmd("history", "XSHE", "000001")
            ],
            ["12.20", "12.30"],
        )
