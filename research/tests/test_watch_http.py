"""Browser -> private Unix listener -> real Chime, only with temporary fixtures."""

import asyncio
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from aiohttp.test_utils import TestClient, TestServer

from research.access import Devices
from research.catalog import Catalog
from research.rights import Rights
from research.server import COOKIE, application
from research.tests.test_catalog import example
from research.tests.test_server import GET, HOST, POST

BIN = os.environ.get("CHIME_TEST_BIN")


@unittest.skipUnless(BIN and os.name == "posix", "requires Unix and CHIME_TEST_BIN")
class WatchHttp(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        folder = tempfile.TemporaryDirectory(dir="/tmp")
        self.addCleanup(folder.cleanup)
        self.root = root = Path(folder.name)
        self.chime = root / "standalone"
        self.chime.mkdir(mode=0o700)
        (self.chime / ".research-simulation").touch(mode=0o600)
        self.sock = root / "private.sock"
        author = Catalog(root / "catalog.sqlite3")
        self.devices = Devices(root / "access.sqlite3")
        self.rights = Rights(root / "watch.sqlite3")
        rows = []
        for i in range(1, 25):
            r, o, docs = example(code=f"{i:06}")
            if i == 1:
                r.update(code="00386", market="XHKG", currency="HKD")
                r["levels"][0]["price"] = "4.645"
            rows.append((r, o))
        plan = author.publish(rows, docs, actor="test")
        author.publish(rows, docs, actor="test", confirm=plan["plan"])
        self.catalog = Catalog(author.path, readonly=True)
        self.items = [
            {"revision": r["id"], "key": "base"} for r in author.feed()["revisions"]
        ]
        self.web = TestClient(
            TestServer(
                application(
                    self.catalog,
                    self.devices,
                    host=HOST,
                    network="127.0.0.1/32",
                    watch_socket=self.sock,
                )
            )
        )
        await self.web.start_server()
        self.addAsyncCleanup(self.web.close)
        await self.start_gateway(BIN)

    async def start_gateway(self, binary):
        self.proc = await asyncio.create_subprocess_exec(
            sys.executable,
            "-BEs",
            "-m",
            "research",
            "--data",
            self.root,
            "watch-serve",
            "--socket",
            self.sock,
            "--binary",
            binary,
            "--profile",
            self.chime,
            "--mode",
            "trial",
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
        )
        self.addAsyncCleanup(self.stop)
        for _ in range(100):
            if self.sock.exists():
                self.assertEqual(self.sock.stat().st_mode & 0o777, 0o600)
                return
            if self.proc.returncode is not None:
                self.fail((await self.proc.communicate())[1].decode())
            await asyncio.sleep(0.03)
        self.fail("watch listener did not start")

    async def stop(self):
        if self.proc.returncode is None:
            self.proc.terminate()
        await asyncio.wait_for(self.proc.communicate(), 5)

    def device(self, label):
        invite = self.devices.invite(label)
        secret = self.devices.pair(invite["code"])["token"]
        return invite["device"], {"Cookie": COOKIE + "=" + secret}

    async def mode(self, headers):
        reply = await self.web.get("/api/sync", headers={**GET, **headers})
        self.assertEqual(reply.status, 200)
        return (await reply.json())["watch_mode"]

    async def send(self, headers, op, data, status=200):
        r = await self.web.post(
            "/api/watch/" + op, headers={**POST, **headers}, json=data
        )
        self.assertEqual(r.status, status, await r.text())
        self.assertEqual(r.headers["Cache-Control"], "no-store")
        self.assertNotIn(str(self.root), await r.text())
        return await r.json()

    def cli(self, action):
        p = subprocess.run(
            [BIN, "--data-dir", self.chime, "cli", "-", "--defer-sync"],
            input=json.dumps({"action": action}).encode(),
            capture_output=True,
            check=True,
        )
        return json.loads(p.stdout)["result"]

    async def test_grant_one_browser_then_confirm_only_the_exact_selection(self):
        m, mac = self.device("Mac")
        p, phone = self.device("Phone")
        chunk = {"items": self.items[:2]}
        self.assertEqual(await self.mode(mac), "read")
        await self.send({}, "inspect", chunk, 401)
        await self.send(mac, "inspect", chunk, 403)
        await self.send({}, "preview", chunk, 401)
        await self.send(mac, "preview", chunk, 403)
        self.rights.change(self.devices, m, grant=True)
        self.assertEqual(await self.mode(mac), "trial")
        self.assertEqual(await self.mode(phone), "read")
        inspected = await self.send(mac, "inspect", chunk)
        self.assertNotIn("plan", inspected)
        self.assertEqual([i["status"] for i in inspected["items"]], ["ready"] * 2)
        await self.send(mac, "inspect", dict(chunk, plan="fake"), 400)
        await self.send(phone, "inspect", chunk, 403)
        preview = await self.send(mac, "preview", chunk)
        self.assertTrue(preview["plan"])
        self.assertEqual([i["status"] for i in preview["items"]], ["ready", "ready"])
        self.assertEqual(self.cli("price.list"), [])
        add = dict(chunk, plan=preview["plan"])
        await self.send(phone, "add", add, 403)
        self.rights.change(self.devices, p, grant=True)
        await self.send(phone, "add", add, 409)
        await self.send(mac, "add", dict(add, actor="forged"), 400)
        self.rights.change(self.devices, m, grant=False)
        await self.send(mac, "add", add, 403)
        self.assertEqual(await self.mode(mac), "read")
        self.rights.change(self.devices, m, grant=True)
        await self.send(mac, "add", add, 409)
        self.assertEqual(self.cli("price.list"), [])
        add["plan"] = (await self.send(mac, "preview", chunk))["plan"]
        result = await self.send(mac, "add", add)
        self.assertTrue(result["receipt"])
        self.assertFalse(result["replayed"])
        self.assertTrue((await self.send(mac, "add", add))["replayed"])
        same = await self.send(mac, "inspect", chunk)
        self.assertEqual([i["status"] for i in same["items"]], ["exists"] * 2)
        self.assertEqual(len(self.cli("price.list")), 2)
        audit = self.cli("audit.list")
        self.assertEqual(len(audit), 1)
        self.assertIn(m, audit[0]["actor"])
        self.assertEqual(self.catalog.feed()["head"], 24)
        self.devices.revoke(m)
        await self.send(mac, "add", add, 401)
        self.assertEqual(await self.mode(phone), "trial")

    async def test_private_gateway_outage_cannot_disable_readers_or_broaden_a_grant(
        self,
    ):
        d, mac = self.device("Mac")
        self.rights.change(self.devices, d, grant=True)
        self.assertEqual(await self.mode(mac), "trial")
        await self.stop()
        self.assertEqual(await self.mode(mac), "read")
        await self.send(mac, "preview", {"items": self.items}, 503)
        self.assertEqual(self.cli("price.list"), [])

    async def test_slow_previews_cannot_authorize_a_late_queued_write(self):
        await self.stop()
        self.sock.unlink(missing_ok=True)
        wrapper = self.root / "slow-cli"
        marker = self.root / "pending"
        wrapper.write_text(f"""#!{sys.executable} -B
import os, sys, time
from pathlib import Path
marker = Path({str(marker)!r})
if marker.exists():
    marker.rename(marker.with_name("busy"))
    time.sleep(2.5)
os.execv({BIN!r}, [{BIN!r}, *sys.argv[1:]])
""")
        wrapper.chmod(0o700)
        await self.start_gateway(wrapper)
        d, mac = self.device("Mac")
        self.rights.change(self.devices, d, grant=True)
        chunk = {"items": self.items[:1]}
        ticket = await self.send(mac, "preview", chunk)
        marker.touch()
        preview = asyncio.create_task(self.send(mac, "preview", chunk))
        try:
            async with asyncio.timeout(4):
                while marker.exists():
                    await asyncio.sleep(0.02)
            mode, _ = await asyncio.gather(
                self.mode(mac),
                self.send(mac, "add", dict(chunk, plan=ticket["plan"]), 503),
            )
            self.assertEqual(mode, "trial")
        finally:
            await preview
        self.assertEqual(self.cli("audit.list"), [])
        self.assertEqual(self.cli("price.list"), [])

    async def test_twenty_four_levels_fit_but_forged_and_ambiguous_inputs_do_not(self):
        d, mac = self.device("Mac")
        self.rights.change(self.devices, d, grant=True)
        await self.send(mac, "preview", {"items": self.items + self.items[:1]}, 400)
        packet = {"items": self.items}
        for bad in ("update", "delete", "grant", "ack", "price.add"):
            await self.send(mac, bad, packet, 404)
        r = await self.web.post(
            "/api/watch/preview",
            headers={**POST, **mac, "Origin": "https://elsewhere.invalid"},
            json=packet,
        )
        self.assertEqual(r.status, 403)
        r = await self.web.post(
            "/api/watch/preview",
            headers={**POST, **mac, "Content-Type": "application/json"},
            data=json.dumps(packet).replace('"key":', '"key":"wrong","key":', 1),
        )
        self.assertEqual(r.status, 400)
        preview = await self.send(mac, "preview", packet)
        self.assertIsNotNone(preview["plan"])
        body = dict(packet, plan=preview["plan"])
        result = await self.send(mac, "add", body)
        self.assertEqual(len(result["items"]), 24)
        rules = self.cli("price.list")
        self.assertEqual(len(rules), 24)
        hk = next(r for r in rules if r["market_symbol"] == "hk00386")
        self.assertEqual(hk["target_price"], 4.645)
        self.assertEqual(hk["buffer_percent"], 0)
        self.assertEqual(len(self.cli("audit.list")), 1)
        self.assertIsNone((await self.send(mac, "preview", packet))["plan"])
