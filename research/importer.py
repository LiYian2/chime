"""Join locally authored facts to dated reports. Never expose input objects verbatim."""

from __future__ import annotations

import csv
import hashlib
import json
import os
import re
import sqlite3
from datetime import date, datetime, timedelta, timezone
from decimal import Decimal
from io import StringIO
from pathlib import Path

from . import reports
from .storage import private_file


def _text(value, *, allow_blank=False, maxlen=2000):
    if (
        not isinstance(value, str)
        or len(value) > maxlen
        or not (allow_blank or value.strip())
        or re.search(
            r"[\x00-\x08\x0b-\x1f\x7f\ud800-\udfff\u202a-\u202e\u2066-\u2069]", value
        )
        or re.search(
            r"(?i)file://|/(home|users|private|root|etc|tmp)/|[a-z]:\\|<\s*(script|iframe|img)\b",
            value,
        )
    ):
        raise ValueError("文本含私人路径、不支持的字符或长度无效")
    return value


def _shape(obj, fields, optional=""):
    required = set(fields.split())
    if not isinstance(obj, dict) or not required <= obj.keys() <= required.union(
        optional.split()
    ):
        raise ValueError("记录字段缺失或含未授权字段")
    return obj


def _choice(value, choices):
    if not isinstance(value, str) or value not in choices.split():
        raise ValueError("不支持的市场、状态或档位类型")
    return value


def _rows(items, maxlen, minimum=1):
    if not isinstance(items, list) or not minimum <= len(items) <= maxlen:
        raise ValueError("项目数量超出限制")
    return items


def _date(value):
    if not isinstance(value, str) or date.fromisoformat(value).isoformat() != value:
        raise ValueError("请按 YYYY-MM-DD 填写日期")
    return value


def _decimal(value):
    if (
        not isinstance(value, str)
        or not re.fullmatch(r"[0-9]{1,12}(?:\.[0-9]{1,8})?", value)
        or Decimal(value) <= 0
    ):
        raise ValueError("价格应为正十进制字符串，最多八位小数")
    return value


def _facts(record):
    _shape(
        record,
        "market code currency name as_of edition status method channel quote_date ask close eligible summary conditions invalidation reason levels reports sources",
        "valid_until",
    )
    market = _choice(record["market"], "XSHG XSHE XBSE XHKG")
    code = record["code"]
    hk = market == "XHKG"
    if (
        not isinstance(code, str)
        or not re.fullmatch("[0-9]{5}" if hk else "[0-9]{6}", code)
        or not int(code)
        or record["currency"] != ("HKD" if hk else "CNY")
    ):
        raise ValueError("代码或报价币与市场不一致")
    rev = {
        "market": market,
        "code": code,
        "currency": record["currency"],
        "status": _choice(record["status"], "review inactive withdrawn"),
        "as_of": _date(record["as_of"]),
    }
    if rev["as_of"] > datetime.now(timezone(timedelta(hours=8))).date().isoformat():
        raise ValueError("研究日期不能是未来日期")
    for key in (
        "name",
        "edition",
        "reason",
        "method",
        "channel",
        "summary",
        "conditions",
        "invalidation",
    ):
        rev[key] = _text(
            record[key], allow_blank=key not in ("name", "edition", "reason")
        )
    for key in ("ask", "close"):
        rev[key] = _decimal(record[key]) if record[key] is not None else None
    for key in ("quote_date", "valid_until"):
        rev[key] = _date(record[key]) if record.get(key) is not None else None
    if (rev["quote_date"] or rev["as_of"]) > rev["as_of"] or (
        rev["valid_until"] or rev["as_of"]
    ) < rev["as_of"]:
        raise ValueError("报价日、研究日和有效期顺序有误")
    if (rev["ask"] or rev["close"]) and not rev["quote_date"]:
        raise ValueError("报价缺少对应日期")
    if record["eligible"] is not None and type(record["eligible"]) is not bool:
        raise ValueError("成交假设字段无效")
    rev["eligible"] = record["eligible"]
    return rev


def _levels(rows):
    seen = set()
    result = []
    for item in _rows(rows, 24, 0):
        _shape(item, "key label price direction role note", "source")
        key = item["key"]
        if (
            not isinstance(key, str)
            or not re.fullmatch("[a-z][a-z0-9_]{0,47}", key)
            or key in seen
        ):
            raise ValueError("请给每档一个唯一的稳定标识")
        seen.add(key)
        result.append(
            {
                "key": key,
                "label": _text(item["label"]),
                "price": _decimal(item["price"]),
                "direction": _choice(item["direction"], "buy_below sell_above"),
                "role": _choice(item["role"], "primary alternative scenario"),
                "note": _text(item["note"], allow_blank=True),
            }
        )
    if sum(x["role"] == "primary" for x in result) > 1:
        raise ValueError("每期每标的最多一个主档")
    return result


