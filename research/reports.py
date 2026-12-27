"""Private host-side Markdown snapshots for the research library."""

import hashlib
import os
import re
import stat
from contextlib import ExitStack, contextmanager
from html import escape
from pathlib import Path
from urllib.parse import unquote, urlsplit

from markdown_it import MarkdownIt
from markdown_it.rules_block import heading as parse_heading

_MAX_FILE = 4 * 1024**2
_INVALID = "报告路径或文件无效，请检查权限、格式和大小"


def _identity(s):
    return s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns


@contextmanager
def _file(root, relative, extensions=(".md", ".markdown")):
    if (
        not isinstance(root, Path)
        or not isinstance(relative, str)
        or not relative.lower().endswith(extensions)
        or len(relative) > 4096
        or any(c in relative for c in "\\:?#")
        or any(ord(c) < 32 or ord(c) == 127 for c in relative)
    ):
        raise ValueError(_INVALID)
    parts = relative.split("/")
    if len(parts) > 64 or any(not p or p.startswith((".", "~")) for p in parts):
        raise ValueError(_INVALID)

    # Pin every directory while reading. Neither a rename nor an intermediate
    # symlink may redirect the read outside the caller's trusted root.
    with ExitStack() as stack:
        flags = os.O_RDONLY | os.O_NOFOLLOW
        parent = os.open(root, flags | os.O_DIRECTORY)
        stack.callback(os.close, parent)
        chain = [(None, root, parent)]
        for part in parts[:-1]:
            child = os.open(part, flags | os.O_DIRECTORY, dir_fd=parent)
            stack.callback(os.close, child)
            chain.append((parent, part, child))
            parent = child
        name = parts[-1]
        s = os.stat(name, dir_fd=parent, follow_symlinks=False)
        if not stat.S_ISREG(s.st_mode) or s.st_size > _MAX_FILE or s.st_nlink != 1:
            raise ValueError(_INVALID)
        fd = os.open(name, flags | os.O_NONBLOCK, dir_fd=parent)
        with os.fdopen(fd, "rb") as stream:
            if _identity(os.fstat(fd)) != _identity(s):
                raise ValueError(_INVALID)
            data = stream.read(_MAX_FILE + 1)
            if len(data) != s.st_size or _identity(os.fstat(fd)) != _identity(s):
                raise ValueError(_INVALID)
        if b"\x00" in data:
            raise ValueError(_INVALID)
        yield data, data.decode("utf-8-sig"), s
        # Rendering large reports can take longer than reading them. Reject a
        # new edition at the original pathname even if the old fd was stable.
        for directory, part, child in chain:
            current = os.stat(part, dir_fd=directory, follow_symlinks=False)
            if not os.path.samestat(current, os.fstat(child)):
                raise ValueError("报告目录已更新，请重新导入")
        if _identity(os.stat(name, dir_fd=parent, follow_symlinks=False)) != _identity(
            s
        ):
            raise ValueError("报告已更新，请重新导入")


def read_bytes(root: Path, relative: str) -> bytes:
    """Read original archive bytes. Match their hash to the desired edition."""
    try:
        with _file(root, relative) as (data, _, _):
            return data
    except (OSError, UnicodeError):
        raise ValueError(_INVALID) from None


def read_table(root: Path, relative: str) -> tuple[bytes, str]:
    """Use the same pinned directory checks for small provenance CSV files."""
    try:
        with _file(root, relative, (".csv",)) as (data, text, _):
            return data, text
    except (OSError, UnicodeError):
        raise ValueError("来源表路径或文件无效") from None


def snapshot(root: Path, relative: str) -> dict:
    """Read one version under a trusted local project directory."""
    try:
        with _file(root, relative) as (data, content, s):
            title, html, anchors = _render(content)
    except (OSError, UnicodeError, RecursionError):
        raise ValueError(_INVALID) from None
    return {
        "path": relative,
        "title": title or Path(relative).stem,
        "sha256": hashlib.sha256(data).hexdigest(),
        "modified_ns": s.st_mtime_ns,
        "size": len(data),
        "html": html,
        "anchors": anchors,
    }


