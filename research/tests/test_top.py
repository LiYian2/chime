"""Private top-ten host workflows. Fake only the clock/market providers."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from research.catalog import Catalog
from research.tests.test_catalog import example

BINARY = os.environ.get("CHIME_TEST_BIN")

# Frozen sessions with controlled prices, passing all workspace operations
# through the actual application. No network, no real user profiles.
MARKET = """
import json,sys,time,subprocess
from pathlib import Path
raw=sys.stdin.buffer.read()
req=json.loads(raw)
action=req["action"]
p=Path(__file__).parent
prices=json.loads((p/'market.json').read_text())
now=time.time_ns()//1_000_000
if action=="price.sessions":
    markets={m:dict(continuous=bool(prices),open=bool(prices),next_open_ms=now+86400000)
             for m in ['XSHG','XSHE','XBSE','XHKG']}
    if (p/'mainland').exists():
        closing=(p/'mainland').read_text()=='closing'
        for m in ('XSHG','XSHE','XBSE'):
            markets[m].update(continuous=False,open=closing)
    result=dict(checked_at_ms=now,markets=markets)
elif action=="price.quote":
    assert prices, "A closed calendar must not query quotes"
    if (p/'cross-close').exists():
        (p/'mainland').write_text('closing')
    deadline=now+80000
    if (p/'slow-queue').exists():
        deadline=now+1500
        (p/'slow-queue').write_text(str(deadline))
    result=[dict(symbol=('hk' if len(s)==5 else 'sz')+s,source="tencent",
                 currency='HKD' if len(s)==5 else 'CNY',at_ms=now,valid_until_ms=deadline,
                 price=prices[s],state="live",fresh=True) for s in req["params"]["codes"] if s in prices]
else:
    assert binary and Path(sys.argv[2])==p/'trial'
    if action=="price.list" and (p/'paused').exists():
        answer=subprocess.check_output([binary,*sys.argv[1:]],input=raw)
        reply=json.loads(answer)
        reply["monitor"]["state"]="paused"
        print(json.dumps(reply))
        sys.exit(0)
    if action=="price.reconcile" and (p/'pause-at-roll').exists():
        (p/'paused').touch()
    if action=="reminder.add" and (p/'peer-edit').exists():
        (p/'peer-edit').unlink()
        peer=dict(action="todo.add",actor="other-device",params={"title":"同步笔记"})
        subprocess.run([binary,*sys.argv[1:]],input=json.dumps(peer).encode(),
                       stdout=subprocess.DEVNULL,check=True)
        if (p/'pause-at-peer-edit').exists():
            (p/'paused').touch()
    elif action=="reminder.add" and (p/'slow-queue').exists():
        deadline=int((p/'slow-queue').read_text())
        time.sleep(max(0, (deadline-now+25)/1000))
        (p/'slow-queue').rename(p/'after-expiry')
    out=subprocess.run([binary,*sys.argv[1:]],input=raw)
    sys.exit(out.returncode)
