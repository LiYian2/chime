"""Use real loopback HTTP and stdin, never the user's default Chime profile."""

import argparse
import http.client
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

if __package__:
    from . import chime_phone as phone
else:
    import chime_phone as phone


# An isolated executable echoes the JSON it received. Only the server builds
# the process arguments, so shell metacharacters in a title stay ordinary text.
ECHO = """
import json, sys
assert sys.argv[1:] == ["cli", "-"]
print(json.dumps({"ok":True, "result":json.load(sys.stdin)}))
"""


class PhoneTest(unittest.TestCase):
    def start(self, command=None, origin=None):
        self.server = phone.Gateway(
            0,
            command or [sys.executable, "-IBc", ECHO],
            {"/index.html": b"chime", "/sw.js": b"// worker"},
            origin,
        )
        self.addCleanup(self.server.server_close)
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()
        self.addCleanup(self.server.shutdown)
        self.port = self.server.server_port
        self.host = "127.0.0.1:" + str(self.port)
        self.headers = {
            "Content-Type": "application/json",
            "Authorization": "Bearer " + self.server.token,
            "Origin": "http://" + self.host,
            "Sec-Fetch-Site": "same-origin",
        }

    def call(self, body=None, *, status=200, path="/api", method="POST", headers=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            if isinstance(body, dict):
                body = json.dumps(body).encode()
            c.request(method, path, body, self.headers if headers is None else headers)
            r = c.getresponse()
            data = r.read()
            self.assertEqual(r.status, status, data)
            self.assertIsNone(r.getheader("Access-Control-Allow-Origin"))
            self.assertEqual(r.getheader("X-Content-Type-Options"), "nosniff")
            if method == "GET" and status == 200:
                self.assertIn("frame-ancestors 'none'", r.getheader("Content-Security-Policy"))
                return data
            self.assertEqual(r.getheader("Cache-Control"), "no-store")
            reply = json.loads(data)
            if status != 200:
                self.assertIs(reply["ok"], False)
                self.assertNotIn(self.server.token.encode(), data)
            return reply
        finally:
            c.close()

    def test_only_approved_actions_reach_the_cli_with_server_chosen_actor(self):
        self.start()
        self.assertEqual(self.server.server_address[0], "127.0.0.1")
        self.assertGreaterEqual(len(self.server.token), 40)
        for action, params in (
            ("todo.list", {"is_completed": False}),
            ("todo.get", {"id": "book"}),
            ("price.list", {"code": "510300"}),
            ("reminder.list", {}),
        ):
            request = {"action": action, "params": params}
            self.assertEqual(self.call(request)["result"], request)
        for action, params in (
            ("todo.add", {"title": "论文 $(date)\n; --help", "deadline_ms": None}),
            ("progress.add", {"todo_id": "book", "position": "p. 12"}),
            ("reminder.add", {"title": "喝水", "due_ms": 1900000000000}),
            ("reminder.update", {"id": "alarm", "due_ms": 1900000000000}),
            ("reminder.ack", {"occurrence_id": "alarm-1"}),
            ("reminder.snooze", {"occurrence_id": "alarm-1", "until_ms": 1900000000000}),
            ("price.ack", {"id": "target", "expected_triggered_at_ms": 123}),
        ):
            request = {"action": action, "params": params, "request_id": "abc", "if_version": "v2"}
            self.assertEqual(self.call(request)["result"], dict(request, actor="mobile"))

    def test_rejects_missing_token_other_origins_and_wrong_host(self):
        self.start()
        body = {"action": "todo.list"}
        for h in [
            {k: v for k, v in self.headers.items() if k != "Authorization"},
            dict(self.headers, Authorization="Bearer other"),
        ]:
            self.call(body, status=401, headers=h)
        for h in [
            {"Host": "other.example"},
            {"Host": "localhost:1"},
            {"Origin": "https://other.example"},
            {"Origin": "null"},
            {"Sec-Fetch-Site": "same-site"},
            {"Sec-Fetch-Site": "cross-site"},
        ]:
            self.call(body, status=403, headers={**self.headers, **h})
        self.call(body, headers={k: v for k, v in self.headers.items() if k != "Origin"})
        self.call(body, path="/api?token=oops", status=404)
        self.call(body, method="OPTIONS", status=501)

    def test_duplicate_headers_and_previous_session_code_are_rejected(self):
        self.start()
        old = self.server.token
        self.start()
        self.call(
            {"action": "todo.list"},
            status=401,
            headers=dict(self.headers, Authorization="Bearer " + old),
        )
        for name, status in [
            ("Host", 403),
            ("Authorization", 401),
            ("Origin", 403),
            ("Content-Length", 400),
            ("Content-Type", 415),
        ]:
            c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
            try:
                c.putrequest("POST", "/api", skip_host=True)
                headers = {**self.headers, "Host": self.host, "Content-Length": "2"}
                for key, value in headers.items():
                    c.putheader(key, value)
                c.putheader(name, headers[name])
                c.endheaders(b"{}")
                response = c.getresponse()
                self.assertEqual(response.status, status)
                self.assertFalse(json.loads(response.read())["ok"])
            finally:
                c.close()

    def test_private_proxy_must_preserve_the_exact_named_origin(self):
        self.start(origin="https://chime.example:9443")
        body = {"action": "price.list"}
        headers = dict(self.headers, Host="chime.example:9443", Origin="https://chime.example:9443")
        self.call(body, headers=headers)
        for origin in [
            "http://chime.example:9443",
            "https://chime.example",
            "http://" + self.host,
            "https://other.chime.example:9443",
        ]:
            self.call(body, status=403, headers=dict(headers, Origin=origin))
        self.assertEqual(phone.proxy_origin("https://Chime.example:443/"), "https://chime.example")
        for origin in [
            "http://chime.example",
            "https://*.example",
            "https://a@example",
            "https://example:0",
            "https://example:65536",
            "https://example/path",
            "https://evil?query",
            "https://example\n",
            "https://a:123#frag",
        ]:
            with self.assertRaises(argparse.ArgumentTypeError):
                phone.proxy_origin(origin)

    def test_assets_load_from_either_package_without_serving_unlisted_files(self):
        with tempfile.TemporaryDirectory() as d:
            base = Path(d)
            root = base / "mobile"
            root.mkdir()
            for route in phone.ASSETS:
                (root / route[1:]).write_bytes(b"asset")
            (root / "secret").write_bytes(b"not for client")
            for location in [base, base / "scripts"]:
                self.assertEqual(phone.read_assets(location), dict.fromkeys(phone.ASSETS, b"asset"))
            (root / "app.js").unlink()
            (root / "app.js").symlink_to(root / "secret")
            with self.assertRaises(OSError):
                phone.read_assets(base)

    def test_only_explicit_static_files_are_served(self):
        self.start()
        for route in ["/", "/index.html"]:
            self.assertEqual(self.call(method="GET", path=route, headers={}), b"chime")
        for route in [
            "/../scripts/chime_phone.py",
            "/%2e%2e/workspace.json",
            "/app.js?token=bad",
            "/workspace.json",
            "/api",
            "/other",
            "/sw.js/..",
        ]:
            self.call(method="GET", path=route, headers={}, status=404)

    def test_disallowed_actions_duplicate_keys_and_invalid_types_do_not_reach_cli(self):
        self.start()
        for body in [
            b'{"action":"todo.list","action":"price.list"}',
            b'{"action":"todo.get","params":{"id":"one","id":"two"}}',
            b'{"action":"todo.add","request_id":"1","params":{"deadline_ms":NaN}}',
            b"\xff",
            b"[]",
            b"null",
            b'{"action":[]}',
            b'{"action":"cli help"}',
            {"action": "todo.add", "params": {"title": "missing-key"}},
            {"action": "progress.add", "params": {}, "request_id": " "},
            {"action": "reminder.list", "params": {"include_history": False}},
            {"action": "todo.get", "params": {"id": "old", "include_deleted": True}},
            {"action": "todo.list", "params": {"is_completed": 0}},
            {"action": "todo.list", "request_id": "allow"},
            {"action": "price.list", "params": {"code": ["510300"]}},
            {"action": "price.list", "actor": "other"},
            {"action": "todo.add", "actor": "other", "request_id": "allow"},
            {"action": "todo.add", "request_id": "allow", "params": {"deadline_ms": True}},
            {"action": "reminder.list", "params": None},
            {"action": "todo.delete", "params": {"id": "a"}, "request_id": "remove"},
            {"action": "audit.list"},
            {"action": "price.update", "request_id": "edit"},
            {"action": "todo.list", "--data-dir": "/tmp/other"},
        ]:
            self.call(body, status=400)

    def test_limits_and_errors_do_not_echo_paths(self):
        self.start([sys.executable, "-IBc", "raise ValueError('private-path')"])
        self.call(b" " * (phone.MAX_REQUEST + 1), status=413)
        self.call(b"{}", headers={**self.headers, "Content-Type": "text/plain"}, status=415)
        self.call(b"{}", headers={**self.headers, "Transfer-Encoding": "chunked"}, status=400)
        result = self.call({"action": "todo.list"}, status=502)
        self.assertEqual(result["error"]["code"], "unconfirmed")
        self.assertNotIn("private-path", str(result))

    @unittest.skipUnless(
        os.environ.get("CHIME_TEST_BIN"), "set CHIME_TEST_BIN for a real desktop test"
    )
    def test_real_cli_stable_retries_and_audit(self):
        workspace = tempfile.TemporaryDirectory()
        self.addCleanup(workspace.cleanup)
        command = [os.environ["CHIME_TEST_BIN"], "--data-dir", workspace.name]
        self.start(command)
        request = {
            "action": "todo.add",
            "params": {"title": "读论文"},
            "request_id": "read-1",
        }
        first = self.call(request)
        self.assertTrue(first["changed"])
        second = self.call(request)
        self.assertEqual(second["audit_id"], first["audit_id"])
        self.assertTrue(second["replayed"])
        progress = {
            "action": "progress.add",
            "params": {"todo_id": first["result"]["id"], "position": "p. 9"},
            "request_id": "read-2",
            "if_version": first["version"],
        }
        self.assertTrue(self.call(progress)["changed"])
        self.assertEqual(
            self.call(dict(progress, request_id="read-3"))["error"]["code"], "version_conflict"
        )
        logs = subprocess.check_output(
            command + ["cli", "audit.list", '{"actor":"mobile"}'], timeout=6
        )
        audit = json.loads(logs)["result"]
        self.assertEqual([r["request_id"] for r in audit], ["read-2", "read-1"])
        self.assertTrue(all(row["actor"] == "mobile" for row in audit))


if __name__ == "__main__":
    unittest.main()
