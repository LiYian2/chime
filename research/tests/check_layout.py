"""Run a browser-only acceptance test with the public client.js contract.

Usage: python3 research/tests/check_layout.py [--chrome /path] [--capture DIR]
Requires Playwright with Chromium or Google Chrome. No server, user profile,
research data or real credentials. All browser requests are intercepted.
"""

import argparse
import shutil
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

WEB = Path(__file__).resolve().parents[1] / "web"
ORIGIN = "https://library.invalid"
CSP = (
    "default-src 'self'; style-src 'self'; script-src 'self'; "
    "img-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'"
)
CLIENT = r"""
const base = {
  market:"XSHG", code:"606001", name:"青岚科技", currency:"CNY",
  as_of:"2026-11-22", edition:"三季报更新", status:"review",
  method:"现金流折现", channel:"一级研究", quote_date:"2026-11-20",
  ask:"44.00", close:"43.51", eligible:true, summary:"本次主要核对在手订单的交付节奏，以及新产线的成本变化。",
  conditions:"复查订单覆盖率与回款周期。", invalidation:"若客户集中度变化，重新评估。",
  reason:"按最新季度报告调整参数。", recorded_at:"2026-11-22T06:40:00Z", valid_until:"2036-12-31",
  levels:[
    {key:"base", label:"基准估值", price:"40.00", direction:"buy_below",role:"primary",note:"维持交付假设",
      source:{file:"研究标的及估值".repeat(15)+".csv",row:123,column:"主档复核价",position:1}},
    {key:"alt",label:"保守估值",price:"37.500",direction:"buy_below",role:"alternative",note:"成本改善较慢"},
    {key:"sc",label:"超预期",price:"54.00",direction:"sell_above",role:"scenario",note:"仅供敏感性分析"},
  ],
  reports:[{id:"1",title:"青岚科技｜三季度研究更新",label:"估值与情景",anchor:"valuation",file:"本期研究.md",file_modified_at:"2026-11-20T04:01:00Z"}],
  sources:[{file:"研究样表.xlsx",row:12,columns:["C","D"]}],
}
const older = {...base, id:"old",seq:2,edition:"年报复核", recorded_at:"2026-11-22T06:17:00Z",
  levels:[{...base.levels[0],price:"38.00"}],reports:[{...base.reports[0],id:"2",title:"青岚科技｜年报复核"}]};
const revisions = [
  older, {...base,id:"latest",seq:3},
  {...older,id:"backfill",seq:4, as_of:"2025-09-20", edition:"补录版", recorded_at:"2026-11-22T06:42:00Z"},
  {...base, id:"hk",seq:5,market:"XHKG",currency:"HKD",code:"00386",name:"云杉实业",
    ask:"33.20", eligible:false, reports:[], valid_until:null},
  {...base,id:"empty",seq:6,market:"XSHE",code:"002021",name:"长河制造",
    levels:[base.levels[2]],ask:null,close:null,eligible:null,status:"inactive", reports:[]},
  {...base,id:"long",seq:7,market:"XBSE",code:"832017",name:"青石文化传播与创意设计集团",
    ask:"42.10", eligible:null, status:"withdrawn",valid_until:"2025-10-12",
    summary:"<img src=x onerror=alert(1)>",method:"ab".repeat(150)},
  ...Array.from({length:333},(_,i)=>({...base,seq:i+8,id:"test"+i,code:String(600100+i),
     name:["芦苇纸业","澜海电气","新野精工","知行设计"][i%4]+(i<4?"":i),
     ask:(44.5+(i%17)*0.4).toFixed(2),eligible:i%3===1?false:true})),
  ...Array.from({length:333},(_,i)=>({...older,seq:i+400,id:"earlier"+i,
    code:String(600100+i),as_of:"2026-08-19"})),
];
const state = {
  authorized:false, online:true, keep:false, label:'演示设备',
  syncedAt:'2026-11-22T06:41:00Z', revisions,
};
let mode = "";
window.addEventListener("simulation", ({detail}) => {mode = detail});
window.syncCalls = 0;
window.pricesRead = new Set();
export const client = {
  async restore() {return {...state}},
  async quotes(symbols) {
    if (symbols.length > 50 || new Set(symbols).size !== symbols.length) throw new Error("报价批次无效");
    const quotes = {};
    for (const symbol of symbols) {
      window.pricesRead.add(symbol);
      const rev = revisions.find(item => item.market + "." + item.code === symbol);
      quotes[symbol] = rev.ask == null ? {state:"missing",price:null} :
        {price:rev.ask,source:"tencent",at_ms:1795149015000,state:"closed",valid_until_ms:null};
    }
    return {checked_at_ms:1795149150000,refresh_ms:60000,quotes};
  },
  async pair(code, keep) {
    if(code !== 'test-only') throw new Error('配对码无效');
    state.authorized = true;
    state.keep = keep;
    return {...state}
  },
  async sync(){
    window.syncCalls++;
    if (mode === "failed") throw new Error("无法连接主机");
    if (mode === "offline") return {...state, online:false};
    if (mode === "revoke") return {...state, authorized:false};
    return {...state, label:"同步成功", syncedAt:"2026-11-22T07:00:00Z"};
  },
  async offline(keep){state.keep = keep; return {...state}},
  async report(id){
    if (mode === "slow") await new Promise(resolve => window.addEventListener("release", resolve, {once:true}));
    const title = id==="2" ? "年报复核" : "三季度研究更新" + "标题很长".repeat(35);
    const prose = "<p>本轮复核拆分收入结构与交付节奏，补充记录关键事项及后续问题。</p>".repeat(30);
    return {id,title,html:
      "<h1 id='start'>报告起点</h1>" + prose +
      "<h2 id='valuation'>" + (id==="2" ? "旧版估值" : "本期估值") + "</h2>" +
      "<p>本段讨论估值基准及不同假设下的变化。<a href='#start'>回到开头</a></p>" +
      "<table><thead><tr><th>项目</th>" + "<th>研究情景</th>".repeat(12) +
      "</tr></thead><tbody><tr><td>回款</td>" + "<td>待复核</td>".repeat(12) + "</tr></tbody></table>" +
      "<p><a href='https://example.invalid/doc'>文献</a> <a href='javascript:alert(1)'>无效链接</a></p>" +
      "<img src='https://example.invalid/x'><script>alert(2)</script><a id='pair' onclick='alert(1)'>正文</a>" +
      "<h3>研究备注</h3><pre><code>" + "long-line".repeat(150) + "</code></pre>" + prose};
  },
  async clear(){
    state.authorized = false;
    state.keep = false;
    window.dispatchEvent(new Event("research-session-cleared"));
    return {...state};
  },
};
"""


