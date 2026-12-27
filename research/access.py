"""Single-use invitations and independently revocable browser credentials."""

from __future__ import annotations

import hashlib
import re
import secrets
import time
from contextlib import contextmanager
from pathlib import Path
from uuid import uuid4

from .storage import Store

PAIR_SECONDS = 15 * 60
SESSION_SECONDS = 180 * 86400
ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"
SCHEMA = """
CREATE TABLE devices (
    device TEXT PRIMARY KEY, label TEXT NOT NULL, created INTEGER NOT NULL,
    code TEXT UNIQUE, paired INTEGER, token TEXT UNIQUE, expires INTEGER NOT NULL,
    revoked INTEGER
) STRICT;
CREATE TABLE audit (
    id INTEGER PRIMARY KEY, device TEXT NOT NULL REFERENCES devices(device),
    event TEXT NOT NULL, at INTEGER NOT NULL
) STRICT;
"""


def _hash(value):
    return hashlib.sha256(value.encode("ascii")).hexdigest()


def _time(now):
    return int(time.time()) if now is None else now


class Devices(Store):
    def __init__(self, path: Path, *, readonly=False):
        super().__init__(path, readonly=readonly, schema=SCHEMA, app_id=0x43524131)

    def invite(self, label, *, now=None):
        when = _time(now)
        if (
            not isinstance(label, str)
            or not label.strip()
            or not label.isprintable()
            or len(label) > 60
        ):
            raise ValueError("请给设备取一个简短的名称")
        code = "".join(secrets.choice(ALPHABET) for _ in range(16))
        device = str(uuid4())
        expires = when + PAIR_SECONDS
        with self.connection(write=True) as db:
            db.execute(
                "INSERT INTO devices(device,label,created,code,expires) VALUES(?,?,?,?,?)",
                (device, label.strip(), when, _hash(code), expires),
            )
            db.execute(
                "INSERT INTO audit(device,event,at) VALUES(?,'invite',?)",
                (device, when),
            )
        return {
            "device": device,
            "code": "-".join(code[i : i + 4] for i in range(0, 16, 4)),
            "expires": expires,
        }

    def pair(self, code, *, now=None):
        when = _time(now)
        if not isinstance(code, str) or len(code) > 48 or not code.isascii():
            return None
        code = code.upper().replace(" ", "").replace("-", "")
        if not re.fullmatch(f"[{ALPHABET}]{{16}}", code):
            return None
        token = secrets.token_urlsafe(32)
        with self.connection(write=True) as db:
            row = db.execute(
                """UPDATE devices SET code=NULL,paired=?,token=?,expires=?
                      WHERE code=? AND revoked IS NULL AND expires>? AND created<=?
                      RETURNING device,label""",
                (when, _hash(token), when + SESSION_SECONDS, _hash(code), when, when),
            ).fetchone()
            if not row:
                return None
            db.execute(
                "INSERT INTO audit(device,event,at) VALUES(?,'pair',?)",
                (row["device"], when),
            )
        return dict(row, token=token)

    def authenticate(self, token, *, now=None):
        with self.reader(token, now=now) as who:
            return who

    @contextmanager
    def reader(self, token, *, now=None, hold=False):
        if not isinstance(token, str) or not re.fullmatch("[a-zA-Z0-9_-]{43}", token):
            yield None
            return
        when = _time(now)
        with self.connection() as db:
            if hold and db.execute("PRAGMA journal_mode").fetchone()[0] != "delete":
                raise ValueError("新增确认需要可锁定的设备表")
            row = db.execute(
                """SELECT device,label,expires FROM devices WHERE token=? AND expires>? AND paired<=?
                           AND revoked IS NULL""",
                (_hash(token), when, when),
            ).fetchone()
            if row is None or hold:
                yield dict(row) if row else None
            else:
                yield {"device": row["device"], "label": row["label"]}

    def revoke(self, device, *, actor="host", now=None):
        when = _time(now)
        with self.connection(write=True) as db:
            changed = db.execute(
                """UPDATE devices SET revoked=?,token=NULL,code=NULL
                               WHERE device=? AND revoked IS NULL""",
                (when, device),
            )
            if changed.rowcount != 1:
                return False
            event = "logout" if actor == "device" else "revoke"
            db.execute(
                "INSERT INTO audit(device,event,at) VALUES(?,?,?)",
                (device, event, when),
            )
            return True

    def list(self, *, now=None):
        with self.connection() as db:
            rows = db.execute(
                """SELECT device,label,created,paired,expires,revoked,
                CASE WHEN revoked IS NOT NULL THEN 'revoked' WHEN expires<=? THEN 'expired'
                     WHEN paired IS NULL THEN 'pending' ELSE 'active' END state
                FROM devices ORDER BY rowid""",
                (_time(now),),
            )
            return [dict(r) for r in rows]

    def events(self):
        with self.connection() as db:
            return [dict(r) for r in db.execute("SELECT * FROM audit ORDER BY id")]
