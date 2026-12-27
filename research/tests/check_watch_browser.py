"""Confirm a browser selection through HTTPS, the Unix gateway and real Chime.

From the repository root, set CHIME_TEST_BIN to the built chime-desktop and run
python3 -B -m research.tests.check_watch_browser [--chrome /path/to/chrome].
Requires Playwright, OpenSSL and Unix sockets. Only price.quote is synthetic.
All credentials, grants, profiles, rules and reports are disposable.
"""

import argparse
import asyncio
import json
import os
import socket
import subprocess
import sys
import tempfile
from contextlib import asynccontextmanager
from datetime import datetime, timedelta, timezone
from pathlib import Path

from aiohttp import web
from playwright.async_api import async_playwright, expect

from research.access import Devices
from research.catalog import Catalog
from research.rights import Rights
from research.server import application
from research.tests.check_browser import publish, tls
from research.tests.test_catalog import example


def quote_fixture(root):
    # The HTTP server still runs its normal quote subprocess, validation and
    # cache. Never send even the synthetic symbols to an external provider.
    program = root / "fake-quotes"
    program.write_text(
        f"#!{sys.executable} -IB\n"
        + """
import json, sys, time
request = json.load(sys.stdin)
assert request["action"] == "price.quote"
now = time.time_ns() // 1_000_000
data = {
    "600001": dict(symbol="sh600001", source="tencent", price=39.00, currency="CNY",
                   state="live", fresh=True, at_ms=now-1000, valid_until_ms=now+60000),
    "00386": dict(symbol="hk00386", source="sina", price=5.250, currency="HKD",
                  state="delayed", fresh=False, at_ms=now-900000, valid_until_ms=None),
}
rows = [data[code] for code in request["params"]["codes"]]
print(json.dumps(dict(action="price.quote", ok=True, result=rows, changed=False)))
""",
        encoding="utf-8",
    )
    program.chmod(0o700)
    return program


def seed(root):
    author = Catalog(root / "catalog.sqlite3")
    cn = example("600001", "2026-03-16", "40.00", "内地测试报告")
    cn[0].update(market="XSHG", name="青岚纸业", valid_until="2099-06-30")
    base = cn[0]["levels"][0]
    cn[0]["levels"].append(
        dict(base, key="alt", label="原有档", role="alternative", price="33.33")
    )
    hk = example("00386", "2026-03-17", "4.645", "港股测试报告")
    hk[0].update(
        market="XHKG", name="云杉设计", currency="HKD", valid_until="2099-09-30"
    )
    hk[0]["levels"].append(
        dict(
            base,
            key="upper",
            label="复核上限",
            role="alternative",
            direction="sell_above",
            price="5.125",
        )
    )
    hk[0]["levels"].append(
        dict(hk[0]["levels"][-1], key="twin", label="同价条件", price="5.1250")
    )
    publish(author, cn, hk)
    return Catalog(author.path, readonly=True)


@asynccontextmanager
async def gateway(root, binary, profile):
    channel = root / "s"
    proc = await asyncio.create_subprocess_exec(
        sys.executable,
        "-BEs",
        "-m",
        "research",
        "--data",
        root,
        "watch-serve",
        "--socket",
        channel,
        "--binary",
        binary,
        "--profile",
        profile,
        "--mode",
        "trial",
        env={"HOME": str(root), "TMPDIR": str(root)},
    )
    try:
        for _ in range(150):
            if proc.returncode is not None:
                raise RuntimeError("Trial gateway exited before accepting requests")
            if channel.is_socket():
                assert channel.stat().st_mode & 0o777 == 0o600
                yield channel
                return
            await asyncio.sleep(0.04)
        raise TimeoutError("Trial gateway never bound its Unix socket")
    finally:
        if proc.returncode is None:
            proc.terminate()
            try:
                await asyncio.wait_for(proc.wait(), 5)
            except TimeoutError:
                proc.kill()
                await proc.wait()


