"""Run on the private author host with /usr/bin/python3, cryptography and OpenSSL."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives.serialization import Encoding

TOOL = Path(__file__).resolve().parents[1] / "issue.py"


class CertificateTest(unittest.TestCase):
    def test_only_the_specific_ip_gets_a_server_certificate_and_the_issuer_key_is_never_saved(
        self,
    ):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / "test"
            command = [sys.executable, str(TOOL), "192.168.37.20", str(folder)]
            subprocess.run(command, check=True)
            self.assertEqual(
                {p.name for p in folder.iterdir()},
                {"server.key", "server.pem", "server.cer", "mobile.cer", "issuer.pem"},
            )
            self.assertEqual((folder / "server.key").stat().st_mode & 0o777, 0o600)
            self.assertEqual(folder.stat().st_mode & 0o777, 0o700)
            cert = x509.load_der_x509_certificate((folder / "server.cer").read_bytes())
            self.assertFalse(
                cert.extensions.get_extension_for_class(x509.BasicConstraints).value.ca
            )
            self.assertEqual(
                [
                    str(ip)
                    for ip in cert.extensions.get_extension_for_class(
                        x509.SubjectAlternativeName
                    ).value.get_values_for_type(x509.IPAddress)
                ],
                ["192.168.37.20"],
            )
            for ip, success in [("192.168.37.20", True), ("192.168.37.21", False)]:
                run = subprocess.run(
                    [
                        "openssl",
                        "verify",
                        "-x509_strict",
                        "-purpose",
                        "sslserver",
                        "-verify_ip",
                        ip,
                        "-CAfile",
                        "issuer.pem",
                        "server.pem",
                    ],
                    cwd=folder,
                    capture_output=True,
                    check=False,
                )
                self.assertEqual(run.returncode == 0, success, run.stderr)
            self.assertNotEqual(
                subprocess.run(command, capture_output=True, check=False).returncode, 0
            )
            self.assertEqual(
                (folder / "server.cer").read_bytes(), cert.public_bytes(Encoding.DER)
            )


if __name__ == "__main__":
    unittest.main()
