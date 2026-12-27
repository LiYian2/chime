"""Serve per-venue observations to paired readers without persisting quotes."""

from __future__ import annotations

import asyncio
import json
import time
from decimal import Decimal
from pathlib import Path

from .bridge import _MARKETS, _SH_FUNDS, _SZ_FUNDS, is_hk_code


def now_ms():
    return time.time_ns() // 1_000_000


def _instrument(symbol):
    market, code = symbol.split(".")
    if market == "XHKG":
        if not is_hk_code(code):
            return None
        return ("hk" + code, "HKD", 3)
    if (
        market not in _MARKETS
        or len(code) != 6
        or not code.startswith(_MARKETS[market][1])
    ):
        return None
    decimals = 3 if code.startswith(_SH_FUNDS + _SZ_FUNDS) else 2
    return (_MARKETS[market][0] + code, "CNY", decimals)


def _project(row, instrument, now):
    _, currency, decimals = instrument
    state = row.get("state")
    value = row.get("price")
    at = row.get("at_ms")
    end = row.get("valid_until_ms")
    if (
        row.get("currency") != currency
        or row.get("source") not in ("sina", "tencent")
        or state not in ("live", "delayed", "closed", "stale")
        or type(at) is not int
        or not 0 < at <= now + 5000
        or type(value) not in (Decimal, int)
        or not 0 < value < 10**12
    ):
        return None
    price = format(value, f".{decimals}f")
    if Decimal(price) != value:
        return None
    if state == "live" and not (
        row.get("fresh") is True and type(end) is int and now <= end <= at + 90_000
    ):
        state = "stale"
    return {
        "state": state,
        "price": price,
        "source": row["source"],
        "at_ms": at,
        "valid_until_ms": end if state == "live" else None,
    }


MISSING = {
    "price": None,
    "source": None,
    "at_ms": None,
    "valid_until_ms": None,
    "state": "missing",
}


class QuoteFeed:
    """Process memory only. Concurrent browsers share a single fetch per code."""

    def __init__(self, catalog, binary: Path):
        if not binary.is_absolute():
            raise ValueError("需要本机 Chime 程序的绝对路径")
        self.catalog = catalog
        self.binary = binary
        self.cache = {}
        self.pending = {}
        self.capacity = asyncio.Semaphore(3)

    async def _query(self, codes):
        # price.quote never opens the writer, touches a profile or initiates sync.
        # Do not expose the regular Chime directory, its IPC socket or credentials.
        proc = await asyncio.create_subprocess_exec(
            self.binary,
            "--data-dir",
            "/nonexistent/chime-quotes",
            "cli",
            "-",
            "--defer-sync",
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL,
            env={"HOME": "/nonexistent", "LC_ALL": "C.UTF-8"},
        )
        body = json.dumps({"action": "price.quote", "params": {"codes": codes}})
        try:
            data, _ = await asyncio.wait_for(
                proc.communicate(body.encode()), timeout=11
            )
        finally:
            if proc.returncode is None:
                try:
                    proc.kill()
                except ProcessLookupError:
                    pass
                await proc.wait()
        if proc.returncode or len(data) > 128 * 1024:
            return {}
        reply = json.loads(data, parse_float=Decimal)
        if (
            not isinstance(reply, dict)
            or reply.get("ok") is not True
            or reply.get("action") != "price.quote"
            or reply.get("changed") is not False
            or not isinstance(reply.get("result"), list)
        ):
            return {}
        return {r["symbol"]: r for r in reply["result"] if isinstance(r, dict)}

    def _expire(self, expiry, symbols):
        # An idle service must also drop prices after readers have left.
        for symbol in symbols:
            entry = self.cache.get(symbol)
            if entry and entry[0] == expiry:
                del self.cache[symbol]

    async def _load(self, symbols):
        targets = {s: _instrument(s) for s in symbols}
        codes = [s.split(".")[1] for s, t in targets.items() if t]
        try:
            async with self.capacity:
                rows = await self._query(codes) if codes else {}
        except (OSError, ValueError, KeyError, TypeError, TimeoutError):
            rows = {}
        finally:
            for symbol in symbols:
                self.pending.pop(symbol, None)
        now = now_ms()
        expirations = {}
        for s, t in targets.items():
            row = rows.get(t[0]) if t else None
            quote = _project(row, t, now) if row else None
            ttl = 8_000
            if quote and quote["state"] == "closed":
                opening = row.get("next_open_ms")
                ttl = (
                    min(180_000, opening - now)
                    if type(opening) is int and opening > now
                    else 60_000
                )
            elif quote and quote["state"] == "live":
                ttl = min(ttl, quote["valid_until_ms"] - now + 1)
            self.cache[s] = (now + ttl, quote or MISSING)
            expirations.setdefault(ttl, []).append(s)
        loop = asyncio.get_running_loop()
        for ttl, symbols_at_expiry in expirations.items():
            loop.call_later(ttl / 1000, self._expire, now + ttl, symbols_at_expiry)

    async def read(self, symbols):
        if (
            not isinstance(symbols, list)
            or not 1 <= len(symbols) <= 50
            or any(not isinstance(s, str) for s in symbols)
            or len(set(symbols)) != len(symbols)
        ):
            raise ValueError("请指定 1 至 50 个不同的研究标的")
        allowed = await asyncio.to_thread(self.catalog.symbols)
        if any(s not in allowed for s in symbols):
            raise ValueError("仅可查询研究库中的标的")
        if not self.binary.is_file():
            raise FileNotFoundError("本机行情程序不可用")
        now = now_ms()
        self.cache = {
            s: v for s, v in self.cache.items() if now < v[0] <= now + 180_000
        }
        new = [s for s in symbols if s not in self.cache and s not in self.pending]
        if new:
            batch = asyncio.create_task(self._load(new))
            self.pending.update(dict.fromkeys(new, batch))
        jobs = {self.pending[s] for s in symbols if s in self.pending}
        if jobs:
            await asyncio.gather(*(asyncio.shield(job) for job in jobs))
        now = now_ms()
        result = {}
        for symbol in symbols:
            _, q = self.cache.get(symbol, (0, MISSING))
            if q["state"] == "live" and now > q["valid_until_ms"]:
                q = {**q, "state": "stale", "valid_until_ms": None}
            result[symbol] = q
        refresh = 10_000
        if all(q["state"] == "closed" for q in result.values()):
            refresh = min(
                60_000, max(1000, min(self.cache[s][0] for s in symbols) - now)
            )
        return {"checked_at_ms": now, "refresh_ms": refresh, "quotes": result}
