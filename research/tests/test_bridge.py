"""Public HTTP-free Chime bridge tests using only synthetic library and CLI data."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from research import bridge


def revision(**changes):
    return {
        "id": "a83fa865-8b2f-4cd8-92e2-fc59228c49c9",
        "seq": 1,
        "market": "XSHG",
        "code": "510300",
        "currency": "CNY",
        "name": "private-title",
        "status": "review",
        "eligible": None,
        "valid_until": None,
        "levels": [
            {
                "key": "buy1",
                "label": "private-level",
                "price": "3.921",
                "direction": "buy_below",
                "role": "primary",
                "note": "private-note",
            }
        ],
        "report": "/private-report",
        **changes,
    }


class Preview(unittest.TestCase):
    def test_hkd_monitoring_excludes_both_usd_ranges_but_keeps_neighboring_codes(self):
        for code in ("09000", "09234", "09599", "09700", "09800", "09849"):
            row = revision(market="XHKG", code=code, currency="HKD")
            self.assertIs(bridge.is_hk_code(code), False)
            with self.subTest(code=code), self.assertRaises(ValueError):
                bridge.preview(row, "buy1", hong_kong=True)
        for code in ("00001", "08999", "09600", "09699", "09850", "09999"):
            with self.subTest(code=code):
                self.assertIs(bridge.is_hk_code(code), True)
                row = revision(market="XHKG", code=code, currency="HKD")
                params = bridge.preview(row, "buy1", hong_kong=True)
                self.assertEqual(params["market_symbol"], "hk" + code)
        for invalid in ("00000", "700", "000700", "８００００", "80700", None, 700):
            self.assertIs(bridge.is_hk_code(invalid), False)

    def test_hong_kong_quotes_require_explicit_support_and_preserve_five_digits(self):
        row = revision(market="XHKG", code="00700", currency="HKD")
        with self.assertRaises(ValueError):
            bridge.preview(row, "buy1")
        params = bridge.preview(row, "buy1", hong_kong=True)
        self.assertEqual(params["market_symbol"], "hk00700")
        self.assertEqual(params["code"], "00700")
        self.assertEqual(params["target_price"], 3.921)
        for override in (
            {"code": "00000"},
            {"code": "80700"},
            {"code": "90700"},
            {"code": "10700"},
            {"code": "700"},
            {"code": "000700"},
            {"code": "００７００"},
            {"currency": "CNY"},
            {"market": "XSHE"},
        ):
            with self.subTest(override=override), self.assertRaises(ValueError):
                bridge.preview({**row, **override}, "buy1", hong_kong=True)
        row["levels"][0]["price"] = "3.9211"
        with self.assertRaises(ValueError):
            bridge.preview(row, "buy1", hong_kong=True)

    def test_selected_level_is_stable_and_contains_no_research_text(self):
        initial = revision()
        params = bridge.preview(initial, "buy1")
        self.assertEqual(params["analysis_source"], "research:" + initial["id"])
        self.assertEqual(params["target_price"], 3.921)
        self.assertEqual(params["buffer_percent"], 0)
        self.assertEqual(params["market_symbol"], "sh510300")
        self.assertEqual(params["direction"], "buy_below")
        self.assertNotIn("private", json.dumps(params))
        later = revision(id="72254203-3d8c-4086-a013-602c2abe2b33", seq=2, name="new")
        later["levels"][0]["price"] = "3.920"
        later["levels"].append(
            dict(later["levels"][0], key="second", role="alternative")
        )
        revised = bridge.preview(later, "buy1")
        self.assertEqual(params["id"], revised["id"])
        self.assertNotEqual(revised["analysis_source"], params["analysis_source"])
        self.assertNotEqual(bridge.preview(later, "second")["id"], params["id"])

    def test_only_named_actionable_reviewed_level_can_be_previewed(self):
        invalid = [
            {"eligible": False},
            {"eligible": 1},
            {"status": "withdrawn"},
            {"status": "inactive"},
            {"status": None},
            {"id": "private-id"},
            {"seq": 0},
            {"levels": None},
            {"levels": []},
            {"levels": revision()["levels"] * 2},
        ]
        for change in invalid:
            with self.subTest(change=change), self.assertRaises(ValueError):
                bridge.preview(revision(**change), "buy1")
        for change in (
            {"role": "scenario"},
            {"direction": "private"},
            {"key": "other"},
        ):
            row = revision()
            row["levels"][0].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                bridge.preview(row, "buy1")
        private = revision()
        private["levels"][0]["key"] = "private key"
        with self.assertRaises(ValueError):
            bridge.preview(private, "private key")

    def test_exchange_and_tick_precision_must_match_chime(self):
        for market, code, symbol, price in (
            ("XSHG", "600000", "sh600000", "8.12"),
            ("XSHE", "159915", "sz159915", "1.023"),
            ("XSHE", "000001", "sz000001", "10.02000000"),
            ("XBSE", "920001", "bj920001", "8"),
        ):
            row = revision(market=market, code=code)
            row["levels"][0].update(price=price, direction="sell_above")
            with self.subTest(symbol=symbol):
                params = bridge.preview(row, "buy1")
                self.assertEqual(params["market_symbol"], symbol)
                self.assertEqual(params["direction"], "sell_above")
        for change in (
            {"market": "XHKG", "code": "00700"},
            {"market": "XSHE"},
            {"currency": "HKD"},
            {"code": "999999"},
            {"code": "６０００００"},
            {"code": "600000"},
            {"market": "XBSE", "code": "921001"},
            {"code": 123456},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                bridge.preview(revision(**change), "buy1")
        for price in (
            None,
            True,
            3.1,
            "",
            "0",
            "-3",
            "1E2",
            "NaN",
            "inf",
            "3.1234",
            "9007199254740993",
        ):
            row = revision()
            row["levels"][0]["price"] = price
            with self.subTest(price=price), self.assertRaises(ValueError):
                bridge.preview(row, "buy1")

    def test_incomplete_revision_cannot_become_an_unrestricted_rule(self):
        for field in ("eligible", "valid_until", "status", "currency", "code"):
            row = revision()
            del row[field]
            with self.subTest(field=field), self.assertRaises(ValueError):
                bridge.preview(row, "buy1")
        row = revision()
        del row["levels"][0]["price"]
        with self.assertRaises(ValueError):
            bridge.preview(row, "buy1")

    def test_valid_through_shanghai_trading_day(self):
        row = revision(valid_until="2099-12-31")
        self.assertEqual(bridge.preview(row, "buy1")["expires_at_ms"], 4102416000000)
        self.assertIsNone(bridge.preview(revision(), "buy1").get("expires_at_ms"))
        for text in ("2001-12-31", "2099-02-29", "20991231", True, ""):
            with self.subTest(text=text), self.assertRaises(ValueError):
                bridge.preview(revision(valid_until=text), "buy1")


CHIME_TEST_BIN = os.environ.get("CHIME_TEST_BIN")


@unittest.skipUnless(
    CHIME_TEST_BIN, "set CHIME_TEST_BIN to an absolute chime-desktop executable"
)
class Simulate(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=Path.cwd())
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        self.profile = self.folder / "profile"
        self.binary = Path(CHIME_TEST_BIN)
        self.row = revision()

    def cli(self, action, **params):
        req = {"action": action, "params": params, "actor": "manual"}
        reply = subprocess.run(
            [self.binary, "--data-dir", self.profile, "cli", "-", "--defer-sync"],
            input=json.dumps(req).encode(),
            capture_output=True,
            check=True,
            timeout=10,
            cwd=self.folder,
            env={"HOME": str(self.folder), "CHIME_DATA_DIR": str(self.profile)},
        )
        return json.loads(reply.stdout)["result"]

    def simulate(self, **options):
        args = {
            "binary": self.binary,
            "profile": self.profile,
            "expected_revision": self.row["id"],
        }
        return bridge.publish(self.row, "buy1", **{**args, **options})

    def test_publish_once_has_a_receipt_and_replays_in_an_empty_profile(self):
        initial = self.simulate()
        replay = self.simulate()
        self.assertTrue(initial["changed"])
        self.assertFalse(replay["changed"])
        self.assertTrue(replay["replayed"])
        self.assertEqual(initial["audit_id"], replay["audit_id"])
        rule_id = initial["result"]["id"]
        self.assertEqual(rule_id, bridge.preview(self.row, "buy1")["id"])
        self.assertEqual([rule_id], [item["id"] for item in self.cli("price.list")])
        history = self.cli("audit.list", record_id=rule_id)
        self.assertEqual(len(history), 1)
        self.assertEqual(history[0]["actor"], "research-simulation")
        self.assertIn(self.row["id"], history[0]["request_id"])
        self.assertNotIn("private", json.dumps(history))

    def test_no_implicit_or_existing_profile_or_stale_revision(self):
        for options in (
            {"profile": None},
            {"profile": Path("relative")},
            {"binary": Path("chime-desktop")},
            {"binary": self.folder / "private-binary"},
            {"expected_revision": ""},
            {"expected_revision": "72254203-3d8c-4086-a013-602c2abe2b33"},
        ):
            with self.subTest(options=options):
                with self.assertRaises(ValueError) as err:
                    self.simulate(**options)
                self.assertNotIn("private", str(err.exception))
                self.assertFalse(self.profile.exists())
        self.cli("price.add", code="510300", direction="buy_below", target_price=12.2)
        with self.assertRaises(ValueError):
            self.simulate()
        self.assertEqual(len(self.cli("price.list")), 1)
        linked = self.folder / "linked"
        blank = self.folder / "blank"
        blank.mkdir(mode=0o700)
        linked.symlink_to(blank, target_is_directory=True)
        with self.assertRaises(ValueError):
            self.simulate(profile=linked)
        self.assertEqual(list(blank.iterdir()), [])

    def test_retries_do_not_override_or_resurrect_a_manually_changed_rule(self):
        for operation in (
            {"name": "private-manual"},
            {"is_enabled": False},
            {"target_price": 2.100},
            None,
        ):
            with self.subTest(operation=operation):
                self.profile = self.folder / (
                    "profile_" + (next(iter(operation)) if operation else "deleted")
                )
                rule_id = self.simulate()["result"]["id"]
                if operation:
                    self.cli("price.update", id=rule_id, **operation)
                else:
                    self.cli("price.delete", id=rule_id)
                before = self.cli("price.list")
                history = self.cli("audit.list")
                with self.assertRaises(ValueError) as err:
                    self.simulate()
                self.assertNotIn("private-manual", str(err.exception))
                self.assertEqual(self.cli("price.list"), before)
                self.assertEqual(self.cli("audit.list"), history)

    def test_duplicate_or_new_revision_requires_manual_review(self):
        self.simulate()
        self.cli(
            "price.add",
            id="manual",
            code="510300",
            target_price=3.921,
            direction="buy_below",
        )
        with self.assertRaises(ValueError):
            self.simulate()
        self.row = revision(id="72254203-3d8c-4086-a013-602c2abe2b33", seq=2)
        self.row["levels"][0]["price"] = "3.800"
        with self.assertRaises(ValueError):
            self.simulate()
        self.row["code"] = "510310"
        self.cli(
            "price.add",
            id="disabled",
            code="510310",
            target_price=3.800,
            direction="buy_below",
            is_enabled=False,
        )
        with self.assertRaises(ValueError):
            self.simulate()
        self.assertEqual(len(self.cli("audit.list")), 3)

    def test_concurrent_cli_write_is_not_retried_blindly(self):
        # Forward every request to the actual CLI, injecting one real writer just
        # before price.add, after the bridge has obtained the current version.
        racer = self.folder / "competing-cli"
        racer.write_text(f"""#!{sys.executable}
