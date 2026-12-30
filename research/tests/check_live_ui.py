"""Exercise the actual browser client with synthetic HTTPS responses only.

Run python3 research/tests/check_live_ui.py [--chrome /path/to/chrome].
No database, market, user profile, VPN or live endpoint is involved.
"""

import argparse
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright

if __package__:
    from .check_layout import CSP, ORIGIN, WEB, viewport_check
else:
    from check_layout import CSP, ORIGIN, WEB, viewport_check


def instrument(seq, name, code, **extra):
    hk = len(code) == 5
    return {
        "market": "XHKG" if hk else "XSHG",
        "currency": "HKD" if hk else "CNY",
        "name": name,
        "code": code,
        "id": f"version-{seq}",
        "seq": seq,
        "status": "review",
        "eligible": True,
        "as_of": "2026-11-20",
        "quote_date": "2026-11-20",
        "recorded_at": "2026-11-20T11:00:00Z",
        "ask": "44.00",
        "close": "42.00",
        "valid_until": None,
        "edition": "季报",
        "levels": [
            {
                "key": "base",
                "label": "复核线",
                "price": "40.00",
                "role": "primary",
                "direction": "buy_below",
            },
            {
                "key": "up",
                "label": "上限",
                "price": "50.00",
                "role": "alternative",
                "direction": "sell_above",
            },
            {
                "key": "test",
                "label": "乐观假设",
                "price": "52.00",
                "role": "scenario",
                "direction": "sell_above",
            },
        ],
        "reports": [],
        "sources": [],
        **extra,
    }


class Feed:
    def __init__(self):
        self.rows = [
            instrument(
                1,
                "青岚纸业",
                "600001",
                as_of="2026-09-01",
                quote_date="2026-09-01",
                ask="32.00",
            ),
            instrument(2, "云杉设计", "00386"),
            instrument(3, "青岚纸业", "600001"),
        ]
        self.calls = []
        self.errors = []
        self.mode = "read"
        self.price_state = "live"
        self.previews = []
        self.additions = []
        self.watched = {("version-2", "base")}
        self.error_on_add = 0
        self.lose_receipt = ""
        self.live_ttl = 15000
        self.board = None
        self.automatic = set()

    def route(self, route):
        req = route.request
        path = req.url.removeprefix(ORIGIN + "/")
        if req.method == "GET":
            if path.startswith("api/sync?"):
                after = int(parse_qs(urlsplit(path).query).get("after", ["0"])[0])
                size = len(self.rows)
                route.fulfill(
                    json={
                        "device": "test-device",
                        "library": "test-library",
                        "label": "试用设备",
                        "watch_mode": self.mode,
                        "head": size,
                        "cursor": size,
                        "more": False,
                        "revisions": self.rows[after:],
                    }
                )
                return
            if path in (
                "",
                "index.html",
                "style.css",
                "app.js",
                "client.js",
                "icon.svg",
                "manifest.webmanifest",
                "icon-192.png",
            ):
                route.fulfill(
                    path=WEB / (path or "index.html"),
                    headers={"Content-Security-Policy": CSP},
                )
                return
        if path == "api/quotes" and req.method == "POST":
            symbols = req.post_data_json["symbols"]
            self.calls.append(symbols)
            assert 0 < len(symbols) <= 50 and len(symbols) == len(set(symbols))
            if self.price_state == "failure":
                route.fulfill(status=503, json={"error": 503})
                return
            if self.price_state == "revoked":
                route.fulfill(status=401, json={"error": 401})
                return
            now = 1795149015000
            quotes = {}
            for symbol in symbols:
                hk = symbol.startswith("XHKG.")
                quotes[symbol] = {
                    "price": "51.125" if hk else "39.00",
                    "at_ms": now - (904000 if self.price_state == "delayed" else 5000),
                    "state": self.price_state,
                    "source": "sina" if hk else "tencent",
                    "valid_until_ms": now + self.live_ttl
                    if self.price_state == "live"
                    else None,
                }
                if self.price_state == "missing":
                    quotes[symbol] = {
                        "price": None,
                        "state": "missing",
                        "at_ms": None,
                        "source": None,
                        "valid_until_ms": None,
                    }
            reply = {"checked_at_ms": now, "refresh_ms": 10000, "quotes": quotes}
            if self.board:
                reply["top"] = self.board
            route.fulfill(json=reply)
            return
        operations = {"api/watch/inspect", "api/watch/preview", "api/watch/add"}
        if path in operations and req.method == "POST":
            assert self.mode in ("add", "trial")
            body = req.post_data_json
            add = path.endswith("/add")
            assert set(body) == ({"plan", "items"} if add else {"items"})
            items = body["items"]
            assert 0 < len(items) <= 24
            assert all(
                set(item) == {"revision", "key"}
                and item["revision"] != "version-1"
                and item["key"] != "test"
                for item in items
            )
            if add:
                self.additions.append(body)
                assert items == self.previews[-1]
                assert body["plan"] == f"plan-{len(self.previews)}"
                if self.error_on_add:
                    route.fulfill(
                        status=self.error_on_add, json={"error": self.error_on_add}
                    )
                    self.error_on_add = 0
                    return
            elif path.endswith("/preview"):
                self.previews.append(items)
            rows = []
            for item in items:
                pair = item["revision"], item["key"]
                if pair in self.watched:
                    status, reason = "exists", "已加入盯盘"
                elif add:
                    status, reason = "added", "本次新增"
                    self.watched.add(pair)
                else:
                    status, reason = "ready", "可加入"
                rows.append(dict(**item, status=status, reason=reason))
                if pair in self.automatic:
                    rows[-1]["automatic"] = True
            reply = {"mode": self.mode, "items": rows}
            if add:
                reply.update(receipt="ephemeral-receipt", replayed=False)
                if self.lose_receipt == "broken":
                    del reply["receipt"]
                if self.lose_receipt == "dropped":
                    route.abort()
                    return
            elif path.endswith("/preview"):
                reply["plan"] = f"plan-{len(self.previews)}"
            route.fulfill(json=reply)
            return
        self.errors.append(f"{req.method} {path}")
        route.abort()


