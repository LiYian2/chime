import asyncio
import json
import sys
import tempfile
import time
import unittest
from pathlib import Path

from aiohttp.test_utils import TestClient, TestServer

from research.access import Devices
from research.catalog import Catalog
from research.server import COOKIE, application
from research.tests.test_catalog import example

HOST = "127.0.0.1:8443"
POST = {"Host": HOST, "Origin": "https://" + HOST}
GET = {"Host": HOST}


class HttpTest(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        folder = Path(tmp.name)
        self.devices = Devices(folder / "access.sqlite3")
        catalog = Catalog(folder / "catalog.sqlite3")
        r, o, docs = example()
        self.doc = r["reports"][0]["id"]
        plan = catalog.publish([(r, o)], docs, actor="reviewer")
        catalog.publish([(r, o)], docs, actor="reviewer", confirm=plan["plan"])
        self.catalog = Catalog(catalog.path, readonly=True)
        self.client = await self.connect("127.0.0.1/32")

    async def connect(self, network, **options):
        server = TestServer(
            application(
                self.catalog, self.devices, host=HOST, network=network, **options
            )
        )
        client = TestClient(server)
        await client.start_server()
        self.addAsyncCleanup(client.close)
        return client

    async def login(self):
        invite = self.devices.invite("我的 Mac")
        data = {"code": invite["code"]}
        r = await self.client.post("/api/pair", headers=POST, json=data)
        self.assertEqual(r.status, 200)
        cookie = r.cookies[COOKIE]
        for flag in ["httponly", "secure"]:
            self.assertTrue(cookie[flag])
        self.assertEqual(
            (cookie["samesite"], cookie["path"], cookie["domain"]), ("Strict", "/", "")
        )
        self.assertEqual(
            await r.json(), {"device": invite["device"], "label": "我的 Mac"}
        )
        replay = await self.client.post("/api/pair", headers=POST, json=data)
        self.assertEqual(replay.status, 401)
        self.device = invite["device"]
        return {**GET, "Cookie": COOKIE + "=" + cookie.value}

    async def test_every_reader_can_view_current_market_prices_without_changing_their_library(
        self,
    ):
        lib = Catalog(self.catalog.path)
        r, o, docs = example(code="00386")
        r.update(market="XHKG", currency="HKD")
        plan = lib.publish([(r, o)], docs, actor="tester")
        lib.publish([(r, o)], docs, actor="tester", confirm=plan["plan"])
        before = self.catalog.feed()
        # An executable stand-in for the external Chime command. Only a
        # dedicated, read-only quote request may cross that process boundary.
        binary = lib.path.parent / "chime"
        binary.write_text(
            f"#!{sys.executable}\n"
            + """
import sys,json,time
req=json.load(sys.stdin)
assert req=={"action":"price.quote","params":{"codes":["000001","00386"]}}
assert sys.argv[1]=="--data-dir" and sys.argv[3:]==["cli","-","--defer-sync"]
t=int(time.time()*1000)
print(json.dumps(dict(ok=True,action='price.quote',changed=False,checked_at_ms=t, result=[
 dict(symbol='sz000001',price=11.75,source='tencent',at_ms=t-2000,state='live',currency='CNY',fresh=True,valid_until_ms=t+88000),
 dict(symbol='hk00386',price=4.645,source='sina',at_ms=t-900000,state='delayed',currency='HKD',fresh=False,valid_until_ms=None)
])))
"""
        )
        binary.chmod(0o700)
        status = lib.path.parent / "summary.json"
        now = time.time_ns() // 1000000
        summary = {
            "state": "ranked",
            "head": 2,
            "symbols": ["XSHE.000001", "XHKG.00386"],
            "selected": 1,
            "fresh": 2,
            "eligible": 2,
            "checked_at_ms": now,
            "next_check_ms": now + 60000,
        }
        status.write_text(
            json.dumps(dict(summary, notes="private-label", gap_percent="99.888"))
        )
        status.chmod(0o600)
        client = await self.connect(
            "127.0.0.1/32", quote_binary=binary, top_status=status
        )
        request = {"symbols": ["XSHE.000001", "XHKG.00386"]}

        async def get(headers):
            return await client.post(
                "/api/quotes", headers={**POST, **headers}, json=request
            )

        self.assertEqual((await get({})).status, 401)
        first = await self.login()
        second = await self.login()
        a, b = await asyncio.gather(get(first), get(second))
        self.assertEqual((a.status, b.status), (200, 200))
        self.assertEqual(a.headers["Cache-Control"], "no-store")
        data = await a.json()
        self.assertEqual(data["top"], summary)
        self.assertNotIn("private-label", str(data))
        self.assertNotIn(
            "top", await (await client.get("/api/sync", headers=first)).json()
        )
        quotes = data["quotes"]
        self.assertEqual(quotes, (await b.json())["quotes"])
        self.assertEqual(quotes["XSHE.000001"]["price"], "11.75")
        self.assertEqual(quotes["XHKG.00386"]["price"], "4.645")
        self.assertEqual(quotes["XHKG.00386"]["state"], "delayed")
        self.assertEqual(quotes["XSHE.000001"]["state"], "live")
        self.assertNotIn("13.70", str(data))
        self.assertEqual(self.catalog.feed(), before)
        status.write_text(json.dumps(dict(summary, state="settling")))
        closing = await (await get(first)).json()
        self.assertEqual(
            closing["top"],
            {"state": "settling", "checked_at_ms": now, "next_check_ms": now + 60000},
        )
        for invalid in (
            {"head": 1},
            {"state": "arbitrary"},
            {"symbols": ["XSHE.055555"]},
            {"checked_at_ms": now - 600000, "next_check_ms": now - 500000},
        ):
            status.write_text(json.dumps({**summary, **invalid}))
            fallback = await (await get(first)).json()
            self.assertEqual(fallback["quotes"], quotes)
            self.assertEqual(fallback["top"], {"state": "unavailable"})
        self.devices.revoke(self.device)
        self.assertEqual((await get(second)).status, 401)
        self.assertEqual((await get(first)).status, 200)

    async def test_reader_gets_only_public_projection_and_revocation_blocks_both_routes(
        self,
    ):
        link = "/api/reports/" + self.doc
        for url in ("/api/sync", link):
            r = await self.client.get(url, headers=GET)
            self.assertEqual(r.status, 401)
            self.assertNotIn("演示", await r.text())
        headers = await self.login()
        r = await self.client.get("/api/sync?limit=1", headers=headers)
        self.assertEqual(r.status, 200)
        self.assertEqual(r.headers["Cache-Control"], "no-store")
        self.assertNotIn("内部", await r.text())
        self.assertNotIn("reviewer", await r.text())
        page = await r.json()
        self.assertEqual(page["label"], "我的 Mac")
        self.assertEqual(page["device"], self.device)
        self.assertEqual(page["revisions"][0]["code"], "000001")
        r = await self.client.get(link, headers=headers)
        self.assertEqual(set(await r.json()), {"id", "title", "html"})
        for url in [
            "/api/sync?limit=999",
            "/api/sync?target=3",
            "/api/sync?after=1&after=1",
        ]:
            self.assertEqual((await self.client.get(url, headers=headers)).status, 400)
        self.assertEqual(
            (
                await self.client.get("/api/sync?after=1&last=bad", headers=headers)
            ).status,
            409,
        )
        for url in ("/api/sync", link, "/api/publish"):
            r = await self.client.post(url, headers={**headers, **POST}, json={})
            self.assertIn(r.status, [404, 405])
        self.devices.revoke(self.device)
        for url in ("/api/sync", link):
            self.assertEqual((await self.client.get(url, headers=headers)).status, 401)
        self.assertEqual(self.catalog.feed()["head"], 1)

    async def test_quotes_do_not_forward_foreign_counters_and_reject_non_catalog_requests(
        self,
    ):
        writer = Catalog(self.catalog.path)
        refs = []
        for code in ("09000", "09849", "09600", "09850"):
            record, origin, docs = example(code=code)
            record.update(market="XHKG", currency="HKD")
            refs.append((record, origin))
        plan = writer.publish(refs, docs, actor="fixture")
        writer.publish(refs, docs, actor="fixture", confirm=plan["plan"])
        binary = writer.path.parent / "official-feed"
        binary.write_text(
            f"#!{sys.executable}\n"
            + """
import json,time,sys
codes=json.load(sys.stdin)['params']['codes']
assert codes==['09600','09850','000001']
t=int(time.time()*1000)
def tick(code,currency):
    return dict(symbol='hk'+code,source='sina',price=3.40,currency=currency,at_ms=t-100,state='live',fresh=True,valid_until_ms=t+85000)
print(json.dumps(dict(ok=True,action='price.quote',changed=False,result=[tick('09600','HKD'),tick('09850','USD')])))
"""
        )
        binary.chmod(0o700)
        client = await self.connect("127.0.0.1/32", quote_binary=binary)
        headers = {**POST, **(await self.login())}

        async def query(symbols):
            return await client.post(
                "/api/quotes", headers=headers, json={"symbols": symbols}
            )

        for symbols in (
            None,
            [],
            ["XHKG.00700"],
            ["XSHG.000001"],
            ["XSHE.000001"] * 2,
            [1],
            ["XHKG.09600"] * 51,
        ):
            self.assertEqual((await query(symbols)).status, 400)
        reply = await query(
            ["XHKG.09000", "XHKG.09849", "XHKG.09600", "XHKG.09850", "XSHE.000001"]
        )
        rows = (await reply.json())["quotes"]
        self.assertEqual(rows.pop("XHKG.09600")["price"], "3.400")
        self.assertTrue(
            all(v["price"] is None and v["state"] == "missing" for v in rows.values())
        )

    async def test_missing_quote_program_leaves_reports_and_sync_available(self):
        missing = self.catalog.path.parent / "chime-not-installed"
        client = await self.connect("127.0.0.1/32", quote_binary=missing)
        headers = await self.login()
        for path in ("/api/sync", "/api/reports/" + self.doc):
            self.assertEqual((await client.get(path, headers=headers)).status, 200)
        reply = await client.post(
            "/api/quotes",
            headers={**POST, **headers},
            json={"symbols": ["XSHE.000001"]},
        )
        self.assertEqual(reply.status, 503)
        self.assertNotIn(str(missing), await reply.text())

    async def test_interface_and_origin_scope_and_no_unbounded_attempts(self):
        foreign = await self.connect("10.20.30.0/24")
        self.assertEqual(
            (
                await foreign.get(
                    "/api/sync", headers={**GET, "X-Forwarded-For": "10.20.30.4"}
                )
            ).status,
            403,
        )
        with self.assertRaises(ValueError):
            application(self.catalog, self.devices, host=HOST, network="0.0.0.0/0")
        for headers in [
            GET,
            {**POST, "Host": "foreign.local"},
            {**POST, "Origin": "https://foreign.local"},
            {**POST, "Sec-Fetch-Site": "cross-site"},
        ]:
            r = await self.client.post(
                "/api/pair", headers=headers, json={"code": "fake"}
            )
            self.assertEqual(r.status, 403)
        r = await self.client.post("/api/pair", headers=POST, data={"code": "fake"})
        self.assertEqual(r.status, 415)
        r = await self.client.post("/api/pair", headers=POST, json={"code": "9" * 2048})
        self.assertEqual(r.status, 413)
        for _ in range(10):
            r = await self.client.post(
                "/api/pair", headers=POST, json={"code": "ZZZZ" * 4}
            )
        self.assertEqual(r.status, 429)

    async def test_logout_retires_browser_session_even_with_its_old_cookie(self):
        headers = await self.login()
        r = await self.client.post("/api/logout", headers={**headers, **POST}, json={})
        self.assertEqual(r.status, 200)
        self.assertEqual(str(r.cookies[COOKIE]["max-age"]), "0")
        self.assertEqual(
            (await self.client.get("/api/sync", headers=headers)).status, 401
        )
        self.assertEqual(self.devices.events()[-1]["event"], "logout")

    async def test_only_a_versioned_static_shell_is_public(self):
        for asset in [
            "/",
            "/sw.js",
            "/manifest.webmanifest",
            "/app.js",
            "/client.js",
            "/style.css",
            "/icon-192.png",
            "/icon-512.png",
        ]:
            r = await self.client.get(asset, headers=GET)
            self.assertEqual(r.status, 200)
            self.assertEqual(r.headers["Referrer-Policy"], "no-referrer")
            self.assertNotIn("unsafe-inline", r.headers["Content-Security-Policy"])
            data = await r.read()
            self.assertNotIn(b"__ASSET_VERSION__", data)
            self.assertNotIn("演示股份".encode(), data)
        for asset in [
            "/catalog.sqlite3",
            "/server.py",
            "/../access.sqlite3",
            "/api/sync.txt",
            "/.git/config",
            "/api/clients",
        ]:
            self.assertEqual((await self.client.get(asset, headers=GET)).status, 404)
        self.assertEqual(
            (
                await self.client.get(
                    "/",
                    headers={
                        **GET,
                        "Sec-Fetch-Site": "cross-site",
                        "Sec-Fetch-Mode": "navigate",
                    },
                )
            ).status,
            200,
        )
        self.assertEqual(
            (
                await self.client.get(
                    "/api/sync", headers={**GET, "Sec-Fetch-Site": "cross-site"}
                )
            ).status,
            403,
        )
