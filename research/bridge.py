"""Explicit one-level preview and write-once publication to a disposable Chime profile."""

import json
import os
import re
import stat
import subprocess
from datetime import datetime, timedelta, timezone
from decimal import Decimal
from pathlib import Path
from uuid import NAMESPACE_URL, uuid5

# Mirrors chime-core/src/stock.rs. Of the 92 prefix Chime only maps 920 to BJ.
_SH_FUNDS = ("50", "51", "52", "53", "55", "56", "57", "58")
_SZ_FUNDS = ("15", "16", "18")
_MARKETS = {
    "XSHG": ("sh", ("60", "68") + _SH_FUNDS),
    "XSHE": ("sz", ("00", "30") + _SZ_FUNDS),
    "XBSE": ("bj", ("83", "87", "88", "920")),
}


def is_hk_code(code: object) -> bool:
    """Recognize supported HKD stock codes, excluding HKEX USD counter ranges."""
    return (
        isinstance(code, str)
        and re.fullmatch("0[0-9]{4}", code) is not None
        and code != "00000"
        and not ("09000" <= code <= "09599" or "09700" <= code <= "09849")
    )


def _price(raw: str, code: str) -> float:
    if not isinstance(raw, str) or not re.fullmatch(r"[0-9]+(?:\.[0-9]{1,8})?", raw):
        raise ValueError("请输入十进制目标价")
    precision = 3 if len(code) == 5 or code.startswith(_SH_FUNDS + _SZ_FUNDS) else 2
    price = float(raw)
    if (
        price <= 0
        or len(raw.partition(".")[2].rstrip("0")) > precision
        or Decimal(str(price)) != Decimal(raw)
    ):
        raise ValueError("目标价必须为正且符合 Chime 报价精度")
    return price


def _expiry(raw: str | None) -> int | None:
    if raw is None:
        return None
    shanghai = timezone(timedelta(hours=8))
    try:
        day = datetime.strptime(raw, "%Y-%m-%d").replace(tzinfo=shanghai)
    except (ValueError, TypeError):
        raise ValueError("档位有效日期无效") from None
    if day.date().isoformat() != raw or day.date() < datetime.now(shanghai).date():
        raise ValueError("档位已过期或有效日期无效")
    # Chime treats the expiry instant as exclusive.
    return int(day.timestamp() + 86400) * 1000


def preview(revision: dict, key: str, *, hong_kong: bool = False) -> dict:
    """Return price.add parameters with opaque references and no report text."""
    if (
        not isinstance(revision, dict)
        or revision.get("status") != "review"
        or "valid_until" not in revision
        or "eligible" not in revision
        or (revision["eligible"] is not None and revision["eligible"] is not True)
        or type(revision.get("seq")) is not int
        or revision["seq"] < 1
        or not isinstance(revision.get("id"), str)
        or not re.fullmatch(
            r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}", revision["id"]
        )
    ):
        raise ValueError("请选择可用的研究版本")
    levels = revision.get("levels")
    if (
        not isinstance(levels, list)
        or not isinstance(key, str)
        or not re.fullmatch(r"[a-z][a-z0-9_]{0,47}", key)
    ):
        raise ValueError("档位无效")
    matches = [row for row in levels if isinstance(row, dict) and row.get("key") == key]
    if len(matches) != 1:
        raise ValueError("需选定唯一的档位")
    level = matches[0]
    if level.get("role") not in ("primary", "alternative") or level.get(
        "direction"
    ) not in ("buy_below", "sell_above"):
        raise ValueError("当前档位不支持创建盯盘规则")
    market, code = revision.get("market"), revision.get("code")
    if (
        hong_kong is True
        and market == "XHKG"
        and revision.get("currency") == "HKD"
        and is_hk_code(code)
    ):
        prefix = "hk"
    elif (
        revision.get("currency") != "CNY"
        or not isinstance(market, str)
        or market not in _MARKETS
        or not isinstance(code, str)
        or not re.fullmatch("[0-9]{6}", code)
        or code == "000000"
        or not code.startswith(_MARKETS[market][1])
    ):
        raise ValueError("不支持此交易所、证券代码或币种")
    else:
        prefix = _MARKETS[market][0]
    identifier = uuid5(NAMESPACE_URL, f"chime:research:{market}:{code}:{key}")
    return {
        "id": f"research-{identifier}",
        "analysis_source": "research:" + revision["id"],
        "code": code,
        "market_symbol": prefix + code,
        "direction": level["direction"],
        "target_price": _price(level.get("price"), code),
        "buffer_percent": 0,
        "expires_at_ms": _expiry(revision["valid_until"]),
    }


