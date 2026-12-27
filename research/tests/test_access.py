import hashlib
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from research.access import PAIR_SECONDS, SESSION_SECONDS, Devices


class DeviceTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "access.sqlite3"
        self.store = Devices(self.path)

    def test_only_one_device_can_redeem_a_code_and_secrets_never_reappear(self):
        invite = self.store.invite("手机", now=123)
        code = invite["code"]
        self.assertRegex(code, r"^[A-Z2-9]{4}(-[A-Z2-9]{4}){3}$")
        with ThreadPoolExecutor(4) as pool:
            results = list(
                pool.map(
                    lambda _: Devices(self.path).pair(
                        code.lower().replace("-", ""), now=125
                    ),
                    range(4),
                )
            )
        self.assertEqual(results.count(None), 3)
        one = next(x for x in results if x)
        who = {"device": invite["device"], "label": "手机"}
        self.assertEqual(self.store.authenticate(one["token"], now=126), who)
        self.assertIsNone(self.store.authenticate("guess", now=126))
        self.assertEqual(self.store.list(now=127)[0]["state"], "active")
        for value in [code, code.replace("-", ""), one["token"]]:
            self.assertNotIn(value.encode(), self.path.read_bytes())
            self.assertNotIn(value, str(self.store.list(now=126)))
            self.assertNotIn(value, str(self.store.events()))
        self.assertIn(
            hashlib.sha256(one["token"].encode()).hexdigest().encode(),
            self.path.read_bytes(),
        )

    def test_expired_revoked_and_signed_out_devices_do_not_affect_other_readers(self):
        a = self.store.invite("手机", now=10)
        b = self.store.invite("Mac", now=11)
        c = self.store.invite("过期", now=11)
        s = self.store.pair(a["code"], now=12)
        t = self.store.pair(b["code"], now=15)
        self.assertIsNone(self.store.pair(c["code"], now=11 + PAIR_SECONDS))
        self.assertTrue(self.store.revoke(a["device"], now=1100))
        self.assertFalse(self.store.revoke(a["device"], now=1101))
        self.assertIsNone(self.store.authenticate(s["token"], now=1101))
        self.assertIsNone(self.store.authenticate(t["token"], now=15 + SESSION_SECONDS))
        self.assertEqual(
            self.store.authenticate(t["token"], now=15 + SESSION_SECONDS - 1)["label"],
            "Mac",
        )
        self.assertTrue(
            self.store.revoke(b["device"], actor="device", now=15 + SESSION_SECONDS - 1)
        )
        self.assertEqual(
            [e["event"] for e in self.store.events()],
            ["invite"] * 3 + ["pair", "pair", "revoke", "logout"],
        )
        self.assertEqual(
            [r["state"] for r in self.store.list(now=15 + SESSION_SECONDS)],
            ["revoked", "revoked", "expired"],
        )
