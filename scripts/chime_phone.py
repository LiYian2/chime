#!/usr/bin/env python3
"""Foreground phone companion for Chime on Python 3.9+.

Forward the same loopback port over SSH, or put a private HTTPS proxy in
front and pass its exact origin. The proxy must preserve Host and Origin.
Only the desktop CLI reads and commits workspace data.
"""

import argparse
import json
import os
import re
import secrets
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

MAX_REQUEST = 64 * 1024
MAX_REPLY = 8 * 1024 * 1024
ASSETS = {
    "/index.html": "text/html; charset=utf-8",
    "/app.js": "text/javascript; charset=utf-8",
    "/style.css": "text/css; charset=utf-8",
    "/sw.js": "text/javascript; charset=utf-8",
    "/manifest.webmanifest": "application/manifest+json",
    "/icon.svg": "image/svg+xml",
    "/icon-192.png": "image/png",
    "/icon-512.png": "image/png",
}
CSP = (
    "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; "
    "script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; "
    "manifest-src 'self'; worker-src 'self'"
)

# Only the narrow mobile subset of the CLI. No history, deleted records,
# arbitrary arguments, actor selection or device settings on this endpoint.
READ = {
    "todo.list": {"is_completed"},
    "todo.get": {"id"},
    "reminder.list": {"todo_id"},
    "price.list": {"code"},
}
WRITE = {
    "todo.add": {"title", "notes", "deadline_ms"},
    "progress.add": {"todo_id", "step_id", "position", "question", "note", "next_action"},
    "reminder.add": {"title", "due_ms", "todo_id"},
    "reminder.update": {"id", "title", "due_ms"},
    "reminder.ack": {"occurrence_id"},
    "reminder.snooze": {"occurrence_id", "until_ms"},
    "price.ack": {"id", "expected_triggered_at_ms"},
}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError
    return obj


def payload(data):
    request = json.loads(data.decode("utf-8"), object_pairs_hook=unique)
    if type(request) is not dict or request.keys() - {"action", "params", "request_id", "if_version"}:
        raise ValueError
    action, params = request.get("action"), request.get("params", {})
    if type(action) is not str or type(params) is not dict:
        raise ValueError
    allowed = READ.get(action, WRITE.get(action))
    if allowed is None or params.keys() - allowed:
        raise ValueError
    for key, value in params.items():
        if key == "deadline_ms" and value is None:
            continue
        expected = bool if key == "is_completed" else int if key.endswith("_ms") else str
        if type(value) is not expected:
            raise ValueError
    if action in WRITE:
        key = request.get("request_id")
        if not isinstance(key, str) or not re.fullmatch(r"[a-zA-Z0-9_.:-]{1,128}", key):
            raise ValueError
        if "if_version" in request and not isinstance(request["if_version"], str):
            raise ValueError
        request["actor"] = "mobile"
    elif "request_id" in request or "if_version" in request:
        raise ValueError
    # The desktop validates required values, deadlines and state transitions.
    return json.dumps(request, ensure_ascii=False, separators=(",", ":")).encode()


def proxy_origin(value):
    if not re.fullmatch(r"https://[A-Za-z0-9.-]+(?::[0-9]{1,5})?/?", value):
        raise argparse.ArgumentTypeError("只允许 HTTPS 来源，请不要包含用户名、路径或参数")
    parsed = urlsplit(value)
    try:
        port = parsed.port
    except ValueError as e:
        raise argparse.ArgumentTypeError("端口无效") from e
    host = parsed.hostname
    if (
        port == 0
        or not host
        or not all(
            re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", part) for part in host.split(".")
        )
    ):
        raise argparse.ArgumentTypeError("来源无效")
    return "https://" + host + (f":{port}" if port not in (None, 443) else "")


