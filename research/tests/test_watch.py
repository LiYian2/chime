"""Research selection and Chime transactions, always in disposable profiles."""

import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch

from research import bridge
from research.catalog import Catalog
from research.tests.test_catalog import example
from research.watch import Watch, WatchError


class Library(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=Path.cwd())
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.writer = Catalog(self.root / "catalog.sqlite3")
        self.library = Catalog(self.writer.path, readonly=True)
        self.device = "test-device"
        self.profile = self.root / "private-profile"
        self.item = self.publish()

    def trial(self):
        self.profile.mkdir(mode=0o700)
        (self.profile / ".research-simulation").touch(mode=0o600)

    def fixture_cli(self, source):
        binary = self.root / "test-chime"
        binary.write_text(f"#!{sys.executable} -B\n{source}\n")
        binary.chmod(0o700)
        return binary

    def listing(self, rows):
        self.trial()
        reply = {
            "ok": True,
            "action": "price.list",
            "version": "v2-private",
            "sync": {"state": "off"},
            "result": rows,
        }
        binary = self.fixture_cli(
            "import json,sys\n"
            "assert json.load(sys.stdin) == {'action':'price.list','params':{'include_deleted':True}}\n"
            f"print({json.dumps(reply)!r})"
        )
        return Watch(self.library, binary, self.profile)

    def publish(self, **changes):
        row, origin, docs = example()
        row.update(changes)
        rows = [(row, origin)]
        plan = self.writer.publish(rows, docs, actor="reviewer")
        self.writer.publish(rows, docs, actor="reviewer", confirm=plan["plan"])
        latest = self.writer.history(row["market"], row["code"])[0]
        return {"revision": latest["id"], "key": "base"}


