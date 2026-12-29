"""Host-side watchlist selection using disposable research and price inputs."""

import asyncio
import json
import sys
import tempfile
import unittest
from decimal import localcontext
from pathlib import Path
from unittest.mock import patch

from research.catalog import Catalog
from research.importer import load_batch
from research.quotes import QuoteFeed, now_ms
from research.ranking import scan
from research.tests.test_catalog import example
from research.tests.test_importer import source


def instrument(n, *, target="100", market="XSHE", direction="buy_below", **changes):
    code = {"XSHE": "00", "XSHG": "60", "XHKG": "0", "XBSE": "92"}[market] + f"{n:04d}"
    record = example(code=code, amount=target)
    rev = record[0]
    rev["levels"][0]["direction"] = direction
    rev.update(market=market, currency="HKD" if market == "XHKG" else "CNY")
    rev.update(changes)
    return record


class Prices:
    """External feed snapshots indexed by the catalog's market and padded code."""

    def __init__(self, prices):
        self.now = now_ms()
        self.quotes = {
            symbol: {
                "state": "live",
                "price": price,
                "source": "sina",
                "at_ms": self.now - 250,
                "valid_until_ms": self.now + 75000,
            }
            for symbol, price in prices.items()
        }

    async def read(self, symbols):
        return {
            "quotes": {s: self.quotes[s] for s in symbols},
            "checked_at_ms": self.now,
        }


