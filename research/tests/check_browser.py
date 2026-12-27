"""Real application, temporary loopback listener & browser profile, synthetic records only."""

import argparse
import asyncio
import base64
import hashlib
import socket
import ssl
import subprocess
import tempfile
from pathlib import Path

from aiohttp import web
from playwright.async_api import async_playwright, expect

from research.access import Devices
from research.catalog import Catalog
from research.server import application
from research.tests.test_catalog import example


def tls(folder):
    certificate = folder / "test.pem"
    key = folder / "test.key"
    subprocess.run(
        [
            "openssl",
            "req",
            "-new",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
            "-keyout",
            key,
            "-out",
            certificate,
            "-days",
            "1",
            "-subj",
            "/CN=Loopback",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
        ],
        check=True,
        capture_output=True,
    )
    pub = subprocess.check_output(
        ["openssl", "pkey", "-in", key, "-pubout", "-outform", "DER"]
    )
    pin = base64.b64encode(hashlib.sha256(pub).digest()).decode()
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(certificate, key)
    return context, pin


def publish(catalog, *fixtures):
    rows = [(r, o) for r, o, d in fixtures]
    docs = {key: val for _, _, files in fixtures for key, val in files.items()}
    plan = catalog.publish(rows, docs, actor="tester")
    return catalog.publish(rows, docs, actor="tester", confirm=plan["plan"])


async def exercise(browser, url, devices, catalog):
    session = await browser.new_context()
    page = await session.new_page()
    page.set_default_timeout(4500)
    loc = page.locator
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    await page.goto(url)
    await expect(loc("#code")).to_be_visible()
    invite = devices.invite("浏览器演示")
    await loc("#code").fill(invite["code"])
    await loc("#connect").click()
    await expect(loc("#count")).to_have_text("140")
    assert not await page.evaluate("document.cookie")
    await page.evaluate("navigator.serviceWorker.ready.then(()=>true)")
    assert await page.evaluate("caches.keys().then(keys=>keys.length>0)")
    await session.set_offline(True)
    await page.reload()
    await expect(loc("#signal")).to_have_text("离线")
    await expect(loc("#count")).to_have_text("140")
    await page.get_by_role("button", name="阅读报告").click()
    await expect(loc(".report")).to_contain_text("已核对一季度")
    await page.get_by_role("button", name="关闭报告").click()
    publish(
        catalog,
        example(code="000140", as_of="2026-01-03", body="刚刚复核", amount="9.87"),
    )
    # Drop the one new report after receiving a successful incremental feed.
    aborted = asyncio.Event()

    async def drop(route):
        await route.abort()
        aborted.set()

    await page.route("**/api/reports/*", drop)
    await session.set_offline(False)
    await asyncio.wait_for(aborted.wait(), 6)
    await expect(loc("#refresh")).to_be_enabled()
    await expect(loc("#detail")).not_to_contain_text("9.87")
    await session.set_offline(True)
    await page.unroute("**/api/reports/*", drop)
    await page.reload()
    await expect(loc("#signal")).to_have_text("离线")
    await expect(loc("#detail")).to_contain_text("12.30")
    await session.set_offline(False)
    await expect(loc("#signal")).to_have_text("已连接")
    await expect(loc("#detail")).to_contain_text("9.87")
    await page.get_by_role("button", name="阅读报告").click()
    await expect(loc(".report")).to_contain_text("刚刚复核")
    await page.get_by_role("button", name="关闭报告").click()
    other = await session.new_page()
    await other.goto(url)
    await expect(other.locator("#count")).to_have_text("140")
    devices.revoke(invite["device"])
    await loc("#refresh").click()
    for tab in (page, other):
        await expect(tab.locator("#code")).to_be_visible()
        assert "演示股份" not in await tab.locator("body").text_content()
    await session.set_offline(True)
    await page.reload()
    await expect(loc("#code")).to_be_visible()
    assert not errors, errors
    await session.close()
    print(
        "PASS two-page pull, offline restart + reading, increment, multi-tab revocation and offline purge"
    )