class Archive:
    def __init__(self, root, hashes):
        self.root = root
        self.hashes = hashes
        self.tables = {}
        self.files = {}
        self.docs = {}

    def verify(self, path, raw):
        sha = hashlib.sha256(raw).hexdigest()
        if self.hashes is not None and self.hashes.get(path) != sha:
            raise ValueError("报告或表格与来源库的版本不符，请先复核后重建来源库")
        return sha

    def report(self, ref):
        _shape(ref, "path anchor heading label")
        path = _text(ref["path"])
        if path not in self.files:
            doc = reports.snapshot(self.root, path)
            raw = reports.read_bytes(self.root, path)
            if self.verify(path, raw) != doc["sha256"]:
                raise ValueError("报告已更新，请重新导入")
            self.files[path] = doc
            self.docs[doc["sha256"]] = {
                "id": doc["sha256"],
                "title": doc["title"],
                "raw": raw,
                "html": doc["html"],
            }
        doc = self.files[path]
        anchor = _text(ref["anchor"], allow_blank=True)
        heading = _text(ref["heading"], allow_blank=True)
        where = reports.locate(doc, anchor, heading)
        if (anchor or heading) and not where:
            raise ValueError("找不到指定的报告章节")
        link = {
            "id": doc["sha256"],
            "title": doc["title"],
            "label": _text(ref["label"]),
            "anchor": where,
        }
        original = {k: doc[k] for k in ("path", "sha256", "size", "modified_ns")}
        return link, dict(original, anchor=anchor, heading=heading)

    def source(self, ref):
        _shape(ref, "path row columns")
        path = _text(ref["path"])
        if path not in self.tables:
            data, text = reports.read_table(self.root, path)
            rows = list(csv.reader(StringIO(text, newline=""), strict=True))
            if not rows or len(rows[0]) != len(set(rows[0])):
                raise ValueError("来源表缺少唯一列名")
            self.tables[path] = (self.verify(path, data), rows)
        sha, rows = self.tables[path]
        row = ref["row"]
        fields = [_text(col) for col in _rows(ref["columns"], 256)]
        if (
            type(row) is not int
            or not 2 <= row <= len(rows)
            or len(fields) != len(set(fields))
            or not set(fields) <= set(rows[0])
            or len(rows[row - 1]) != len(rows[0])
        ):
            raise ValueError("无法核对来源行列")
        line = dict(zip(rows[0], rows[row - 1], strict=True))
        return (
            {"file": Path(path).name, "row": row, "columns": fields},
            {
                "path": path,
                "row": row,
                "sha256": sha,
                "cells": {k: line[k] for k in fields},
            },
        )

    def add(self, record):
        rev = _facts(record)
        rev["levels"] = _levels(record["levels"])
        origin = {}
        for name, count, load in (
            ("sources", 20, self.source),
            ("reports", 8, self.report),
        ):
            pairs = [load(r) for r in _rows(record[name], count)]
            rev[name] = [p[0] for p in pairs]
            origin[name] = [p[1] for p in pairs]
        for source in origin["sources"]:
            if rev["code"] not in {
                v
                for k, v in source["cells"].items()
                if k in ("代码", "A代码", "H代码", "证券代码", "code")
            }:
                raise ValueError("所选原始行列未包含对应的交易代码")
        return rev, origin