_ID = r"[^\W_][\w.-]{0,127}"
_MARKER = re.compile(
    rf"""<a[ \t]+(?:id|name)[ \t]*=[ \t]*(["'])({_ID})\1[ \t]*>[ \t]*</a>[ \t]*""",
    re.IGNORECASE,
)
_TAGS = frozenset(
    [
        "p",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "ul",
        "ol",
        "li",
        "strong",
        "em",
        "s",
        "blockquote",
        "table",
        "thead",
        "tbody",
        "tr",
        "th",
        "td",
    ]
)


def _markers(source, pos, end):
    names = []
    while match := _MARKER.match(source, pos, end):
        names.append(match.group(2))
        pos = match.end()
    return names, pos


def _anchor_block(state, start, end, silent):
    """Treat empty anchors as block markers, including <a ...></a>## 标题."""
    if state.sCount[start] - state.blkIndent >= 4:
        return False
    base = state.bMarks[start]
    stop = state.eMarks[start]
    names, pos = _markers(state.src, base + state.tShift[start], stop)
    if not names or (
        pos < stop and not re.match(r"#{1,6}[ \t]", state.src[pos : pos + 7])
    ):
        return False
    if silent:
        return True
    for name in names:
        state.push("report_anchor", "", 0).content = name
    if pos == stop:
        state.line = start + 1
        return True
    old = state.tShift[start]
    state.tShift[start] = pos - base
    try:
        return parse_heading(state, start, end, False)
    finally:
        state.tShift[start] = old


_DOMAIN = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}")
_SAFE_QUERY = re.compile(
    r"(?:(?:page|id|announcementId|stockCode|code)=[0-9]{1,20})(?:&(?:page|id|announcementId|stockCode|code)=[0-9]{1,20})*"
)
_FRAGMENT = re.compile(rf"(?:{_ID}|page=[0-9]{{1,6}})")
_URL = re.compile(r"""(?:https?|file)://[^\s"'<>，。；、）】」”’]+""", re.IGNORECASE)


def _public_link(target):
    """Permit explicit public web references, never signed or authenticated URLs."""
    if len(target) > 4096 or any(c.isspace() or c in "\\<>" for c in target):
        return False
    try:
        parsed = urlsplit(target)
        host = parsed.hostname or ""
        return (
            parsed.scheme in {"http", "https"}
            and parsed.username is None
            and parsed.port in (None, 80, 443)
            and _DOMAIN.fullmatch(host)
            and not host.endswith(
                (
                    ".lan",
                    ".local",
                    ".localhost",
                    ".home",
                    ".internal",
                    ".localdomain",
                    ".onion",
                )
            )
            and (not parsed.query or _SAFE_QUERY.fullmatch(parsed.query))
            and (not parsed.fragment or _FRAGMENT.fullmatch(unquote(parsed.fragment)))
            and not any(c in unquote(parsed.path) for c in "\r\n\t\\?#")
        )
    except ValueError:
        return False


# Recognize URLs and numeric scenarios before scanning for local paths.
# A leading slash still belongs to the path, including /2026/01/report.pdf.
_CN_NUMBER = r"[零〇一二两三四五六七八九十百千万亿]{1,16}"
_LEVEL = (
    rf"[(（]?[+＋−－-]?(?:\d+(?:[.．]\d+)?|[.．]\d+|{_CN_NUMBER}分之{_CN_NUMBER})"
    r"[%％‰]?[)）]?"
)
_LOCAL = re.compile(
    rf"(?P<url>{_URL.pattern})|"
    rf"(?P<levels>(?<![\d.．]){_LEVEL}(?:[ \t]*/[ \t]*{_LEVEL})+)|"
    r"""(?<![a-z0-9/\\])(?:[a-z]:[\\/]|~[\w.-]*[\\/]|/(?![(（{])|\\(?=\\|[\w.-]+\\))"""
    r"""[^\s"'<>，。；、）】」”’)\],;]+""",
    re.IGNORECASE,
)
_SYSTEM_ROOT = re.compile(
    r"/(?:Users|home|tmp|private|etc|var|usr|opt|root|mnt|media|Volumes|Applications|Library|System)(?=$|/)",
    re.IGNORECASE,
)
_EXTENSION = re.compile(r"\.[a-z][a-z0-9_-]{0,15}(?=$|[?#])", re.IGNORECASE)
# A chain of variables followed by an explicit numerical scale, as in
# （股数/31%）/λ/生息资产×10000. The scanner stops just before a closing bracket.
_DIVISOR = re.compile(
    r"(?:/(?:[a-zA-Z]|[Α-Ωα-ω\u3400-\u9fff]+))+[×÷][(（]?[+＋−－-]?\d[\d.．+＋−－×÷/%％‰-]*"
)