def _prepare_profile(profile: Path, *, initialize: bool = True) -> Path:
    if (
        not isinstance(profile, Path)
        or not profile.is_absolute()
        or profile.is_symlink()
        or ".." in profile.parts
    ):
        raise ValueError("试跑目录必须为独立的绝对路径")
    profile = profile.resolve()
    # Environment variables may only deny a destination, never select one.
    home = Path.home()
    excluded = [home / "Library/Application Support/chime", home / ".local/share/chime"]
    if os.environ.get("XDG_DATA_HOME"):
        excluded.append(Path(os.environ["XDG_DATA_HOME"]) / "chime")
    for name in ("CHIME_DATA_DIR", "CHIME_SYNC_PATH"):
        if os.environ.get(name):
            excluded.append(Path(os.environ[name]))
    if any(profile.is_relative_to(path.resolve()) for path in excluded):
        raise ValueError("禁止将正式工作区或同步目录用于试跑")
    if initialize:
        profile.mkdir(mode=0o700, exist_ok=True)
    info = profile.stat()
    if info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("试跑目录必须为当前用户独占")
    marker = profile / ".research-simulation"
    if initialize and not any(profile.iterdir()):
        marker.touch(mode=0o600, exist_ok=False)
    allowed = {marker.name, "workspace.json", ".chime-writer.lock"}
    for child in profile.iterdir():
        info = child.lstat()
        if (
            child.name not in allowed
            or not stat.S_ISREG(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_nlink != 1
        ):
            raise ValueError("拒绝向非隔离目录写入")
    if not marker.is_file():
        raise ValueError("试跑仅可使用单独的空目录或已有试跑目录")
    return profile


def _call(binary: Path, profile: Path, action: str, params: dict, **metadata) -> dict:
    request = {"action": action, "params": params, **metadata}
    try:
        proc = subprocess.run(
            [binary, "--data-dir", profile, "cli", "-", "--defer-sync"],
            input=json.dumps(request).encode(),
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=10,
            check=False,
            cwd=profile,
            env={"HOME": str(profile), "CHIME_DATA_DIR": str(profile)},
        )
        reply = json.loads(proc.stdout)
        if reply.get("error", {}).get("code") == "version_conflict":
            raise ValueError("试跑工作区已更改，请重新核对")
        valid = (
            proc.returncode == 0
            and reply["ok"] is True
            and reply["action"] == action
            and reply["sync"]["state"] == "off"
            and isinstance(reply["version"], str)
            and reply["version"]
        )
        result = reply["result"]
        if action == "price.add":
            valid = valid and (
                result == {"id": params["id"]}
                and isinstance(reply["audit_id"], str)
                and type(reply["changed"]) is bool
                and reply["replayed"] is not reply["changed"]
                and type(reply["replayed"]) is bool
            )
        else:
            fields = (
                {"id", "code", "target_price", "direction"}
                if action == "price.list"
                else {"id"}
            )
            valid = (
                valid
                and isinstance(result, list)
                and all(
                    isinstance(row, dict) and fields <= row.keys() for row in result
                )
            )
    except (
        OSError,
        subprocess.SubprocessError,
        UnicodeError,
        json.JSONDecodeError,
        KeyError,
        TypeError,
        AttributeError,
    ):
        valid = False
    if not valid:
        raise ValueError("Chime 未能在隔离工作区完成试跑")
    return reply


def publish(
    revision: dict,
    key: str,
    *,
    binary: Path,
    profile: Path,
    expected_revision: str,
    hong_kong: bool = False,
) -> dict:
    """Create once in a separate local-only test profile; never update a rule."""
    params = preview(revision, key, hong_kong=hong_kong)
    if expected_revision != revision["id"]:
        raise ValueError("研究版本已变更，请重新预览")
    try:
        if (
            not isinstance(binary, Path)
            or not binary.is_absolute()
            or not binary.is_file()
            or not os.access(binary, os.X_OK)
        ):
            raise ValueError("请提供 Chime 可执行文件的绝对路径")
        profile = _prepare_profile(profile)
    except (OSError, RuntimeError):
        raise ValueError("无法访问隔离工作区或 Chime 程序") from None
    current = _call(binary, profile, "price.list", {})
    actor = "research-simulation"
    request_id = f"{params['id']}:{expected_revision}"
    history = _call(
        binary, profile, "audit.list", {"record_id": params["id"], "limit": 1}
    )
    if history["version"] != current["version"]:
        raise ValueError("试跑工作区已更改，请重新核对")
    if any(
        row["id"] != params["id"]
        and all(row[k] == params[k] for k in ("code", "target_price", "direction"))
        for row in current["result"]
    ):
        raise ValueError("工作区已有相同的证券、方向与价位")
    existing = [row for row in current["result"] if row["id"] == params["id"]]
    latest = history["result"][0] if history["result"] else {}
    if (existing or latest) and (
        len(existing) != 1
        or existing[0].get("is_enabled") is not True
        or any(existing[0].get(k) != v for k, v in params.items())
        or latest.get("actor") != actor
        or latest.get("action") != "price.add"
        or latest.get("request_id") != request_id
    ):
        raise ValueError("此规则已有变更或已删除，拒绝覆盖")
    reply = _call(
        binary,
        profile,
        "price.add",
        params,
        actor=actor,
        request_id=request_id,
        if_version=current["version"],
    )
    if reply["replayed"] and (
        reply["version"] != current["version"] or latest.get("id") != reply["audit_id"]
    ):
        raise ValueError("试跑回执已过期，请重新核对")
    return {
        field: reply[field]
        for field in (
            "ok",
            "action",
            "result",
            "audit_id",
            "version",
            "changed",
            "replayed",
        )
    }
