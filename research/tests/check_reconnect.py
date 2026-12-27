"""Run on Linux with python -m research.tests.check_reconnect.

Use a temporary loopback HTTPS server and a simulated interface replacement.
No network interfaces, VPNs, system units or existing databases are modified.
"""

import http.client
import json
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import contextmanager
from pathlib import Path

from research.access import Devices
from research.catalog import Catalog
from research.tests.test_catalog import example

# Only the OS-reported adapter identity changes. All network IO is real.
START = """
import socket, sys
from pathlib import Path
from research.__main__ import main
replacement = Path(sys.argv.pop(1))
resolve = socket.if_nametoindex
socket.if_nametoindex = lambda name: resolve(name) + int(replacement.exists())
sys.exit(main())
"""


@unittest.skipUnless(sys.platform.startswith("linux"), "Linux interface binding")
class ReconnectTest(unittest.TestCase):
    def test_replaced_tunnel_releases_stale_listener_and_preserves_reader(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            key, cert = root / "key.pem", root / "cert.pem"
            subprocess.run(
                [
                    "openssl",
                    "req",
                    "-new",
                    "-x509",
                    "-newkey",
                    "ec",
                    "-pkeyopt",
                    "ec_paramgen_curve:P-256",
                    "-nodes",
                    "-keyout",
                    key,
                    "-out",
                    cert,
                    "-days",
                    "1",
                    "-subj",
                    "/CN=Loopback",
                    "-addext",
                    "subjectAltName=IP:127.0.0.1",
                ],
                check=True,
                capture_output=True,
            )
            key.chmod(0o600)
            ctx = ssl.create_default_context(cafile=str(cert))
            lib = Catalog(root / "catalog.sqlite3")
            record, origin, docs = example()
            rows = [(record, origin)]
            plan = lib.publish(rows, docs, actor="tester")
            lib.publish(rows, docs, actor="tester", confirm=plan["plan"])
            devices = Devices(root / "access.sqlite3")
            cookie = devices.pair(devices.invite("test")["code"])["token"]
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                port = sock.getsockname()[1]
            replacement = root / "changed"

            @contextmanager
            def listener():
                args = [
                    sys.executable,
                    "-BEs",
                    "-c",
                    START,
                    replacement,
                    "--data",
                    root,
                    "serve",
                    "--bind",
                    "127.0.0.1",
                    "--port",
                    str(port),
                    "--interface",
                    "lo",
                    "--network",
                    "127.0.0.1/32",
                    "--cert",
                    cert,
                    "--key",
                    key,
                ]
                with subprocess.Popen(args) as child:
                    try:
                        for _ in range(100):
                            self.assertIsNone(child.poll(), "listener exited early")
                            client = http.client.HTTPSConnection(
                                "127.0.0.1", port, context=ctx, timeout=3
                            )
                            try:
                                client.request(
                                    "GET",
                                    "/api/sync",
                                    headers={
                                        "Cookie": "__Host-chime-research=" + cookie
                                    },
                                )
                                response = client.getresponse()
                                self.assertEqual(response.status, 200)
                                self.assertEqual(json.load(response)["head"], 1)
                                break
                            except ConnectionRefusedError:
                                time.sleep(0.05)
                            finally:
                                client.close()
                        else:
                            self.fail("timed out waiting for HTTPS")
                        yield child
                    finally:
                        if child.poll() is None:
                            child.terminate()
                            child.wait(timeout=12)

            with listener() as child:
                replacement.touch()
                try:
                    self.assertEqual(child.wait(timeout=42), 1)
                except subprocess.TimeoutExpired:
                    self.fail(
                        "stale listener remained active after interface replacement"
                    )
            # Repeat the service manager's Restart=on-failure with the same
            # listener address. A previously paired browser can still sync.
            with listener() as child:
                child.terminate()
                self.assertEqual(child.wait(timeout=12), 0)


if __name__ == "__main__":
    unittest.main()