def _redact_reference(match):
    text = match[0]
    if match["url"]:
        return text if _public_link(text) else "[链接已省略]"
    if match["levels"]:
        return text
    # A bare /P, /昨收 or /1.25 is often a denominator. Require evidence of
    # a path for POSIX-style names. Drive, home and UNC prefixes suffice.
    # In running text, 低/中/高 and 收入/股/年 are sequences of terms.
    previous = match.string[match.start() - 1] if match.start() else ""
    divisor = previous in {"%", "％", "‰", ")", "）"} and _DIVISOR.fullmatch(text)
    if text.startswith("/") and not (
        (not previous.isalnum() and not divisor and "/" in text[1:])
        or text.startswith("/.")
        or _SYSTEM_ROOT.match(text)
        or _EXTENSION.search(text)
    ):
        return text
    return "[本地路径已省略]"


def _clean(text):
    return _LOCAL.sub(_redact_reference, text)


def _visible(tokens, i):
    t = tokens[i]
    if t.type == "image":
        return _plain(t.children or [])
    return _clean(t.content)


def _plain(children):
    return "".join(
        _visible(children, i)
        for i, t in enumerate(children)
        if t.type in {"text", "code_inline", "image"}
    ).strip()


def _sections(tokens):
    title, anchors, pending, counts = "", {}, [], {}
    heading_budget = _MAX_FILE
    for i, t in enumerate(tokens):
        if t.type == "report_anchor":
            pending.append(t.content)
        elif t.type == "heading_open":
            inline = tokens[i + 1]
            text = _plain(inline.children)
            if not title and t.tag == "h1":
                title = text
            names, _ = _markers(inline.content, 0, len(inline.content))
            used = []
            for name in pending + names:
                if name not in anchors:
                    anchors[name] = text
                    used.append(name)
            if not used:
                # A heading's ID should survive unrelated insertions above it.
                base = "section-" + hashlib.sha256(text.encode()).hexdigest()[:16]
                number = counts.get(base, 0) + 1
                name = base if number == 1 else f"{base}-{number}"
                while name in anchors:
                    number += 1
                    name = f"{base}-{number}"
                counts[base] = number
                anchors[name] = text
                used.append(name)
            heading_budget -= len(text.encode()) * len(used)
            if heading_budget < 0:
                raise ValueError("报告章节索引过大")
            t.meta["ids"] = used
            pending.clear()
        else:
            pending.clear()
    return title, anchors


