"""Host-side publication and read-only device views. No mutable 'current' rows."""

from __future__ import annotations

import hashlib
import json
import os
import sqlite3
import zlib
from datetime import datetime, timezone
from pathlib import Path
from uuid import uuid4

from .storage import Store, private_dir, utc_now

SCHEMA = Path(__file__).with_suffix(".sql").read_text(encoding="utf-8")
for _table in (
    "library",
    "publications",
    "instruments",
    "revisions",
    "reports",
    "report_links",
):
    for _op in ("UPDATE", "DELETE"):
        SCHEMA += f"""CREATE TRIGGER no_{_op}_{_table} BEFORE {_op} ON {_table}
              BEGIN SELECT RAISE(ABORT,'append-only'); END;\n"""


def encode(value):
    return json.dumps(
        value,
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
        allow_nan=False,
    )


def digest(data):
    return hashlib.sha256(encode(data).encode("utf-8")).hexdigest()


def _fingerprint(revision, origin):
    # An edit to another instrument in the same CSV must not change this one.
    # The publication seal still commits to all original file digests.
    rows = [
        {k: v for k, v in row.items() if k != "sha256"} for row in origin["sources"]
    ]
    identity = [revision, [r["path"] for r in origin["reports"]], rows]
    if origin.get("level_paths"):
        identity.append(origin["level_paths"])
    return digest(identity)


def expose(row):
    # Show when the source file changed, separately from publication time.
    # Expose a basename only. Directory names and the raw cells stay on the host.
    public = json.loads(row["payload"])
    sources = json.loads(row["origin"])["reports"]
    for ref, source in zip(public["reports"], sources, strict=True):
        ref["file"] = Path(source["path"]).name
        ref["file_modified_at"] = (
            datetime.fromtimestamp(source["modified_ns"] / 1_000_000_000, timezone.utc)
            .isoformat(timespec="microseconds")
            .replace("+00:00", "Z")
        )
    return {
        **public,
        "id": row["id"],
        "seq": row["seq"],
        "recorded_at": row["recorded_at"],
    }


SELECT = "SELECT r.*,p.actor,p.recorded_at FROM revisions r JOIN publications p ON p.id=r.publication "


