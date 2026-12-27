#!/usr/bin/env python3
"""Chime v2 stdio relay for a private account running Python 3.9+ on Linux.

SSH authenticates the account. Group names only partition that account's data.
The relay stores unencrypted revisions and never interprets task contents.
"""

import fcntl
import json
import os
import re
import signal
import sqlite3
import stat
import struct
import sys
import uuid
from pathlib import Path

FRAME = struct.Struct(">BI")
LIMIT = 32 * 1024 * 1024
APP = 0x43484D45
INVALID = "同步数据或版本不正确"
FORK = "设备同步记录不一致，已停止写入"
BUSY = "同一设备正在同步，请稍后重试"
MISMATCH = "同步组已绑定其他设备，请使用新的组名"


class Refused(Exception):
    """Only fixed, non-sensitive messages may be sent back to the desktop."""


def require(condition, message=INVALID):
    if not condition:
        raise Refused(message)


def encode(obj):
    return json.dumps(
        obj, allow_nan=False, sort_keys=True, separators=(",", ":"), ensure_ascii=False
    ).encode()


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


def parse(data):
    return json.loads(data.decode(), object_pairs_hook=unique, parse_constant=lambda _: require(False))


def device(key):
    require(isinstance(key, str) and key.strip() and len(key.encode()) <= 192)
    require(not re.search(r"[\0-\x1f\x7f-\x9f]", key))


def check_tip(tip):
    require(type(tip["seq"]) is int and 0 < tip["seq"] < 2**63)
    require(isinstance(tip["id"], str))
    uuid.UUID(tip["id"])


def check_request(req):
    require(isinstance(req, dict) and req.keys() == {"version", "room", "device", "heads", "batch"})
    require(type(req["version"]) is int and req["version"] == 2)
    require(re.fullmatch(r"[a-zA-Z0-9_-]{1,48}", req["room"]))
    device(req["device"])
    require(isinstance(req["heads"], dict) and isinstance(req["batch"], list))
    for key, tip in req["heads"].items():
        device(key)
        require(isinstance(tip, dict) and tip.keys() == {"seq", "id"})
        check_tip(tip)


def private(path, directory=False):
    s = path.lstat()
    require(s.st_uid == os.geteuid() and s.st_mode & 0o077 == 0)
    require(stat.S_ISDIR(s.st_mode) if directory else stat.S_ISREG(s.st_mode) and s.st_nlink == 1)


def lock(path, wait=False):
    fd = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    handle = os.fdopen(fd, "r+b")
    try:
        private(path)
        fcntl.flock(fd, fcntl.LOCK_EX | (0 if wait else fcntl.LOCK_NB))
    except BlockingIOError:
        handle.close()
        return None
    except Exception:
        handle.close()
        raise
    return handle


def check_version(db):
    require(db.execute("PRAGMA application_id").fetchone() == (APP,))
    require(db.execute("PRAGMA user_version").fetchone() == (2,))


def database(folder):
    path = folder / "relay.sqlite3"
    # Only initialization requires a separate lock. Each exchange below uses
    # one SQLite write transaction, including cursor updates and validation.
    with lock(folder / "init.lock", wait=True):
        fresh = not os.path.lexists(path)
        if not fresh:
            private(path)
        db = sqlite3.connect(path, isolation_level=None)
        try:
            if fresh:
                db.executescript(f"""
                    BEGIN IMMEDIATE;
                    PRAGMA application_id = {APP};
                    PRAGMA user_version = 2;
                    CREATE TABLE members(slot INTEGER PRIMARY KEY, device TEXT UNIQUE, seen BLOB);
                    CREATE TABLE streams(writer TEXT PRIMARY KEY);
                    CREATE TABLE events(writer TEXT, seq INTEGER, id TEXT UNIQUE, clock TEXT,
                                        body BLOB, PRIMARY KEY(writer, seq));
                    COMMIT;
                """)
            check_version(db)
            require(db.execute("PRAGMA quick_check").fetchall() == [("ok",)])
            return db
        except Exception:
            db.close()
            raise


def append(db, edit):
    require(isinstance(edit, dict) and edit.keys() == {"writer", "seq", "id", "clock", "prev", "delta"})
    writer, seq, clock = edit["writer"], edit["seq"], edit["clock"]
    device(writer)
    check_tip(edit)
    require(type(clock) is int and 0 < clock < 2**64 - 1 and isinstance(edit["delta"], dict))
    body = encode(edit)
    old = db.execute("SELECT body FROM events WHERE writer=? AND seq=?", (writer, seq)).fetchone()
    if old:
        require(old[0] == body, FORK)
        return
    tip = db.execute(
        "SELECT seq,id,clock FROM events WHERE writer=? ORDER BY seq DESC LIMIT 1", (writer,)
    ).fetchone()
    n, previous, last_clock = tip or (0, None, 0)
    require(seq == n + 1 and edit["prev"] == previous and clock > int(last_clock), FORK)
    if not tip:
        db.execute("INSERT INTO streams VALUES (?)", (writer,))
    db.execute("INSERT INTO events VALUES (?,?,?,?,?)", (writer, seq, edit["id"], str(clock), body))