def _serialize(tokens, targets):
    links = []
    for i, t in enumerate(tokens):
        if t.hidden:
            continue
        if t.type == "inline":
            yield from _serialize(t.children, targets)
        elif t.type in {"text", "image"}:
            yield escape(_visible(tokens, i))
        elif t.type == "code_inline":
            yield f"<code>{escape(_visible(tokens, i))}</code>"
        elif t.type in {"code_block", "fence"}:
            yield f"<pre><code>{escape(_clean(t.content))}</code></pre>"
        elif t.type == "softbreak":
            yield "\n"
        elif t.type in {"hardbreak", "hr"}:
            yield "<hr>" if t.type == "hr" else "<br>"
        elif t.type == "heading_open":
            name, *aliases = t.meta["ids"]
            for alias in aliases:
                yield f'<a id="{alias}"></a>'
            yield f'<{t.tag} id="{name}">'
        elif t.type == "link_open":
            target = t.attrGet("href")
            fragment = unquote(target[1:]) if target.startswith("#") else ""
            if fragment and fragment in targets:
                yield f'<a href="#{targets[fragment]}">'
                links.append(True)
            elif _public_link(target):
                yield f'<a href="{escape(target)}" rel="noopener noreferrer" target="_blank">'
                links.append(True)
            else:
                links.append(False)
        elif t.type == "link_close":
            if links.pop():
                yield "</a>"
        elif t.tag in _TAGS and t.nesting:
            yield f"<{t.tag}>" if t.nesting == 1 else f"</{t.tag}>"


def _limit_expansion(md):
    # Empty cells in a wide table can produce many more tokens than bytes.
    # Limit allocations as markdown-it fills the shared block/inline lists.
    remaining = 240_000

    class TokenList(list):
        def append(self, token):
            nonlocal remaining
            if not remaining:
                raise ValueError("报告结构过于复杂")
            remaining -= 1
            super().append(token)

    def blocks(state):
        state.tokens = TokenList()

    def inlines(state):
        for token in state.tokens:
            if token.type == "inline":
                token.children = TokenList()

    md.core.ruler.before("block", "bounded_blocks", blocks)
    md.core.ruler.before("inline", "bounded_inlines", inlines)


def _markdown():
    md = (
        MarkdownIt("commonmark", {"html": True})
        .enable(["table", "strikethrough"])
        .disable("html_block")
    )
    md.block.ruler.before(
        "heading", "report_anchor", _anchor_block, {"alt": ["paragraph"]}
    )
    # Parse unsafe destinations into tokens, too. Markdown-it would otherwise
    # leave the entire link (including a local path) as visible literal text.
    # No default renderer runs. Only _serialize can emit a link.
    md.validateLink = lambda target: True
    _limit_expansion(md)
    return md


def _by_heading(anchors):
    """Keep ambiguous titles marked so a lookup never guesses the first ID."""
    result = {}
    for name, heading in anchors.items():
        if heading:
            result[heading] = "" if heading in result else name
    return result


def _render(content):
    if content.count("\n") + content.count("\r") - content.count("\r\n") >= 64_000:
        raise ValueError("报告行数过多")
    tokens = _markdown().parse(content)
    title, anchors = _sections(tokens)
    targets = {text: name for text, name in _by_heading(anchors).items() if name}
    targets.update((name, name) for name in anchors)
    # Repeating one long reference link must not amplify a short document.
    rendered = []
    remaining = 3 * _MAX_FILE
    for chunk in _serialize(tokens, targets):
        remaining -= len(chunk.encode())
        if remaining < 0:
            raise ValueError("报告渲染结果过大")
        rendered.append(chunk)
    return title, "".join(rendered), anchors


def locate(doc, anchor: str, heading: str) -> str:
    """Prefer an existing ID, then a unique visible or Markdown heading."""
    anchors = doc["anchors"]
    name = unquote((anchor or "").strip().removeprefix("#"))
    if name in anchors:
        return name
    text = (heading or "").strip()
    by_heading = _by_heading(anchors)
    if text in by_heading:
        return by_heading[text]
    if not text or len(text) > 8192 or "\n" in text or "\r" in text:
        return ""

    # Source headings can include a local Markdown link on the ticker. Use
    # the snapshot parser's visible text, never render the lookup argument.
    body = re.sub(r"^#{1,6}[ \t]+", "", text)
    try:
        tokens = _markdown().parse("## " + body)
    except (ValueError, RecursionError):
        return ""
    if len(tokens) != 3 or tokens[0].type != "heading_open":
        return ""
    children = tokens[1].children
    if any(t.type == "html_inline" for t in children):
        return ""
    return by_heading.get(_plain(children), "")