def exercise(browser, width):
    ctx = browser.new_context(
        viewport={"width": width, "height": 810 if width > 340 else 640},
        is_mobile=width < 680,
        has_touch=width < 680,
        locale="zh-CN",
        timezone_id="Asia/Shanghai",
        color_scheme="dark" if width == 320 else "light",
        service_workers="block",
    )
    try:
        feed = Feed()
        ctx.route("**/*", feed.route)
        page = ctx.new_page()
        page.set_default_timeout(4500)
        page.on("pageerror", lambda error: feed.errors.append(str(error)))
        page.clock.install()
        page.goto(ORIGIN)

        def button(name):
            return page.get_by_role("button", name=name)

        detail = page.get_by_role("region", name="标的详情")
        expect(button("青岚纸业")).to_contain_text("39.00", timeout=3000)
        expect(button("青岚纸业")).to_contain_text("−2.50%")
        expect(button("云杉设计")).to_contain_text("51.125")
        button("青岚纸业").click()
        expect(detail).to_contain_text("腾讯")
        expect(detail).to_contain_text("卖一 44.00")
        expect(detail).to_contain_text("实时")
        expect(detail).to_contain_text("已达到 · 低 1.00 元")
        expect(detail).to_contain_text("还需涨 11.00 元")
        expect(detail).to_contain_text("距目标 −22.00%")
        expect(detail).to_contain_text("还需涨 13.00 元")
        expect(detail).to_contain_text("距目标 −25.00%")
        expect(detail).to_contain_text("当前设备仅可查看")
        button("设备与同步").click()
        settings = page.get_by_role("dialog")
        expect(settings).to_contain_text("试用设备")
        expect(settings).to_contain_text("test-dev")
        expect(settings).to_contain_text("授权盯盘.command")
        button("关闭设置").click()
        expect(button("选择 乐观假设")).to_have_count(0)
        button("选择 复核线").click()
        expect(button("选择 复核线")).to_have_attribute("aria-pressed", "true")
        button("历次修订").click()
        button("查看该版").click()
        expect(detail).to_contain_text("历史版本")
        expect(detail).to_contain_text("当期卖一32.00")
        expect(detail).to_contain_text("低 8.00 元")
        expect(detail).to_contain_text("距目标 −20.00%")
        expect(detail).not_to_contain_text("实时")
        expect(button("选择 复核线")).to_have_count(0)
        button("返回最新版").click()
        if width < 760:
            button("返回列表").click()
        button("云杉设计").click()
        expect(detail).to_contain_text("新浪")
        expect(detail).to_contain_text("还需跌 11.125 港元")
        expect(detail).to_contain_text("距目标 +27.81%")
        expect(detail).to_contain_text("已达到 · 高 1.125 港元")
        expect(detail).to_contain_text("距目标 +2.25%")
        button("选择 上限").click()
        expect(page.get_by_text("已选 2 只 · 2 档")).to_be_visible()
        button("查看清单").click()
        expect(settings).to_contain_text("青岚纸业")
        expect(settings).to_contain_text("云杉设计")
        expect(settings).to_contain_text("≤ 40.00 CNY")
        expect(settings).to_contain_text("≥ 50.00 HKD")
        expect(settings).to_contain_text("授权盯盘.command")
        expect(button("确认加入")).to_have_count(0)
        viewport_check(page)
        button("返回选档").click()
        button("清空选择").click()
        expect(button("查看清单")).to_have_count(0)
        assert not feed.errors, feed.errors
        viewport_check(page)
        # The market time intentionally differs from the browser's local clock.
        calls = len(feed.calls)
        page.evaluate("""() => {
            Object.defineProperty(document, "visibilityState", {value:"hidden", configurable:true});
            document.dispatchEvent(new Event("visibilitychange"));
        }""")
        page.clock.fast_forward(20000)
        assert len(feed.calls) == calls
        feed.price_state = "failure"
        page.evaluate("""() => {
            delete document.visibilityState;
            document.dispatchEvent(new Event("visibilitychange"));
        }""")
        expect(detail).not_to_contain_text("实时", timeout=1200)
        expect(detail).to_contain_text("报价更新失败")
        for market_state, text in [
            ("missing", "暂无有效报价"),
            ("delayed", "延迟报价"),
            ("closed", "休市报价"),
            ("stale", "过期报价"),
            ("live", "实时报价"),
        ]:
            feed.price_state = market_state
            button("立即同步").click()
            expect(detail).to_contain_text(text)
            if market_state == "missing":
                expect(detail).not_to_contain_text("距目标 +")
                expect(detail).not_to_contain_text("距目标 −")
                expect(detail).to_contain_text("卖一 44.00")
                expect(detail).to_contain_text("研究快照仅供对照")
            elif market_state == "delayed":
                expect(detail).to_contain_text("取价时延迟 15 分 04 秒")
                expect(detail).to_contain_text("不触发提醒")
                expect(detail).to_contain_text("北京时间")
                viewport_check(page)
            elif market_state != "live":
                expect(detail).not_to_contain_text("实时报价")
        # A read-only user can prepare the selection without any watch request.
        button("选择 上限").click()
        assert not feed.previews and not feed.additions
        feed.mode = "add"
        button("立即同步").click()
        expect(detail).to_contain_text("已加入盯盘")
        expect(button("选择 复核线")).to_have_count(0)
        if width < 760:
            button("返回列表").click()
        button("青岚纸业").click()
        button("选择 复核线").click()
        expect(page.get_by_text("已选 2 只 · 2 档")).to_be_visible()
        button("核对加入").click()
        expect(settings).to_contain_text("仅新增")
        expect(settings).to_contain_text("每日一次")
        expect(settings).to_contain_text("Ubuntu")
        expect(settings).to_contain_text("0%")
        confirm = button("确认加入正式盯盘")
        expect(confirm).to_be_enabled()
        assert not feed.additions
        viewport_check(page)
        button("返回选档").click()
        assert not feed.additions
        button("核对加入").click()
        confirm.click()
        expect(settings).to_contain_text("已新增 2 档")
        expect(settings).to_contain_text("Ubuntu")
        assert len(feed.additions) == 1
        assert feed.additions[0]["items"] == [
            {"revision": "version-2", "key": "up"},
            {"revision": "version-3", "key": "base"},
        ]
        button("完成").click()
        expect(detail).to_contain_text("已加入盯盘")
        expect(button("选择 复核线")).to_have_count(0)
        expect(button("核对加入")).to_have_count(0)
        assert not page.evaluate(
            'Object.values(localStorage).join().includes("ephemeral-receipt")'
        )
        # A conflict invalidates the preview. Fresh confirmation is mandatory.
        button("选择 上限").click()
        button("核对加入").click()
        feed.error_on_add = 409
        confirm.click()
        expect(settings).to_contain_text("已变化")
        expect(confirm).to_have_count(0)
        assert len(feed.additions) == 2
        button("重新核对").click()
        expect(confirm).to_be_enabled()
        assert len(feed.additions) == 2
        feed.error_on_add = 403
        confirm.click()
        expect(page.get_by_role("alert")).to_contain_text("盯盘权限")
        expect(detail).to_contain_text("当前设备仅可查看")
        expect(detail).to_contain_text("实时")
        assert len(feed.additions) == 3
        assert feed.additions[1]["plan"] != feed.additions[2]["plan"]
        expect(confirm).to_have_count(0)
        feed.mode = "trial"
        button("立即同步").click()
        button("核对试用").click()
        expect(settings).to_contain_text("隔离试用")
        feed.lose_receipt = "broken" if width == 1280 else "dropped"
        button("确认加入试用").click()
        expect(settings).to_contain_text("暂未收到确定回执")
        expect(button("确认加入试用")).to_have_count(0)
        button("重新核对").click()
        expect(settings).to_contain_text("清单中有不可加入的档位")
        expect(button("确认加入试用")).to_have_count(0)
        button("返回选档").click()
        expect(detail).to_contain_text("已加入试用")
        expect(button("选择 上限")).to_have_count(0)
        assert len(feed.additions) == 4
        viewport_check(page)
        assert not feed.errors, feed.errors
        print(f"{width}px OK", flush=True)
    finally:
        ctx.close()