async def exercise(browser, url, devices, rights, catalog, cli):
    context = await browser.new_context(locale="zh-CN", timezone_id="Asia/Shanghai")
    errors, watch_requests = [], []

    async def loopback(route):
        if not route.request.url.startswith(url):
            errors.append("unexpected external request")
            return await route.abort()
        if route.request.url.startswith(url + "api/watch/"):
            watch_requests.append(route.request.url.removeprefix(url + "api/watch/"))
        await route.continue_()

    await context.route("**/*", loopback)
    page = await context.new_page()
    page.set_default_timeout(8000)
    page.on("pageerror", lambda error: errors.append(str(error)))
    detail = page.get_by_role("region", name="标的详情")
    dialog = page.get_by_role("dialog")

    def button(name):
        return page.get_by_role("button", name=name)

    original = cli("price.list")
    initial_audit = cli("audit.list")
    assert len(original) == len(initial_audit) == 1
    invite = devices.invite("临时验收浏览器")
    await page.goto(url)
    await expect(page.locator("#privacy")).to_contain_text("实时行情不保存")
    await page.get_by_label("配对码", exact=True).fill(invite["code"])
    await button("连接研究库").click()
    await button("青岚纸业").click()
    await asyncio.wait_for(
        page.evaluate("navigator.serviceWorker.ready.then(()=>true)"), 10
    )
    for value in (
        "当前设备仅可查看",
        "研究日期 2026-03-16",
        "CNY",
        "实时报价",
        "距目标 −2.50%",
    ):
        await expect(detail).to_contain_text(value)
    await button("选择 双条件").click()
    await button("查看清单").click()
    await expect(dialog).to_contain_text("≤ 40.00 CNY")
    await expect(button("确认加入")).to_have_count(0)
    await button("返回选档").click()
    assert not watch_requests
    assert cli("price.list") == original and cli("audit.list") == initial_audit
    print("Read-only browser can view live data and select without a watch request")

    device = invite["device"]
    rights.change(devices, device, grant=True)
    await button("立即同步").click()
    await expect(detail).to_contain_text("已加入试用")
    await expect(button("选择 原有档")).to_have_count(0)
    await button("云杉设计").click()
    for value in (
        "研究日期 2026-03-17",
        "HKD",
        "延迟报价",
        "不触发提醒",
        "距目标 +2.44%",
    ):
        await expect(detail).to_contain_text(value)
    await expect(button("选择 同价条件")).to_be_visible()
    assert "inspect" in watch_requests and "preview" not in watch_requests
    await button("选择 复核上限").click()
    await expect(page.get_by_text("已选 2 只 · 2 档")).to_be_visible()
    await button("选择 同价条件").click()
    assert cli("price.list") == original
    await button("核对试用").click()
    confirm = button("确认加入试用")
    await expect(dialog).to_contain_text("请仅选择一档")
    await expect(confirm).to_have_count(0)
    await button("移除 云杉设计 同价条件").click()
    await expect(confirm).to_be_enabled()
    print("Equal targets can be selected separately but not confirmed together")
    for value in (
        "≤ 40.00 CNY",
        "≥ 5.125 HKD",
        "缓冲 0%",
        "每日一次",
        "研究日 2026-03-16",
        "有效至 2099-06-30",
        "研究日 2026-03-17",
        "有效至 2099-09-30",
    ):
        await expect(dialog).to_contain_text(value)
    assert "preview" in watch_requests and "add" not in watch_requests
    assert cli("price.list") == original and cli("audit.list") == initial_audit
    print("Mixed-market preview is read-only and detects an existing rule")

    async with page.expect_response(url + "api/watch/add") as submitted:
        await confirm.click()
    response = await submitted.value
    assert response.status == 200
    reply = await response.json()
    assert reply["mode"] == "trial" and reply["replayed"] is False
    assert len(reply["items"]) == 2
    await expect(dialog).to_contain_text("已新增 2 档")
    await button("完成").click()
    await expect(detail).to_contain_text("已加入试用")
    await expect(button("选择 复核上限")).to_have_count(0)
    await expect(button("选择 同价条件")).to_have_count(0)
    rules, audit = cli("price.list"), cli("audit.list")
    assert len(rules) == 3 and original[0] in rules
    assert audit[1:] == initial_audit and audit[0]["id"] == reply["receipt"]
    assert audit[0]["action"] == "price.add_many" and device in audit[0]["actor"]
    assert audit[0]["request_id"]
    records = {row["code"]: row for row in catalog.feed()["revisions"]}
    expected = {
        "sh600001": ("CNY", "2026-03-16", "base", "buy_below", 40, "2099-07-01"),
        "hk00386": ("HKD", "2026-03-17", "upper", "sell_above", 5.125, "2099-10-01"),
    }
    added = {r["market_symbol"]: r for r in rules if r not in original}
    assert added.keys() == expected.keys()
    for symbol, (currency, day, key, direction, target, end) in expected.items():
        rule = added[symbol]
        record = records[symbol[2:]]
        assert record["currency"] == currency and record["as_of"] == day
        assert rule["analysis_source"] == "research:" + record["id"]
        assert rule["code"] == record["code"] and rule["direction"] == direction
        assert rule["target_price"] == target and rule["buffer_percent"] == 0
        assert rule["is_enabled"] and rule["repeat_policy"] == "daily_once"
        midnight = datetime.fromisoformat(end).replace(
            tzinfo=timezone(timedelta(hours=8))
        )
        assert rule["expires_at_ms"] == int(midnight.timestamp()) * 1000
        assert any(
            row["key"] == key
            and row["revision"] == record["id"]
            and row["status"] == "added"
            for row in reply["items"]
        )
    print(
        "One receipt, two selected rules with matching research dates and currencies, original untouched"
    )

    rights.change(devices, device, grant=False)
    await button("立即同步").click()
    await expect(detail).to_contain_text("当前设备仅可查看")
    await expect(detail).to_contain_text("延迟报价")
    after_revoke = watch_requests.copy()
    await button("选择 双条件").click()
    await button("查看清单").click()
    await expect(dialog).to_contain_text("≤ 4.645 HKD")
    await expect(button("确认加入")).to_have_count(0)
    await button("返回选档").click()
    await button("阅读报告").click()
    await expect(dialog).to_contain_text("港股测试报告")
    await button("关闭报告").click()
    await context.set_offline(True)
    await page.reload()
    await expect(page.locator("#signal")).to_have_text("离线")
    await button("云杉设计").click()
    await expect(detail).to_contain_text("卖一 13.70")
    await expect(detail).not_to_contain_text("5.250")
    await expect(button("核对试用")).to_have_count(0)
    await expect(page.locator("#tray")).to_be_hidden()
    assert watch_requests == after_revoke
    assert watch_requests.count("add") == 1 and not errors, errors
    assert cli("price.list") == rules and cli("audit.list") == audit
    print(
        "Revoking add access keeps reports available, offline reload has no live prices"
    )
    await context.close()


