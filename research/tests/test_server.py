import tempfile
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

    async def connect(self, network):
        server = TestServer(
            application(self.catalog, self.devices, host=HOST, network=network)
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
