"""Host-side, explicitly confirmed additions from a read-only research catalog."""

import json
import math
import os
import re
import secrets
import sqlite3
import stat
import subprocess
import threading
import time
from collections import Counter
from contextlib import contextmanager
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from pathlib import Path

from . import bridge
from .catalog import Catalog
from .storage import private_file

REVISION = re.compile(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}")
LEVEL = re.compile(r"[a-z][a-z0-9_]{0,47}")
SHANGHAI = timezone(timedelta(hours=8))
PLAN_SECONDS = 120


@dataclass
class _Plan:
    device: str
    refs: tuple
    version: str
    rules: list
    deadline: float
    request_id: str
    receipt: str | None = None
    committed_version: str | None = None


class WatchError(Exception):
    def __init__(self, status: int, message: str):
        super().__init__(message)
        self.status = status


def _selection(device, items):
    if (
        not isinstance(device, str)
        or not re.fullmatch(r"[A-Za-z0-9_.-]{1,64}", device)
        or not isinstance(items, list)
        or not 1 <= len(items) <= 24
    ):
        raise WatchError(400, "请使用已授权设备，选择 1 至 24 档。")
    refs = []
    for item in items:
        if (
            not isinstance(item, dict)
            or item.keys() != {"revision", "key"}
            or not isinstance(item["revision"], str)
            or not REVISION.fullmatch(item["revision"])
            or not isinstance(item["key"], str)
            or not LEVEL.fullmatch(item["key"])
        ):
            raise WatchError(400, "请只提交研究版本号和档位标识。")
        refs.append((item["revision"], item["key"]))
    return tuple(refs)


def _item(ref, status, reason):
    return {"revision": ref[0], "key": ref[1], "status": status, "reason": reason}


def _target(rule):
    return rule["market_symbol"], rule["direction"], rule["target_price"]


def _matches(row, rule):
    # price.list may overlay a market-supplied name and volatile observations.
    return (
        not row["deleted"]
        and row["is_enabled"]
        and all(row.get(k) == value for k, value in rule.items())
        and row.get("repeat_policy", "daily_once") == "daily_once"
        and not row.get("notify_on_target")
        and not any(row.get(k) for k in ("thesis", "tags", "planned_qty"))
        and (not row.get("name") or bool(row.get("quote_source")))
    )


def _check_existing(review, rows):
    now = int(time.time() * 1000)
    for entry, rule in review:
        if entry["status"] != "ready":
            continue
        for row in rows:
            if row["id"] == rule["id"] and not _matches(row, rule):
                entry.update(
                    status="conflict", reason="同一档位已变更或删除，无法覆盖。"
                )
                break
            if row["deleted"] or _target(row) != _target(rule):
                continue
            # A host-managed match may leave the ranking on the next scan.
            # Confirming a manual match pins it under a separate rule ID.
            if row.get("auto_selected") is not None:
                if row["auto_selected"] and entry["status"] == "ready":
                    entry["automatic"] = True
                continue
            if not row["is_enabled"] or (
                row["expires_at_ms"] is not None and row["expires_at_ms"] <= now
            ):
                entry.update(
                    status="conflict",
                    reason="已有同价规则停用或过期，请到 Chime 核对。",
                )
                break
            entry.update(status="exists", reason="Chime 已有该方向和价位。")


def _review(db, refs):
    """Resolve submitted IDs against latest, never trusting client-supplied prices."""
    placeholders = ",".join("?" for _ in refs)
    query = f"SELECT id, seq, payload FROM latest WHERE id IN ({placeholders})"
    records = {
        row["id"]: dict(json.loads(row["payload"]), id=row["id"], seq=row["seq"])
        for row in db.execute(query, [ref[0] for ref in refs])
    }
    review = []
    today = datetime.now(SHANGHAI).date().isoformat()
    for ref in refs:
        revision = records.get(ref[0])
        params = None
        if revision is None:
            entry = _item(ref, "stale", "研究版本已变更，请刷新后重新选择。")
        elif revision.get("valid_until") and revision["valid_until"] < today:
            entry = _item(ref, "expired", "研究档位已过期。")
        else:
            try:
                params = bridge.preview(revision, ref[1], hong_kong=True)
                entry = _item(ref, "ready", "到价提醒，每日一次。")
            except ValueError as error:
                entry = _item(ref, "unsupported", str(error))
        review.append((entry, params))
    return review


def _mark_duplicates(review):
    counts = Counter(_target(rule) for _, rule in review if rule)
    for entry, rule in review:
        if rule and counts[_target(rule)] > 1:
            entry.update(
                status="duplicate",
                reason="本批次有相同标的、方向和价位，请仅选择一档。",
            )