async def no_copy(browser, url, devices):
    session = await browser.new_context(viewport={"width": 390, "height": 844})
    page = await session.new_page()
    page.set_default_timeout(5500)
    loc = page.locator
    await page.goto(url)
    invite = devices.invite("不保留副本")
    await loc("#keep").uncheck()
    await loc("#code").fill(invite["code"])

    # Pairing has already consumed the invitation if the first sync is lost.
    async def interrupted(route):
        await route.abort()

    await page.route("**/api/sync?*", interrupted)
    await loc("#connect").click()
    await expect(loc("#retry")).to_be_visible()
    await expect(loc("#resume")).to_contain_text("已配对")
    await expect(loc("#code")).not_to_be_visible()
    await page.unroute("**/api/sync?*", interrupted)
    await loc("#retry").click()
    await expect(loc("#count")).to_have_text("140")
    assert not await page.evaluate(
        "localStorage.getItem('chime-research-1-control').includes('不保留副本')"
    )
    await page.evaluate("navigator.serviceWorker.ready.then(()=>true)")
    await page.get_by_role("button", name="演示股份").first.click()
    await page.get_by_role("button", name="阅读报告").click()
    await expect(loc(".report")).to_be_visible()
    await session.set_offline(True)
    for restart in (False, True):
        if restart:
            await page.reload()
        await expect(loc("#retry")).to_be_visible()
        await expect(loc("#exit")).to_be_visible()
        await expect(loc("#code")).not_to_be_visible()
        assert "演示股份" not in await loc("body").text_content()
        await expect(loc(".report")).to_have_count(0)
    await session.set_offline(False)
    await expect(loc("#count")).to_have_text("140")
    await loc("#settings").click()
    await expect(loc("#offline")).not_to_be_checked()
    await loc("#offline").check()
    await expect(loc("#offline")).to_be_enabled()
    await page.reload()
    await expect(loc("#count")).to_have_text("140")
    await session.set_offline(True)
    await page.reload()
    await expect(loc("#signal")).to_have_text("离线")
    await loc("#settings").click()
    await loc("#offline").uncheck()
    await expect(loc("#retry")).to_be_visible()
    assert "演示股份" not in await loc("body").text_content()
    await loc("#exit").click()
    await loc("#clear").click()
    for restart in (False, True):
        if restart:
            await page.reload()
        await expect(loc("#resume")).to_contain_text("等待主机确认退出")
        await expect(loc("#resume")).to_contain_text("联网")
    await session.set_offline(False)
    await expect(loc("#code")).to_be_visible()
    await page.reload()
    await expect(loc("#code")).to_be_visible()
    assert devices.list()[-1]["state"] == "revoked"
    cache_urls = await page.evaluate("""async () => (await Promise.all((await caches.keys())
        .map(async k => (await (await caches.open(k)).keys()).map(r=>r.url)))).flat()""")
    assert cache_urls and all("/api/" not in u for u in cache_urls)
    await session.close()
    print(
        "PASS opt-out, enabling, turning off offline, logout after reconnect, no API responses in SW"
    )


async def copy_contents(page):
    """Read only our synthetic profile. No title, code or price leaves the page."""
    return await page.evaluate("""async () => {
        const db = await new Promise((ok, fail) => {
          const req = indexedDB.open("chime-research-1");
          req.onsuccess = () => ok(req.result);
          req.onerror = () => fail(req.error);
        });
        const tx = db.transaction(["library","reports"]);
        const head = tx.objectStore("library").get("head");
        const reports = tx.objectStore("reports").count();
        await new Promise((ok, fail) => {tx.oncomplete = ok; tx.onabort = fail;});
        db.close();
        return [!!head.result, reports.result];
    }""")


async def cleanup(browser, url, devices):
    session = await browser.new_context()
    page = await session.new_page()
    page.set_default_timeout(5500)
    loc = page.locator
    await page.goto(url)
    invite = devices.invite("副本中断")
    await loc("#keep").uncheck()
    await loc("#code").fill(invite["code"])
    await loc("#connect").click()
    await expect(loc("#count")).to_have_text("140")
    await loc("#settings").click()

    # Cancel exactly when the metadata for enabling a copy would be written.
    await page.evaluate("""() => {
        const original = Storage.prototype.setItem;
        Storage.prototype.setItem = function (key, value) {
            if (key.endsWith("-control") && JSON.parse(value).keep) {
                Storage.prototype.setItem = original;
                throw new DOMException("模拟存储中断", "QuotaExceededError");
            }
            return original.call(this, key, value);
        };
    }""")
    await loc("#offline").check()
    await expect(loc("#offline")).to_be_enabled()
    await expect(loc("#offline")).not_to_be_checked()
    await page.reload()
    await expect(loc("#count")).to_have_text("140")
    assert await copy_contents(page) == [False, 0], (
        "interrupted opt-in saved a private copy"
    )

    await loc("#settings").click()
    await loc("#offline").check()
    await expect(loc("#offline")).to_be_enabled()
    assert (await copy_contents(page))[0]

    # The first clearing transaction aborts. The retry has to finish erasing
    # before the browser may restore a session or call the logout endpoint.
    await page.evaluate("""() => {
        const original = IDBObjectStore.prototype.clear;
        IDBObjectStore.prototype.clear = function () {
            IDBObjectStore.prototype.clear = original;
            throw new DOMException("模拟删除中断", "AbortError");
        };
    }""")
    await loc("#leave").click()
    await loc("#clear").click()
    await expect(loc("#resume")).to_contain_text("删除失败")
    assert "演示股份" not in await loc("body").text_content()
    await loc("#retry").click()
    await expect(loc("#code")).to_be_visible()
    assert await copy_contents(page) == [False, 0]
    assert devices.list()[-1]["state"] == "revoked"
    await session.close()
    print(
        "PASS interrupted opt-in, failed erase, explicit retry and credential revocation"
    )


