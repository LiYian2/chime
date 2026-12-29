"""Optional Playwright smoke test of the local browser, gateway and real CLI."""

import argparse
import json
import subprocess
import tempfile
import threading
import time
from datetime import datetime
from pathlib import Path

from chime_phone import Gateway, read_assets
from playwright.sync_api import expect, sync_playwright


def demo(base, folder):
    now = int(time.time() * 1000)
    sample = int(datetime.fromisoformat("2026-12-25T10:27:00+08:00").timestamp() * 1000)
    prototype = {
        "id": "first",
        "code": "510300",
        "market_symbol": "sh510300",
        "name": "演示 ETF",
        "target_price": 3.95,
        "direction": "buy_below",
        "buffer_percent": 1.0,
        "last_price": 4.02,
        "last_quote_at_ms": sample - 5_000,
        "triggered_at_ms": sample - 25_000,
        "updated_at_ms": sample - 60_000,
        "updated_by": "example",
        "signal": {
            "review": "reference_shift",
            "stage": "near",
            "price": 3.98,
            "quote_at_ms": sample - 26_000,
            "round": 0,
            "source": "sina",
        },
    }
    rules = folder / "test-rules.json"
    rules.write_text(
        json.dumps(
            {
                "schema_version": 1,
                "device_id": "example",
                "exported_at_ms": now,
                "stock_alerts": [
                    prototype,
                    dict(prototype, id="expired", expires_at_ms=now - 1000),
                    dict(
                        prototype,
                        id="hong-kong",
                        code="00386",
                        market_symbol="hk00386",
                        name="演示港股",
                        target_price=4.64,
                        last_price=4.645,
                        triggered_at_ms=None,
                        signal=None,
                    ),
                ],
            }
        )
    )
    subprocess.run(
        [*base, "--import-rules", str(rules)], stdout=subprocess.DEVNULL, check=True
    )


def exercise(browser, binary, root, width, capture):
    folder = root / str(width)
    folder.mkdir()
    base = [str(binary), "--data-dir", str(folder / "db")]

    def cli(action, params):
        reply = subprocess.check_output(
            [*base, "cli", action, json.dumps(params), "--actor", "desktop-test"]
        )
        return json.loads(reply)["result"]

    demo(base, folder)
    server = Gateway(0, base, read_assets(Path(__file__).resolve().parent))
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    context = browser.new_context(
        viewport={"width": width, "height": 844 if width > 340 else 640},
        is_mobile=True,
        has_touch=True,
        locale="zh-CN",
        device_scale_factor=1,
        color_scheme="light" if width > 340 else "dark",
    )
    errors = []
    try:
        page = context.new_page()
        page.set_default_timeout(6000)
        page.on("pageerror", lambda err: errors.append(str(err)))
        page.on(
            "console",
            lambda msg: (
                errors.append(msg.text)
                if "Content Security Policy" in msg.text
                else None
            ),
        )
        page.goto(f"http://127.0.0.1:{server.server_port}/")

        def save(name):
            assert page.evaluate(
                "document.documentElement.scrollWidth <= window.innerWidth"
            ), name
            if capture:
                capture.mkdir(exist_ok=True, parents=True)
                page.screenshot(path=capture / f"phone-{width}-{name}.png")

        def button(name):
            return page.get_by_role("button", name=name, exact=True)

        save("login")
        page.locator("#token").fill(server.token)
        page.locator("#login button").click()
        expect(page.locator("#desk")).to_be_visible()
        page.locator("#create").click()
        page.get_by_placeholder("想做什么？").fill("阅读论文 · 方法部分")
        button("添加待办").click()
        button("记进度 · 阅读论文 · 方法部分").click()
        page.get_by_placeholder("页码、段落或章节").fill("第 12 页")
        page.get_by_placeholder("还有哪点没弄明白？").fill("公式的假设是什么？")
        page.get_by_placeholder("下次从哪里开始？").fill("查附录 B")
        expect(page.locator("#details")).not_to_contain_text("正在读取上次进度")
        save("progress")
        button("保存进度").click()
        expect(page.locator("#editor")).not_to_be_visible()
        button("记进度 · 阅读论文 · 方法部分").click()
        expect(page.locator("#details")).to_contain_text("公式的假设是什么？")
        page.locator("#close").click()
        page.locator("[data-page=prices]").click()
        expect(page.locator("#items")).to_contain_text("3.980")
        expect(page.locator("#items")).to_contain_text(
            "疑似除权/异常波动，请核对目标价"
        )
        expect(page.locator("#items")).to_contain_text("4.020")
        expect(page.locator("#items")).to_contain_text("HK00386 · HKD")
        expect(page.locator("#items")).to_contain_text("4.640")
        expect(page.locator("#items")).to_contain_text("4.645")
        expect(page.locator("#items")).to_contain_text("桌面应用未运行")
        expect(page.locator("#items")).to_contain_text("已过期")
        expect(button("知道了")).to_have_count(1)
        expect(button("知道了")).to_be_enabled()
        save("prices")
        button("知道了").click()
        expect(page.locator("#items")).to_contain_text("已确认")
        assert cli("price.get", {"id": "first"})["acknowledged_at_ms"]
        assert not cli("price.get", {"id": "expired"})["acknowledged_at_ms"]
        page.locator("[data-page=reminders]").click()
        page.locator("#create").click()
        page.get_by_placeholder("想在什么时候做什么？").fill("整理阅读记录")
        button("1 小时后").click()
        button("保存提醒").click()
        button("改时间 · 整理阅读记录").click()
        button("明早 9 点").click()
        # Make a concurrent desktop edit. The draft must remain in the form.
        cli("todo.add", {"title": "复查实验结果"})
        button("保存提醒").click()
        expect(page.locator("#editor-message")).to_contain_text("核对")
        button("保存提醒").click()
        expect(page.locator("#editor")).not_to_be_visible()
        assert len(cli("reminder.list", {})) == 1
        page.locator("[data-page=tasks]").click()
        expect(page.locator("#items")).to_contain_text("复查实验结果")
        assert len(cli("audit.list", {"actor": "mobile"})) == 5
        page.evaluate("navigator.serviceWorker.ready.then(() => true)")
        cached = page.evaluate("""async () => {
            const urls = [];
            for (const key of await caches.keys()) {
                for (const r of await (await caches.open(key)).keys()) urls.push(r.url);
            }
            return urls;
        }""")
        assert cached and all("/api" not in u and server.token not in u for u in cached)
        assert server.token not in page.url
        page.locator("#disconnect").click()
        button("断开并清除连接码").click()
        expect(page.locator("#pair")).to_be_visible()
        page.reload()
        expect(page.locator("#pair")).to_be_visible()
        if width == 390:
            check_opening(page, server.token)
        assert not errors, errors
        print(f"{width}px browser, PWA shell and audited CLI workflows passed")
    finally:
        context.close()
        server.shutdown()
        server.server_close()
        worker.join()