class Desktop:
    """An explicit, verified local CLI destination shared by the host services."""

    def __init__(
        self, catalog: Catalog, binary: Path, profile: Path, mode: str = "trial"
    ):
        if not catalog.readonly or mode not in ("trial", "add"):
            raise WatchError(400, "盯盘服务需要只读研究库和明确的新增方式。")
        self.catalog = catalog
        self.binary = binary
        self.profile = profile
        self.mode = mode

    def _paths(self):
        """Validate the host's explicit destination without provisioning a profile."""
        try:
            if not all(
                isinstance(p, Path) and p.is_absolute() and ".." not in p.parts
                for p in (self.binary, self.profile)
            ):
                raise ValueError
            binary = self.binary.resolve(strict=True)
            exe = binary.stat()
            folder = self.profile.lstat()
            if (
                not stat.S_ISREG(exe.st_mode)
                or exe.st_uid not in (0, os.getuid())
                or exe.st_mode & 0o022
                or not os.access(binary, os.X_OK)
                or not stat.S_ISDIR(folder.st_mode)
                or folder.st_uid != os.getuid()
                or folder.st_mode & 0o077
            ):
                raise ValueError
            profile = self.profile.resolve(strict=True)
            marker = profile / ".research-simulation"
            if self.mode == "trial":
                private_file(marker)
                bridge._prepare_profile(profile, initialize=False)
            else:
                if marker.exists() or marker.is_symlink():
                    raise ValueError
                private_file(profile / "workspace.json")
            return binary, profile
        except (OSError, RuntimeError, ValueError):
            raise WatchError(503, "请在主机核对 Chime 程序和工作区配置。") from None

    def _call(self, action, params, **metadata):
        binary, profile = self._paths()
        home = profile if self.mode == "trial" else Path.home()
        request = {"action": action, "params": params, **metadata}
        try:
            proc = subprocess.run(
                [binary, "--data-dir", profile, "cli", "-", "--defer-sync"],
                input=json.dumps(request).encode(),
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                timeout=5,
                check=False,
                cwd=profile,
                env={"HOME": str(home)},
            )
            reply = json.loads(proc.stdout)
            if (
                isinstance(reply, dict)
                and reply.get("ok") is False
                and isinstance(reply.get("error"), dict)
                and reply["error"].get("code")
                in ("version_conflict", "request_conflict", "deadline_elapsed")
            ):
                raise WatchError(409, "Chime 已发生变更，请重新预览。")
            states = (
                ("off",)
                if self.mode == "trial"
                else ("local", "off", "paused", "background")
            )
            if (
                proc.returncode != 0
                or reply["ok"] is not True
                or reply["action"] != action
                or reply["sync"]["state"] not in states
                or not isinstance(reply["version"], str)
                or not reply["version"]
            ):
                raise ValueError
            return reply
        except (OSError, subprocess.SubprocessError, KeyError, TypeError, ValueError):
            raise WatchError(503, "Chime 暂时不可用，请稍后重新预览。") from None

    def _listing(self):
        reply = self._call("price.list", {"include_deleted": True})
        rows = reply.get("result")
        if not isinstance(rows, list) or not all(
            isinstance(r, dict)
            and isinstance(r.get("id"), str)
            and isinstance(r.get("market_symbol"), str)
            and r.get("direction") in ("buy_below", "sell_above")
            and type(r.get("target_price")) in (int, float)
            and math.isfinite(r["target_price"])
            and type(r.get("is_enabled")) is bool
            and type(r.get("auto_selected")) in (bool, type(None))
            and type(r.get("deleted")) is bool
            and type(r.get("expires_at_ms")) in (int, type(None))
            and "expires_at_ms" in r
            for r in rows
        ):
            raise WatchError(503, "无法核对 Chime 的价位列表。")
        return reply["version"], rows