def changes(db, seen):
    heads, batch = {}, []
    size = 0
    for (writer,) in db.execute("SELECT writer FROM streams ORDER BY writer"):
        seq, uid = db.execute(
            "SELECT seq,id FROM events WHERE writer=? ORDER BY seq DESC LIMIT 1", (writer,)
        ).fetchone()
        heads[writer] = {"seq": seq, "id": uid}
        tip = seen.get(writer)
        n = tip["seq"] if tip else 0
        # The first round trip can advertise a longer local stream. The client
        # checks our prefix and supplies the missing suffix in its next request.
        if 0 < n <= seq:
            row = db.execute("SELECT id FROM events WHERE writer=? AND seq=?", (writer, n)).fetchone()
            require(row == (tip["id"],), FORK)
        if n < seq:
            rows = db.execute(
                "SELECT body FROM events WHERE writer=? AND seq>? ORDER BY seq", (writer, n)
            )
            for (body,) in rows:
                size += len(body)
                require(size <= LIMIT, "单次同步数据超过 32 MiB")
                batch.append(parse(body))
    return heads, batch


class Session:
    def __init__(self):
        self.group = self.db = self.live = None

    def close(self):
        if self.db:
            self.db.close()
        if self.live:
            self.live.close()

    def exchange(self, req):
        check_request(req)
        group, key = req["room"], req["device"]
        if self.db is None:
            self.folder = Path.home() / ".local/share/chime/relay" / group
            self.folder.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
            private(self.folder.parent, directory=True)
            self.folder.mkdir(mode=0o700, exist_ok=True)
            private(self.folder, directory=True)
            self.db = database(self.folder)
            self.file = (self.folder / "relay.sqlite3").stat()
            self.group = group, key
        require(self.group == (group, key), MISMATCH)

        path = self.folder / "relay.sqlite3"
        private(path)
        require(os.path.samestat(path.stat(), self.file))
        with self.db as db:
            db.execute("BEGIN IMMEDIATE")
            check_version(db)
            members = list(db.execute("SELECT device,seen FROM members ORDER BY slot"))
            other = next(((name, seen) for name, seen in members if name != key), (None, None))
            slot = next((i for i, member in enumerate(members) if member[0] == key), len(members))
            require(slot < 2, MISMATCH)
            online = False
            if other[0]:
                probe = lock(self.folder / f"{1 - slot}.lock")
                if probe:
                    probe.close()
                else:
                    online = True
            for edit in req["batch"]:
                append(db, edit)
            heads, batch = changes(db, req["heads"])
            seen = encode(req["heads"])
            if slot == len(members):
                db.execute("INSERT INTO members VALUES (?,?,?)", (slot, key, seen))
            elif members[slot][1] != seen:
                db.execute("UPDATE members SET seen=? WHERE slot=?", (seen, slot))
            reply = encode(
                {
                    "version": 2,
                    "other": other[0],
                    "online": online,
                    "confirmed": other[1] == encode(heads),
                    "heads": heads,
                    "batch": batch,
                }
            )
            require(len(reply) <= LIMIT, "单次同步数据超过 32 MiB")
            # Hold the presence lock only after the first payload has passed
            # validation. A rejected join must leave its slot available.
            if not self.live:
                self.live = lock(self.folder / f"{slot}.lock")
                require(self.live, BUSY)
            return reply


def serve():
    os.umask(0o077)
    source, sink = sys.stdin.buffer, sys.stdout.buffer
    session = Session()
    sink.write(b"CHIME/2\n")
    sink.flush()
    try:
        while True:
            signal.alarm(300)
            header = source.read(FRAME.size)
            if len(header) != FRAME.size:
                return
            tag, size = FRAME.unpack(header)
            if tag or size > LIMIT:
                return
            raw = source.read(size)
            if len(raw) != size:
                return
            try:
                status, body = 0, session.exchange(parse(raw))
            except Refused as error:
                status, body = 1, str(error).encode()
            except (ValueError, TypeError, OverflowError, RecursionError, KeyError):
                status, body = 1, INVALID.encode()
            except (OSError, sqlite3.Error):
                status, body = 1, "无法读写同步记录，请检查文件和磁盘空间".encode()
            sink.write(FRAME.pack(status, len(body)))
            sink.write(body)
            sink.flush()
    finally:
        session.close()


if __name__ == "__main__":
    serve()