class Rankings(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.writer = Catalog(self.root / "data" / "catalog.sqlite3")
        self.catalog = Catalog(self.writer.path, readonly=True)

    def publish(self, rows, docs):
        plan = self.writer.publish(rows, docs, actor="tester")
        self.writer.publish(rows, docs, actor="tester", confirm=plan["plan"])

    def seed(self, *items):
        self.publish(
            [(rev, origin) for rev, origin, _ in items],
            {k: v for _, _, docs in items for k, v in docs.items()},
        )

    async def test_imported_main_level_yields_an_auditable_rule_but_no_market_data(
        self,
    ):
        originals = self.root / "原件"
        originals.mkdir()
        (originals / "研报.md").write_text(
            '# 联合复核\n\n<a id="r1"></a>\n## 演示股份\n\n仅研究页面可见。'
        )
        (originals / "对照.csv").write_text("代码,档位\n000001,12.30\n")
        draft = self.root / "draft.json"
        draft.write_text(json.dumps([source()]))
        self.publish(*load_batch(draft, root=self.root))
        snapshot = self.catalog.feed()
        binary = self.root / "quote"
        binary.write_text(
            f"#!{sys.executable} -B\n"
            + """
import json,sys,time
assert json.load(sys.stdin) == {"action":"price.quote","params":{"codes":["000001"]}}
now = time.time_ns()//1000000
tick = dict(symbol="sz000001",price=11.07,source="tencent",at_ms=now-1000,
            state="live",currency="CNY",fresh=True,valid_until_ms=now+50000)
print(json.dumps(dict(ok=True,action="price.quote",changed=False,result=[tick])))
"""
        )
        binary.chmod(0o700)
        result = await scan(self.catalog, QuoteFeed(self.catalog, binary), {"XSHE"})
        self.assertEqual((result.head, result.eligible, result.fresh), (1, 1, 1))
        self.assertFalse(result.degraded or result.all_negative)
        self.assertGreater(result.deadline_ms, now_ms())
        self.assertEqual(result.top, [{"symbol": "XSHE.000001", "gap_percent": "-10"}])
        (rule,) = result.rules
        self.assertRegex(rule["id"], r"^auto-[a-f0-9-]{36}$")
        self.assertEqual(
            rule,
            {
                "id": rule["id"],
                "name": "演示股份",
                "code": "000001",
                "market_symbol": "sz000001",
                "target_price": 12.3,
                "direction": "buy_below",
                "buffer_percent": 0,
                "expires_at_ms": None,
                "analysis_source": "research:" + snapshot["revisions"][0]["id"],
            },
        )
        self.assertEqual(self.catalog.feed(), snapshot)

    async def test_signed_percentage_precedes_symbol_and_keeps_tiny_differences(self):
        special = {2: "50", 7: "100000.01", 8: "100000"}
        self.seed(*(instrument(n, target=special.get(n, "100")) for n in range(1, 13)))
        prices = [
            "100",
            "25",
            "60",
            "90",
            "200",
            "51",
            "100000",
            "99999.99",
            "99",
            "100",
            "200",
            "201",
        ]
        feed = Prices({f"XSHE.{n:06d}": v for n, v in enumerate(prices, 1)})
        feed.quotes["XSHE.000011"]["valid_until_ms"] = feed.now + 30000
        feed.quotes["XSHE.000006"]["valid_until_ms"] = feed.now + 45000
        result = await scan(self.catalog, feed, {"XSHE"})
        self.assertEqual(
            [r["code"] for r in result.rules],
            [
                "000002",
                "000006",
                "000003",
                "000004",
                "000009",
                "000008",
                "000007",
                "000001",
                "000010",
                "000005",
            ],
        )
        self.assertEqual(
            (result.fresh, len(result.top), result.deadline_ms),
            (12, 10, feed.now + 45000),
        )
        self.assertEqual(result.top[0]["gap_percent"], "-50")
        self.assertEqual(result.top[-1]["gap_percent"], "100")

    async def test_all_negative_is_strict_requires_ten_and_keeps_the_preview(self):
        self.seed(*(instrument(n) for n in range(1, 10)))
        feed = Prices({f"XSHE.{n:06d}": "99.99" for n in range(1, 12)})
        nine = await scan(self.catalog, feed, {"XSHE"})
        self.assertFalse(nine.all_negative or nine.degraded)
        self.assertEqual(len(nine.rules), 9)
        self.seed(instrument(10), instrument(11))
        feed.quotes["XSHE.000011"]["price"] = "102.00"
        full = await scan(self.catalog, feed, {"XSHE"})
        self.assertTrue(full.all_negative)
        self.assertFalse(full.degraded)
        self.assertEqual((len(full.top), full.rules), (10, []))
        feed.quotes["XSHE.000010"]["price"] = "100"
        zero = await scan(self.catalog, feed, {"XSHE"})
        self.assertFalse(zero.all_negative)
        self.assertEqual((zero.top[-1]["gap_percent"], len(zero.rules)), ("0", 10))

    async def test_only_latest_valid_main_levels_are_queried_in_open_venues(self):
        level = example()[0]["levels"][0]
        eligible = instrument(
            1,
            market="XHKG",
            target="7.645",
            direction="sell_above",
            eligible=None,
            valid_until="2099-12-31",
        )
        eligible[0]["levels"].insert(0, dict(level, key="extra", role="alternative"))
        self.seed(
            eligible,
            instrument(1),
            instrument(2),
            instrument(3, eligible=False),
            instrument(4, status="inactive"),
            instrument(5, levels=[]),
            instrument(6, levels=[dict(level, role="scenario")]),
            instrument(7, target="1.321"),
            instrument(8, currency="USD"),
            instrument(9, valid_until="2001-01-02", as_of="2001-01-01"),
            instrument(10, market="XSHG"),
            instrument(9100, market="XHKG"),
        )
        self.seed(instrument(2, status="withdrawn"))
        self.seed(instrument(2, as_of="2025-12-31"))
        result = await scan(
            self.catalog,
            Prices({"XHKG.00001": "7.645", "XSHE.000001": "100"}),
            {"XSHE", "XHKG"},
        )
        self.assertEqual((result.eligible, result.fresh, result.head), (2, 2, 14))
        self.assertEqual(
            [r["market_symbol"] for r in result.rules], ["hk00001", "sz000001"]
        )
        hk = result.rules[0]
        self.assertEqual((hk["direction"], hk["target_price"]), ("sell_above", 7.645))
        self.assertEqual(hk["expires_at_ms"], 4102416000000)

    async def test_only_live_prices_with_valid_timestamps_can_form_the_board(self):
        self.seed(*(instrument(n, market="XHKG") for n in range(1, 23)))
        feed = Prices(
            {f"XHKG.{n:05d}": "90" if n <= 12 else "105" for n in range(1, 23)}
        )
        invalid = [
            {"state": "closed"},
            {"state": "stale"},
            {"state": "delayed"},
            {"state": "missing", "price": None},
            {"valid_until_ms": feed.now - 1000},
            {"at_ms": feed.now - 94000},
            {"at_ms": feed.now + 30000},
            {"price": "0"},
            {"price": "NaN"},
            {"price": None},
            {"valid_until_ms": None},
            {"valid_until_ms": feed.now + 123456},
        ]
        for n, fields in enumerate(invalid, 1):
            feed.quotes[f"XHKG.{n:05d}"].update(fields)
        result = await scan(self.catalog, feed, {"XHKG"})
        self.assertEqual((result.eligible, result.fresh), (22, 10))
        self.assertFalse(result.degraded or result.all_negative)
        self.assertEqual(
            [r["code"] for r in result.rules], [f"{n:05d}" for n in range(13, 23)]
        )

    async def test_too_few_live_prices_freeze_rotation_instead_of_firing(self):
        self.seed(*(instrument(n) for n in range(1, 11)))
        feed = Prices({f"XSHE.{n:06d}": "95.00" for n in range(1, 11)})
        feed.quotes["XSHE.000010"]["state"] = "delayed"
        result = await scan(self.catalog, feed, {"XSHE"})
        self.assertEqual((result.eligible, result.fresh), (10, 9))
        self.assertTrue(result.degraded)
        self.assertFalse(result.all_negative)
        self.assertEqual((result.rules, result.deadline_ms), ([], 0))
        for q in feed.quotes.values():
            q["state"] = "stale"
        none = await scan(self.catalog, feed, {"XSHE"})
        self.assertTrue(none.degraded)
        self.assertEqual(none.fresh, 0)
        closed = await scan(self.catalog, feed, set())
        self.assertTrue(closed.degraded)
        self.assertEqual((closed.eligible, closed.rules), (0, []))

    async def test_half_day_and_long_tail_are_grouped_by_venue_and_bounded(self):
        self.seed(
            *(instrument(n, market="XHKG") for n in range(1, 152)),
            instrument(1),
            instrument(2, market="XSHG"),
            instrument(3, market="XBSE"),
        )

        class PublicFeed(Prices):
            running = 0

            async def read(self, symbols):
                assert 1 <= len(symbols) <= 50
                assert len({s.split(".")[0] for s in symbols}) == 1
                self.running += 1
                try:
                    assert self.running <= 3
                    await asyncio.sleep(0)
                    return await super().read(symbols)
                finally:
                    self.running -= 1

        feed = PublicFeed({f"XHKG.{n:05d}": "110" for n in range(1, 152)})
        feed.quotes["XHKG.00151"] = {"state": "missing", "price": None}
        only_hk = await scan(self.catalog, feed, {"XHKG"})
        self.assertEqual((only_hk.eligible, only_hk.fresh), (151, 150))
        self.assertFalse(only_hk.degraded)
        feed.quotes.update(
            Prices(
                {"XSHE.000001": "80", "XSHG.600002": "70", "XBSE.920003": "60"}
            ).quotes
        )
        both = await scan(self.catalog, feed, {"XSHE", "XSHG", "XBSE", "XHKG"})
        self.assertEqual((both.eligible, both.fresh), (154, 153))
        self.assertEqual(
            [r["market_symbol"] for r in both.rules[:3]],
            ["bj920003", "sh600002", "sz000001"],
        )

    async def test_lost_batch_or_market_cannot_trigger_an_all_negative_alert(self):
        self.seed(*(instrument(n) for n in range(1, 62)), instrument(1, market="XHKG"))
        prices = {f"XSHE.{n:06d}": "50" for n in range(1, 62)}
        feed = Prices({**prices, "XHKG.00001": "100"})
        feed.quotes["XHKG.00001"]["state"] = "delayed"
        broken = await scan(self.catalog, feed, {"XSHE", "XHKG"})
        self.assertEqual((broken.eligible, broken.fresh), (62, 61))
        self.assertTrue(broken.degraded)
        self.assertFalse(broken.all_negative or broken.rules)

        class Interrupted(Prices):
            async def read(self, symbols):
                if "XSHE.000001" in symbols:
                    raise TimeoutError
                return await super().read(symbols)

        partial = await scan(self.catalog, Interrupted(prices), {"XSHE"})
        self.assertGreaterEqual(partial.fresh, 10)
        self.assertTrue(partial.degraded)
        self.assertFalse(partial.all_negative or partial.rules)
        self.assertEqual(partial.deadline_ms, 0)

    async def test_ranking_deadline_stops_at_the_end_of_the_research_day(self):
        self.seed(instrument(1, valid_until="2099-12-31"))
        # A provider's validity alone cannot extend a target across midnight UTC+8.
        midnight = 4102416000000
        with patch("time.time_ns", return_value=(midnight - 900) * 1_000_000):
            feed = Prices({"XSHE.000001": "91"})
            ready = await scan(self.catalog, feed, {"XSHE"})
            self.assertEqual(ready.deadline_ms, midnight)
        with patch("time.time_ns", return_value=midnight * 1_000_000):
            expired = await scan(self.catalog, feed, {"XSHE"})
            self.assertFalse(expired.rules)
            self.assertEqual(expired.deadline_ms, 0)

    async def test_identity_follows_exact_target_not_edition_or_decimal_format(self):
        self.seed(instrument(1, target="120.34"))
        feed = Prices({"XSHE.000001": "120.33"})

        async def rule():
            board = await scan(self.catalog, feed, {"XSHE"})
            return board.rules[0]

        first = await rule()
        self.seed(instrument(1, target="0120.34000", edition="复核"))
        with localcontext() as ctx:
            ctx.prec = 4
            same = await rule()
        self.assertNotEqual(first["analysis_source"], same["analysis_source"])
        self.assertEqual(first["id"], same["id"])
        self.seed(instrument(1, target="120.35"))
        repriced = await rule()
        self.seed(instrument(1, target="120.35", direction="sell_above"))
        flipped = await rule()
        self.assertEqual(len({first["id"], repriced["id"], flipped["id"]}), 3)