def viewport_check(page):
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), (
        "page overflow"
    )
    assert page.evaluate("""Array.from(document.querySelectorAll(
        '#browser, #items, #focus, .pages, dialog[open]')).every(
        node => node.scrollWidth <= node.clientWidth + 1)"""), "pane overflow"


def capture(page, folder, title):
    viewport_check(page)
    if folder:
        page.screenshot(path=folder / f"{title}.png", animations="disabled")


def exercise(browser, root, width, dark, folder):
    context = browser.new_context(
        viewport={"width": width, "height": 844 if width > 340 else 640},
        is_mobile=width < 680,
        has_touch=width < 680,
        locale="zh-CN",
        timezone_id="Asia/Shanghai",
        device_scale_factor=1,
        color_scheme="dark" if dark else "light",
        service_workers="block",
    )
    errors = []

    def route(req):
        url = req.request.url
        allowed = ("index.html", "style.css", "app.js", "client.js", "icon.svg")
        if url == ORIGIN + "/manifest.webmanifest":
            req.fulfill(status=200, content_type="application/manifest+json", body="{}")
            return
        filename = url.removeprefix(ORIGIN + "/") or "index.html"
        if filename not in allowed or req.request.method != "GET":
            errors.append("unexpected network request")
            req.abort()
            return
        req.fulfill(path=root / filename, headers={"Content-Security-Policy": CSP})

    try:
        context.route("**/*", route)
        page = context.new_page()
        page.set_default_timeout(4000)
        page.on("pageerror", lambda exc: errors.append(str(exc)))
        page.on(
            "console",
            lambda msg: errors.append(msg.text) if msg.type == "error" else None,
        )
        page.clock.install()
        page.goto(ORIGIN)
        code = page.get_by_label("配对码", exact=True)
        expect(code).to_be_visible()
        capture(page, folder, f"{width}-pair")
        keep = page.get_by_role("checkbox", name="保留本地副本")
        keep.uncheck()
        code.fill("invalid")
        page.get_by_role("button", name="连接研究库").click()
        expect(page.get_by_text("配对码无效", exact=True)).to_be_visible()
        expect(keep).not_to_be_checked()
        keep.check()
        code.fill("test-only")
        code.press("Enter")
        expect(page.get_by_role("searchbox")).to_be_visible()
        expect(code).to_have_value("")

        def button(text):
            return page.get_by_role("button", name=text)

        def find(text):
            return page.get_by_text(text, exact=True)

        search = page.get_by_role("searchbox")
        expect(button("青岚科技")).to_have_count(1)
        expect(button("芦苇纸业332")).to_contain_text("48.10")
        assert 0 < page.evaluate("window.pricesRead.size") < 50
        expect(button("青岚科技")).not_to_contain_text("+10.00%")
        capture(page, folder, f"{width}-list")
        page.get_by_label("排序方式").select_option(label="距主档近")
        expect(page.get_by_text("可比较 336 / 337 只")).to_be_visible(timeout=5000)
        assert page.evaluate("window.pricesRead.size") == 337
        expect(button("青岚科技")).to_contain_text("+10.00%")
        expect(button("云杉实业")).to_contain_text("−17.00%")
        expect(button("长河制造")).not_to_contain_text("54.00")
        listing = (
            page.get_by_role("complementary").get_by_role("button").filter(has_text="%")
        )
        expect(listing.first).to_contain_text("青石文化")
        page.get_by_label("排序方式").select_option(label="负值优先", timeout=1500)
        expect(listing.first).to_contain_text("云杉实业")
        expect(page.locator("#market-note")).to_contain_text("从低到高")
        page.get_by_label("排序方式").select_option(label="代码升序")
        expect(listing.first).to_contain_text("云杉实业")
        button("港股").click()
        expect(button("青岚科技")).to_have_count(0)
        expect(button("云杉实业")).to_have_count(1)
        button("全部").click()
        search.fill("606001")
        expect(button("云杉实业")).to_have_count(0)
        button("青岚科技").click()
        expect(page.get_by_role("heading", name="青岚科技", exact=True)).to_be_visible()
        expect(find("三季报更新")).to_be_visible()
        expect(find("37.500")).to_be_visible()
        expect(find("超预期")).to_be_visible()
        expect(find("2026-11-20")).to_be_visible()
        expect(find("成交假设通过")).to_be_visible()
        capture(page, folder, f"{width}-detail")
        expect(find("查看出处")).to_have_count(1)
        find("查看出处").click()
        expect(find("研究标的及估值" * 15 + ".csv")).to_be_visible()
        expect(find("第 123 行 · 「主档复核价」列")).to_be_visible()
        expect(find("来源表 1")).to_be_visible()
        capture(page, folder, f"{width}-source")
        find("查看出处").click()
        button("历次修订").click()
        expect(find("38.00 → 40.00")).to_be_visible()
        expect(find("2026-11-22 14:17")).to_be_visible()
        expect(find("补录版")).to_be_visible()
        capture(page, folder, f"{width}-history")
        button("查看该版").first.click()
        expect(find("年报复核")).to_be_visible()
        button("历次修订").click()
        expect(button("返回最新版")).to_have_count(1)
        button("研究概览").click()
        expect(find("超预期")).to_have_count(0)
        expect(find("历史版本")).to_be_visible()
        button("阅读报告").click()
        expect(page.get_by_role("heading", name="旧版估值")).to_be_in_viewport()
        button("关闭报告").click()
        button("返回最新版").click()
        button("资料来源").click()
        expect(find("研究样表.xlsx")).to_be_visible()
        expect(
            page.get_by_text("本期研究.md · 文件修改于 2026-11-20 12:01")
        ).to_be_visible()
        expect(find("第 12 行 · C、D 列")).to_be_visible()
        button("青岚科技｜三季度研究更新").click()
        reader = page.get_by_role("dialog")
        expect(page.get_by_role("heading", name="本期估值")).to_be_in_viewport()
        expect(reader.locator("img,script,[onclick],#pair")).to_have_count(0)
        expect(reader.get_by_role("link")).to_have_count(2)
        expect(reader.get_by_role("link", name="文献")).to_have_attribute(
            "rel", "noopener noreferrer"
        )
        assert reader.evaluate("(d) => d.scrollWidth <= d.clientWidth")
        capture(page, folder, f"{width}-report")
        reader.get_by_role("link", name="回到开头").click()
        expect(page.get_by_role("heading", name="报告起点")).to_be_in_viewport()
        button("定位原文").click()
        expect(page.get_by_role("heading", name="本期估值")).to_be_in_viewport()
        page.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
        assert page.evaluate("window.syncCalls") == 0
        page.clock.fast_forward(121000)
        page.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
        assert page.evaluate("window.syncCalls") == 1
        expect(page.get_by_role("heading", name="本期估值")).to_be_in_viewport()
        page.keyboard.press("Escape")
        expect(reader).to_have_count(0)
        expect(find("本期估值")).to_have_count(0)
        expect(find("研究样表.xlsx")).to_be_visible()
        button("研究概览").click()
        expect(find("超预期")).to_be_visible()
        if width < 760:
            button("返回列表").click()
        expect(search).to_have_value("606001")
        search.fill("青石")
        button("青石文化").click()
        expect(find("<img src=x onerror=alert(1)>")).to_be_visible()
        capture(page, folder, f"{width}-long")
        button("设备与同步").click()
        expect(find("同步成功")).to_be_visible()
        expect(keep).to_be_checked()
        capture(page, folder, f"{width}-device")
        keep.uncheck()
        button("关闭设置").click()
        button("设备与同步").click()
        expect(keep).not_to_be_checked()
        keep.check()
        button("关闭设置").click()

        def simulate(mode):
            page.evaluate(
                "detail => window.dispatchEvent(new CustomEvent('simulation', {detail}))",
                mode,
            )

        signal = page.get_by_role("status")
        simulate("failed")
        button("立即同步").click()
        expect(signal).to_have_text("离线")
        expect(page.get_by_role("alert")).to_have_text("无法连接主机")
        simulate("offline")
        button("立即同步").click()
        expect(signal).to_have_text("离线")
        expect(page.get_by_role("alert")).to_contain_text("离线副本")
        expect(find("<img src=x onerror=alert(1)>")).to_be_visible()
        simulate("")
        page.evaluate("window.dispatchEvent(new Event('online'))")
        expect(signal).to_have_text("已连接")
        expect(find("<img src=x onerror=alert(1)>")).to_be_visible()
        simulate("slow")
        button("阅读报告").click()
        expect(find("正在读取报告…")).to_be_visible()
        page.evaluate("window.dispatchEvent(new Event('research-session-cleared'))")
        page.evaluate("window.dispatchEvent(new Event('release'))")
        expect(code).to_be_visible()
        expect(page.get_by_role("searchbox", include_hidden=True)).to_have_value("")
        expect(find("本期估值")).to_have_count(0)
        assert "青石" not in page.locator("body").text_content()
        simulate("revoke")
        code.fill("test-only")
        code.press("Enter")
        button("立即同步").click()
        expect(code).to_be_visible()
        expect(search).not_to_be_visible()
        simulate("")
        code.fill("test-only")
        code.press("Enter")
        button("设备与同步").click()
        button("退出并清除本机数据").click()
        button("确认退出").click()
        expect(code).to_be_visible()
        assert "青岚" not in page.locator("body").text_content()
        assert not errors, errors
        print(f"{width}px OK")
    finally:
        context.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chrome")
    parser.add_argument("--capture", type=Path)
    args = parser.parse_args()
    if args.capture:
        args.capture.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp, sync_playwright() as p:
        root = Path(tmp)
        for filename in ("index.html", "style.css", "app.js", "icon.svg"):
            shutil.copyfile(WEB / filename, root / filename)
        (root / "client.js").write_text(CLIENT, encoding="utf-8")
        browser = p.chromium.launch(executable_path=args.chrome)
        try:
            for width, dark in [(1280, False), (390, False), (320, True)]:
                exercise(browser, root, width, dark, args.capture)
        finally:
            browser.close()


if __name__ == "__main__":
    main()
