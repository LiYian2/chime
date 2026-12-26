#!/usr/bin/env python3
"""Example script for an external analysis node to push a target-price alert
into a shared Chime SyncEnvelope JSON file (e.g. via iCloud Drive / Syncthing)."""

import json
import sys
import time
from pathlib import Path


def normalize_symbol(code: str) -> str:
    digits = "".join(ch for ch in code if ch.isdigit())
    if len(digits) != 6:
        raise ValueError(f"Expected 6-digit A-share/ETF code, got: {code}")
    if digits.startswith(("6", "5", "900")):
        return "sh" + digits
    if digits.startswith(("4", "8", "920")):
        return "bj" + digits
    return "sz" + digits


def upsert_alert(
    sync_path: Path,
    code: str,
    name: str,
    direction: str,
    target_price: float,
    thesis: str,
    qty: str,
    source_device: str = "analysis-node",
) -> None:
    now_ms = int(time.time() * 1000)
    digits = "".join(ch for ch in code if ch.isdigit())
    alert_id = f"alert-{digits}-{direction}"

    if sync_path.exists():
        env = json.loads(sync_path.read_text(encoding="utf-8"))
    else:
        env = {
            "schema_version": 1,
            "device_id": source_device,
            "exported_at_ms": now_ms,
            "todos": [],
            "stock_alerts": [],
        }

    record = {
        "id": alert_id,
        "code": digits,
        "market_symbol": normalize_symbol(digits),
        "name": name,
        "direction": direction,  # "buy_below" | "sell_above"
        "target_price": float(target_price),
        "buffer_percent": 1.5,
        "planned_qty": qty,
        "thesis": thesis,
        "tags": ["analysis"],
        "analysis_source": source_device,
        "expires_at_ms": None,
        "repeat_policy": "every30_min",
        "is_enabled": True,
        "triggered_at_ms": None,
        "acknowledged_at_ms": None,
        "last_price": None,
        "last_quote_at_ms": None,
        "updated_at_ms": now_ms,
        "updated_by": source_device,
        "deleted": False,
    }

    alerts = [a for a in env.get("stock_alerts", []) if a.get("id") != alert_id]
    alerts.insert(0, record)
    env["stock_alerts"] = alerts
    env["exported_at_ms"] = now_ms

    sync_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = sync_path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(env, ensure_ascii=False, indent=2), encoding="utf-8")
    tmp.replace(sync_path)
    print(f"Synced {record['market_symbol']} ({name}) @ {target_price} -> {sync_path}")


if __name__ == "__main__":
    target = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("./sync_state.json")
    upsert_alert(
        target,
        code="510300",
        name="CSI 300 ETF",
        direction="buy_below",
        target_price=3.950,
        thesis="Support pullback entry",
        qty="5000 shares",
    )