class RequestValidation(Library):
    def test_only_exact_level_references_reach_preview(self):
        watch = Watch(self.library, self.root / "missing", self.profile)
        for batch in (
            [],
            [self.item] * 25,
            [dict(self.item, target_price=999)],
            [dict(self.item, revision="../private-source")],
            [dict(self.item, key="other/path")],
            [{"key": "base"}],
            [dict(self.item, key=False)],
            self.item,
            [None],
        ):
            with self.subTest(batch=batch), self.assertRaises(WatchError) as err:
                watch.preview(self.device, batch)
            self.assertEqual(err.exception.status, 400)
            self.assertNotIn("private", str(err.exception))
        self.assertFalse(self.profile.exists())

    def test_invalid_revisions_give_safe_per_level_reasons_before_contacting_chime(
        self,
    ):
        expired = self.publish(code="000002", valid_until="2001-01-01")
        inactive = self.publish(code="000003", status="inactive")
        rejected = self.publish(code="000004", eligible=False)
        old = self.item.copy()
        current = self.publish(as_of="2026-01-12", status="withdrawn")
        scenario = self.publish(
            code="000005",
            levels=[dict(example()[0]["levels"][0], role="scenario")],
        )
        unknown = dict(old, revision="00000000-0000-0000-0000-000000000000")
        refs = [old, unknown, expired, inactive, rejected, current, scenario]
        result = Watch(self.library, self.root / "missing", self.profile).preview(
            self.device, refs
        )
        self.assertEqual(set(result), {"mode", "plan", "items"})
        self.assertIsNone(result["plan"])
        self.assertEqual(result["mode"], "trial")
        statuses = ["stale", "stale", "expired"] + ["unsupported"] * 4
        self.assertEqual(len(result["items"]), len(refs))
        for ref, entry, status in zip(refs, result["items"], statuses, strict=True):
            self.assertTrue(entry["reason"])
            self.assertEqual(
                entry, {**ref, "status": status, "reason": entry["reason"]}
            )
        self.assertFalse(self.profile.exists())

    def test_batch_rejects_duplicate_refs_and_equivalent_prices_even_for_other_keys(
        self,
    ):
        base = example()[0]["levels"][0]
        latest = self.publish(
            levels=[base, dict(base, key="second", role="alternative", price="12.300")]
        )
        refs = [latest, dict(latest, key="second"), latest]
        response = Watch(self.library, self.root / "missing", self.profile).preview(
            self.device, refs
        )
        self.assertIsNone(response["plan"])
        self.assertEqual([x["status"] for x in response["items"]], ["duplicate"] * 3)

    def test_inspection_checks_each_candidate_without_issuing_a_confirmation(self):
        base = example()[0]["levels"][0]
        latest = self.publish(
            levels=[base, dict(base, key="second", role="alternative", price="12.300")]
        )
        refs = [latest, dict(latest, key="second")]
        watch = self.listing([])
        candidates = watch.inspect(self.device, refs)
        self.assertEqual(set(candidates), {"mode", "items"})
        self.assertEqual([i["status"] for i in candidates["items"]], ["ready"] * 2)
        for ref in refs:
            self.assertTrue(watch.preview(self.device, [ref])["plan"])
        self.assertIsNone(watch.preview(self.device, refs)["plan"])

    def test_watch_cannot_be_configured_as_a_writer_or_with_an_unknown_mode(self):
        for catalog, mode in ((self.writer, "trial"), (self.library, "anything")):
            with self.assertRaises(WatchError) as err:
                Watch(catalog, self.root / "binary", self.profile, mode)
            self.assertEqual(err.exception.status, 400)
        self.assertFalse(self.profile.exists())

    def test_directory_and_file_ownership_boundaries_fail_before_running_a_command(
        self,
    ):
        binary = self.root / "chime"
        probe = self.root / "invoked"
        binary.write_text('#!/bin/sh\ntouch "' + str(probe) + '"\n')
        binary.chmod(0o700)
        trial = self.root / "trial"
        trial.mkdir(mode=0o700)
        (trial / ".research-simulation").touch(mode=0o600)
        work = self.root / "holder"
        work.mkdir(mode=0o700)
        (work / "workspace.json").touch(mode=0o600)
        shared = self.root / "shared"
        shared.mkdir(mode=0o700)
        (shared / "workspace.json").touch(mode=0o600)
        (shared / "workspace.json").chmod(0o644)
        linked = self.root / "link"
        linked.symlink_to(work, target_is_directory=True)
        blank = self.root / "blank"
        blank.mkdir(mode=0o700)
        for mode, path in (
            ("add", self.profile),
            ("add", linked),
            ("add", blank),
            ("add", trial),
            ("add", shared),
            ("trial", self.profile),
            ("trial", blank),
            ("trial", work),
            ("trial", linked),
            ("trial", Path("relative")),
        ):
            watch = Watch(self.library, binary, path, mode)
            with self.subTest(path=path, mode=mode):
                with self.assertRaises(WatchError) as err:
                    watch.preview(self.device, [self.item])
                self.assertEqual(err.exception.status, 503)
                self.assertNotIn(str(self.root), str(err.exception))
                self.assertFalse(probe.exists())
        self.assertFalse(self.profile.exists())
        self.assertEqual(list(blank.iterdir()), [])

    def test_trial_rejects_synchronized_or_malformed_chime_output_without_echoing_it(
        self,
    ):
        self.trial()
        for response in (
            "private-source",
            '{"ok":true,"action":"price.list","version":"v2","sync":{"state":"background"},"result":[]}',
            '{"ok":true,"action":"price.list","version":"v2","sync":{"state":"off"},"result":[{}]}',
            '{"ok":false,"error":{"code":"workspace","message":"private-source"}}',
        ):
            with self.subTest(response=response):
                binary = self.fixture_cli(f"print({response!r})")
                watch = Watch(self.library, binary, self.profile)
                with self.assertRaises(WatchError) as err:
                    watch.preview(self.device, [self.item])
                self.assertEqual(err.exception.status, 503)
                self.assertNotIn("private", str(err.exception))

    def test_only_fully_valid_batches_receive_opaque_confirmation_tickets(self):
        watch = self.listing([])
        invalid = dict(self.item, key="missing")
        mixed = watch.preview(self.device, [self.item, invalid])
        self.assertEqual(
            [x["status"] for x in mixed["items"]], ["ready", "unsupported"]
        )
        self.assertIsNone(mixed["plan"])
        valid = watch.preview(self.device, [self.item])
        self.assertIsInstance(valid["plan"], str)
        self.assertGreaterEqual(len(valid["plan"]), 32)
        self.assertNotIn("private", json.dumps(valid))
        self.assertNotEqual(
            valid["plan"], watch.preview(self.device, [self.item])["plan"]
        )

    def test_an_automatic_level_can_be_pinned_while_a_manual_one_stays_protected(self):
        refs, rows = [], []
        for index, selected in enumerate([True, False, None], 1):
            code = f"{index:06d}"
            refs.append(self.publish(code=code))
            rule = bridge.preview(self.writer.history("XSHE", code)[0], "base")
            rule.update(id=f"other-{index}", deleted=False, is_enabled=True)
            if selected is not None:
                rule["auto_selected"] = selected
            rows.append(rule)
        watch = self.listing(rows)
        badges = watch.inspect(self.device, refs)["items"]
        self.assertEqual([r["status"] for r in badges], ["ready", "ready", "exists"])
        self.assertIs(badges[0].get("automatic"), True)
        self.assertNotIn("automatic", badges[1])
        self.assertTrue(watch.preview(self.device, refs[:2])["plan"])
        self.assertIsNone(watch.preview(self.device, refs)["plan"])

    def test_existing_and_retired_rules_block_new_batches_without_disclosing_private_fields(
        self,
    ):
        refs, rows = [], []
        for index, change in enumerate(
            (
                {"id": "private-rule", "thesis": "private"},
                {"is_enabled": False},
                {"deleted": True},
                {"target_price": 45},
                {"id": "another-id", "expires_at_ms": 123456},
                {"name": "private-note"},
                {"id": "deleted-other-rule", "deleted": True},
            )
        ):
            code = f"{index + 1:06d}"
            refs.append(self.publish(code=code))
            revision = self.writer.history("XSHE", code)[0]
            rule = bridge.preview(revision, "base")
            rows.append({**rule, "is_enabled": True, "deleted": False, **change})
        response = self.listing(rows).preview(self.device, refs)
        self.assertIsNone(response["plan"])
        self.assertEqual(
            [x["status"] for x in response["items"]],
            ["exists"] + ["conflict"] * 5 + ["ready"],
        )
        self.assertNotIn("private", json.dumps(response))

    def test_enabling_sync_after_trial_preview_blocks_the_write_command_itself(self):
        self.trial()
        sync = self.root / "enabled"
        attempted = self.root / "attempted"
        binary = self.fixture_cli(f"""
import json, sys
from pathlib import Path
action = json.load(sys.stdin)["action"]
if action != "price.list":
    Path({str(attempted)!r}).touch()
state = "background" if Path({str(sync)!r}).exists() else "off"
print(json.dumps(dict(ok=True, action=action, version="v2", sync=dict(state=state), result=[])))
""")
        watch = Watch(self.library, binary, self.profile)
        refs = [self.item]
        plan = watch.preview(self.device, refs)["plan"]
        sync.touch()
        with self.assertRaises(WatchError) as err:
            watch.add(self.device, refs, plan)
        self.assertEqual(err.exception.status, 503)
        self.assertFalse(attempted.exists())

    def test_a_success_response_with_an_unrelated_receipt_is_not_confirmation(self):
        self.trial()
        binary = self.fixture_cli("""
import json, sys
request = json.load(sys.stdin)
reply = dict(ok=True, action=request["action"], version="v2", sync=dict(state="off"), result=[])
if request["action"] == "price.add_many":
    ids = [r["id"] for r in request["params"]["rules"]]
    reply.update(result=dict(ids=ids), changed=True, replayed=False,
                 audit_id="bb7eee70-49ea-4e7c-ae22-e5adda20fe1a")
print(json.dumps(reply))
""")
        watch = Watch(self.library, binary, self.profile)
        refs = [self.item]
        plan = watch.preview(self.device, refs)["plan"]
        with self.assertRaises(WatchError) as err:
            watch.add(self.device, refs, plan)
        self.assertEqual(err.exception.status, 503)


