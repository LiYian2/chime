#!/usr/bin/env python3
"""Write an analysis rule to a separate Chime v1 import file.

    python3 examples/push_analysis_alert.py rules.json --rule-id level-a --target-price 3.95
    python3 examples/push_analysis_alert.py rules.json --rule-id level-b --target-price 3.85

Choose one stable ID per level. Without --rule-id the original symbol/direction
ID is used. Updating the same target keeps its event and acknowledgment. A new
target or direction clears the event. Use a fresh ID after deleting a rule.
Only one program should write this file at a time. Never pass workspace.json
or a Chime replica journal. This example does not fetch quotes or send alerts.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import tempfile
import time
from pathlib import Path


def normalize_symbol(code: str) -> str:
    compact = re.sub(r"[.\s-]", "", code.lower())
    match = re.fullmatch(r"(sh|sz|bj)?([0-9]{6})(sh|sz|bj)?", compact)
    if not match or (match[1] and match[3]):
        raise ValueError(f"Expected 6-digit A-share/ETF code, got: {code}")
    digits = match[2]
    if match[1] or match[3]:
        return (match[1] or match[3]) + digits
    if digits.startswith(("6", "5", "900")):
        return "sh" + digits
    if digits.startswith(("4", "8", "920")):
        return "bj" + digits
    return "sz" + digits


def _unique_keys(pairs):
    items = dict(pairs)
    if len(items) != len(pairs):
        raise ValueError("File contains duplicate JSON keys")
    return items


def _stamp(value):
    return type(value) is int and -(2**63) <= value < 2**63


def _text(value):
    return isinstance(value, str) and bool(value.strip())


def _price(value):
    return type(value) in (float, int) and 0 < value < float("inf")


def _records(rows):
    if not isinstance(rows, list) or not all(isinstance(row, dict) for row in rows):
        raise ValueError("Expected a list of v1 records")
    ids = set()
    for row in rows:
        if (
            not _text(row.get("id"))
            or row["id"] in ids
            or not _stamp(row.get("updated_at_ms"))
            or not isinstance(row.get("updated_by", ""), str)
            or type(row.get("deleted", False)) is not bool
        ):
            raise ValueError("Invalid or duplicate v1 record")
        ids.add(row["id"])
        yield row


def _validate(env):
    keys = {"schema_version", "device_id", "exported_at_ms", "stock_alerts", "todos"}
    if (
        not isinstance(env, dict)
        or env.keys() - keys
        or type(env.get("schema_version")) is not int
        or env["schema_version"] != 1
        or not _text(env.get("device_id"))
        or not _stamp(env.get("exported_at_ms"))
    ):
        raise ValueError("Expected a Chime v1 exchange file")
    for todo in _records(env.get("todos", [])):
        count = todo.get("snoozed_count", 0)
        if (
            not _text(todo.get("title"))
            or not isinstance(todo.get("notes", ""), str)
            or type(todo.get("is_completed", False)) is not bool
            or type(todo.get("is_pinned", False)) is not bool
            or type(count) is not int
            or not 0 <= count < 2**32
            or todo.get("priority", "normal") not in ("normal", "high")
            or todo.get("source", "manual")
            not in ("manual", "clipboard", "stock_alert", "external_sync")
            or (todo.get("linked_alert_id") is not None and not _text(todo["linked_alert_id"]))
            or any(
                todo.get(k) is not None and not _stamp(todo[k])
                for k in ("deadline_ms", "remind_at_ms")
            )
        ):
            raise ValueError("Invalid task")
        for step in _records(todo.get("steps", [])):
            if (
                not _text(step.get("title"))
                or type(step.get("is_done")) is not bool
                or not isinstance(step.get("note", ""), str)
            ):
                raise ValueError("Invalid task step")
    for row in _records(env.get("stock_alerts", [])):
        code = row.get("code")
        buffer = row.get("buffer_percent", 1.5)
        tags = row.get("tags", [])
        labels = ("name", "planned_qty", "thesis", "analysis_source")
        timestamps = ("triggered_at_ms", "acknowledged_at_ms", "expires_at_ms", "last_quote_at_ms")
        if (
            not isinstance(code, str)
            or not re.fullmatch("[0-9]{6}", code)
            or row.get("market_symbol") not in ("sh" + code, "sz" + code, "bj" + code)
            or row.get("direction") not in ("buy_below", "sell_above")
            or row.get("repeat_policy", "daily_once") not in ("once", "daily_once", "every30_min")
            or any(not isinstance(row.get(k, ""), str) for k in labels)
            or not isinstance(tags, list)
            or not all(isinstance(tag, str) for tag in tags)
            or not _price(row.get("target_price"))
            or type(buffer) not in (float, int)
            or not 0 <= buffer < float("inf")
            or (row.get("last_price") is not None and not _price(row["last_price"]))
            or type(row.get("is_enabled", True)) is not bool
            or type(row.get("notify_on_target", False)) is not bool
            or any(row.get(k) is not None and not _stamp(row[k]) for k in timestamps)
            or (row.get("acknowledged_at_ms") is not None and row.get("triggered_at_ms") is None)
        ):
            raise ValueError("Invalid price rule")


def _save(path: Path, data: bytes, original: bytes | None):
    path.parent.mkdir(parents=True, exist_ok=True)
    staged = None
    try:
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
            staged = Path(tmp.name)
            tmp.write(data)
            tmp.flush()
            os.fsync(tmp.fileno())
        if original is None:
            os.link(staged, path)
        elif path.read_bytes() == original:
            staged.replace(path)
        else:
            raise ValueError("File changed while editing. Retry the import.")
    finally:
        if staged is not None:
            staged.unlink(missing_ok=True)


def upsert_alert(
    sync_path: Path,
    code: str,
    name: str,
    direction: str,
    target_price: float,
    thesis: str,
    qty: str,
    source_device: str = "analysis-node",
    rule_id: str | None = None,
) -> None:
    now_ms = time.time_ns() // 1_000_000
    if sync_path.name.casefold() == "workspace.json":
        raise ValueError("Choose a separate v1 exchange file")
    if not _price(target_price) or direction not in ("buy_below", "sell_above"):
        raise ValueError("Invalid target or direction")
    symbol = normalize_symbol(code)
    digits = symbol[2:]
    alert_id = rule_id if rule_id is not None else f"alert-{digits}-{direction}"
    if not _text(alert_id) or not _text(source_device):
        raise ValueError("Specify a nonempty rule and device ID")

    original = sync_path.read_bytes() if sync_path.exists() else None
    if original is not None:
        env = json.loads(original, object_pairs_hook=_unique_keys)
        _validate(env)
    else:
        env = {
            "schema_version": 1,
            "device_id": source_device,
            "exported_at_ms": now_ms,
            "todos": [],
            "stock_alerts": [],
        }

    alerts = env.get("stock_alerts", [])
    previous = next((a for a in alerts if a["id"] == alert_id), None)
    record = {
        "id": alert_id,
        "buffer_percent": 1.5,
        "tags": ["analysis"],
        "expires_at_ms": None,
        "repeat_policy": "daily_once",
        "is_enabled": True,
        "deleted": False,
        **(previous or {}),
    }
    if record["deleted"]:
        raise ValueError("This ID has been deleted. Choose a new rule ID.")
    if record.get("market_symbol") != symbol:
        record.update(last_price=None, last_quote_at_ms=None)
    if (record.get("market_symbol"), record.get("direction"), record.get("target_price")) != (
        symbol,
        direction,
        target_price,
    ):
        record.update(triggered_at_ms=None, acknowledged_at_ms=None)
        record.pop("signal", None)
    record.update(
        code=digits,
        market_symbol=symbol,
        name=name,
        direction=direction,
        target_price=float(target_price),
        planned_qty=qty,
        thesis=thesis,
        analysis_source=source_device,
    )
    if record == previous:
        return
    now_ms = max(now_ms, record.get("updated_at_ms", 0) + 1)
    record.update(updated_at_ms=now_ms, updated_by=source_device)

    env["stock_alerts"] = [record] + [a for a in alerts if a["id"] != alert_id]
    env["exported_at_ms"] = now_ms

    _validate(env)
    payload = json.dumps(env, ensure_ascii=False, indent=2, allow_nan=False).encode("utf-8")
    _save(sync_path, payload, original)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("file", type=Path, nargs="?", default=Path("sync_state.json"))
    parser.add_argument("--rule-id", help="Stable, unique ID for one target level")
    parser.add_argument("--target-price", type=float, default=3.950)
    parser.add_argument("--code", default="510300")
    parser.add_argument("--name", default="CSI 300 ETF")
    parser.add_argument("--direction", choices=("buy_below", "sell_above"), default="buy_below")
    parser.add_argument("--thesis", default="Support pullback entry")
    parser.add_argument("--qty", default="5000 shares")
    parser.add_argument("--source-device", default="analysis-node")
    args = parser.parse_args()
    try:
        upsert_alert(
            args.file,
            args.code,
            args.name,
            args.direction,
            args.target_price,
            args.thesis,
            args.qty,
            source_device=args.source_device,
            rule_id=args.rule_id,
        )
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(f"Rule stored in {args.file}")
