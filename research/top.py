"""Private host scanning. No browser request can start a scan or submit its rules."""

import asyncio
import json
import os
import sqlite3
import subprocess
import tempfile
from datetime import datetime
from pathlib import Path

from .quotes import QuoteFeed, now_ms
from .ranking import scan
from .storage import private_dir, private_file
from .watch import SHANGHAI, Desktop, WatchError

MARKETS = {"XSHG", "XSHE", "XBSE", "XHKG"}
ACTOR = "research-top10"


def sessions(binary):
    # Same data directory and built-in calendar as the read-only QuoteFeed.
    try:
        call = subprocess.run(
            [
                binary,
                "--data-dir",
                "/nonexistent/chime-quotes",
                "cli",
                "-",
                "--defer-sync",
            ],
            input=b'{"action":"price.sessions"}',
            capture_output=True,
            env={"HOME": "/nonexistent", "LC_ALL": "C.UTF-8"},
            timeout=5,
            check=True,
        )
        reply = json.loads(call.stdout)
        result = reply["result"]
        current = now_ms()
        markets = result["markets"]
        if (
            reply["action"] != "price.sessions"
            or reply["ok"] is not True
            or reply["changed"] is not False
            or set(markets) != MARKETS
            or abs(result["checked_at_ms"] - current) > 10000
            or not all(
                type(s["open"]) is bool and type(s["continuous"]) is bool
                for s in markets.values()
            )
        ):
            raise ValueError
        starts = [
            s["next_open_ms"]
            for s in markets.values()
            if type(s.get("next_open_ms")) is int and s["next_open_ms"] > current
        ]
        opened = {m for m, v in markets.items() if v["continuous"]}
        # The closing auction and final print still belong to existing watches.
        # Replacing them with a Hong Kong-only list would miss that last trade.
        settling = any(
            s["open"] and not s["continuous"] for m, s in markets.items() if m != "XHKG"
        )
        return opened, min(starts, default=None), settling
    except (
        OSError,
        subprocess.SubprocessError,
        TypeError,
        ValueError,
        AttributeError,
        KeyError,
    ):
        raise ValueError("无法核对市场交易时段") from None


def outcome(board):
    if board.degraded:
        return "degraded"
    return "all_negative" if board.all_negative else "ranked"


async def preview(catalog, binary):
    feed = QuoteFeed(catalog, binary)
    opened, start, settling = await asyncio.to_thread(sessions, binary)
    if settling:
        return {"state": "settling", "top": []}
    if not opened:
        return {"state": "closed", "next_open_ms": start, "top": []}
    board = await scan(catalog, feed, opened)
    _, _, settling = await asyncio.to_thread(sessions, binary)
    if settling:
        return {"state": "settling", "top": []}
    return {
        "state": outcome(board),
        "eligible": board.eligible,
        "fresh": board.fresh,
        "checked_at_ms": now_ms(),
        "top": board.top,
    }


def save_status(path, status):
    """Publish a price-free snapshot atomically in a private runtime directory."""
    with tempfile.NamedTemporaryFile("w", dir=path.parent, delete=False) as f:
        temp = Path(f.name)
        try:
            json.dump(status, f)
            f.close()
            os.replace(temp, path)
        finally:
            temp.unlink(missing_ok=True)


def read_status(path, catalog):
    """Read the service's untrusted runtime file into a small public projection."""
    unavailable = {"state": "unavailable"}
    try:
        private_file(path)
        with path.open("rb") as f:
            data = json.loads(f.read(4096))
        state = data["state"]
        checked = data["checked_at_ms"]
        next_check = data["next_check_ms"]
        now = now_ms()
        if (
            type(checked) is not int
            or type(next_check) is not int
            or not 0 < next_check - checked <= 900000
            or not checked - 5000 <= now < next_check + 60000
        ):
            return unavailable
        summary = {
            "state": state,
            "checked_at_ms": checked,
            "next_check_ms": next_check,
        }
        if state in ("degraded", "closed", "settling", "paused", "error"):
            return summary
        if state not in ("ranked", "all_negative"):
            return unavailable
        symbols = data["symbols"]
        chosen = data["selected"]
        fresh = data["fresh"]
        eligible = data["eligible"]
        if (
            not isinstance(symbols, list)
            or not 1 <= len(symbols) <= 10
            or len(set(symbols)) != len(symbols)
            or not all(type(v) is int for v in (chosen, fresh, eligible, data["head"]))
            or not 0 <= chosen <= len(symbols) <= fresh <= eligible
            or (
                state == "all_negative"
                and (len(symbols) != 10 or chosen or data.get("reminded") is not True)
            )
        ):
            return unavailable
        with catalog.connection() as db:
            head = db.execute("SELECT coalesce(max(seq),0) FROM revisions").fetchone()[
                0
            ]
            known = {
                r[0] for r in db.execute("SELECT market||'.'||code FROM instruments")
            }
        if data["head"] != head or not set(symbols) <= known:
            return unavailable
        return dict(
            summary,
            head=head,
            symbols=symbols,
            selected=chosen,
            fresh=fresh,
            eligible=eligible,
        )
    except (OSError, TypeError, ValueError, KeyError, RecursionError, sqlite3.Error):
        return unavailable


