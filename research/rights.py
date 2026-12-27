"""Per-session, host-managed add rights. The HTTPS service cannot write this store."""

import time
from contextlib import contextmanager

from .access import _hash
from .storage import Store, utc_now

SCHEMA = """
CREATE TABLE events (
    id INTEGER PRIMARY KEY, device TEXT NOT NULL, identity TEXT NOT NULL,
    event TEXT NOT NULL CHECK(event IN ('grant','revoke')), at TEXT NOT NULL
) STRICT;
CREATE INDEX by_device ON events(device, id DESC);
"""


def _current(db, device, identity):
    row = db.execute(
        "SELECT * FROM events WHERE device=? ORDER BY id DESC LIMIT 1", (device,)
    ).fetchone()
    if row and row["identity"] == identity and row["event"] == "grant":
        return row["id"]
    return None


class Rights(Store):
    def __init__(self, path, *, readonly=False):
        super().__init__(path, readonly=readonly, schema=SCHEMA, app_id=0x43524731)

    def devices(self, access):
        with access.connection() as auth, self.connection() as db:
            now = int(time.time())
            return [
                {
                    "device": row["device"],
                    "label": row["label"],
                    "can_add": bool(_current(db, row["device"], row["token"])),
                }
                for row in auth.execute(
                    """SELECT device, label, token FROM devices
                    WHERE token IS NOT NULL AND revoked IS NULL AND paired<=? AND expires>?
                    ORDER BY rowid""",
                    (now, now),
                )
            ]

    def change(self, access, device, *, grant):
        with access.connection() as auth, self.connection(write=True) as db:
            now = int(time.time())
            row = auth.execute(
                """SELECT token FROM devices WHERE device=? AND token IS NOT NULL
                   AND revoked IS NULL AND paired<=? AND expires>?""",
                (device, now, now),
            ).fetchone()
            if not row:
                raise ValueError("请从已配对且有效的设备中选择完整 ID")
            current = _current(db, device, row["token"])
            if bool(current) != grant:
                db.execute(
                    "INSERT INTO events(device,identity,event,at) VALUES(?,?,?,?)",
                    (device, row["token"], "grant" if grant else "revoke", utc_now()),
                )
        return {"device": device, "can_add": grant, "changed": bool(current) != grant}

    @contextmanager
    def permit(self, device, token):
        # Keep this snapshot through the CLI transaction. A fresh grant
        # must never re-enable a confirmation issued under a previous grant.
        with self.connection() as db:
            if db.execute("PRAGMA journal_mode").fetchone()[0] != "delete":
                raise ValueError("新增确认需要可锁定的授权表")
            event = _current(db, device, _hash(token))
            yield f"{device}.{event}" if event else None

    def events(self):
        with self.connection() as db:
            return [
                dict(row)
                for row in db.execute(
                    "SELECT id,device,event,at FROM events ORDER BY id"
                )
            ]
