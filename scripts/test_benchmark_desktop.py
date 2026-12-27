"""Check that resource tests only touch a fresh, synthetic profile."""

import json
import os
import tempfile
import unittest
from pathlib import Path

if __package__:
    from . import benchmark_desktop as bench
else:
    import benchmark_desktop as bench


@unittest.skipUnless(os.environ.get("CHIME_TEST_BIN"), "needs a Chime CLI binary")
class DisposableProfileTest(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("CHIME_BENCH_VERRE_BIN"), "optional Verre CLI")
    def test_empty_official_peer_is_scoped_to_a_single_temporary_profile(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = Path(os.environ["CHIME_TEST_BIN"]).resolve()
            cli = Path(os.environ["CHIME_BENCH_VERRE_BIN"]).resolve()
            run = bench.prepare(binary, root / "new", "tray", None)
            grant = run.root / "profile/verre.session"
            with bench.fixture(run, bench.fixture_binary(), cli):
                self.assertEqual(grant.stat().st_mode & 0o777, 0o600)
                self.assertGreater(json.loads(grant.read_bytes())["port"], 0)
            self.assertFalse(grant.exists())
            self.assertFalse((run.root / "grant/verre.session").exists())

    def test_bad_artwork_cannot_be_counted_as_an_animated_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            sheet = root / "corrupt.webp"
            sheet.write_bytes(b"RIFF\x04\x00\x00\x00WEBP")
            binary = Path(os.environ["CHIME_TEST_BIN"]).resolve()
            run = bench.prepare(binary, root / "new", "animated", sheet)
            with self.assertRaisesRegex(RuntimeError, "Petdex"):
                bench.validate_sheet(run, bench.fixture_binary())

    def test_isolated_modes_only_full_has_a_single_disposable_rule(self):
        binary = Path(os.environ["CHIME_TEST_BIN"]).resolve()
        for mode in ["tray", "static", "animated", "full"]:
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                sheet = root / "an-example.webp"
                sheet.write_bytes(b"fixture, intentionally never rendered")
                target = root / "new"
                work = bench.prepare(binary, target, mode, sheet)
                data = json.loads((target / "profile/workspace.json").read_text())[
                    "data"
                ]
                prefs = data["preferences"]
                self.assertEqual(prefs["show_pet"], mode != "tray")
                self.assertEqual(
                    bool(prefs.get("pet_pack")), mode in {"animated", "full"}
                )
                self.assertFalse(prefs["notifications"] or prefs["quick_shortcut"])
                self.assertEqual(data["sync"], {"mode": "off"})
                self.assertEqual(
                    [r["code"] for r in data["alerts"]],
                    ["510300"] if mode == "full" else [],
                )
                self.assertNotIn("CHIME_DATA_DIR", work.env)
                self.assertNotIn("CHIME_SYNC_PATH", work.env)
                self.assertEqual(Path(work.env["HOME"]), target / "home")
                self.assertEqual(work.cli("price.list")["monitor"]["state"], "stopped")
                with self.assertRaises(FileExistsError):
                    bench.prepare(binary, target, mode, sheet)