def trading_boundaries(browser):
    supported = ["00001", "08999", "09600", "09699", "09850", "09999"]
    unavailable = ["00000", "09000", "09599", "09700", "09849", "10000"]
    feed = Feed()
    feed.rows = [
        instrument(i + 1, "样本" + code, code)
        for i, code in enumerate(supported + unavailable)
    ]
    ctx = browser.new_context(service_workers="block")
    try:
        ctx.route("**/*", feed.route)
        page = ctx.new_page()
        page.set_default_timeout(4000)
        page.goto(ORIGIN)
        detail = page.get_by_role("region", name="标的详情")
        for code in unavailable + supported:
            page.get_by_role("button", name="样本" + code).click()
            choices = page.get_by_role("button", name="选择 复核线")
            if code in unavailable:
                expect(choices).to_have_count(0)
                expect(detail).to_contain_text("暂不支持盯盘")
                expect(detail).not_to_contain_text("实时报价")
            else:
                expect(choices).to_be_visible()
                expect(detail).to_contain_text("实时报价")
        assert {symbol for batch in feed.calls for symbol in batch} == {
            "XHKG." + code for code in supported
        }
        assert not feed.errors and not feed.previews and not feed.additions
        print("currency boundaries OK", flush=True)
    finally:
        ctx.close()


