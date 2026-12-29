"""Single-writer maintenance commands. The HTTPS process only opens the catalog read-only."""

from __future__ import annotations

import argparse
import os
import sqlite3
import sys
import zlib
from datetime import datetime, timezone
from pathlib import Path

from .access import Devices
from .catalog import Catalog, encode

HOME = Path.home() / ".local/share/chime-research/store"


def parser():
    cli = argparse.ArgumentParser(prog="chime-research", description="研究库主机管理")
    cli.add_argument("--data", type=Path, default=HOME, help="主机独占数据目录")
    subs = cli.add_subparsers(dest="cmd", required=True)
    sub = subs.add_parser
    publish = sub("publish", help="核对来源和变更，确认后追加研究版本")
    publish.add_argument("--input", type=Path, required=True)
    publish.add_argument("--root", type=Path, required=True, help="受信任的报告目录")
    publish.add_argument("--actor", required=True)
    publish.add_argument(
        "--allow-restore",
        action="store_true",
        help="已核对本次确需重新采用旧口径或恢复已撤回版本",
    )
    publish.add_argument("--confirm", help="来自同一批数据的预览摘要")
    sub("verify", help="校验历史、报告和审计批次")
    sub("backup", help="新建并校验研究库备份，不包含设备授权").add_argument(
        "destination", type=Path
    )
    sub("audit", help="查看发布与授权记录")
    sub("detail", help="按版本号查看完整来源和操作人").add_argument("revision")
    for name, desc in (
        ("history", "查看标的历次版本"),
        ("draft", "把最新研究记录导出为带来源的更新草稿"),
        ("preview", "预览当前版的一个 Chime 档位"),
        ("simulate", "在独立、无同步的空目录中试跑，不操作正式规则"),
    ):
        command = sub(name, help=desc)
        command.add_argument("market", choices=["XSHG", "XSHE", "XBSE", "XHKG"])
        command.add_argument("code")
        if name == "draft":
            command.add_argument("--out", type=Path, required=True)
        if name not in ("history", "draft"):
            command.add_argument("key")
        if name == "simulate":
            command.add_argument("--binary", type=Path, required=True)
            command.add_argument("--profile", type=Path, required=True)
            command.add_argument("--revision", required=True)
    sub("devices", help="列出已配对、待配对、失效或撤销的设备")
    pair = sub("pair", help="生成一次性配对码")
    pair.add_argument("label")
    pair.add_argument("--code-only", action="store_true", help="仅在当前终端输出配对码")
    sub("revoke", help="撤销该设备授权或作废未使用的配对码").add_argument("device")
    sub("watch-devices", help="列出已配对的浏览器和盯盘新增权限")
    sub("watch-grant", help="仅允许此设备确认新增档位").add_argument("device")
    sub("watch-revoke", help="撤销新增权限，保留查看行情和研究的权限").add_argument(
        "device"
    )
    sub("watch-audit", help="核对新增权限的授权和撤销记录")
    top = sub("top-scan", help="只读预览盘中主档前十，负值优先")
    top.add_argument("--binary", type=Path, required=True)
    rotation = sub("top-serve", help="主机专用的滚动主档盯盘")
    rotation.add_argument("--mode", choices=("trial", "add"), required=True)
    rotation.add_argument("--once", action="store_true")
    for key in ("binary", "profile", "status"):
        rotation.add_argument("--" + key, type=Path, required=True)
    serve = sub("serve", help="仅在指定 Linux 网卡和私有 IPv4 地址上启动只读 HTTPS")
    serve.add_argument("--quote-binary", type=Path, help="可选的只读 Chime 行情命令")
    serve.add_argument("--top-status", type=Path, help="自动前十的临时摘要文件")
    serve.add_argument("--watch-socket", type=Path, help="可选的仅新增本机通道")
    gateway = sub("watch-serve", help="在私有 Unix 套接字处理经授权的盯盘预览和新增")
    gateway.add_argument("--mode", choices=("trial", "add"), required=True)
    for name in ("socket", "binary", "profile"):
        gateway.add_argument("--" + name, type=Path, required=True)
    for field in ["bind", "interface", "network"]:
        serve.add_argument("--" + field, required=True)
    serve.add_argument("--port", type=int, default=8443)
    for field in ["cert", "key"]:
        serve.add_argument("--" + field, type=Path, required=True)
    return cli