class Gateway(ThreadingHTTPServer):
    """Bound simultaneous clients, including incomplete requests and slow CLI calls."""

    def __init__(self, port, command, assets, origin=None):
        self.slots = threading.BoundedSemaphore(8)
        self.token = secrets.token_urlsafe(32)
        self.command = [*command, "cli", "-"]
        self.assets = assets
        proxy = proxy_origin(origin) if origin else None
        super().__init__(("127.0.0.1", port), Handler)
        suffix = "" if self.server_port == 80 else f":{self.server_port}"
        self.origins = {f"http://{name}{suffix}" for name in ("localhost", "127.0.0.1")}
        if proxy:
            self.origins.add(proxy)

    def process_request(self, request, address):
        if not self.slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        try:
            request.settimeout(5)
            super().process_request(request, address)
        except Exception:
            self.slots.release()
            raise

    def process_request_thread(self, request, address):
        try:
            super().process_request_thread(request, address)
        finally:
            self.slots.release()

    def handle_error(self, request, address):
        # Never print request paths, authorization data or client input.
        pass


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, status, data, content_type):
        self.close_connection = True
        self.send_response_only(status)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Content-Type", content_type)
        private = status != 200 or self.path == "/api"
        self.send_header("Cache-Control", "no-store" if private else "no-cache")
        self.send_header("Connection", "close")
        self.send_header("Content-Security-Policy", CSP)
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Referrer-Policy", "same-origin")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def reply(self, status, body):
        data = json.dumps(body, ensure_ascii=False, allow_nan=False).encode()
        self.respond(status, data, "application/json; charset=utf-8")

    def fail(self, status, message="请求无效", code="invalid_request"):
        self.reply(status, {"ok": False, "error": {"code": code, "message": message}})

    def send_error(self, code, message=None, explain=None):
        # Suppress the standard HTML error page, which can echo client input.
        self.fail(code)

    def valid_site(self):
        hosts = self.headers.get_all("Host", [])
        if len(hosts) != 1:
            return False
        candidates = {s for s in self.server.origins if s.partition("://")[2] == hosts[0].lower()}
        if not candidates:
            return False
        origins = self.headers.get_all("Origin", [])
        return not origins or (len(origins) == 1 and origins[0] in candidates)

    def do_GET(self):
        if not self.valid_site():
            return self.fail(403)
        path = "/index.html" if self.path == "/" else self.path
        if path not in ASSETS or path not in self.server.assets:
            return self.fail(404)
        self.respond(200, self.server.assets[path], ASSETS[path])

    do_HEAD = do_GET

    def do_POST(self):
        if self.path != "/api":
            return self.fail(404)
        if not self.valid_site() or self.headers.get_all("Sec-Fetch-Site", []) not in (
            [],
            ["same-origin"],
        ):
            return self.fail(403)
        auth = self.headers.get_all("Authorization", [])
        if len(auth) != 1 or not secrets.compare_digest(
            auth[0].encode(), b"Bearer " + self.server.token.encode()
        ):
            return self.fail(401, "连接码无效，请重新连接", "unauthorized")
        if (
            len(self.headers.get_all("Content-Type", [])) != 1
            or self.headers.get_content_type() != "application/json"
        ):
            return self.fail(415)
        if "Transfer-Encoding" in self.headers or "Content-Encoding" in self.headers:
            return self.fail(400)
        lengths = self.headers.get_all("Content-Length", [])
        if len(lengths) != 1 or not re.fullmatch(r"[0-9]{1,10}", lengths[0]):
            return self.fail(400)
        size = int(lengths[0])
        if size > MAX_REQUEST:
            return self.fail(413, "内容过长，请分次提交")
        try:
            data = self.rfile.read(size)
            if len(data) != size:
                return self.fail(400)
            request = payload(data)
        except (ValueError, RecursionError):
            return self.fail(400)
        try:
            proc = subprocess.run(
                self.server.command,
                input=request,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                timeout=32,
                check=False,
            )
            if len(proc.stdout) > MAX_REPLY:
                return self.fail(502, "返回内容过多，请在桌面端查看", "too_large")
            result = json.loads(proc.stdout.decode())
            if not isinstance(result, dict) or type(result.get("ok")) is not bool:
                raise ValueError
            if result["ok"]:
                if proc.returncode or "result" not in result:
                    raise ValueError
            elif not isinstance(result.get("error"), dict):
                raise ValueError
        except (OSError, ValueError, RecursionError, subprocess.TimeoutExpired):
            return self.fail(502, "未收到桌面端回执，请使用原编号重试", "unconfirmed")
        if not result["ok"]:
            error = result.get("error", {})
            if error.get("code") in {"workspace", "busy"}:
                return self.fail(503, "桌面工作区暂时不可用，请稍后再试", error["code"])
        if isinstance(result.get("sync"), dict):
            result["sync"].pop("message", None)
        self.reply(200, result)


def read_assets(base):
    root = base / "mobile"
    if not root.is_dir() and base.name == "scripts":
        root = base.parent / "mobile"
    files = {}
    for route in ASSETS:
        path = root / route[1:]
        if path.is_symlink() or not path.is_file():
            raise OSError(f"缺少手机端资源 {path.name}")
        files[route] = path.read_bytes()
    return files


def default_bin(base):
    bundle = Path("Chime.app/Contents/MacOS/chime-desktop")
    candidates = [
        base / bundle,
        base / "chime-desktop",
        Path.home() / ".local/bin/chime-desktop",
        Path.home() / "Applications" / bundle,
        Path("/Applications") / bundle,
        base.parent / "target/release/chime-desktop",
    ]
    return next((p for p in candidates if p.is_file() and os.access(p, os.X_OK)), None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8765, help="本机端口，设为 0 可自动选择")
    parser.add_argument("--bin", type=Path, help="chime-desktop 程序路径")
    parser.add_argument("--data-dir", type=Path, help="指定工作区目录")
    parser.add_argument("--origin", type=proxy_origin, help="受信任的私有 HTTPS 反向代理来源")
    parser.add_argument("--desktop-session", action="store_true", help=argparse.SUPPRESS)
    options = parser.parse_args()
    if not 0 <= options.port <= 65535:
        parser.error("端口需要在 0 到 65535 之间")
    base = Path(__file__).resolve().parent
    binary = options.bin.expanduser().absolute() if options.bin else default_bin(base)
    if not binary or not binary.is_file() or not os.access(binary, os.X_OK):
        parser.error("找不到 chime-desktop，请用 --bin 指定可执行文件")
    command = [str(binary)]
    if options.data_dir:
        command.extend(["--data-dir", str(options.data_dir.expanduser().absolute())])
    try:
        with Gateway(options.port, command, read_assets(base), options.origin) as server:
            if options.desktop_session:
                # Stdin is the owning desktop's pipe. A crash or force-quit
                # must not leave an unattended gateway running.
                def parent_closed():
                    sys.stdin.buffer.read(1)
                    server.shutdown()

                threading.Thread(target=parent_closed, daemon=True).start()
                print(json.dumps({"port": server.server_port, "token": server.token}), flush=True)
                server.serve_forever(poll_interval=0.25)
                return
            print(f"Chime 仅在本机监听 http://127.0.0.1:{server.server_port}/")
            if options.origin:
                print(f"信任的私有代理 {options.origin}")
            print("请使用 SSH 转发或已配置的私有 HTTPS 代理。按 Ctrl+C 停止。")
            print(f"本次连接码 {server.token}", flush=True)
            server.serve_forever()
    except KeyboardInterrupt:
        pass
    except OSError as e:
        parser.error(f"手机服务无法启动。{e}")


if __name__ == "__main__":
    main()