async def main(chrome):
    if not os.environ.get("CHIME_TEST_BIN"):
        raise SystemExit("Set CHIME_TEST_BIN to a built chime-desktop executable")
    binary = Path(os.environ["CHIME_TEST_BIN"]).resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=Path.cwd()) as tmp, socket.socket() as sock:
        root = Path(tmp)
        profile = root / "trial"
        profile.mkdir(mode=0o700)
        (profile / ".research-simulation").touch(mode=0o600)

        def cli(action, **params):
            proc = subprocess.run(
                [binary, "--data-dir", profile, "cli", "-", "--defer-sync"],
                input=json.dumps(
                    {"action": action, "params": params, "actor": "fixture"}
                ).encode(),
                cwd=profile,
                env={"HOME": str(profile)},
                check=True,
                capture_output=True,
                timeout=8,
            )
            reply = json.loads(proc.stdout)
            assert reply["ok"] and reply["sync"]["state"] == "off"
            return reply["result"]

        cli(
            "price.add",
            code="600001",
            target_price=33.33,
            direction="buy_below",
            thesis="preserve fixture",
        )
        catalog = seed(root)
        devices = Devices(root / "access.sqlite3")
        rights = Rights(root / "watch.sqlite3")
        sock.bind(("127.0.0.1", 0))
        host = "127.0.0.1:" + str(sock.getsockname()[1])
        context, pin = tls(root)
        async with gateway(root, binary, profile) as channel:
            server = application(
                catalog,
                devices,
                host=host,
                network="127.0.0.1/32",
                quote_binary=quote_fixture(root),
                watch_socket=channel,
            )
            runner = web.AppRunner(server, access_log=None)
            await runner.setup()
            try:
                await web.SockSite(runner, sock, ssl_context=context).start()
                async with async_playwright() as p:
                    browser = await p.chromium.launch(
                        executable_path=chrome,
                        env={"HOME": str(root), "PATH": os.defpath},
                        args=[
                            "--ignore-certificate-errors-spki-list=" + pin,
                            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
                            "--proxy-server=http://127.0.0.1:1",
                            "--proxy-bypass-list=127.0.0.1",
                        ],
                    )
                    try:
                        await exercise(
                            browser,
                            "https://" + host + "/",
                            devices,
                            rights,
                            catalog,
                            cli,
                        )
                    finally:
                        await browser.close()
            finally:
                await runner.cleanup()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chrome")
    asyncio.run(main(parser.parse_args().chrome))