def _date(timestamp):
    return (
        datetime.fromtimestamp(timestamp, timezone.utc).isoformat()
        if timestamp
        else None
    )


def execute(args):
    path = args.data / "catalog.sqlite3"
    # Keep host decisions out of the web process's writable directory.
    rights_path = (
        HOME.parent / "authority" if args.data == HOME else args.data
    ) / "watch.sqlite3"

    def access():
        return Devices(args.data / "access.sqlite3")

    if args.cmd == "pair":
        invite = access().invite(args.label)
        return (
            invite["code"]
            if args.code_only
            else dict(invite, expires=_date(invite["expires"]))
        )
    if args.cmd == "devices":
        devices = access().list()
        for d in devices:
            for field in ("created", "paired", "revoked", "expires"):
                d[field] = _date(d[field])
        return devices
    if args.cmd == "revoke":
        return {"revoked": access().revoke(args.device)}
    if args.cmd in {"watch-grant", "watch-revoke", "watch-devices", "watch-audit"}:
        from .rights import Rights

        rights = Rights(rights_path)
        if args.cmd == "watch-audit":
            return rights.events()
        if args.cmd == "watch-devices":
            return rights.devices(access())
        return rights.change(access(), args.device, grant=args.cmd == "watch-grant")
    if args.cmd == "publish":
        from .importer import load_batch

        rows, docs = load_batch(args.input, root=args.root)
        catalog = Catalog(path)
        result = catalog.publish(
            rows,
            docs,
            actor=args.actor,
            confirm=args.confirm,
            allow_restore=args.allow_restore,
        )
        return dict(
            result, documents=len(docs), levels=sum(len(r["levels"]) for r, _ in rows)
        )

    catalog = Catalog(path, readonly=True)
    if args.cmd == "top-scan":
        import asyncio

        from .top import preview

        return asyncio.run(preview(catalog, args.binary))
    if args.cmd == "top-serve":
        import asyncio

        from .top import Rotation

        return asyncio.run(
            Rotation(catalog, args.binary, args.profile, args.mode).run(
                args.status, once=args.once
            )
        )
    if args.cmd == "watch-serve":
        from . import gateway
        from .rights import Rights
        from .watch import Watch

        return gateway.serve(
            args.socket,
            Devices(args.data / "access.sqlite3", readonly=True),
            Rights(rights_path, readonly=True),
            Watch(catalog, args.binary, args.profile, args.mode),
        )
    if args.cmd == "verify":
        return catalog.verify()
    if args.cmd == "backup":
        return catalog.backup(args.destination)
    if args.cmd == "detail":
        return catalog.record(args.revision)
    if args.cmd == "audit":
        return {
            "publications": catalog.audit(),
            "access": [dict(e, at=_date(e["at"])) for e in access().events()],
        }
    if args.cmd == "serve":
        from .server import serve

        return serve(
            catalog,
            access(),
            bind=args.bind,
            port=args.port,
            network=args.network,
            interface=args.interface,
            cert=args.cert,
            key=args.key,
            quote_binary=args.quote_binary,
            top_status=args.top_status,
            watch_socket=args.watch_socket,
        )
    history = catalog.history(args.market, args.code)
    if args.cmd == "history":
        return history
    if not history:
        raise ValueError("未收录该标的")
    if args.cmd == "draft":
        from .importer import write_draft

        return write_draft(catalog.record(history[0]["id"]), args.out)
    from . import bridge

    latest = history[0]
    if args.cmd == "preview":
        return {
            "revision": latest["id"],
            "as_of": latest["as_of"],
            "params": bridge.preview(latest, args.key, hong_kong=True),
        }
    return bridge.publish(
        latest,
        args.key,
        binary=args.binary,
        profile=args.profile,
        expected_revision=args.revision,
        hong_kong=True,
    )


def main(argv=None):
    args = parser().parse_args(argv)
    try:
        result = execute(args)
        if result is not None:
            print(result if isinstance(result, str) else encode(result))
        return 0
    except (KeyError, ValueError, OSError, sqlite3.Error, zlib.error) as exc:
        print(encode({"error": str(exc)}), file=sys.stderr)
        return 1


if __name__ == "__main__":
    os.umask(0o077)
    raise SystemExit(main())