import json, subprocess, sys
command = [{str(self.binary)!r}, *sys.argv[1:]]
payload = sys.stdin.buffer.read()
if json.loads(payload)["action"] == "price.add":
    manual = dict(actor="manual", action="price.add", params=dict(
        id="competitor", code="510310", target_price=1.234, direction="buy_below"))
    subprocess.run(command, input=json.dumps(manual).encode(), check=True, capture_output=True)
sys.exit(subprocess.run(command, input=payload).returncode)
""")
        racer.chmod(0o700)
        with self.assertRaisesRegex(ValueError, "工作区已更改"):
            self.simulate(binary=racer)
        self.assertEqual([r["id"] for r in self.cli("price.list")], ["competitor"])

    def test_active_default_paths_and_inherited_sync_are_not_used(self):
        for name in ("Library/Application Support", ".local/share", "xdg"):
            (self.folder / name).mkdir(parents=True)
        ambient = {
            "HOME": str(self.folder),
            "XDG_DATA_HOME": str(self.folder / "xdg"),
            "CHIME_DATA_DIR": str(self.folder / "live"),
            "CHIME_SYNC_PATH": str(self.folder / "sync"),
        }
        with patch.dict(os.environ, ambient):
            for name in (
                "live",
                "Library/Application Support/chime",
                ".local/share/chime",
                "xdg/chime",
            ):
                with self.subTest(name=name):
                    active = self.folder / name
                    with self.assertRaises(ValueError):
                        self.simulate(profile=active)
                    self.assertFalse(active.exists())
            self.assertTrue(self.simulate()["changed"])
            self.assertFalse((self.folder / "sync").exists())

    def test_incompatible_or_failed_cli_does_not_expose_private_errors(self):
        incompatible = self.folder / "private-cli"
        for reply in (
            "[1,2]",
            '{"ok":true,"action":"price.list","sync":{"state":"off"}}',
            "bad",
        ):
            with self.subTest(reply=reply):
                incompatible.write_text(
                    f"#!{sys.executable}\nimport sys\nprint({reply!r})\nprint('private',file=sys.stderr)\n"
                )
                incompatible.chmod(0o700)
                with self.assertRaises(ValueError) as caught:
                    self.simulate(binary=incompatible)
                self.assertNotIn("private", str(caught.exception))