async def interrupted_revocation(browser, url, devices):
    # A locally failed control write cannot leave the last research view open
    # after the server has explicitly rejected this browser's authorization.
    session = await browser.new_context()
    page = await session.new_page()
    loc = page.locator
    await page.goto(url)
    invite = devices.invite("撤权清理")
    await loc("#code").fill(invite["code"])
    await loc("#connect").click()
    await expect(loc("#count")).to_have_text("140")
    await page.evaluate("""() => {
        const original = Storage.prototype.setItem;
        Storage.prototype.setItem = function (key, value) {
            if (key.endsWith("-control") && JSON.parse(value).needsErase) {
                Storage.prototype.setItem = original;
                throw new DOMException("模拟写入中断", "QuotaExceededError");
            }
            return original.call(this, key, value);
        };
    }""")
    devices.revoke(invite["device"])
    await loc("#refresh").click()
    await expect(loc("#resume")).to_contain_text("删除失败")
    assert "演示股份" not in await loc("body").text_content()
    await session.set_offline(True)
    await loc("#retry").click()
    await expect(loc("#code")).to_be_visible()
    assert await copy_contents(page) == [False, 0]
    await session.close()
    print(
        "PASS revoked session with interrupted metadata write and offline cleanup retry"
    )


async def delayed_sync(browser, url, devices, catalog, locks):
    session = await browser.new_context()
    if not locks:
        await session.add_init_script(
            "Object.defineProperty(navigator, 'locks', {value:undefined})"
        )
    first = await session.new_page()
    second = await session.new_page()
    first.set_default_timeout(6500)
    second.set_default_timeout(6500)
    await first.goto(url)
    await second.goto(url)
    await expect(second.locator("#code")).to_be_visible()
    invite = devices.invite("并发切换")
    await first.locator("#code").fill(invite["code"])
    await first.locator("#connect").click()
    await expect(first.locator("#count")).to_have_text("140")
    await expect(second.locator("#count")).to_have_text("140")

    for logout in (False, True):
        # A report request on the first tab remains in flight as another tab
        # turns local storage off, or clears the entire session.
        # Let Chromium perform the actual TLS and cookie checks. Delay only
        # delivery of the parsed response to the waiting application code.
        await first.evaluate("""() => {
            const json = Response.prototype.json;
            let notify;
            window.reportHeld = new Promise(ok => notify = ok);
            Response.prototype.json = async function () {
                const value = await json.call(this);
                if (this.url.includes("/api/reports/")) {
                    Response.prototype.json = json;
                    notify();
                    await new Promise(ok => window.releaseReport = ok);
                }
                return value;
            };
        }""")

        day = 4 + int(locks) * 2 + int(logout)
        publish(
            catalog,
            example(code="000140", as_of=f"2026-01-{day:02}", body=f"并发资料 {day}"),
        )
        await first.locator("#refresh").click()
        await asyncio.wait_for(first.evaluate("() => window.reportHeld"), 8)
        await expect(first.locator("#activity")).to_contain_text("同步报告 0/1")
        await second.locator("#settings").click()
        try:
            if logout:
                await second.locator("#leave").click()
                await second.locator("#clear").click()
                await expect(second.locator("#code")).to_be_visible()
                await expect(first.locator("#code")).to_be_visible()
            else:
                await second.locator("#offline").uncheck()
                await expect(second.locator("#offline")).to_be_enabled()
            assert await copy_contents(second) == [False, 0]
        finally:
            await first.evaluate(
                "() => {window.releaseReport(); delete window.releaseReport}"
            )
        if logout:
            await expect(first.locator("#code")).to_be_visible()
            assert "演示股份" not in await first.locator("body").text_content()
        else:
            await expect(first.locator("#refresh")).to_be_enabled()
            await first.locator("#settings").click()
            await expect(first.locator("#offline")).not_to_be_checked()
            await first.locator("#dismiss").click()
        assert await copy_contents(first) == [False, 0], "stale sync restored the copy"
        if not logout:
            await second.locator("#dismiss").click()
            await second.locator("#refresh").click()
            await expect(second.locator("#refresh")).to_be_enabled()
            await second.locator("#settings").click()
            await second.locator("#offline").check()
            await expect(second.locator("#offline")).to_be_enabled()
            await second.locator("#dismiss").click()
            await expect(first.locator("#refresh")).to_be_enabled()
    await session.close()
    print(f"PASS disable and logout during a report transfer (Web Locks = {locks})")


