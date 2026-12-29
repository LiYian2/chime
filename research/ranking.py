"""Read-only primary-level watchlist selection for the research host."""

import asyncio
import json
import re
from collections import defaultdict
from dataclasses import dataclass, field
from decimal import Decimal
from fractions import Fraction
from uuid import NAMESPACE_URL, uuid5

from . import bridge
from .catalog import Catalog
from .quotes import QuoteFeed, now_ms

LIMIT = 10


@dataclass(frozen=True, slots=True)
class Ranking:
    """Ephemeral preview. A degraded scan must never replace the active set.

    A reliable all-negative board has a top ten but proposes no active rules.
    Before committing, recheck head under the publication lock and enforce
    deadline_ms. Keep top in memory because its gaps reveal live prices.
    """

    head: int
    rules: list[dict] = field(repr=False)
    all_negative: bool
    degraded: bool
    eligible: int
    fresh: int
    deadline_ms: int
    top: list[dict] = field(repr=False)


def _candidates(catalog, markets):
    candidates = {}
    with catalog.connection() as db:
        head = db.execute("SELECT coalesce(max(seq),0) FROM revisions").fetchone()[0]
        for row in db.execute("SELECT id,seq,market,payload FROM latest"):
            if row["market"] not in markets:
                continue
            rev = dict(json.loads(row["payload"]), id=row["id"], seq=row["seq"])
            symbol = rev["market"] + "." + rev["code"]
            main = [level for level in rev["levels"] if level["role"] == "primary"]
            if len(main) != 1:
                continue
            primary = main[0]
            try:
                rule = bridge.preview(rev, primary["key"], hong_kong=True)
            except ValueError:
                continue
            target = Decimal(primary["price"])
            canonical = format(target, "f")
            if "." in canonical:
                canonical = canonical.rstrip("0").rstrip(".")
            identity = f"chime:auto:{symbol}:{rule['direction']}:{canonical}"
            rule.update(
                id="auto-" + str(uuid5(NAMESPACE_URL, identity)), name=rev["name"]
            )
            candidates[symbol] = (target, rule)
    return head, candidates


def _live(quote, rule, now):
    if not isinstance(quote, dict) or quote.get("state") != "live":
        return False
    at, end, price = (quote.get(k) for k in ("at_ms", "valid_until_ms", "price"))
    expires = rule["expires_at_ms"]
    return (
        type(at) is int
        and type(end) is int
        and 0 < at <= now + 5000
        and now < end <= at + 90000
        and (expires is None or now < expires)
        and isinstance(price, str)
        and re.fullmatch(r"[0-9]{1,12}(?:\.[0-9]{1,8})?", price)
        and Decimal(price) > 0
    )


def _batches(candidates):
    venues = defaultdict(list)
    for symbol in sorted(candidates):
        venues[symbol.split(".")[0]].append(symbol)
    for group in venues.values():
        # Balance batches so one illiquid stock cannot make a last, tiny
        # batch look like a failed request.
        count = (len(group) + 49) // 50
        for start in range(count):
            yield group[start::count]


async def scan(catalog: Catalog, feed: QuoteFeed, markets: set[str]) -> Ranking:
    """Rank the latest eligible main targets for the supplied open venues."""
    # Keep SQLite contention off the event loop. The read transaction ends
    # before the external price requests begin, so publication can continue.
    head, candidates = await asyncio.to_thread(_candidates, catalog, markets)
    limit = asyncio.Semaphore(3)

    async def read(batch):
        async with limit:
            try:
                prices = (await feed.read(batch))["quotes"]
            except (OSError, ValueError, LookupError, TypeError):
                return {}
            if not isinstance(prices, dict):
                return {}
            return {s: prices[s] for s in batch if s in prices}

    responses = await asyncio.gather(*(read(batch) for batch in _batches(candidates)))
    # An earlier batch can expire while later markets are still responding.
    now = now_ms()
    quotes = {
        s: q
        for response in responses
        for s, q in response.items()
        if _live(q, candidates[s][1], now)
    }
    # Keep the sign and order by the exact ratio. Format only the final ten.
    ordered = sorted(
        (Fraction(Decimal(quotes[symbol]["price"])) / Fraction(target) - 1, symbol)
        for symbol, (target, _) in candidates.items()
        if symbol in quotes
    )[:LIMIT]
    degraded = (
        not quotes
        or len(quotes) < LIMIT <= len(candidates)
        or any(quotes.keys().isdisjoint(reply) for reply in responses)
    )
    all_negative = not degraded and len(ordered) == LIMIT and ordered[-1][0] < 0
    rules = [] if degraded or all_negative else [candidates[s][1] for _, s in ordered]
    top = []
    for gap, symbol in ordered:
        percent = Decimal(gap.numerator * 100) / gap.denominator
        top.append({"symbol": symbol, "gap_percent": f"{percent.normalize():f}"})
    deadline = (
        0
        if degraded
        else min(
            t
            for _, s in ordered
            for t in (quotes[s]["valid_until_ms"], candidates[s][1]["expires_at_ms"])
            if t is not None
        )
    )
    return Ranking(
        head, rules, all_negative, degraded, len(candidates), len(quotes), deadline, top
    )