def load_batch(path: Path, *, root: Path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 128 * 1024**2:
        raise ValueError("输入必须是可信的本地文件")
    if path.suffix == ".sqlite3":
        rows, hashes, links = _staging(path)
    elif path.suffix == ".json":
        rows = json.loads(path.read_text(encoding="utf-8"))
        hashes = links = None
    else:
        raise ValueError("输入格式无效")
    archive = Archive(root, hashes)
    records = []
    for n, row in enumerate(_rows(rows, 25000), 1):
        try:
            rev, origin = archive.add(row)
            mapping = (
                links.get(n, {}) if links is not None else _json_links(row, origin)
            )
            _bind(rev, origin, mapping)
            records.append((rev, origin))
        except (ValueError, csv.Error) as exc:
            raise ValueError(f"第 {n} 项校验失败，{exc}") from exc
    return records, archive.docs


def _staging(path):
    private_file(path)
    db = sqlite3.connect(path.absolute().as_uri() + "?mode=ro", uri=True)
    try:
        db.execute("PRAGMA trusted_schema=OFF")
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        required = {"files", "levels", "export_rows"}
        if not required.issubset(
            r[0]
            for r in db.execute(
                "SELECT name FROM sqlite_schema WHERE type='table' AND sql NOT LIKE 'CREATE VIRTUAL%'"
            )
        ):
            raise ValueError("来源库缺少必要的事实表")
        files = dict(db.execute("SELECT path,sha256 FROM files"))
        rows = []
        for seq, payload in db.execute(
            "SELECT seq,payload FROM export_rows ORDER BY seq LIMIT 25001"
        ):
            if seq != len(rows) + 1:
                raise ValueError("来源库序号不连续")
            rows.append(json.loads(payload))
        links = {}
        for (
            seq,
            key,
            file_path,
            row,
            col,
            price,
        ) in db.execute("""SELECT l.seq,l.key,f.path,l.row_num,l.column_name,l.price
            FROM levels l LEFT JOIN files f ON f.id=l.file_id"""):
            item = links.setdefault(seq, {})
            if not 1 <= seq <= len(rows) or key in item or file_path not in files:
                raise ValueError("档位引用无效")
            item[key] = (file_path, row, col, price)
        return rows, files, links
    finally:
        db.close()


_OBSERVED = re.compile(
    r".*(?:代码|日期)$|(?:开盘|收盘|昨收|前收|末收|最高|最低|最新|现|成交均|卖一|买一|卖[1一]|买[1一])价?(?:格|快照)?(?:元|港元)?|"
    r"(?:成交量|市盈率|营业收入|收入|股息率|成交额|换手率|市净率|总市值|市值)|"
    r"(?:code|ticker|symbol|close|open|high|low|ask|bid|last|volume|price_date|quote_date)",
    re.IGNORECASE,
)


def _price_column(column):
    normalized = re.sub(r"[\s()（）]", "", column)
    return not _OBSERVED.fullmatch(normalized)


def _json_links(record, origin):
    links = {}
    for level in record["levels"]:
        price = level["price"]
        optional = level.get("source")
        if optional is not None:
            _shape(optional, "path row column")
            if type(optional["row"]) is not int or not isinstance(
                optional["column"], str
            ):
                raise ValueError("档位来源无效")
        elif (
            sum(
                bool(re.fullmatch(r"[0-9]+(?:\.[0-9]+)?", v)) and _price_column(k)
                for ref in origin["sources"]
                for k, v in ref["cells"].items()
            )
            != 1
        ):
            raise ValueError("存在多个可能的数字列，请明确档位来源")
        choices = [
            (ref["path"], ref["row"], column, price)
            for ref in origin["sources"]
            for column, value in ref["cells"].items()
            if _price_column(column)
            and value == price
            and (
                optional is not None
                or re.search("档|目标|双线|target|threshold", column, re.IGNORECASE)
            )
            and (
                optional is None
                or (optional["path"], optional["row"], optional["column"])
                == (ref["path"], ref["row"], column)
            )
        ]
        if len(choices) != 1:
            raise ValueError("档位与原表不符或多个来源同价，请明确档位来源")
        links[level["key"]] = choices[0]
    return links


def _bind(rev, origin, links):
    if {item["key"] for item in rev["levels"]} != set(links):
        raise ValueError("档位与来源不一致")
    for item in rev["levels"]:
        path, row, col, price = links[item["key"]]
        found = any(
            x["path"] == path and x["row"] == row and x["cells"].get(col) == price
            for x in origin["sources"]
        )
        if not found or price != item["price"] or not _price_column(col):
            raise ValueError("档位与原始价格列不一致")
        item["source"] = {"file": Path(path).name, "row": row, "column": col}
        same_name = [
            x
            for x in origin["sources"]
            if Path(x["path"]).name == Path(path).name
            and x["row"] == row
            and x["cells"].get(col) == price
        ]
        if len(same_name) > 1:
            origin.setdefault("level_paths", {})[item["key"]] = path
            item["source"]["position"] = next(
                i
                for i, x in enumerate(origin["sources"], 1)
                if x["path"] == path
                and x["row"] == row
                and x["cells"].get(col) == price
            )


def write_draft(record, out: Path):
    """Recreate an editable input without disclosing other columns or archived bodies."""
    from .storage import private_dir

    if out.suffix != ".json":
        raise ValueError("请使用 .json 草稿文件名")
    private_dir(out.parent)
    original = record["origin"]
    draft = {
        key: record[key]
        for key in [
            "market",
            "code",
            "currency",
            "name",
            "as_of",
            "edition",
            "status",
            "method",
            "channel",
            "quote_date",
            "ask",
            "close",
            "eligible",
            "summary",
            "conditions",
            "invalidation",
            "reason",
            "valid_until",
        ]
    }
    draft["reports"] = [
        {
            "label": link["label"],
            "path": raw["path"],
            "anchor": raw["anchor"],
            "heading": raw["heading"],
        }
        for link, raw in zip(record["reports"], original["reports"], strict=True)
    ]
    draft["sources"] = [
        {"path": raw["path"], "row": raw["row"], "columns": link["columns"]}
        for link, raw in zip(record["sources"], original["sources"], strict=True)
    ]
    draft["levels"] = []
    for level in record["levels"]:
        source = level["source"]
        bound = original.get("level_paths", {}).get(level["key"])
        candidates = [
            r["path"]
            for r in original["sources"]
            if (not bound or r["path"] == bound)
            and Path(r["path"]).name == source["file"]
            and source["row"] == r["row"]
            and r["cells"].get(source["column"]) == level["price"]
        ]
        if len(candidates) != 1:
            raise ValueError("档位来源不唯一，请核对原始发布记录")
        draft["levels"].append(
            {
                **level,
                "source": {
                    "path": candidates[0],
                    "column": source["column"],
                    "row": source["row"],
                },
            }
        )
    payload = json.dumps([draft], ensure_ascii=False, indent=2, allow_nan=False) + "\n"
    with os.fdopen(
        os.open(out, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w", encoding="utf-8"
    ) as stream:
        stream.write(payload)
    return {"revision": record["id"], "levels": len(draft["levels"]), "file": str(out)}
