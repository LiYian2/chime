"""Measure one process launched by the caller. Emit one JSON record on success.

Start the workload and this CLI as direct children of the same launcher.
CPU uses one logical core as 100%. Memory maxima are sampled, not high-water
marks. The two Darwin counters are distinct and should not be added together.
Only this PID is measured. Child processes, including curl, are excluded.
"""

from __future__ import annotations

import argparse
import ctypes as c
import json
import os
import platform
import statistics
import sys
import time
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class Sample:
    started: int
    cpu_seconds: float
    rss: int
    footprint: int | None = None
    interrupts: int | None = None
    package_idle: int | None = None

    def verify_after(self, prior):
        if self.started != prior.started or self.cpu_seconds < prior.cpu_seconds:
            raise ValueError("process changed during measurement")
        for previous, current in (
            (prior.interrupts, self.interrupts),
            (prior.package_idle, self.package_idle),
        ):
            if previous is not None and current < previous:
                raise ValueError("process counters reset during measurement")


# Darwin SDK sys/proc_info.h and sys/resource.h. Skip the fixed-width name
# and never fetch arguments, environment, or any list of running processes.
class BsdShortInfo(c.Structure):
    _fields_ = [
        ("pid", c.c_uint32),
        ("ppid", c.c_uint32),
        ("pgid", c.c_uint32),
        ("status", c.c_uint32),
        ("_comm", c.c_byte * 16),
        ("flags", c.c_uint32),
        ("uid", c.c_uint32),
        ("gid", c.c_uint32),
        ("ruid", c.c_uint32),
        ("rgid", c.c_uint32),
        ("svuid", c.c_uint32),
        ("svgid", c.c_uint32),
        ("reserved", c.c_uint32),
    ]


class RUsageV2(c.Structure):
    _fields_ = [
        ("ri_uuid", c.c_uint8 * 16),
        ("ri_user_time", c.c_uint64),
        ("ri_system_time", c.c_uint64),
        ("ri_pkg_idle_wkups", c.c_uint64),
        ("ri_interrupt_wkups", c.c_uint64),
        ("ri_pageins", c.c_uint64),
        ("ri_wired_size", c.c_uint64),
        ("ri_resident_size", c.c_uint64),
        ("ri_phys_footprint", c.c_uint64),
        ("ri_proc_start_abstime", c.c_uint64),
        ("ri_proc_exit_abstime", c.c_uint64),
        ("_child_and_disk_counters", c.c_uint64 * 8),
    ]


class Darwin:
    def __init__(self, pid):
        self.pid = pid
        self.lib = c.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
        self.lib.proc_pidinfo.argtypes = [
            c.c_int,
            c.c_int,
            c.c_uint64,
            c.c_void_p,
            c.c_int,
        ]
        self.lib.proc_pid_rusage.argtypes = [c.c_int, c.c_int, c.POINTER(RUsageV2)]
        ratio = (c.c_uint32 * 2)()
        if self.lib.mach_timebase_info(ratio) or not all(ratio):
            raise OSError("cannot read Mach timebase")
        self.seconds_per_tick = ratio[0] / ratio[1] / 1e9

    def read(self):
        info = BsdShortInfo()
        # PROC_PIDT_SHORTBSDINFO = 13, SZOMB = 5.
        n = self.lib.proc_pidinfo(self.pid, 13, 0, c.byref(info), c.sizeof(info))
        if n != c.sizeof(info) or info.pid != self.pid or info.status == 5:
            raise OSError("process exited or access denied")
        if (
            info.ppid != os.getppid()
            or info.uid != os.geteuid()
            or info.ruid != os.getuid()
        ):
            raise ValueError("expected a child of this caller under the same user")
        usage = RUsageV2()
        if (
            self.lib.proc_pid_rusage(self.pid, 2, c.byref(usage))
            or usage.ri_proc_exit_abstime
        ):
            raise OSError("process exited or resource counters unavailable")
        return Sample(
            started=usage.ri_proc_start_abstime,
            cpu_seconds=(usage.ri_user_time + usage.ri_system_time)
            * self.seconds_per_tick,
            rss=usage.ri_resident_size,
            footprint=usage.ri_phys_footprint,
            interrupts=usage.ri_interrupt_wkups,
            package_idle=usage.ri_pkg_idle_wkups,
        )