def lifecycle(browser):
    feed = Feed()
    feed.mode = "add"
    feed.live_ttl = 1500
    ctx = browser.new_context(service_workers="block")
    try:
        ctx.route("**/*", feed.route)
        page = ctx.new_page()
        page.set_default_timeout(4500)
        page.clock.install()
        page.add_init_script("""Object.defineProperty(
            document, 'visibilityState', {value: 'hidden', configurable: true}
        )""")
        page.goto(ORIGIN)
        detail = page.get_by_role("region", name="标的详情")

        def button(name):
            return page.get_by_role("button", name=name)

        expect(detail).to_contain_text("青岚纸业")
        page.clock.fast_forward(1100)
        assert not feed.calls and not feed.previews
        page.evaluate("""() => {
            delete document.visibilityState;
            document.dispatchEvent(new Event("visibilitychange"));
        }""")
        expect(button("选择 复核线")).to_be_visible(timeout=2000)
        expect(detail).to_contain_text("实时报价")
        page.clock.fast_forward(1800)
        expect(detail).to_contain_text("过期报价")
        button("选择 复核线").click()
        button("核对加入").click()
        confirm = button("确认加入正式盯盘")
        expect(confirm).to_be_enabled()
        # An online refresh can publish a new revision on top of an open dialog.
        feed.rows.append(instrument(4, "青岚纸业", "600001", edition="修订季报"))
        page.evaluate("window.dispatchEvent(new Event('online'))")
        expect(detail).to_contain_text("修订季报")
        expect(confirm).to_have_count(0)
        expect(
            page.get_by_text("研究版本已更新，原清单已清空，请重新选档。")
        ).to_be_visible()
        assert not feed.additions
        button("选择 复核线").click()
        button("核对加入").click()
        expect(confirm).to_be_enabled()
        # No write or offline submission is queued when the connection drops.
        ctx.set_offline(True)
        expect(confirm).to_have_count(0)
        expect(page.get_by_role("searchbox")).not_to_be_visible()
        ctx.set_offline(False)
        expect(detail).to_contain_text("修订季报")
        expect(button("核对加入")).to_have_count(0)
        assert not feed.additions
        button("选择 复核线").click()
        button("核对加入").click()
        expect(confirm).to_be_enabled()
        feed.price_state = "revoked"
        page.clock.fast_forward(20000)
        expect(page.get_by_label("配对码", exact=True)).to_be_visible()
        expect(page.get_by_role("dialog")).to_have_count(0)
        assert "青岚" not in page.locator("body").text_content()
        assert not feed.errors and not feed.additions
        print("expiry, revision, offline, revocation OK", flush=True)
    finally:
        ctx.close()