class Rotation(Desktop):
    def _notify(self, deadline):
        # A prior receipt also survives a user acknowledging or deleting the
        # reminder. Restarts and repeated crossings must not create another.
        current = now_ms()
        day = datetime.fromtimestamp(current / 1000, SHANGHAI).date().isoformat()
        key = "all-negative-" + day
        query = {
            "actor": ACTOR,
            "action": "reminder.add",
            "request_id": key,
            "limit": 1,
        }
        params = {
            "title": "主档前十现价均低于目标价，请查看研究库",
            # Chime rejects a due time in the past at execution, even when
            # this request waited in the desktop queue past quote expiry.
            "due_ms": min(current + 10000, deadline),
        }
        # A peer edit can advance the workspace after reconciliation. Retry
        # only the same notification, never replay a stale ranking.
        for attempt in range(2):
            if self._call("audit.list", query)["result"]:
                return True
            version = self._ready()
            if version is None:
                return False
            if now_ms() >= params["due_ms"]:
                raise WatchError(409, "榜单已过期，请等待刷新。")
            try:
                receipt = self._call(
                    "reminder.add",
                    params,
                    actor=ACTOR,
                    request_id=key,
                    if_version=version,
                )
                break
            except WatchError as exc:
                if attempt or exc.status != 409:
                    raise
        if not receipt.get("audit_id"):
            raise WatchError(503, "未取得提醒回执。")
        return True

    def _ready(self):
        info = self._call("price.list", {})
        state = info.get("monitor", {}).get("state")
        if state == "paused":
            return None
        if self.mode == "add" and state not in ("active", "idle", "closed"):
            raise WatchError(503, "等待本机 Chime 接管。")
        return info["version"]

    def _commit(self, board):
        # The CLI sees only resolved targets, never the ranking scores.
        version = self._ready()
        if version is None:
            return {"state": "paused"}
        with self.catalog.connection() as db:
            if (
                db.execute("PRAGMA journal_mode").fetchone()[0]
                not in ("delete", "truncate", "persist")
                or db.execute("SELECT coalesce(max(seq),0) FROM revisions").fetchone()[
                    0
                ]
                != board.head
            ):
                raise WatchError(409, "研究版已变化，等待下一轮。")
            current = now_ms()
            if board.deadline_ms <= current:
                raise WatchError(409, "行情已过期。")
            reply = self._call(
                "price.reconcile",
                {"rules": board.rules},
                actor=ACTOR,
                if_version=version,
                deadline_ms=min(board.deadline_ms, current + 4000),
            )
            result = reply["result"]
            reported = result["ids"] + result["skipped"]
            if sorted(reported) != sorted(r["id"] for r in board.rules):
                raise WatchError(503, "自动榜回执不匹配。")
            reminded = board.all_negative and self._notify(board.deadline_ms)
            if board.all_negative and not reminded:
                return {"state": "paused"}
            return {
                "state": outcome(board),
                "head": board.head,
                "reminded": reminded,
                "symbols": [s["symbol"] for s in board.top],
                "selected": len(result["ids"]),
                "fresh": board.fresh,
                "eligible": board.eligible,
            }

    async def cycle(self, feed):
        binary, _ = self._paths()
        markets, opening, settling = await asyncio.to_thread(sessions, binary)
        if settling:
            return {"state": "settling"}
        if not markets:
            return {"state": "closed", "next_open_ms": opening}
        if self._ready() is None:
            return {"state": "paused"}
        board = await scan(self.catalog, feed, markets)
        # A batch started during continuous trading can finish in the auction.
        _, _, settling = await asyncio.to_thread(sessions, binary)
        if settling:
            return {"state": "settling"}
        if board.degraded:
            return {
                "state": "degraded",
                "fresh": board.fresh,
                "eligible": board.eligible,
            }
        return self._commit(board)

    async def run(self, path, *, once=False):
        if not path.is_absolute() or path.name != "summary.json":
            raise ValueError("请指定私有运行目录中的 summary.json")
        private_dir(path.parent)
        if path.exists() or path.is_symlink():
            private_file(path)
        feed = QuoteFeed(self.catalog, self.binary)
        while True:
            try:
                result = await self.cycle(feed)
            except (
                WatchError,
                sqlite3.Error,
                OSError,
                ValueError,
                KeyError,
                TypeError,
            ):
                if once:
                    raise ValueError("未能完成本轮自动盯盘") from None
                result = {"state": "error"}
            checked = now_ms()
            delay = 60
            if result["state"] == "closed" and (start := result.get("next_open_ms")):
                delay = min(900, max(1, (start - checked + 999) // 1000))
            result.update(checked_at_ms=checked, next_check_ms=checked + delay * 1000)
            save_status(path, result)
            if once:
                return result
            await asyncio.sleep(delay)
