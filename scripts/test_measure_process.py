"""Exercise the sampler through its CLI with isolated child workloads."""

import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("measure_process.py")


@unittest.skipUnless(sys.platform in {"darwin", "linux"}, "macOS or Linux")
class ProcessTest(unittest.TestCase):
    def target(self, source):
        child = subprocess.Popen(
            [sys.executable, "-IBc", source],
            stdout=subprocess.PIPE,
            stdin=subprocess.DEVNULL,
            text=True,
        )
        self.addCleanup(child.stdout.close)
        self.addCleanup(child.wait, timeout=5)
        self.addCleanup(child.kill)
        self.assertEqual(child.stdout.readline().strip(), "ready")
        return child

    def sample(self, pid, *args):
        return subprocess.run(
            [sys.executable, "-IB", str(SCRIPT), "--pid", str(pid), *args],
            capture_output=True,
            check=False,
            text=True,
            timeout=6,
        )

    def test_idle_process_emits_one_anonymous_json_record(self):
        child = self.target("import time; print('ready', flush=True); time.sleep(15)")
        result = self.sample(child.pid, "--seconds", ".3", "--interval", ".1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(result.stdout.splitlines()), 1)
        data = json.loads(result.stdout)
        self.assertNotIn("pid", data)
        self.assertNotIn("name", data)
        self.assertGreaterEqual(data["elapsed_seconds"], 0.3)
        self.assertGreaterEqual(data["samples"], 2)
        self.assertLess(data["cpu_percent"], 5)
        self.assertLess(0, data["rss_mib_median"])
        self.assertGreaterEqual(data["rss_mib_max"], data["rss_mib_median"])
        if sys.platform == "darwin":
            self.assertGreater(data["footprint_mib_median"], 0)
            self.assertGreaterEqual(
                data["footprint_mib_max"], data["footprint_mib_median"]
            )
            for key in ("pkg_idle_wakeups", "interrupt_wakeups"):
                self.assertGreaterEqual(data[key], 0)
                self.assertGreaterEqual(data[key + "_per_second"], 0)
        else:
            for key in ("pkg_idle_wakeups", "interrupt_wakeups", "footprint_mib_max"):
                self.assertIsNone(data[key])

    def test_busy_worker_reports_an_appreciable_fraction_of_one_logical_core(self):
        child = self.target("print('ready', flush=True)\nwhile True: pass")
        result = self.sample(
            child.pid, "--seconds", ".6", "--interval", ".2", "--warmup", ".1"
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)
        self.assertEqual(data["warmup_seconds"], 0.1)
        self.assertGreater(data["cpu_percent"], 5)
        self.assertLess(data["cpu_percent"], 115)

    def test_invalid_input_is_rejected_without_any_partial_report(self):
        child = self.target("import time; print('ready', flush=True); time.sleep(15)")
        # A C int must never silently wrap an oversized input onto this child.
        invalid = [
            (child.pid + 2**32, "--seconds", ".1"),
            (0, "--seconds", ".1"),
            (child.pid, "--warmup", "-1"),
            (child.pid, "--warmup", "inf"),
            (child.pid, "--seconds", "nan"),
            (child.pid, "--seconds", "0"),
            (child.pid, "--seconds", "86401"),
            (child.pid, "--interval", "-1"),
            (child.pid, "--interval", "0"),
            (child.pid, "--interval", "0.001"),
            (child.pid, "--interval", "nan"),
        ]
        for pid, key, value in invalid:
            result = self.sample(pid, key, value)
            self.assertEqual(result.returncode, 2, key)
            self.assertFalse(result.stdout)
            self.assertNotIn("Traceback", result.stderr)

    def test_exit_during_warmup_does_not_wait_for_a_long_benchmark_or_emit_data(self):
        child = self.target("import time; print('ready', flush=True); time.sleep(.3)")
        result = self.sample(child.pid, "--warmup", "30", "--seconds", "60")
        self.assertEqual(result.returncode, 2)
        self.assertFalse(result.stdout)
        self.assertIn("process", result.stderr.lower())

    def test_workloads_require_a_common_launcher(self):
        child = self.target("import time; print('ready', flush=True); time.sleep(15)")
        # The extra subprocess is a separate launcher with no relationship
        # to the sibling workload. Its sampler must refuse the supplied PID.
        result = subprocess.run(
            [
                sys.executable,
                "-IBc",
                "import subprocess, sys; sys.exit(subprocess.call(sys.argv[1:]))",
                sys.executable,
                "-IB",
                str(SCRIPT),
                "--pid",
                str(child.pid),
                "--seconds",
                ".1",
            ],
            text=True,
            capture_output=True,
            check=False,
            timeout=5,
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("child", result.stderr)
        self.assertFalse(result.stdout)
