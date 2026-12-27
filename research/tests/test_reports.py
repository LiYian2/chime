"""Published snapshots are immutable even when the working notes change."""

import tempfile
import unittest
from pathlib import Path

from research.reports import locate, read_bytes, snapshot


class ReportsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.name = "复核/原始报告.md"
        self.file = self.root / self.name
        self.file.parent.mkdir()

    def render(self, source):
        self.file.write_text(source, encoding="utf-8")
        return snapshot(self.root, self.name)

    def test_snapshot_identifies_the_raw_edition_and_renders_chinese_markdown(self):
        original = self.render("# 研究周报\n\n甲 **乙** 和 A&H\n")
        self.assertEqual(
            set(original),
            {"title", "path", "html", "anchors", "size", "modified_ns", "sha256"},
        )
        self.assertEqual(original["title"], "研究周报")
        self.assertEqual(original["path"], self.name)
        self.assertEqual(original["size"], 36)
        self.assertEqual(original["modified_ns"], self.file.stat().st_mtime_ns)
        self.assertEqual(
            original["sha256"],
            "a0be5cf7620b872336b9c93f9c3bc47de9c207b65a2446580103ac7a42718036",
        )
        self.assertEqual(snapshot(self.root, self.name), original)
        modified = self.render("# 修订版")
        self.assertNotEqual(modified["sha256"], original["sha256"])
        self.assertIn("甲 <strong>乙</strong> 和 A&amp;H", original["html"])

    def test_unpublishable_files_raise_without_disclosing_paths(self):
        self.file.write_bytes(b"ok")
        (self.root / ".hidden").mkdir()
        (self.root / ".hidden/secret.md").write_bytes(b"secret")
        (self.root / "symlink.md").symlink_to(self.file)
        (self.root / "redirect").symlink_to(self.file.parent)
        (self.root / "folder.md").mkdir()
        (self.root / "source.html").write_bytes(b"<p>draft</p>")
        (self.root / "encoded.md").write_bytes(b"\xf0\xff")
        (self.root / "binary.md").write_bytes(b"data\0hidden")
        (self.root / "big.md").write_bytes(b"x" * (4 * 1024**2 + 1))
        alias = self.root / "alias"
        alias.symlink_to(self.root)
        for relative in (
            "absent.md",
            str(self.file),
            "./" + self.name,
            "复核/../" + self.name,
            "复核//原始报告.md",
            r"复核\原始报告.md",
            ".hidden/secret.md",
            "symlink.md",
            "redirect/原始报告.md",
            "folder.md",
            "source.html",
            "encoded.md",
            "binary.md",
            "big.md",
            None,
            "",
            False,
        ):
            with self.subTest(relative=relative):
                with self.assertRaises(ValueError) as failure:
                    snapshot(self.root, relative)
                self.assertNotIn(str(self.root), str(failure.exception))
                self.assertNotIn("secret", str(failure.exception))
        with self.assertRaises(ValueError):
            snapshot(alias, self.name)

    def test_report_replaced_while_rendering_must_be_retried(self):
        # Use a live editor changing the named file during a nontrivial render.
        import os
        import threading

        self.file.write_text(
            "# 初稿\n\n" + "核对原始数据。\n\n" * 2048, encoding="utf-8"
        )
        stop = threading.Event()

        def edit():
            epoch = 1700000000
            while not stop.wait(0.004):
                epoch += 1
                os.utime(self.file, (epoch, epoch))

        editor = threading.Thread(target=edit)
        editor.start()
        try:
            with self.assertRaises(ValueError):
                snapshot(self.root, self.name)
        finally:
            stop.set()
            editor.join()

    def test_locate_native_and_generated_sections_even_after_reordering(self):
        report = """# 总 **表**

[阅读](#s03316)
<a id="s03316"></a>
## 甲

<a name='hk'></a><a id="cn"></a>## **乙**
正文

### <a name='third'></a> 丙
### 我的小节
### 我的小节
"""
        doc = self.render(report)
        self.assertEqual(doc["title"], "总 表")
        self.assertEqual(locate(doc, "s03316", "乙"), "s03316")
        self.assertEqual(locate(doc, "#s03316", ""), "s03316")
        self.assertEqual(locate(doc, "gone", "丙"), "third")
        self.assertEqual(locate(doc, "gone", "我的"), "")
        self.assertEqual(locate(doc, "", ""), "")
        for key, heading in (
            ("s03316", "甲"),
            ("hk", "乙"),
            ("cn", "乙"),
            ("third", "丙"),
        ):
            self.assertEqual(doc["anchors"][key], heading)
            self.assertEqual(doc["html"].count(f'id="{key}"'), 1)
        self.assertIn('href="#s03316"', doc["html"])
        keys = [k for k, v in doc["anchors"].items() if v == "我的小节"]
        self.assertEqual(len(keys), 2)
        self.assertEqual(locate(doc, "", "我的小节"), "")
        edited = self.render("# 新标题\n\n" + report)
        self.assertEqual(locate(edited, "", "我的小节"), "")
        for key in keys:
            self.assertEqual(locate(edited, key, "我的小节"), key)
        self.assertTrue(all(f'id="{key}"' in edited["html"] for key in keys))

    def test_untrusted_markdown_can_only_produce_safe_text_and_reference_links(self):
        from html.parser import HTMLParser

        class Inspect(HTMLParser):
            def __init__(self):
                super().__init__()
                self.tags = []
                self.links = []

            def handle_starttag(self, tag, attrs):
                self.tags.append((tag, dict(attrs)))
                if tag == "a":
                    self.links.append(dict(attrs))

        doc = self.render(r"""# 样例

<a id="s" onclick="steal()"></a>
## 概览 <script>alert(9)</script>
<img src="x" onerror="steal()"><iframe src="/private/hide"></iframe>
<style>body {display:none}</style>
<script src="https://evil.example/evil.js"></script>
<svg><a xlink:href="javascript:steal()">内容</a></svg>
[甲](javascript:doevil) [乙](data:text/html,evil) [丙](//evil.example)
[丁](file:///home/private/report.md) [戊](../private/report.md) [己](/Users/private/file.pdf)
![图表](https://evil.example/beacon?secret=hidden)
[本地](http://127.0.0.1/admin) [局域网](http://10.11.12.13/)
[登录](https://user:password@example.org/report)
[凭证](https://invalid.example/report?token=hidden)
<https://invalid.example/show?signature=hidden>
[年报][ref] [季报](http://public.example/report.pdf#page=47 "私密标题")
原始数据和估值 A & B < C，D > E

[ref]: https://www.example.org/annual.pdf
""")
        parser = Inspect()
        parser.feed(doc["html"])
        for tag, attrs in parser.tags:
            self.assertIn(tag, {"p", "a", "h1", "h2"})
            self.assertFalse(set(attrs) - {"id", "href", "target", "rel"})
        self.assertEqual(
            parser.links,
            [
                {
                    "href": "https://www.example.org/annual.pdf",
                    "target": "_blank",
                    "rel": "noopener noreferrer",
                },
                {
                    "href": "http://public.example/report.pdf#page=47",
                    "target": "_blank",
                    "rel": "noopener noreferrer",
                },
            ],
        )
        for fragment in (
            "onerror",
            ".js",
            "javascript:",
            "steal",
            "evil.example",
            "hidden",
            "private",
            "password",
            "私密标题",
        ):
            self.assertNotIn(fragment, doc["html"])
        for label in ("丁", "戊", "己", "图表", "内容", "A &amp; B &lt; C，D &gt; E"):
            self.assertIn(label, doc["html"])

    def test_redaction_includes_plain_text_code_titles_and_image_alt(self):
        doc = self.render(r"""# 私享 /Users/person/report.md

查看 `/home/person/file.xlsx` 和 C:\Users\person\sheet.xlsx
请见 file:///private/tmp/person/report.pdf 以及 /private/cache/person/secret.pdf
![图 [来源](file:///home/person/abc)](https://example.org/a)
文档 <https://person:password@example.org/report> 和 https://foo.example/file?key=privateInfo

```html
<button onclick="act()">转到 /opt/private/path</button>
```
""")
        view = str((doc["html"], doc["title"], doc["anchors"]))
        for fragment in [
            "person",
            "password",
            "private",
            "secret",
            "file://",
            "privateInfo",
        ]:
            self.assertNotIn(fragment, view)
        self.assertIn("图 来源", doc["html"])
        self.assertIn("<pre><code>&lt;button", doc["html"])
        self.assertIn("<code>", doc["html"])

    def test_gfm_large_table_and_lists_preserve_legitimate_text(self):
        rows = "".join(
            f"| {i:06} | **标的**{i} | 1.25 元/股 | ~~旧~~ |\n" for i in range(3000)
        )
        doc = self.render(
            """# 汇总

> 三千行

1. 首项
2. 次项

- *备注*
- <https://www.example.org/summary.pdf>

| 代码 | 简称 | 参考价 | 更新 |
|:---|---:|:---:|---|
"""
            + rows
        )
        view = doc["html"]
        self.assertEqual(view.count("<tr>"), 3001)
        self.assertEqual(view.count("<td>"), 12000)
        for item in (
            "<blockquote>",
            "<ol>",
            "<ul>",
            "<em>备注</em>",
            "<thead>",
            "<tbody>",
            "<td>002999</td>",
            "<td><strong>标的</strong>2999</td>",
            "<td>1.25 元/股</td>",
            "<s>旧</s>",
            ">https://www.example.org/summary.pdf</a>",
        ):
            self.assertIn(item, view[:1024] + view[-1024:])
        self.assertNotIn("style=", view)

    def test_rejects_oversized_structure_even_if_file_bytes_fit(self):
        with self.assertRaises(ValueError):
            self.render("\n" * 65000 + "# notes")
        with self.assertRaises(ValueError):
            self.render(
                "| x " * 120
                + "|\n"
                + "|---" * 120
                + "|\n"
                + ("| y " * 120 + "|\n") * 700
            )

    def test_archive_bytes_match_snapshot_including_bom_and_crlf(self):
        source = b"\xef\xbb\xbf# original\r\n"
        self.file.write_bytes(source)
        self.assertEqual(read_bytes(self.root, self.name), source)
        self.assertEqual(snapshot(self.root, self.name)["title"], "original")
        self.assertRaises(ValueError, read_bytes, self.root, "../report.md")
        self.file.write_bytes(b"\xff")
        self.assertRaises(ValueError, read_bytes, self.root, self.name)
        (self.root / "symlink.md").symlink_to(self.file)
        self.assertRaises(ValueError, read_bytes, self.root, "symlink.md")

    def test_reference_reuse_and_heading_aliases_cannot_amplify_the_snapshot(self):
        link = "https://example.org/" + "x" * 3800
        with self.assertRaises(ValueError):
            self.render("[来源][a] " * 3500 + f"\n\n[a]: {link}")
        aliases = "".join(f'<a id="a{n}"></a>' for n in range(2000))
        with self.assertRaises(ValueError):
            self.render(aliases + "\n## " + "机构" * 400)

    def test_document_links_accept_only_existing_ids_or_exact_titles(self):
        doc = self.render("""[去阅读](#风险因素) [失效](#不存在)

~~~md
<a id='fake'></a>
## 样例
~~~

## 风险因素

<a id='en'></a>
## 风险提示
""")
        ident = locate(doc, "", "风险因素")
        self.assertTrue(ident)
        self.assertIn(f'<a href="#{ident}">去阅读</a>', doc["html"])
        self.assertEqual(doc["html"].count("href="), 1)
        self.assertEqual(locate(doc, "fake", "样例"), "")
        self.assertIn("&lt;a id=", doc["html"])

    def test_inline_formatting_is_not_mistaken_for_a_path(self):
        doc = self.render(
            "# 每股估值 **元**/股\n\n参考 **A**/H 溢价，**每年**/月对照\n\n**本地**/Users/private/note.pdf"
        )
        self.assertEqual(doc["title"], "每股估值 元/股")
        self.assertIn("<strong>A</strong>/H", doc["html"])
        self.assertNotIn("private", doc["html"])

    def test_symlink_substitution_of_a_parent_invalidates_a_snapshot(self):
        import threading

        self.file.write_text("# 资料\n\n" + "待复核\n\n" * 4096, encoding="utf-8")

        def replace_parent():
            stale = self.root / "moved"
            self.file.parent.rename(stale)
            self.file.parent.symlink_to(stale)

        editor = threading.Timer(0.008, replace_parent)
        editor.start()
        try:
            with self.assertRaises(ValueError):
                snapshot(self.root, self.name)
        finally:
            editor.join()

    def test_locate_markdown_heading_matches_its_exact_visible_title(self):
        raw = "演示股份　[00002](投资决策台.html#stock=00002)"
        doc = self.render(f"## {raw}\n\n<a id='original'></a>\n## 另一个标的")
        expected = next(
            key for key, title in doc["anchors"].items() if title == "演示股份　00002"
        )
        for candidate in (
            raw,
            "## " + raw,
            "演示股份　00002",
            "**演示股份**　[00002](../private.md)",
        ):
            self.assertEqual(locate(doc, "", candidate), expected)
        self.assertEqual(locate(doc, "#original", raw), "original")
        self.assertEqual(locate(doc, "missing", raw), expected)
        for wrong in (
            "演示股份",
            "演示股份 00002",
            "演示股份　00003",
            raw.replace("00002", "00003"),
            raw + "\n## 另一个标的",
            raw + "<img src=x onerror=evil()>",
        ):
            self.assertEqual(locate(doc, "", wrong), "")
        for excluded in ("href=", "投资决策台", "stock=", "onerror", "../private.md"):
            self.assertNotIn(excluded, doc["html"])

    def test_ambiguous_titles_require_an_explicit_id(self):
        raw = "重复标的　[00002](投资决策台.html#stock=00002)"
        doc = self.render(f"""[跳转](#重复标的　00002) [指定](#second)
<a id="first"></a>
## {raw}
<a id="second"></a>
## 重复标的　00002
""")
        self.assertEqual(locate(doc, "", raw), "")
        self.assertEqual(locate(doc, "", "重复标的　00002"), "")
        self.assertEqual(locate(doc, "second", raw), "second")
        self.assertNotIn('href="#first"', doc["html"])
        self.assertIn('href="#second"', doc["html"])

    def test_math_division_preserves_financial_formulas_and_units(self):
        formulas = (
            "T = F∞/(r−g) + K",
            "R=(D+T)/P−1",
            "(FS,0)/(1+k)³",
            "(1−x)/10000",
            "(A) / 3",
            "基准 /昨收−1",
            "净利 /30%",
            "股息 /P",
            "净现金 /1.25",
            "A/H、P/E、EV/EBITDA 和 元/股",
            "低/中/高、股价/每股盈利、收入/股/年、营业利润/销售净额",
            "基准 /昨收−1、净利 /30%、股息 /P",
            "见 https://example.org/reports/annual/sheet.pdf",
        )
        doc = self.render("# " + formulas[0] + "\n\n" + "\n\n".join(formulas))
        self.assertEqual(doc["title"], formulas[0])
        self.assertNotIn("本地路径已省略", doc["html"])
        for formula in formulas:
            self.assertIn(formula, doc["html"])
        self.assertTrue(locate(doc, "", formulas[0]))

    def test_real_paths_next_to_math_are_masked_without_erasing_the_math(self):
        paths = (
            "/Users/secrettest/report.md",
            "/home/secrettest",
            "~/secrettest",
            "~secrettest/doc",
            "/tmp/secrettest",
            "/opt/secrettest",
            r"\\secrettest\share\report.xlsx",
            r"C:\secrettest\report",
            "D:/secrettest",
            "/secrettest.xlsx",
            "/secrettest/notes",
            "/secrettest/多层目录/文档",
            "/.secrettest",
        )
        doc = self.render(
            "\n\n".join(f"基准 /昨收−1，{path}；股息 /P" for path in paths)
        )
        self.assertNotIn("secrettest", doc["html"])
        self.assertEqual(
            doc["html"].count("基准 /昨收−1，[本地路径已省略]；股息 /P"), len(paths)
        )

    def test_url_and_local_paths_in_the_same_chinese_list(self):
        doc = self.render(
            "参考 https://example.org/a/report.pdf、/Users/secrettest/file.pdf、/tmp/secrettest、A/H"
        )
        self.assertIn(
            "https://example.org/a/report.pdf、[本地路径已省略]、[本地路径已省略]、A/H",
            doc["html"],
        )
        self.assertNotIn("secrettest", doc["html"])

    def test_scenario_percentages_survive_in_chinese_text_and_tables(self):
        cases = (
            "−6%/0/+1%",
            "1.5%/−0.5%/0",
            "80%/85%/90%",
            "0/2.5%/3%/3%",
            "100%/105%/110%",
            "（31%）/80%/100%/100%",
            "－3％/0/＋1％",
            "－2‰/0/+1.5‰",
            "(−3%)/(0)/(+1%)",
            "（－3‰）/0/（＋1‰）",
            "2% /3%/4%",
        )
        body = "\n\n".join(f"三档{case}对应保守基准乐观" for case in cases)
        doc = self.render(
            body + "\n\n|增长|覆盖|\n|---|---|\n|−3%/0/+1%|100%/105%/110%|"
        )
        for case in cases:
            self.assertIn(f"三档{case}对应保守基准乐观", doc["html"])
        self.assertIn("<td>−3%/0/+1%</td><td>100%/105%/110%</td>", doc["html"])
        self.assertNotIn("本地路径已省略", doc["html"])

    def test_numeric_directories_alongside_rates_are_still_redacted(self):
        doc = self.render(
            "取值−3%/0/+1%见/Users/secrettest/2026/03，"
            "覆盖率100%/105%/110%、/2026/01/secrettest.xlsx，"
            "增速1‰/2‰/3‰；/2026/02/secrettest"
        )
        self.assertEqual(doc["html"].count("[本地路径已省略]"), 3)
        self.assertNotIn("secrettest", doc["html"])
        self.assertIn("取值−3%/0/+1%见[本地路径已省略]", doc["html"])
        self.assertIn("覆盖率100%/105%/110%", doc["html"])
        self.assertIn("增速1‰/2‰/3‰", doc["html"])

    def test_weighted_denominators_and_chinese_fractions_are_not_directories(self):
        cases = (
            "（股数/31%）/λ/生息资产×10000",
            "(930−7500)×93.5%/万×(0.38/1.13−0.145)×78%",
            "a 取 25%/三分之一/40% 得",
            "占比25％/四分之一/40％三档",
        )
        doc = self.render("\n\n".join(cases))
        for case in cases:
            self.assertIn(case, doc["html"])
        self.assertNotIn("本地路径已省略", doc["html"])

    def test_percent_and_closing_parenthesis_alone_do_not_exempt_real_paths(self):
        paths = (
            "25%/Users/secrettest/notes",
            "（31%）/home/secrettest/data.md",
            "(x)/secrettest/archive",
            "50%/secrettest/raw/2026",
            "50%/tmp/secrettest×10000",
            "（x）/secrettest/结果×10000.pdf",
            "/三分之一/40%/secrettest",
        )
        doc = self.render("\n\n".join(paths))
        self.assertNotIn("secrettest", doc["html"])
        self.assertEqual(doc["html"].count("[本地路径已省略]"), len(paths))