class Watch(Desktop):
    """Browser requests are limited to inspecting, previewing and adding."""

    def __init__(self, catalog, binary, profile, mode="trial"):
        super().__init__(catalog, binary, profile, mode)
        self._plans = {}
        self._lock = threading.Lock()

    @contextmanager
    def _snapshot(self, refs, *, purpose):
        try:
            with self.catalog.connection() as db:
                review = _review(db, refs)
                # A detail page shows alternatives, not a proposed batch.
                if purpose != "inspect":
                    _mark_duplicates(review)
                # Keep SQLite's shared rollback-journal lock until Chime replies.
                # With WAL a publisher could commit between validation and add.
                if purpose == "add":
                    mode = db.execute("PRAGMA journal_mode").fetchone()[0]
                    if mode not in ("delete", "truncate", "persist"):
                        raise WatchError(503, "研究库当前无法锁定版本，请在主机核对。")
                yield review
        except (sqlite3.Error, OSError, ValueError, TypeError, KeyError):
            raise WatchError(503, "暂时无法核对研究版本，请稍后重试。") from None

    def inspect(self, device: str, items: list[dict]) -> dict:
        """Report each candidate independently, without minting a plan."""
        refs = _selection(device, items)
        with self._snapshot(refs, purpose="inspect") as review:
            entries = [entry for entry, _ in review]
        if any(entry["status"] == "ready" for entry in entries):
            _, rows = self._listing()
            _check_existing(review, rows)
        return {"mode": self.mode, "items": entries}

    def preview(self, device: str, items: list[dict]) -> dict:
        refs = _selection(device, items)
        with self._snapshot(refs, purpose="preview") as review:
            entries = [entry for entry, _ in review]
        plan = None
        if any(entry["status"] == "ready" for entry, _ in review):
            version, rows = self._listing()
            _check_existing(review, rows)
            if all(entry["status"] == "ready" for entry, _ in review):
                plan = secrets.token_hex(32)
                now = time.monotonic()
                with self._lock:
                    while self._plans:
                        oldest = next(iter(self._plans))
                        if (
                            len(self._plans) < 256
                            and self._plans[oldest].deadline > now
                        ):
                            break
                        del self._plans[oldest]
                    self._plans[plan] = _Plan(
                        device,
                        refs,
                        version,
                        [rule for _, rule in review],
                        now + PLAN_SECONDS,
                        secrets.token_hex(16),
                    )
        return {"mode": self.mode, "plan": plan, "items": entries}

    def _commit(self, ticket, session_deadline_ms):
        if ticket.receipt is None:
            # Chime may be open and queue the command on its UI thread.
            # A dead CLI process cannot cancel a job already sent to it.
            now = time.time_ns() // 1_000_000
            remaining = int(1000 * (ticket.deadline - time.monotonic()))
            end = now + min(4000, remaining)
            if session_deadline_ms is not None:
                end = min(end, session_deadline_ms)
            for rule in ticket.rules:
                if rule["expires_at_ms"] is not None:
                    end = min(end, rule["expires_at_ms"])
            if end <= now:
                raise WatchError(409, "确认已失效，请重新预览。")
            response = self._call(
                "price.add_many",
                {"rules": ticket.rules},
                actor="research-watch:" + ticket.device,
                request_id=ticket.request_id,
                if_version=ticket.version,
                deadline_ms=end,
            )
            receipt = response.get("audit_id")
            version = response["version"]
            if (
                response.get("result") != {"ids": [rule["id"] for rule in ticket.rules]}
                or type(response.get("replayed")) is not bool
                or type(response.get("changed")) is not bool
                or response["changed"] == response["replayed"]
                or not isinstance(receipt, str)
                or not REVISION.fullmatch(receipt)
                or (
                    response["changed"]
                    and (ticket.version == version or receipt not in version.split("."))
                )
            ):
                raise WatchError(503, "未能核实新增回执，请重新预览。")
            ticket.receipt = receipt
            ticket.committed_version = version
            if not response["replayed"]:
                return False

        # CLI receipts survive later edits and deletions. A replay must not
        # resurrect a rule or falsely show it as still being monitored.
        version, rows = self._listing()
        at_head = ticket.receipt in version.split(".")
        if not at_head or version != ticket.committed_version:
            raise WatchError(409, "确认后 Chime 已有新记录，请重新预览。")
        current = {row["id"]: row for row in rows}
        if not all(
            rule["id"] in current and _matches(current[rule["id"]], rule)
            for rule in ticket.rules
        ):
            raise WatchError(409, "规则已变动，请到 Chime 核对。")
        return True

    def add(
        self,
        device: str,
        items: list[dict],
        plan: str,
        *,
        session_deadline_ms: int | None = None,
    ) -> dict:
        refs = _selection(device, items)
        if not isinstance(plan, str) or not re.fullmatch("[a-f0-9]{64}", plan):
            raise WatchError(400, "请先预览价位清单。")
        with self._lock:
            ticket = self._plans.get(plan)
            if (
                not ticket
                or ticket.device != device
                or ticket.refs != refs
                or time.monotonic() >= ticket.deadline
            ):
                raise WatchError(409, "确认已失效，请重新预览。")
            if self.mode == "trial" and ticket.receipt is None:
                # Sync preferences can change without changing the journal.
                # Reject a trial workspace that was paired after preview.
                self._listing()
            with self._snapshot(refs, purpose="add") as review:
                if (
                    time.monotonic() >= ticket.deadline
                    or any(item["status"] != "ready" for item, _ in review)
                    or [rule for _, rule in review] != ticket.rules
                ):
                    raise WatchError(409, "研究档位已变化，请重新预览。")
                replayed = self._commit(ticket, session_deadline_ms)
            return {
                "mode": self.mode,
                "items": [
                    _item(ref, "exists" if replayed else "added", "已加入盯盘。")
                    for ref in refs
                ],
                "receipt": ticket.receipt,
                "replayed": replayed,
            }