CHIME_TEST_BIN = os.environ.get("CHIME_TEST_BIN")


@unittest.skipUnless(CHIME_TEST_BIN, "provide a Chime build with price.add_many")
class Desktop(Library):
    def setUp(self):
        super().setUp()
        self.trial()
        self.binary = Path(CHIME_TEST_BIN)
        self.watch = Watch(self.library, self.binary, self.profile)

    def cli(self, action, **params):
        proc = subprocess.run(
            [self.binary, "--data-dir", self.profile, "cli", "-", "--defer-sync"],
            input=json.dumps(
                {"action": action, "params": params, "actor": "manual"}
            ).encode(),
            env={"HOME": str(self.root)},
            cwd=self.root,
            capture_output=True,
            timeout=8,
            check=True,
        )
        return json.loads(proc.stdout)["result"]

    def test_mixed_markets_add_only_the_selected_levels_in_one_audit_record(self):
        original = self.cli(
            "price.add",
            code="600000",
            direction="buy_below",
            target_price=11.55,
            thesis="original-private",
        )["id"]
        before = self.cli("price.get", id=original)
        history = self.cli("audit.list")
        base = example()[0]["levels"][0]
        hk = self.publish(
            market="XHKG",
            code="00700",
            currency="HKD",
            levels=[
                base,
                dict(base, key="alt", role="alternative", price="11.235"),
                dict(base, key="other", role="alternative", price="10.1"),
            ],
        )
        items = [
            self.item,
            dict(hk, key="alt"),
            hk,
            self.publish(code="920001", market="XBSE"),
            self.publish(code="510300", market="XSHG"),
        ]
        preview = self.watch.preview(self.device, items)
        self.assertEqual([x["status"] for x in preview["items"]], ["ready"] * 5)
        self.assertIsInstance(preview["plan"], str)
        self.assertEqual(self.cli("audit.list"), history)
        result = self.watch.add(self.device, items, preview["plan"])
        self.assertEqual(set(result), {"mode", "items", "receipt", "replayed"})
        self.assertFalse(result["replayed"])
        self.assertEqual(result["mode"], "trial")
        self.assertEqual(len(result["items"]), 5)
        for entry, item in zip(result["items"], items, strict=True):
            self.assertEqual(
                entry, {**item, "status": "added", "reason": entry["reason"]}
            )
            self.assertTrue(entry["reason"])
        self.assertNotIn("private", json.dumps([preview, result]))
        self.assertEqual(self.cli("price.get", id=original), before)
        audit = self.cli("audit.list")
        self.assertEqual(audit[1:], history)
        self.assertEqual(audit[0]["id"], result["receipt"])
        self.assertEqual(audit[0]["action"], "price.add_many")
        self.assertTrue(audit[0]["request_id"])
        self.assertIn(self.device, audit[0]["actor"])
        rows = [r for r in self.cli("price.list") if r["id"] != original]
        self.assertEqual(len(rows), 5)
        self.assertCountEqual(
            [(r["market_symbol"], r["target_price"]) for r in rows],
            [
                ("sz000001", 12.3),
                ("hk00700", 11.235),
                ("hk00700", 12.3),
                ("bj920001", 12.3),
                ("sh510300", 12.3),
            ],
        )
        for rule in rows:
            self.assertEqual(rule["buffer_percent"], 0)
            self.assertEqual(rule["repeat_policy"], "daily_once")
            self.assertIn(
                rule["analysis_source"], ["research:" + r["revision"] for r in items]
            )
            self.assertTrue(rule["is_enabled"])

    def test_parallel_confirmation_returns_the_same_receipt_without_second_write(self):
        refs = [self.item]
        token = self.watch.preview(self.device, refs)["plan"]
        with ThreadPoolExecutor(2) as pool:
            results = list(
                pool.map(lambda _: self.watch.add(self.device, refs, token), range(2))
            )
        self.assertCountEqual([r["replayed"] for r in results], [True, False])
        self.assertEqual(results[0]["receipt"], results[1]["receipt"])
        self.assertCountEqual(
            [r["items"][0]["status"] for r in results], ["exists", "added"]
        )
        self.assertEqual(len(self.cli("price.list")), 1)
        self.assertEqual(len(self.cli("audit.list")), 1)
        verified = self.watch.preview(self.device, refs)
        self.assertIsNone(verified["plan"])
        self.assertEqual(verified["items"][0]["status"], "exists")

    def test_stale_workspace_version_rejects_the_whole_batch_including_unrelated_levels(
        self,
    ):
        refs = [self.item, self.publish(code="000002")]
        plan = self.watch.preview(self.device, refs)["plan"]
        self.cli("price.add", code="000002", direction="buy_below", target_price=12.3)
        before = self.cli("price.list")
        with self.assertRaises(WatchError) as err:
            self.watch.add(self.device, refs, plan)
        self.assertEqual(err.exception.status, 409)
        self.assertEqual(self.cli("price.list"), before)
        self.assertEqual(len(self.cli("audit.list")), 1)

    def test_replay_after_a_manual_retarget_and_reversal_is_not_current_authorization(
        self,
    ):
        refs = [self.item]
        plan = self.watch.preview(self.device, refs)["plan"]
        self.watch.add(self.device, refs, plan)
        rule_id = self.cli("price.list")[0]["id"]
        self.cli("price.update", id=rule_id, target_price=10.0)
        self.cli("price.update", id=rule_id, target_price=12.3)
        before = self.cli("price.list")
        with self.assertRaises(WatchError) as err:
            self.watch.add(self.device, refs, plan)
        self.assertEqual(err.exception.status, 409)
        self.assertEqual(self.cli("price.list"), before)
        self.assertEqual(len(self.cli("audit.list")), 3)

    def test_confirmation_binds_device_exact_order_and_latest_research(self):
        refs = [self.item, self.publish(code="000002")]
        plan = self.watch.preview(self.device, refs)["plan"]
        for device, selected, token in (
            ("second", refs, plan),
            (self.device, refs[::-1], plan),
            (self.device, refs[:1], plan),
            (self.device, refs, "0" * 64),
        ):
            with self.subTest(device=device, selected=selected):
                with self.assertRaises(WatchError) as err:
                    self.watch.add(device, selected, token)
                self.assertEqual(err.exception.status, 409)
        self.publish(code="000002", as_of="2026-03-12")
        with self.assertRaises(WatchError) as err:
            self.watch.add(self.device, refs, plan)
        self.assertEqual(err.exception.status, 409)
        self.assertEqual(self.cli("price.list"), [])
        self.assertEqual(self.cli("audit.list"), [])

    def test_deleting_a_rule_on_the_desktop_blocks_replay_and_fresh_recreation(self):
        refs = [self.item]
        plan = self.watch.preview(self.device, refs)["plan"]
        self.watch.add(self.device, refs, plan)
        self.cli("price.delete", id=self.cli("price.list")[0]["id"])
        with self.assertRaises(WatchError) as err:
            self.watch.add(self.device, refs, plan)
        self.assertEqual(err.exception.status, 409)
        result = self.watch.preview(self.device, refs)
        self.assertIsNone(result["plan"])
        self.assertEqual(result["items"][0]["status"], "conflict")
        self.assertEqual(self.cli("price.list"), [])
        self.assertEqual(len(self.cli("audit.list")), 2)

    def test_confirmation_cannot_use_an_unlocked_read_snapshot_during_publication(self):
        refs = [self.item]
        plan = self.watch.preview(self.device, refs)["plan"]
        with sqlite3.connect(self.writer.path) as setup:
            setup.execute("PRAGMA journal_mode=WAL")
        setup.close()
        with self.assertRaises(WatchError) as err:
            self.watch.add(self.device, refs, plan)
        self.assertEqual(err.exception.status, 503)
        self.assertEqual(self.cli("audit.list"), [])

    def test_unavailable_catalog_fails_closed_without_disclosing_filesystem_details(
        self,
    ):
        refs = [self.item]
        plan = self.watch.preview(self.device, refs)["plan"]
        self.writer.path.rename(self.root / "relocated.sqlite3")
        for action in (
            lambda: self.watch.preview(self.device, refs),
            lambda: self.watch.add(self.device, refs, plan),
        ):
            with self.assertRaises(WatchError) as err:
                action()
            self.assertEqual(err.exception.status, 503)
            self.assertNotIn(str(self.root), str(err.exception))
        self.assertEqual(self.cli("audit.list"), [])

    def test_host_add_mode_targets_only_an_explicit_existing_private_profile(self):
        self.profile = self.root / "separate-existing-profile"
        self.cli("price.add", code="600000", direction="sell_above", target_price=23)
        before = self.cli("price.list")[0]
        watch = Watch(self.library, self.binary, self.profile, mode="add")
        refs = [self.item]
        destination = self.root / "ignored-environment"
        with patch.dict(
            os.environ,
            {
                "HOME": str(self.root),
                "CHIME_DATA_DIR": str(destination),
                "CHIME_SYNC_PATH": str(destination),
                "CHIME_ACTOR": "other",
            },
        ):
            ticket = watch.preview(self.device, refs)
            self.assertEqual(ticket["mode"], "add")
            reply = watch.add(self.device, refs, ticket["plan"])
        self.assertEqual(reply["mode"], "add")
        self.assertEqual(reply["items"][0]["status"], "added")
        self.assertFalse(destination.exists())
        self.assertEqual(self.cli("price.get", id=before["id"]), before)
        self.assertEqual(len(self.cli("price.list")), 2)
        self.assertIn(self.device, self.cli("audit.list")[0]["actor"])

    def test_two_minute_confirmation_cannot_be_submitted_later(self):
        refs = [self.item]
        with patch("time.monotonic", return_value=50):
            token = self.watch.preview(self.device, refs)["plan"]
        with (
            patch("time.monotonic", return_value=170),
            self.assertRaises(WatchError) as err,
        ):
            self.watch.add(self.device, refs, token)
        self.assertEqual(err.exception.status, 409)
        self.assertEqual(self.cli("audit.list"), [])

    def test_desktop_confirmation_cannot_outlive_the_browser_or_caller(self):
        wrapper = self.fixture_cli(f"""
import json, sys, subprocess, time
from pathlib import Path
request = json.load(sys.stdin)
if request["action"] == "price.add_many":
    assert time.time_ns() // 1000000 < request["deadline_ms"] <= time.time_ns() // 1000000 + 4000
    Path({str(self.root / "marker")!r}).write_text(str(request["deadline_ms"]))
result = subprocess.run([{str(self.binary)!r}, *sys.argv[1:]],
        input=json.dumps(request).encode(), capture_output=True, check=True)
sys.stdout.buffer.write(result.stdout)
""")
        watch = Watch(self.library, wrapper, self.profile)
        refs = [self.item]
        ticket = watch.preview(self.device, refs)["plan"]
        now = time.time_ns() // 1_000_000
        with self.assertRaises(WatchError) as error:
            watch.add(self.device, refs, ticket, session_deadline_ms=now)
        self.assertEqual(error.exception.status, 409)
        self.assertEqual(self.cli("audit.list"), [])
        deadline = time.time_ns() // 1_000_000 + 3000
        watch.add(self.device, refs, ticket, session_deadline_ms=deadline)
        self.assertEqual(int((self.root / "marker").read_text()), deadline)

    def test_lost_receipt_retries_the_exact_cli_request_once(self):
        refs = [self.item]
        wrapper = self.fixture_cli(f"""
import json, subprocess, sys
from pathlib import Path
request = sys.stdin.buffer.read()
result = subprocess.run([{str(self.binary)!r}, *sys.argv[1:]], input=request,
                        capture_output=True, check=True)
if json.loads(request)["action"] == "price.add_many" and json.loads(result.stdout)["changed"]:
    print("lost-private-receipt")
else:
    sys.stdout.buffer.write(result.stdout)
""")
        watch = Watch(self.library, wrapper, self.profile)
        plan = watch.preview(self.device, refs)["plan"]
        with self.assertRaises(WatchError) as err:
            watch.add(self.device, refs, plan)
        self.assertEqual(err.exception.status, 503)
        self.assertNotIn("private", str(err.exception))
        restored = watch.add(self.device, refs, plan)
        self.assertTrue(restored["replayed"])
        self.assertEqual(restored["items"][0]["status"], "exists")
        audit = self.cli("audit.list")
        self.assertEqual(len(audit), 1)
        self.assertEqual(restored["receipt"], audit[0]["id"])
        self.assertEqual(len(self.cli("price.list")), 1)
