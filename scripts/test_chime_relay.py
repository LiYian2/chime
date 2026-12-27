"""Use two real pipes and a disposable HOME. No external host is involved."""

import json
import os
import sqlite3
import struct
import subprocess
import sys
import tempfile
import unittest
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

PROGRAM = [sys.executable, "-IB", str(Path(__file__).with_name("chime_relay.py"))]


def revision(writer, prev=None, clock=1):
    return {
        "writer": writer,
        "seq": 1 if prev is None else prev["seq"] + 1,
        "id": str(uuid.uuid4()),
        "prev": prev and prev["id"],
        "clock": clock,
        "delta": {"tasks": {"edits": [], "entries": []}},
    }


def cursor(*changes):
    return {e["writer"]: {"seq": e["seq"], "id": e["id"]} for e in changes}


def request(device="a", heads=None, batch=(), room="trial-1"):
    return {"version": 2, "room": room, "device": device, "heads": heads or {}, "batch": batch}


class RelayTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.env = dict(os.environ, HOME=directory.name)
        self.room = Path(directory.name, ".local/share/chime/relay/trial-1")

    def client(self):
        p = subprocess.Popen(
            PROGRAM, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=self.env
        )
        self.addCleanup(self.close, p)
        self.assertEqual(p.stdout.read(8), b"CHIME/2\n")
        return p

    def close(self, p):
        if not p.stdin.closed:
            p.stdin.close()
            p.wait(timeout=5)
            p.stdout.close()
            errors = p.stderr.read()
            p.stderr.close()
            self.assertEqual(errors, b"")
            self.assertEqual(p.returncode, 0)

    def call(self, p, message, error=False):
        payload = message if isinstance(message, bytes) else json.dumps(message).encode()
        p.stdin.write(struct.pack(">BI", 0, len(payload)) + payload)
        p.stdin.flush()
        kind, size = struct.unpack(">BI", p.stdout.read(5))
        data = p.stdout.read(size)
        self.assertEqual(kind, int(error), data)
        if error:
            self.assertGreater(size, 0)
            self.assertLessEqual(size, 4096)
            self.assertNotIn("private", data.decode())
            return
        reply = json.loads(data)
        self.assertEqual(set(reply), {"version", "online", "other", "confirmed", "heads", "batch"})
        self.assertEqual(reply["version"], 2)
        return reply

    def test_initial_late_join_bidirectional_and_peer_presence(self):
        a = self.client()
        first = self.call(a, request())
        self.assertIsNone(first["other"])
        self.assertFalse(first["confirmed"])
        self.assertFalse(first["online"])
        one = revision("a")
        self.assertEqual(self.call(a, request("a", cursor(one), [one]))["batch"], [])
        self.close(a)

        b = self.client()
        joined = self.call(b, request("b"))
        self.assertEqual(joined["batch"], [one])
        self.assertEqual(joined["heads"], cursor(one))
        self.assertEqual(joined["other"], "a")
        self.assertTrue(joined["confirmed"])
        self.assertFalse(joined["online"])
        two = revision("b", clock=2)
        both = cursor(one, two)
        self.assertFalse(self.call(b, request("b", both, [two]))["confirmed"])

        a = self.client()
        last = self.call(a, request("a", cursor(one)))
        self.assertEqual(last["batch"], [two])
        self.assertTrue(last["online"])
        self.assertEqual(last["other"], "b")
        self.assertTrue(self.call(a, request("a", both))["confirmed"])
        self.assertTrue(self.call(b, request("b", both))["confirmed"])
        self.close(a)
        self.assertFalse(self.call(b, request("b", both))["online"])

    def test_simultaneous_sessions_exclude_duplicate_ids_and_the_third_member(self):
        a, duplicate, b, c = self.client(), self.client(), self.client(), self.client()
        self.call(a, request())
        self.call(duplicate, request(), error=True)
        self.call(b, request("b"))
        self.call(c, request("private"), error=True)
        self.call(a, request("b"), error=True)
        self.call(a, request(room="other"), error=True)
        self.close(a)
        self.assertTrue(self.call(duplicate, request())["online"])
        self.close(b)
        self.call(c, request("private"), error=True)

    def test_repeated_writes_and_idle_polls_leave_history_unchanged(self):
        p = self.client()
        first = revision("old")
        later = revision("old", first, clock=2**64 - 2)
        own = revision("a", clock=2)
        both = cursor(later, own)
        update = request("a", both, [first, later, own])
        self.call(p, update)
        db = self.room / "relay.sqlite3"
        stamp = db.stat().st_mtime_ns
        self.assertEqual(db.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.room.stat().st_mode & 0o777, 0o700)
        self.assertEqual(self.call(p, update)["batch"], [])
        for _ in range(3):
            self.assertEqual(self.call(p, request("a", both))["batch"], [])
        self.assertEqual(db.stat().st_mtime_ns, stamp)
        self.assertEqual(self.call(p, request("a", cursor(first, own)))["batch"], [later])
        self.assertEqual(self.call(p, request())["batch"], [own, first, later])

    def test_bad_histories_are_rejected_atomically_and_first_good_request_still_works(self):
        p = self.client()
        first, new = revision("a"), revision("old")
        self.call(p, request("a", cursor(first), [first]))
        second = revision("a", first, clock=2)
        for bad in [
            dict(first, delta={"private": 10}),
            dict(second, prev=None),
            dict(second, seq=3),
            dict(second, clock=1),
            dict(second, seq=True),
            dict(second, clock=2**64 - 1),
            dict(second, id=first["id"]),
            dict(second, private=True),
            dict(second, id="private"),
        ]:
            with self.subTest(edit=bad):
                self.call(p, request("a", cursor(second, new), [new, bad]), error=True)
                self.assertEqual(self.call(p, request())["batch"], [first])
        self.call(p, request("a", cursor(revision("a")), [new]), error=True)
        self.assertEqual(self.call(p, request())["batch"], [first])
        self.call(p, request("a", cursor(second), [second]))
        self.assertEqual(self.call(p, request())["batch"], [first, second])

    def test_invalid_first_payload_does_not_reserve_an_empty_group(self):
        bad, good = self.client(), self.client()
        self.call(bad, request("private", {}, [dict(revision("private"), seq=2)]), error=True)
        self.assertIsNone(self.call(good, request())["other"])

    def test_invalid_requests_do_not_create_or_escape_a_group(self):
        p = self.client()
        malformed = [
            b"{",
            b"\xff",
            b"[]",
            b'{"version":"private","version":2}',
            request(room="../private"),
            request(room="a" * 49),
            request(room="名"),
            request(device="private\0"),
            request(device="x" * 193),
            request(device=" "),
            dict(request(), version=3),
            dict(request(), private=True),
            request(heads={"a": {}}),
            dict(request(), batch={}),
            dict(request(), device=[]),
        ]
        for raw in malformed:
            with self.subTest(request=raw):
                self.call(p, raw, error=True)
        self.assertFalse(self.room.exists())
        self.assertIsNone(self.call(p, request())["other"])

    def test_corrupt_files_and_unknown_database_versions_are_never_replaced(self):
        db = self.room / "relay.sqlite3"
        first = revision("a")
        a = self.client()
        self.call(a, request("a", cursor(first), [first]))
        self.close(a)
        conn = sqlite3.connect(db)
        conn.execute("PRAGMA user_version=3")
        conn.close()
        for bad in [db.read_bytes(), b"not a database", b""]:
            with self.subTest(length=len(bad)):
                db.write_bytes(bad)
                p = self.client()
                self.call(p, request(), error=True)
                self.close(p)
                self.assertEqual(db.read_bytes(), bad)

    def test_active_session_stops_writing_after_schema_version_changes(self):
        p = self.client()
        self.call(p, request())
        path = self.room / "relay.sqlite3"
        db = sqlite3.connect(path)
        db.execute("PRAGMA user_version=3")
        db.close()
        before = path.read_bytes()
        event = revision("a")
        self.call(p, request("a", cursor(event), [event]), error=True)
        self.assertEqual(path.read_bytes(), before)

    def test_unknown_oversize_or_truncated_frame_never_creates_a_group(self):
        for content in [
            b"\0\0",
            struct.pack(">BI", 2, 0),
            struct.pack(">BI", 0, 32 * 1024 * 1024 + 1),
            struct.pack(">BI", 0, 30) + b"private",
        ]:
            with self.subTest(frame=content):
                child = subprocess.run(
                    PROGRAM, input=content, capture_output=True, env=self.env, timeout=5, check=True
                )
                self.assertEqual(child.stdout, b"CHIME/2\n")
                self.assertEqual(child.stderr, b"")
                self.assertFalse(self.room.exists())

    def test_parallel_first_writes_are_serialized_without_losing_either_stream(self):
        a, b = self.client(), self.client()
        first, second = revision("a"), revision("b")
        with ThreadPoolExecutor(max_workers=2) as pool:
            parallel = [
                pool.submit(self.call, p, request(change["writer"], cursor(change), [change]))
                for p, change in ((a, first), (b, second))
            ]
            for outcome in parallel:
                outcome.result(timeout=10)
        self.assertEqual(self.call(a, request("a", cursor(first)))["batch"], [second])
        self.assertEqual(self.call(b, request("b", cursor(second)))["batch"], [first])
        self.assertTrue(self.call(a, request("a", cursor(first, second)))["online"])

    def test_relay_root_symlink_is_rejected_before_creating_a_group(self):
        root = self.room.parent
        redirected = Path(self.env["HOME"], "other")
        redirected.mkdir(mode=0o700)
        root.parent.mkdir(parents=True)
        root.symlink_to(redirected, target_is_directory=True)
        self.call(self.client(), request(), error=True)
        self.assertEqual(list(redirected.iterdir()), [])

    def test_new_connection_rejects_other_users_read_permissions(self):
        p = self.client()
        self.call(p, request())
        self.close(p)
        db = self.room / "relay.sqlite3"
        db.chmod(0o644)
        raw = db.read_bytes()
        self.call(self.client(), request("b"), error=True)
        self.assertEqual(raw, db.read_bytes())
