"""A private Unix channel for inspecting, previewing and adding watch levels.

The HTTP process can submit references and a short-lived confirmation. The
separate writer validates the browser session and host grant again immediately
before use. Only the writer sees Chime's workspace and local desktop socket.
"""

import asyncio
import json
import os
import signal
import stat
from pathlib import Path

from .catalog import encode
from .storage import private_dir

LIMIT = 16 * 1024


def _verify_socket(path):
    folder = path.parent.lstat()
    sock = path.lstat()
    if (
        not stat.S_ISDIR(folder.st_mode)
        or not stat.S_ISSOCK(sock.st_mode)
        or any(s.st_uid != os.geteuid() or s.st_mode & 0o077 for s in (folder, sock))
    ):
        raise OSError("盯盘连接不可用")


async def request(path, op, token, data):
    """Only send the browser cookie over the configured private user socket."""
    if path is None:
        return 503, {}
    try:
        _verify_socket(path)
        async with asyncio.timeout(1.5 if op == "mode" else 12):
            reader, writer = await asyncio.open_unix_connection(path, limit=LIMIT)
            try:
                writer.write(encode([op, token, data]).encode() + b"\n")
                await writer.drain()
                status, body = json.loads(await reader.readline())
                if status in (200, 400, 401, 403, 409, 503) and isinstance(body, dict):
                    return status, body
            finally:
                writer.close()
                await writer.wait_closed()
    except (OSError, ValueError, TypeError, TimeoutError, RecursionError):
        pass
    return 503, {}


def serve(path: Path, devices, rights, watch):
    from .watch import WatchError

    if not path.is_absolute() or not devices.readonly or not rights.readonly:
        raise ValueError("仅支持指定的私有套接字和只读授权")
    private_dir(path.parent)
    gate = asyncio.Lock()

    def dispatch(op, token, data):
        if op not in ("mode", "inspect", "preview", "add") or not isinstance(
            data, dict
        ):
            return 400, {}
        # Acquire before checking identity. No stale grant survives a queued
        # operation, a revocation, or a new grant to the same browser.
        with devices.reader(token, hold=True) as who:
            if who is None:
                return 401, {}
            with rights.permit(who["device"], token) as permit:
                if op == "mode":
                    return 200, {"mode": watch.mode if permit else "read"}
                if not permit:
                    return 403, {}
                if op == "inspect" and data.keys() == {"items"}:
                    return 200, watch.inspect(permit, data["items"])
                if op == "preview" and data.keys() == {"items"}:
                    return 200, watch.preview(permit, data["items"])
                if op == "add" and data.keys() == {"items", "plan"}:
                    return 200, watch.add(
                        permit,
                        data["items"],
                        data["plan"],
                        session_deadline_ms=who["expires"] * 1000,
                    )
                return 400, {}

    async def handle(reader, writer):
        try:
            try:
                line = await asyncio.wait_for(reader.readline(), 2)
                op, token, data = json.loads(line)
                if op == "mode":
                    # A slow desktop must not downgrade an unrelated reader.
                    reply = await asyncio.to_thread(dispatch, op, token, data)
                else:
                    # Leave enough time for the CLI and any receipt checks.
                    # Time out before dispatch, never abandon a running writer.
                    await asyncio.wait_for(gate.acquire(), 1)
                    try:
                        if reader.at_eof():
                            return
                        reply = await asyncio.to_thread(dispatch, op, token, data)
                    finally:
                        gate.release()
            except WatchError as exc:
                reply = exc.status, {}
            except Exception:  # noqa: BLE001 - keep private IPC input and error details local.
                reply = 503, {}
            writer.write(encode(reply).encode() + b"\n")
            await writer.drain()
        except OSError:
            pass
        finally:
            writer.close()

    async def listen():
        end = asyncio.Event()
        asyncio.get_running_loop().add_signal_handler(signal.SIGTERM, end.set)
        mask = os.umask(0o177)
        try:
            server = await asyncio.start_unix_server(handle, path=path, limit=LIMIT)
        finally:
            os.umask(mask)
        async with server:
            await end.wait()

    asyncio.run(listen())