class Catalog(Store):
    """Open one existing reader or initialize a new writer in its private folder."""

    def __init__(self, path: Path, *, readonly=False):
        super().__init__(path, readonly=readonly, schema=SCHEMA, app_id=0x43525331)

    def publish(self, records, docs, *, actor, confirm=None, allow_restore=False):
        """Preview the exact set of changes. Only commit a confirmed, still-current plan."""
        if not actor.strip() or len(actor) > 80 or not records:
            raise ValueError("发布需要操作者和记录")
        with self.connection(write=confirm is not None) as db:
            head = db.execute("SELECT coalesce(max(seq),0) FROM revisions").fetchone()[
                0
            ]
            library = db.execute("SELECT id FROM library").fetchone()[0]
            changes = []
            corrections = 0
            restorations = 0
            corrected = []
            seen = set()

            def identity(item):
                revision = item[0]
                return revision["as_of"], revision["market"], revision["code"]

            for rev, origin in sorted(records, key=identity):
                slot = identity((rev, origin))
                if slot in seen:
                    raise ValueError("同一批次出现重复的标的与研究日期")
                seen.add(slot)
                prior = db.execute(
                    """SELECT r.* FROM revisions r JOIN instruments i ON i.id=r.instrument
                    WHERE market=? AND code=? AND r.as_of<=? ORDER BY r.as_of DESC,r.seq DESC LIMIT 1""",
                    (rev["market"], rev["code"], rev["as_of"]),
                ).fetchone()
                fingerprint = _fingerprint(rev, origin)
                if (
                    prior is not None
                    and prior["as_of"] == rev["as_of"]
                    and prior["fingerprint"] == fingerprint
                ):
                    continue
                if prior is not None and prior["as_of"] == rev["as_of"]:
                    corrections += 1
                    previous_status = json.loads(prior["payload"])["status"]
                    replay = db.execute(
                        """SELECT 1 FROM revisions WHERE instrument=? AND as_of=?
                        AND fingerprint=? LIMIT 1""",
                        (prior["instrument"], rev["as_of"], fingerprint),
                    ).fetchone()
                    restoring = bool(
                        replay
                        or (
                            previous_status == "withdrawn"
                            and rev["status"] != "withdrawn"
                        )
                    )
                    restorations += int(restoring)
                    if len(corrected) < 20:
                        corrected.append(
                            {
                                "market": rev["market"],
                                "code": rev["code"],
                                "as_of": rev["as_of"],
                                "before": previous_status,
                                "after": rev["status"],
                                "restoring": restoring,
                            }
                        )
                changes.append((rev, origin, fingerprint))
            plan = digest(
                [library, head, actor, [(fp, digest(o)) for _, o, fp in changes]]
            )
            result = {
                "plan": plan,
                "head": head,
                "added": len(changes),
                "same_day_corrections": corrections,
                "restorations": restorations,
                "first_corrections": corrected,
                "unchanged": len(records) - len(changes),
            }
            if confirm is None:
                return result
            if confirm != plan:
                raise ValueError("预览已失效，请重新核对来源和改动")
            if restorations and not allow_restore:
                raise ValueError(
                    "本批次会恢复旧口径或撤回的版本，核对后请显式使用 --allow-restore"
                )
            if not changes:
                return result
            batch = str(uuid4())
            now = utc_now()
            db.execute(
                "INSERT INTO publications VALUES (?,?,?,?,?)",
                (batch, actor, now, plan, len(changes)),
            )
            for rev, origin, fingerprint in changes:
                db.execute(
                    "INSERT OR IGNORE INTO instruments(market,code,currency) VALUES(?,?,?)",
                    (rev["market"], rev["code"], rev["currency"]),
                )
                key = db.execute(
                    "SELECT id,currency FROM instruments WHERE market=? AND code=?",
                    (rev["market"], rev["code"]),
                ).fetchone()
                if key["currency"] != rev["currency"]:
                    raise ValueError("同一交易标识的报价币种不一致")
                rid = str(uuid4())
                latest = db.execute(
                    """SELECT id FROM revisions WHERE instrument=? AND as_of<=?
                    ORDER BY as_of DESC,seq DESC LIMIT 1""",
                    (key["id"], rev["as_of"]),
                ).fetchone()
                previous = latest["id"] if latest else None
                db.execute(
                    """INSERT INTO revisions(id,instrument,as_of,publication,previous,fingerprint,payload,origin)
                    VALUES(?,?,?,?,?,?,?,?)""",
                    (
                        rid,
                        key["id"],
                        rev["as_of"],
                        batch,
                        previous,
                        fingerprint,
                        encode(rev),
                        encode(origin),
                    ),
                )
                for j, ref in enumerate(rev["reports"]):
                    key = ref["id"]
                    if not db.execute(
                        "SELECT 1 FROM reports WHERE id=?", (key,)
                    ).fetchone():
                        doc = docs[key]
                        if hashlib.sha256(doc["raw"]).hexdigest() != key:
                            raise ValueError("报告指纹不匹配")
                        db.execute(
                            "INSERT INTO reports VALUES (?,?,?,?,?)",
                            (
                                key,
                                doc["title"],
                                zlib.compress(doc["raw"]),
                                zlib.compress(doc["html"].encode()),
                                len(doc["raw"]),
                            ),
                        )
                    db.execute(
                        "INSERT INTO report_links VALUES (?,?,?,?,?)",
                        (rid, j, key, ref["anchor"], origin["reports"][j]["path"]),
                    )
            return {
                **result,
                "publication": batch,
                "head": head + len(changes),
                "recorded_at": now,
            }

    def symbols(self):
        with self.connection() as db:
            return {
                f"{r['market']}.{r['code']}"
                for r in db.execute("SELECT market,code FROM instruments")
            }

    def history(self, market, code):
        with self.connection() as db:
            rows = db.execute(
                SELECT
                + "JOIN instruments i ON i.id=r.instrument WHERE i.market=? AND i.code=? ORDER BY r.as_of DESC,r.seq DESC",
                (market, code),
            )
            return [expose(row) for row in rows]

    def record(self, rid):
        with self.connection() as db:
            r = db.execute(SELECT + "WHERE r.id=?", (rid,)).fetchone()
            if r is None:
                raise KeyError("研究版本不存在")
            predecessor = db.execute(
                """SELECT id FROM revisions WHERE instrument=? AND
                (as_of<? OR (as_of=? AND seq<?)) ORDER BY as_of DESC,seq DESC LIMIT 1""",
                (r["instrument"], r["as_of"], r["as_of"], r["seq"]),
            ).fetchone()
            return {
                **expose(r),
                "chronological_previous": predecessor["id"] if predecessor else None,
                "origin": json.loads(r["origin"]),
                "actor": r["actor"],
                "publication": r["publication"],
                "previous": r["previous"],
            }

    def report(self, identifier):
        with self.connection() as db:
            r = db.execute(
                "SELECT id,title,html FROM reports WHERE id=?", (identifier,)
            ).fetchone()
            if r is None:
                raise KeyError("报告不存在")
            return {
                "id": r["id"],
                "title": r["title"],
                "html": zlib.decompress(r["html"]).decode(),
            }

    def feed(self, *, after=0, limit=96, library=None, until=None, last=None):
        """Bound a pull to the observed head. A stale database requires a fresh copy."""
        if type(limit) is not int or not 1 <= limit <= 128:
            raise ValueError("分页数量无效")
        with self.connection() as db:
            current = db.execute("SELECT id FROM library").fetchone()[0]
            head = db.execute("SELECT coalesce(max(seq),0) FROM revisions").fetchone()[
                0
            ]
            ceiling = head if until is None else until
            if (
                type(after) is not int
                or type(ceiling) is not int
                or not 0 <= after <= ceiling <= head
                or library not in (None, current)
                or (
                    after
                    and (
                        library != current
                        or not db.execute(
                            "SELECT 1 FROM revisions WHERE seq=? AND id=?",
                            (after, last),
                        ).fetchone()
                    )
                )
            ):
                raise ValueError("同步游标已失效")
            rows = db.execute(
                SELECT + "WHERE r.seq>? AND r.seq<=? ORDER BY r.seq LIMIT ?",
                (after, ceiling, limit),
            )
            data = [expose(row) for row in rows]
            cursor = data[-1]["seq"] if data else after
            return {
                "library": current,
                "head": ceiling,
                "cursor": cursor,
                "more": cursor < ceiling,
                "revisions": data,
            }

    def audit(self):
        with self.connection() as db:
            return [
                dict(r)
                for r in db.execute("SELECT * FROM publications ORDER BY rowid DESC")
            ]

    def verify(self):
        """Check not only SQLite, but report integrity, links, and recorded batch seals."""
        with self.connection() as db:
            if (
                db.execute("PRAGMA integrity_check").fetchone()[0] != "ok"
                or db.execute("PRAGMA foreign_key_check").fetchone()
            ):
                raise ValueError("研究库完整性检查失败")

            def num(table):
                return db.execute("SELECT count(*) FROM " + table).fetchone()[0]

            library = db.execute("SELECT id FROM library").fetchone()[0]
            for row in db.execute("SELECT * FROM reports"):
                raw = zlib.decompress(row["content"])
                if (
                    len(raw) != row["size"]
                    or hashlib.sha256(raw).hexdigest() != row["id"]
                ):
                    raise ValueError("原始报告摘要校验失败")
                zlib.decompress(row["html"]).decode()
            head = 0
            for batch in db.execute("SELECT * FROM publications ORDER BY rowid"):
                seals = []
                for row in db.execute(
                    "SELECT * FROM revisions WHERE publication=? ORDER BY seq",
                    (batch["id"],),
                ):
                    original = json.loads(row["origin"])
                    rev = json.loads(row["payload"])
                    if row["seq"] != head + len(seals) + 1:
                        raise ValueError("同步版本序号不连续")
                    fingerprint = _fingerprint(rev, original)
                    if fingerprint != row["fingerprint"]:
                        raise ValueError("研究记录校验失败")
                    links = db.execute(
                        """SELECT report_id,anchor,source_path FROM report_links
                                WHERE revision_id=? ORDER BY position""",
                        (row["id"],),
                    )
                    wanted = [
                        (l["id"], l["anchor"], src["path"])
                        for l, src in zip(
                            rev["reports"], original["reports"], strict=True
                        )
                    ]
                    if [tuple(r) for r in links] != wanted:
                        raise ValueError("报告位置不一致")
                    seals.append((fingerprint, digest(original)))
                if (
                    len(seals) != batch["count"]
                    or digest([library, head, batch["actor"], seals]) != batch["plan"]
                ):
                    raise ValueError("发布批次校验失败")
                head += len(seals)
            dates = dict(
                db.execute(
                    "SELECT as_of,count(DISTINCT instrument) FROM revisions GROUP BY as_of ORDER BY as_of"
                )
            )
            return {
                "library": library,
                "instruments": num("instruments"),
                "revisions": head,
                "reports": num("reports"),
                "links": num("report_links"),
                "levels": num("target_levels"),
                "publications": num("publications"),
                "by_date": dates,
            }

    def backup(self, destination: Path):
        private_dir(destination.parent)
        fd = os.open(destination, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        os.close(fd)
        try:
            with self.connection() as db:
                copy = sqlite3.connect(destination)
                try:
                    db.backup(copy)
                finally:
                    copy.close()
            return Catalog(destination, readonly=True).verify()
        except BaseException:
            destination.unlink()
            raise