def ranking_board(browser, width):
    ctx = browser.new_context(
        viewport={"width": width, "height": 700},
        locale="zh-CN",
        color_scheme="dark" if width == 320 else "light",
        is_mobile=width < 700,
        has_touch=width < 700,
        service_workers="block",
    )
    try:
        feed = Feed()
        feed.rows = [
            instrument(i, "样本" + str(i), str(600000 + i), id="top-" + str(i))
            for i in range(1, 11)
        ]
        feed.board = {
            "head": 10,
            "state": "all_negative",
            "symbols": ["XSHG." + str(600000 + i) for i in range(1, 11)],
            "selected": 0,
            "checked_at_ms": 1795149015000,
            "next_check_ms": 1795149075000,
            "fresh": 10,
            "eligible": 10,
        }
        ctx.route("**/*", feed.route)
        page = ctx.new_page()
        page.set_default_timeout(3500)
        page.on("pageerror", lambda err: feed.errors.append(str(err)))
        page.clock.install()
        page.goto(ORIGIN)
        status = page.locator("#top-board")
        expect(status).to_contain_text("前十全负", timeout=2500)
        status.click()
        panel = page.get_by_role("dialog")
        expect(panel).to_contain_text("仅提醒")
        expect(panel).to_contain_text("负值优先")
        expect(panel.locator(".top-row")).to_have_count(10)
        expect(panel.locator(".top-row").first).to_contain_text("样本1")
        expect(panel.locator(".top-row").first).to_contain_text("−2.50%")
        viewport_check(page)
        panel.locator(".top-row").first.click()
        expect(page.locator("#detail")).to_contain_text("样本1")
        assert not feed.previews and not feed.additions
        feed.board.update(state="ranked", selected=9)
        feed.mode = "add"
        feed.automatic = {("top-1", "base")}
        page.get_by_role("button", name="立即同步").click()
        expect(page.locator("#detail")).to_contain_text("固定")
        page.get_by_role("button", name="选择 复核线").click()
        page.get_by_role("button", name="核对加入").click()
        expect(panel).to_contain_text("保留为手动档")
        page.get_by_role("button", name="返回选档").click()
        if width < 700:
            page.get_by_role("button", name="返回列表").click()
        expect(status).to_contain_text("自动盯盘 9")
        viewport_check(page)
        assert not feed.additions and not feed.errors, feed.errors
        assert not page.evaluate(
            "Object.values(localStorage).join().includes('all_negative')"
        )
        # A board held open across the closing auction must not keep showing
        # the previous ten as if they were still a fresh ranking.
        status.click()
        expect(panel.locator(".top-row")).to_have_count(10)
        feed.board = {"state": "settling"}
        page.clock.fast_forward(20000)
        expect(status).to_contain_text("内地收盘核对")
        expect(status).to_be_disabled()
        expect(panel).not_to_be_visible()
        assert not feed.additions and not feed.errors, feed.errors
        ctx.set_offline(True)
        expect(status).to_be_hidden()
        print("top ten and pinning", width, "OK", flush=True)
    finally:
        ctx.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chrome")
    args = parser.parse_args()
    with sync_playwright() as p:
        browser = p.chromium.launch(executable_path=args.chrome)
        try:
            lifecycle(browser)
            trading_boundaries(browser)
            for width in (1280, 390, 320):
                ranking_board(browser, width)
                exercise(browser, width)
        finally:
            browser.close()


if __name__ == "__main__":
    main()