async def first_download(browser, url, devices, catalog):
    # Each document has an independent content ID. Stall the batch deterministically
    # after three responses while preserving the real cookie and HTTPS flow.
    publish(
        catalog,
        *(
            example(code=f"{i:06d}", as_of="2026-01-08", body=f"记录{i}")
            for i in range(1, 81)
        ),
    )
    session = await browser.new_context(
        viewport={"width": 320, "height": 640}, is_mobile=True
    )
    page = await session.new_page()
    page.set_default_timeout(7000)
    loc = page.locator
    await page.goto(url)
    invite = devices.invite("首次批量同步")
    await loc("#code").fill(invite["code"])
    await page.evaluate("""() => {
        const json = Response.prototype.json;
        const gate = new Promise(ok => window.resumeReports = ok);
        let read = 0;
        Response.prototype.json = async function () {
            const value = await json.call(this);
            if (this.url.endsWith("/api/pair")) throw new TypeError("模拟配对响应丢失");
            if (this.url.includes("/api/reports/") && ++read > 3) await gate;
            return value;
        };
    }""")
    await loc("#connect").click()
    await expect(loc("#waiting")).to_contain_text("已配对")
    await expect(loc("#waiting")).to_contain_text("同步报告 3/")
    await expect(loc("#code")).not_to_be_visible()
    assert "演示股份" not in await loc("body").text_content()
    assert "季报" not in await loc("body").text_content()
    assert await copy_contents(page) == [False, 0]
    await page.evaluate("() => window.resumeReports()")
    await expect(loc("#count")).to_have_text("140", timeout=15000)
    assert (await copy_contents(page))[1] >= 80
    assert (
        sum(
            e["device"] == invite["device"] and e["event"] == "pair"
            for e in devices.events()
        )
        == 1
    )
    await session.close()
    print(
        "PASS interrupted pair response, one invitation, private report progress and complete snapshot"
    )


async def main(chrome):
    with tempfile.TemporaryDirectory() as folder, socket.socket() as sock:
        directory = Path(folder)
        devices = Devices(directory / "devices.sqlite3")
        catalog = Catalog(directory / "catalog.sqlite3")
        publish(catalog, *(example(code=f"{i:06d}") for i in range(1, 141)))
        sock.bind(("127.0.0.1", 0))
        host = "127.0.0.1:" + str(sock.getsockname()[1])
        server = application(
            Catalog(catalog.path, readonly=True),
            devices,
            host=host,
            network="127.0.0.1/32",
        )
        runner = web.AppRunner(server, access_log=None)
        await runner.setup()
        context, pin = tls(directory)
        await web.SockSite(runner, sock, ssl_context=context).start()
        try:
            async with async_playwright() as p:
                browser = await p.chromium.launch(
                    executable_path=chrome,
                    args=[
                        "--no-proxy-server",
                        "--ignore-certificate-errors-spki-list=" + pin,
                    ],
                )
                try:
                    await exercise(browser, "https://" + host + "/", devices, catalog)
                    await no_copy(browser, "https://" + host + "/", devices)
                    await cleanup(browser, "https://" + host + "/", devices)
                    await interrupted_revocation(
                        browser, "https://" + host + "/", devices
                    )
                    for locks in (False, True):
                        await delayed_sync(
                            browser, "https://" + host + "/", devices, catalog, locks
                        )
                    await first_download(
                        browser, "https://" + host + "/", devices, catalog
                    )
                finally:
                    await browser.close()
        finally:
            await runner.cleanup()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--chrome")
    asyncio.run(main(parser.parse_args().chrome))