class Linux:
    def __init__(self, pid):
        self.path = Path("/proc") / str(pid) / "stat"
        self.ticks = os.sysconf("SC_CLK_TCK")
        self.pages = os.sysconf("SC_PAGE_SIZE")

    def read(self):
        with self.path.open("rb") as stream:
            if os.fstat(stream.fileno()).st_uid != os.geteuid():
                raise ValueError("expected the calling user")
            # The parenthesized name can itself contain spaces and ')'s.
            fields = stream.read().rpartition(b")")[2].split()
        if len(fields) < 22 or fields[0] in (b"Z", b"X", b"x"):
            raise OSError("process exited")
        if int(fields[1]) != os.getppid():
            raise ValueError("expected a child of this caller")
        return Sample(
            started=int(fields[19]),
            cpu_seconds=(int(fields[11]) + int(fields[12])) / self.ticks,
            rss=int(fields[21]) * self.pages,
        )


def measure(pid, seconds, interval, warmup):
    if sys.platform not in {"darwin", "linux"}:
        raise ValueError("supported systems: macOS and Linux")
    if not 1 <= pid <= 2**31 - 1 or pid == os.getpid():
        raise ValueError("supply a positive target PID in signed 32-bit range")
    if not 0.05 <= seconds <= 86400:
        raise ValueError("--seconds must be between 0.05 and 86400")
    if not 0.05 <= interval <= 3600 or seconds / interval > 100000:
        raise ValueError("--interval must be 0.05 to 3600, up to 100000 intervals")
    if not 0 <= warmup <= 3600:
        raise ValueError("--warmup must be between 0 and 3600")
    reader = {"darwin": Darwin, "linux": Linux}[sys.platform](pid)
    parent = os.getppid()

    def until(deadline, previous):
        # Check long waits in chunks so an early exit is reported promptly,
        # including when the original process vanishes during warmup.
        while True:
            time.sleep(max(0, min(1, deadline - time.monotonic())))
            if parent != os.getppid():
                raise ValueError("launcher process exited during measurement")
            sample = reader.read()
            sample.verify_after(previous)
            if time.monotonic() >= deadline:
                return sample
            previous = sample

    first = reader.read()
    if warmup:
        first = until(time.monotonic() + warmup, first)
    start = time.monotonic()
    samples = [first]
    end = start
    while end - start < seconds:
        next_slot = int((end - start) / interval) + 1
        deadline = start + min(next_slot * interval, seconds)
        last = until(deadline, samples[-1])
        end = time.monotonic()
        samples.append(last)
    elapsed = end - start
    cpu = last.cpu_seconds - first.cpu_seconds
    data = {
        "platform": sys.platform,
        "arch": platform.machine(),
        "samples": len(samples),
        "warmup_seconds": warmup,
        "interval_seconds": interval,
        "elapsed_seconds": round(elapsed, 6),
        "cpu_seconds": round(cpu, 6),
        "cpu_percent": round(cpu * 100 / elapsed, 4),
    }
    for name in ("rss", "footprint"):
        values = [getattr(s, name) for s in samples if getattr(s, name) is not None]
        for label, fn in (("median", statistics.median), ("max", max)):
            data[f"{name}_mib_{label}"] = (
                round(fn(values) / 2**20, 3) if values else None
            )
    for name, field in (
        ("interrupt_wakeups", "interrupts"),
        ("pkg_idle_wakeups", "package_idle"),
    ):
        a, b = getattr(first, field), getattr(last, field)
        delta = b - a if a is not None else None
        data[name] = delta
        data[name + "_per_second"] = (
            round(delta / elapsed, 4) if delta is not None else None
        )
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--seconds", type=float, default=60)
    parser.add_argument("--interval", type=float, default=1)
    parser.add_argument("--warmup", type=float, default=0)
    args = parser.parse_args()
    try:
        report = measure(args.pid, args.seconds, args.interval, args.warmup)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(json.dumps(report, allow_nan=False))


if __name__ == "__main__":
    main()
