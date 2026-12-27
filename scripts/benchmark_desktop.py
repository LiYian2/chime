"""Reproduce the macOS tray, pet and optional quote + Verre measurements.

Uses disposable profiles, no clipboard history or sync. Only --live-quotes
requests public quotes (510300), paired with a loopback Verre peer. Supply
--verre to start a trusted, adapter-free Verre CLI with a blank temporary HOME.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SAMPLER = ROOT / "scripts/measure_process.py"


@dataclass(frozen=True)
class Work:
    binary: Path
    root: Path
    env: dict

    @property
    def command(self):
        return [self.binary, "--data-dir", self.root / "profile"]

    def cli(self, *args):
        result = subprocess.run(
            [*self.command, "cli", *args],
            cwd=self.root,
            env=self.env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=20,
            check=True,
        )
        return json.loads(result.stdout)


def prepare(binary, root, mode, sheet):
    root.mkdir(mode=0o700)
    home = root / "home"
    home.mkdir(mode=0o700)
    env = {k: v for k, v in os.environ.items() if not k.startswith("CHIME_")}
    env["HOME"] = str(home)
    env["XDG_DATA_HOME"] = str(home / ".local/share")
    work = Work(binary, root, env)
    if mode == "full":
        rule = {"direction": "buy_below", "target_price": 0.001, "code": "510300"}
        work.cli("price.add", json.dumps(rule), "--actor", "resource-test")
    else:
        work.cli("todo.list")
    path = root / "profile/workspace.json"
    doc = json.loads(path.read_text())
    prefs = doc["data"]["preferences"]
    prefs["show_pet"] = mode != "tray"
    prefs["brief"]["morning"] = prefs["brief"]["close"] = False
    if mode in {"animated", "full"}:
        folder = home / ".petdex/pets/benchmark"
        folder.mkdir(parents=True)
        (folder / "pet.json").write_text('{"id":"benchmark"}')
        shutil.copyfile(sheet, folder / "spritesheet.webp")
        prefs["pet_pack"] = "benchmark"
    path.write_text(json.dumps(doc))
    return work


def fixture_binary():
    output = subprocess.check_output(
        [
            "cargo",
            "test",
            "--offline",
            "--locked",
            "-p",
            "chime-desktop",
            "--bin",
            "chime-desktop",
            "--no-run",
            "--message-format=json",
        ],
        cwd=ROOT,
    )
    for line in output.splitlines():
        msg = json.loads(line)
        if msg.get("executable") and msg["target"]["name"] == "chime-desktop":
            return Path(msg["executable"])
    raise RuntimeError("Build the desktop tests first")


def validate_sheet(work, tests):
    # Verify the exact copy under the disposable HOME with Chime's decoder.
    # A broken pack otherwise silently falls back to the static pet.
    check = subprocess.run(
        [
            tests,
            "--ignored",
            "--exact",
            "sprites::tests::installed_packs_decode_without_exporting_artwork",
        ],
        cwd=work.root,
        env=work.env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=30,
        check=False,
    )
    if check.returncode or b"1 passed" not in check.stdout:
        raise RuntimeError("Petdex spritesheet failed the desktop decoder check")


@contextmanager
def child(cmd, work, env, log, *, pipe=False):
    proc = subprocess.Popen(
        cmd,
        cwd=work.root,
        env=env,
        stdin=subprocess.PIPE if pipe else subprocess.DEVNULL,
        stdout=log,
        stderr=subprocess.STDOUT,
    )
    try:
        yield proc
    finally:
        if proc.stdin and not proc.stdin.closed:
            proc.stdin.close()
            try:
                proc.wait(timeout=6)
            except subprocess.TimeoutExpired:
                pass
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


@contextmanager
def fixture(work, server, verre=None):
    if server is None:
        yield
        return
    # The test peer requires an empty directory. All grants are disposable.
    grant = work.root / "grant"
    grant.mkdir(mode=0o700)
    env = dict(work.env, CHIME_VERRE_FIXTURE=str(grant))
    log = work.root / "peer.log"
    if verre:
        env["CHIME_VERRE_TEST_BIN"] = str(verre.resolve())
    test = "upstream_verre_benchmark" if verre else "local_verre_benchmark"
    cmd = [server, test, "--ignored", "--nocapture"]
    with log.open("wb") as f, child(cmd, work, env, f, pipe=bool(verre)) as peer:
        deadline = time.monotonic() + 25
        while "Local Verre fixture ready" not in log.read_text():
            if peer.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError("Verre fixture failed to start")
            time.sleep(0.05)
        path = work.root / "profile/verre.session"
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "wb") as out:
            out.write((grant / "verre.session").read_bytes())
        try:
            yield
        finally:
            path.unlink(missing_ok=True)
            if peer.stdin:
                peer.stdin.close()
        if peer.wait(timeout=6) or "1 passed" not in log.read_text():
            raise RuntimeError("Temporary Verre connection did not complete")


def check_peer(work, app):
    """Verify only our own child and the port of the freshly created grant."""
    port = json.loads((work.root / "profile/verre.session").read_bytes())["port"]
    deadline = time.monotonic() + 5
    while app.poll() is None and time.monotonic() < deadline:
        result = subprocess.run(
            [
                "/usr/sbin/lsof",
                "-nP",
                "-t",
                "-a",
                "-p",
                str(app.pid),
                f"-iTCP@127.0.0.1:{port}",
                "-sTCP:ESTABLISHED",
            ],
            capture_output=True,
            timeout=4,
            check=False,
        )
        if not result.returncode and result.stdout.strip() == str(app.pid).encode():
            return
        time.sleep(0.1)
    raise RuntimeError("Desktop has no connection to the disposable Verre peer")


def sample(work, mode, args):
    with child([*work.command, "--tray"], work, work.env, subprocess.DEVNULL) as app:
        deadline = time.monotonic() + 12
        while app.poll() is None:
            state = work.cli("price.list")["monitor"]["state"]
            if state != "stopped":
                break
            if time.monotonic() > deadline:
                raise RuntimeError("Desktop did not become ready")
            time.sleep(0.1)
        else:
            raise RuntimeError("Desktop exited before measurement")
        cmd = [
            sys.executable,
            "-IB",
            SAMPLER,
            "--pid",
            str(app.pid),
            "--warmup",
            str(args.warmup),
            "--seconds",
            str(args.seconds),
        ]
        full = mode == "full"
        if full and state not in {"active", "closed"}:
            raise RuntimeError("Quote monitor did not start")
        if full:
            check_peer(work, app)
        ticks = 0
        with child(cmd, work, work.env, subprocess.PIPE) as meter:
            next_tick = time.monotonic()
            while True:
                if full and state == "closed" and time.monotonic() >= next_tick:
                    work.cli("price.refresh")
                    next_tick += 10
                    ticks += 1
                try:
                    timeout = max(0.01, next_tick - time.monotonic()) if ticks else None
                    data, _ = meter.communicate(timeout=timeout)
                    break
                except subprocess.TimeoutExpired:
                    continue
            if meter.returncode:
                raise RuntimeError("Sampling failed")
        record = json.loads(data)
        if full:
            check_peer(work, app)
            reply = work.cli("price.list")
            monitor = reply["monitor"]
            if (
                monitor["error"]
                or monitor["missing"]
                or not monitor["checked_at_ms"]
                or not reply["result"][0].get("last_quote_at_ms")
            ):
                raise RuntimeError("No valid public quote, discard this measurement")
            record.update(
                market_state=state,
                manual_refreshes=ticks,
                verre="official-empty" if args.verre else "synthetic-0.8.7",
            )
        return dict(mode=mode, **record)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument(
        "--binary", type=Path, default=ROOT / "target/release/chime-desktop"
    )
    parser.add_argument(
        "--sheet", type=Path, required=True, help="A local Petdex spritesheet.webp"
    )
    parser.add_argument(
        "--live-quotes",
        action="store_true",
        help="Include real 510300 quotes and a loopback Verre peer",
    )
    parser.add_argument("--seconds", type=int, default=60)
    parser.add_argument("--warmup", type=int, default=8)
    parser.add_argument(
        "--verre", type=Path, help="Adapter-free local Verre CLI for --live-quotes"
    )
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("Use measure_process.py on Linux, desktop suite requires macOS")
    if not 5 <= args.seconds <= 3600 or not 1 <= args.warmup <= 60:
        parser.error("Use 5–3600 seconds with a 1–60 second warmup")
    if not args.sheet.is_file() or args.sheet.stat().st_size > 16 * 1024**2:
        parser.error("Select a valid local WebP sheet up to 16 MiB")
    if args.verre and (not args.live_quotes or not args.verre.is_file()):
        parser.error("--verre requires --live-quotes and a local Verre executable")
    tests = fixture_binary()
    modes = ["tray", "static", "animated"] + (["full"] if args.live_quotes else [])
    for mode in modes:
        with tempfile.TemporaryDirectory(prefix="chime-resource-") as tmp:
            run = prepare(args.binary.resolve(), Path(tmp) / "run", mode, args.sheet)
            if mode in {"animated", "full"}:
                validate_sheet(run, tests)
            with fixture(run, tests if mode == "full" else None, args.verre):
                result = sample(run, mode, args)
            print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