def check_opening(page, token):
    """Time travel on the browser only. Model a desktop crossing lunch."""
    replies = []

    def status(route):
        if route.request.post_data_json["action"] != "price.list":
            route.continue_()
            return
        reply = route.fetch().json()
        # Server time is intentionally unrelated to the phone's local clock.
        reply["monitor"] = (
            {
                "state": "closed",
                "market": "午间休市",
                "server_ms": 5000,
                "next_open_ms": 65000,
            }
            if not replies
            else {
                "state": "active",
                "quote_states": {"hk00386": "delayed", "sh510300": "closed"},
            }
        )
        if len(replies) == 2:
            reply["monitor"]["owner"] = "headless"
            original = reply["result"][0]
            reply["result"].extend(
                [
                    dict(original, id="ranking", name="当前主档", auto_selected=True),
                    dict(original, id="old", name="旧榜主档", auto_selected=False),
                    dict(
                        original,
                        id="still-pending",
                        name="离榜待确认",
                        triggered_at_ms=1000,
                        acknowledged_at_ms=None,
                        auto_selected=False,
                    ),
                ]
            )
        replies.append(reply["monitor"]["state"])
        route.fulfill(json=reply)

    page.clock.install()
    page.route("**/api", status)
    page.locator("#token").fill(token)
    page.locator("#login button").click()
    page.locator("[data-page=prices]").click()
    expect(page.locator("#items")).to_contain_text("午间休市")
    page.clock.fast_forward(45000)
    assert replies == ["closed"]
    page.clock.fast_forward(17000)
    expect(page.locator("#items")).to_contain_text("桌面盯盘中", timeout=2500)
    expect(page.locator("#items")).to_contain_text("延迟报价")
    expect(page.locator("#items")).to_contain_text("休市报价")
    with page.expect_response(lambda r: r.url.endswith("/api"), timeout=2500):
        page.clock.fast_forward(16000)
    expect(page.locator("#items")).to_contain_text("后台盯盘中")
    expect(page.locator("#items")).to_contain_text("自动前十")
    expect(page.locator("#items")).to_contain_text("已离榜")
    expect(page.locator("#items")).to_contain_text("离榜待确认")
    expect(page.locator("#items")).not_to_contain_text("旧榜主档")
    page.locator("[data-page=tasks]").click()
    page.clock.fast_forward(90000)
    assert replies == ["closed", "active", "active"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--chrome", type=Path)
    parser.add_argument("--capture", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp, sync_playwright() as p:
        browser = p.chromium.launch(executable_path=args.chrome, headless=True)
        try:
            for width in (390, 320):
                exercise(browser, args.bin.resolve(), Path(temp), width, args.capture)
        finally:
            browser.close()


if __name__ == "__main__":
    main()