print(json.dumps(dict(action=action,ok=True,changed=False,result=result)))
"""


class Host(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=Path.cwd())
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.bin = self.root / "public-quotes"
        self.bin.write_text(f"#!{sys.executable} -B\nbinary={BINARY!r}\n" + MARKET)
        self.bin.chmod(0o700)
        self.directory = self.root / "store"
        self.catalog = Catalog(self.directory / "catalog.sqlite3")
        samples = [example(f"{n:06d}", amount="10.00") for n in range(1, 13)]
        rows = [(r, o) for r, o, _ in samples]
        docs = samples[0][2]
        proposal = self.catalog.publish(rows, docs, actor="test")
        self.catalog.publish(rows, docs, actor="test", confirm=proposal["plan"])
        self.data = self.root / "market.json"
        self.prices = {f"{n:06d}": 9 + n / 4 for n in range(1, 13)}
        self.data.write_text(json.dumps(self.prices))

    def command(self, op, *args, expected_exit=0):
        proc = subprocess.run(
            [
                sys.executable,
                "-B",
                "-m",
                "research",
                "--data",
                self.directory,
                op,
                "--binary",
                self.bin,
                *args,
            ],
            capture_output=True,
            check=False,
            timeout=15,
        )
        self.assertEqual(proc.returncode, expected_exit, proc.stderr.decode()[-450:])
        return json.loads(proc.stderr if expected_exit else proc.stdout)


class Preview(Host):
    def test_read_only_preview_never_touches_chime_or_the_catalog(self):
        original = self.catalog.path.read_bytes()
        active = self.command("top-scan")
        self.assertEqual(active["state"], "ranked")
        self.assertEqual(len(active["top"]), 10)
        self.assertEqual(
            active["top"][0], {"symbol": "XSHE.000001", "gap_percent": "-7.5"}
        )
        self.assertEqual(active["top"][-1]["symbol"], "XSHE.000010")
        self.data.write_text("{}")
        inactive = self.command("top-scan")
        self.assertEqual(inactive["state"], "closed")
        self.assertEqual(inactive["top"], [])
        self.assertFalse((self.root / "trial").exists())
        self.assertEqual(self.catalog.path.read_bytes(), original)


@unittest.skipUnless(BINARY, "supply a desktop binary with price.reconcile")
class Rotation(Host):
    def setUp(self):
        super().setUp()
        self.profile = self.root / "trial"
        self.profile.mkdir(mode=0o700)
        (self.profile / ".research-simulation").touch(mode=0o600)
        self.status = self.root / "summary.json"

    def desk(self, action, params=None):
        out = subprocess.run(
            [BINARY, "--data-dir", self.profile, "cli", "-", "--defer-sync"],
            input=json.dumps(
                {"action": action, "actor": "testing", "params": params or {}}
            ).encode(),
            capture_output=True,
            check=True,
            timeout=6,
        )
        return json.loads(out.stdout)["result"]

    def tick(self, *, expected_exit=0):
        self.data.write_text(json.dumps(self.prices))
        return self.command(
            "top-serve",
            "--profile",
            self.profile,
            "--mode",
            "trial",
            "--once",
            "--status",
            self.status,
            expected_exit=expected_exit,
        )

    def selected(self):
        return sorted(
            r["code"] for r in self.desk("price.list") if r.get("auto_selected")
        )

    def test_roll_preserves_manual_rules_and_avoids_unchanged_audit_entries(self):
        self.desk(
            "price.add",
            {
                "id": "mine",
                "code": "000001",
                "target_price": 10,
                "direction": "buy_below",
            },
        )
        manual = self.desk("price.get", {"id": "mine"})
        first = self.tick()
        self.assertEqual((first["state"], first["selected"]), ("ranked", 9))
        self.assertEqual(self.selected(), [f"{n:06d}" for n in range(2, 11)])
        self.assertEqual(len(self.desk("audit.list")), 2)
        again = self.tick()
        self.assertEqual(again["selected"], 9)
        self.assertEqual(len(self.desk("audit.list")), 2)
        self.prices["000012"] = 8.0
        second = self.tick()
        self.assertEqual(
            self.selected(), [f"{n:06d}" for n in range(2, 10)] + ["000012"]
        )
        self.assertEqual(second["symbols"][0], "XSHE.000012")
        self.assertEqual(self.desk("price.get", {"id": "mine"}), manual)
        self.assertEqual(len(self.desk("audit.list")), 3)
        self.assertEqual(json.loads(self.status.read_text()), second)
        self.assertNotIn("price", self.status.read_text())
        self.assertNotIn("gap", self.status.read_text())
        self.assertEqual(self.status.stat().st_mode & 0o777, 0o600)
        self.assertNotIn("9.25", (self.profile / "workspace.json").read_text())
        self.assertNotIn("内部/", (self.profile / "workspace.json").read_text())

    def test_ten_strictly_negative_only_notify_once_across_restarts_and_reentry(self):
        self.desk(
            "price.add",
            {
                "id": "manual",
                "code": "600036",
                "target_price": 8,
                "direction": "buy_below",
            },
        )
        before = self.desk("price.get", {"id": "manual"})
        self.assertEqual(self.tick()["selected"], 10)
        self.prices = {s: 7.25 for s in self.prices}
        negative = self.tick()
        self.assertEqual((negative["state"], negative["selected"]), ("all_negative", 0))
        self.assertEqual(len(negative["symbols"]), 10)
        self.assertEqual(self.selected(), [])
        docs = self.desk("reminder.list")
        self.assertEqual(len(docs), 1)
        self.assertIn("研究库", docs[0]["title"])
        self.assertIn("前十", docs[0]["title"])
        self.assertTrue(negative["reminded"])
        self.assertTrue(self.tick()["reminded"])
        self.assertEqual(self.desk("reminder.list"), docs)
        self.prices = {s: 10.00 for s in self.prices}
        self.assertEqual(self.tick()["selected"], 10)
        self.prices = {s: 9.99 for s in self.prices}
        self.assertEqual(self.tick()["state"], "all_negative")
        records = self.desk(
            "audit.list", {"actor": "research-top10", "action": "reminder.add"}
        )
        self.assertEqual(len(records), 1)
        self.assertEqual(self.desk("price.get", {"id": "manual"}), before)

    def test_peer_edit_during_all_negative_transition_preserves_one_notice(self):
        self.desk(
            "price.add",
            {
                "id": "manual",
                "code": "600036",
                "target_price": 8,
                "direction": "buy_below",
            },
        )
        manual = self.desk("price.get", {"id": "manual"})
        self.assertEqual(self.tick()["selected"], 10)
        self.prices = dict.fromkeys(self.prices, 7.25)
        (self.root / "peer-edit").touch()
        first = self.tick()
        self.assertEqual((first["state"], first["reminded"]), ("all_negative", True))
        self.assertEqual(self.selected(), [])
        self.assertEqual(self.desk("todo.list")[0]["title"], "同步笔记")
        (notice,) = self.desk("reminder.list")
        self.assertIn("研究库", notice["title"])
        self.assertTrue(self.tick()["reminded"])
        self.desk("reminder.delete", {"id": notice["id"]})
        self.prices = dict.fromkeys(self.prices, 10)
        self.assertEqual(self.tick()["selected"], 10)
        self.prices = dict.fromkeys(self.prices, 9.5)
        self.assertTrue(self.tick()["reminded"])
        self.assertEqual(self.desk("reminder.list"), [])
        records = self.desk(
            "audit.list", {"actor": "research-top10", "action": "reminder.add"}
        )
        self.assertEqual(len(records), 1)
        self.assertEqual(self.desk("price.get", {"id": "manual"}), manual)

    def test_desktop_pause_blocks_both_initial_and_retried_notice(self):
        self.prices = dict.fromkeys(self.prices, 7.25)
        for stage in ("pause-at-peer-edit", "pause-at-roll"):
            with self.subTest(stage=stage):
                if stage == "pause-at-peer-edit":
                    (self.root / "peer-edit").touch()
                (self.root / stage).touch()
                status = self.tick()
                (self.root / stage).unlink()
                (self.root / "paused").unlink()
                self.assertEqual(status["state"], "paused")
                self.assertEqual(self.desk("reminder.list"), [])
        self.assertTrue(self.tick()["reminded"])
        self.assertEqual(len(self.desk("reminder.list")), 1)

    def test_retry_queued_until_after_quote_expiry_never_submits_a_stale_notice(self):
        self.prices = dict.fromkeys(self.prices, 7.25)
        (self.root / "peer-edit").touch()
        (self.root / "slow-queue").touch()
        self.assertIn("error", self.tick(expected_exit=1))
        self.assertTrue((self.root / "after-expiry").exists())
        self.assertEqual(self.desk("reminder.list", {"include_history": True}), [])
        self.assertEqual(self.desk("audit.list", {"action": "reminder.add"}), [])
        self.assertTrue(self.tick()["reminded"])
        self.assertEqual(len(self.desk("reminder.list")), 1)

    def test_missing_or_closed_feed_leaves_the_last_valid_set_untouched(self):
        self.assertEqual(self.tick()["state"], "ranked")
        before = self.desk("price.list")
        self.prices = {key: 6.25 for key in sorted(self.prices)[:8]}
        short = self.tick()
        self.assertEqual((short["state"], short["fresh"]), ("degraded", 8))
        self.assertEqual(self.desk("price.list"), before)
        self.prices.clear()
        self.assertEqual(self.tick()["state"], "closed")
        self.assertEqual(self.desk("price.list"), before)
        self.assertEqual(len(self.desk("audit.list")), 1)
        self.assertEqual(self.desk("reminder.list"), [])

    def test_keep_mainland_watches_through_the_final_trade_before_hk_only_rotation(
        self,
    ):
        hong_kong = [f"{n:05d}" for n in range(501, 511)]
        rows = []
        for code in hong_kong:
            rev, origin, docs = example(code, amount="10.00")
            rev.update(market="XHKG", currency="HKD")
            rows.append((rev, origin))
        plan = self.catalog.publish(rows, docs, actor="test")
        self.catalog.publish(rows, docs, actor="test", confirm=plan["plan"])
        self.prices.update(dict.fromkeys(hong_kong, 13.0))
        self.assertEqual(self.tick()["selected"], 10)
        self.assertEqual(self.selected(), [f"{n:06d}" for n in range(1, 11)])
        before = self.desk("price.list")

        # 14:57 through 15:00:44. A Hong Kong-only board would be all negative.
        mainland = self.root / "mainland"
        mainland.write_text("closing")
        self.prices.update(dict.fromkeys(hong_kong, 8.0))
        status = self.tick()
        self.assertEqual(self.desk("price.list"), before)
        self.assertEqual(self.desk("reminder.list"), [])
        self.assertEqual(len(self.desk("audit.list")), 1)
        self.assertEqual(status["state"], "settling")
        self.assertNotIn("symbols", status)
        self.assertEqual(self.command("top-scan"), {"state": "settling", "top": []})

        # The same two session flags apply during lunch or after the final trade.
        mainland.write_text("closed")
        self.prices.update(dict.fromkeys(hong_kong, 10.5))
        self.assertEqual(self.tick()["state"], "ranked")
        self.assertEqual(self.selected(), hong_kong)
        self.assertEqual(self.command("top-scan")["state"], "ranked")

    def test_scan_that_crosses_the_start_of_the_closing_auction_never_commits(self):
        self.assertEqual(self.tick()["selected"], 10)
        before = self.desk("price.list")
        # The session changed while waiting for a 14:56:59 quote batch.
        (self.root / "cross-close").touch()
        self.prices = dict.fromkeys(self.prices, 8.0)
        self.assertEqual(self.tick()["state"], "settling")
        self.assertEqual(self.desk("price.list"), before)
        self.assertEqual(self.desk("reminder.list"), [])
        self.assertEqual(len(self.desk("audit.list")), 1)
        (self.root / "mainland").unlink()
        self.assertEqual(self.command("top-scan"), {"state": "settling", "top": []})
