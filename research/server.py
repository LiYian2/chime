"""Read-only HTTPS listener for a single author and explicitly paired readers."""

from __future__ import annotations

import asyncio
import hashlib
import ipaddress
import json
import re
import signal
import socket
import ssl
import time
from collections import deque
from pathlib import Path

from aiohttp import web

from . import gateway
from .access import SESSION_SECONDS, Devices
from .catalog import Catalog, encode
from .storage import private_file

COOKIE = "__Host-chime-research"
WEB = Path(__file__).parent / "web"
ASSETS = {
    "index.html": "text/html",
    "app.js": "text/javascript",
    "client.js": "text/javascript",
    "style.css": "text/css",
    "icon.svg": "image/svg+xml",
    "icon-192.png": "image/png",
    "icon-512.png": "image/png",
    "manifest.webmanifest": "application/manifest+json",
    "sw.js": "text/javascript",
}
HEADERS = {
    "Cache-Control": "no-store",
    "Referrer-Policy": "no-referrer",
    "X-Content-Type-Options": "nosniff",
    "X-Frame-Options": "DENY",
    "Cross-Origin-Resource-Policy": "same-origin",
    "Cross-Origin-Opener-Policy": "same-origin",
    "Permissions-Policy": "camera=(), microphone=(), geolocation=(), payment=()",
    "Content-Security-Policy": (
        "default-src 'self'; base-uri 'none'; object-src 'none'; frame-src 'none'; "
        "img-src 'self'; form-action 'none'; frame-ancestors 'none'; connect-src 'self'"
    ),
}


def error(status):
    return web.json_response({"error": status}, status=status)


def response(data):
    reply = web.Response(
        body=encode(data).encode("utf-8"),
        content_type="application/json",
        zlib_executor_size=128 * 1024,
    )
    if reply.body and len(reply.body) > 4096:
        reply.enable_compression()
    return reply


def strict_json(raw):
    def unique(pairs):
        fields = dict(pairs)
        if len(fields) != len(pairs):
            raise ValueError("请求字段重复")
        return fields

    return json.loads(raw, object_pairs_hook=unique)


def application(
    catalog: Catalog,
    devices: Devices,
    *,
    host: str,
    network: str,
    quote_binary: Path | None = None,
    top_status: Path | None = None,
    watch_socket: Path | None = None,
):
    if not catalog.readonly:
        raise ValueError("网页进程必须以只读方式打开研究库")
    subnet = ipaddress.ip_network(network)
    if (
        subnet.version != 4
        or not subnet.is_private
        or subnet.prefixlen < 16
        or subnet.network_address.is_unspecified
        or subnet.network_address.is_link_local
    ):
        raise ValueError("请指定明确的内网 IPv4 网段")
    expected = "https://" + host
    assets = {name: (WEB / name).read_bytes() for name in ASSETS}
    version = hashlib.sha256(b"\0".join(assets.values())).hexdigest()[:20]
    assets["sw.js"] = assets["sw.js"].replace(b"__ASSET_VERSION__", version.encode())
    attempts = {}
    capacity = asyncio.Semaphore(6)
    quotes = None
    if quote_binary:
        from .quotes import QuoteFeed

        quotes = QuoteFeed(catalog, quote_binary)

    @web.middleware
    async def boundary(request, handler):
        try:
            remote = ipaddress.ip_address(request.remote)
            origin = request.headers.getall("Origin", [])
            origin_required = request.method not in {"GET", "HEAD"}
            navigation = (
                request.path in ("/", "/index.html")
                and request.method == "GET"
                and request.headers.get("Sec-Fetch-Mode") == "navigate"
            )
            if (
                remote not in subnet
                or request.headers.getall("Host", []) != [host]
                or ((origin or origin_required) and origin != [expected])
                or (
                    not navigation
                    and request.headers.get("Sec-Fetch-Site", "none")
                    not in {"none", "same-origin"}
                )
            ):
                reply = error(403)
            elif origin_required and (
                request.content_type != "application/json"
                or "Content-Encoding" in request.headers
            ):
                reply = error(415)
            elif request.path != "/api/sync" and request.query_string:
                reply = error(400)
            else:
                async with capacity:
                    async with asyncio.timeout(15):
                        reply = await handler(request)
        except web.HTTPException as exc:
            reply = error(exc.status)
        except (TimeoutError, OSError):
            reply = error(503)
        except Exception:  # noqa: BLE001 - redact unexpected failures at the HTTP boundary
            # Never echo request data, filesystem paths or library values.
            reply = error(500)
        reply.headers.update(HEADERS)
        return reply

    async def identity(request):
        return await asyncio.to_thread(
            devices.authenticate, request.cookies.get(COOKIE)
        )

    async def pair(request):
        now = time.monotonic()
        queue = attempts.setdefault(request.remote, deque())
        while queue and now - queue[0] > 60:
            queue.popleft()
        if len(queue) >= 10:
            return error(429)
        queue.append(now)
        try:
            obj = await request.json(loads=strict_json)
        except (ValueError, LookupError):
            return error(400)
        if not isinstance(obj, dict) or obj.keys() != {"code"}:
            return error(400)
        paired = await asyncio.to_thread(devices.pair, obj["code"])
        if not paired:
            return error(401)
        secret = paired.pop("token")
        reply = response(paired)
        reply.set_cookie(
            COOKIE,
            secret,
            path="/",
            secure=True,
            httponly=True,
            samesite="Strict",
            max_age=SESSION_SECONDS,
        )
        return reply

    async def logout(request):
        who = await identity(request)
        if who:
            await asyncio.to_thread(devices.revoke, who["device"], actor="device")
        reply = response({"ok": True})
        reply.set_cookie(
            COOKIE,
            "",
            path="/",
            secure=True,
            httponly=True,
            samesite="Strict",
            max_age=0,
        )
        return reply

    async def sync(request):
        who = await identity(request)
        if not who:
            return error(401)
        params = {}
        for k, v in request.query.items():
            if k in params or len(v) > 80:
                return error(400)
            if k in {"after", "limit", "until"} and re.fullmatch("[0-9]{1,15}", v):
                params[k] = int(v)
            elif k in {"last", "library"}:
                params[k] = v
            else:
                return error(400)
        if not 1 <= params.get("limit", 96) <= 128:
            return error(400)
        try:
            feed = await asyncio.to_thread(catalog.feed, **params)
        except ValueError:
            return error(409)
        mode = "read"
        if watch_socket:
            status, body = await gateway.request(
                watch_socket, "mode", request.cookies.get(COOKIE), {}
            )
            if status == 401:
                return error(401)
            if status == 200 and body.get("mode") in ("add", "trial"):
                mode = body["mode"]
        return response({**feed, **who, "watch_mode": mode})

    async def prices(request):
        if not await identity(request):
            return error(401)
        if quotes is None:
            return error(503)
        try:
            data = await request.json(loads=strict_json)
            if not isinstance(data, dict) or data.keys() != {"symbols"}:
                return error(400)
            feed = await quotes.read(data["symbols"])
            if top_status:
                from .top import read_status

                feed["top"] = await asyncio.to_thread(read_status, top_status, catalog)
        except (ValueError, LookupError):
            return error(400)
        if not await identity(request):
            return error(401)
        return response(feed)

    async def watch(request):
        if not await identity(request):
            return error(401)
        if not watch_socket:
            return error(403)
        op = request.match_info["op"]
        try:
            data = await request.clone(client_max_size=8192).json(loads=strict_json)
        except (ValueError, LookupError, RecursionError):
            return error(400)
        expected_keys = {"items", "plan"} if op == "add" else {"items"}
        if not isinstance(data, dict) or data.keys() != expected_keys:
            return error(400)
        status, body = await gateway.request(
            watch_socket, op, request.cookies.get(COOKIE), data
        )
        return response(body) if status == 200 else error(status)

    async def report(request):
        if not await identity(request):
            return error(401)
        try:
            doc = await asyncio.to_thread(catalog.report, request.match_info["digest"])
        except KeyError:
            return error(404)
        return response(doc)

    async def asset(request):
        name = request.path[1:] or "index.html"
        if name not in ASSETS:
            return error(404)
        return web.Response(body=assets[name], content_type=ASSETS[name])

    app = web.Application(
        middlewares=[boundary],
        client_max_size=1024,
        handler_args={"auto_decompress": False},
    )
    app.router.add_post("/api/pair", pair)
    app.router.add_post("/api/logout", logout)
    app.router.add_get("/api/sync", sync)
    app.router.add_post("/api/quotes", prices)
    app.router.add_post("/api/watch/{op:inspect|preview|add}", watch)
    app.router.add_get("/api/reports/{digest:[0-9a-f]{64}}", report)
    app.router.add_get("/", asset)
    app.router.add_get("/{asset}", asset)
    return app


async def _listen(app, sock, context, interface, original_index):
    # Linux binds to an interface index. If the VPN creates another adapter
    # with the same name, systemd must restart us to bind to the replacement.
    stop = asyncio.Event()
    loop = asyncio.get_running_loop()
    loop.add_signal_handler(signal.SIGTERM, stop.set)
    runner = web.AppRunner(
        app,
        access_log=None,
        shutdown_timeout=8,
        keepalive_timeout=20,
        handler_cancellation=True,
    )
    await runner.setup()
    try:
        await web.SockSite(runner, sock, ssl_context=context).start()
        while not stop.is_set():
            try:
                await asyncio.wait_for(stop.wait(), timeout=30)
            except TimeoutError:
                if socket.if_nametoindex(interface) != original_index:
                    raise OSError("虚拟网卡已重建，需要重新绑定") from None
    finally:
        await runner.cleanup()
        loop.remove_signal_handler(signal.SIGTERM)


def serve(
    catalog,
    devices,
    *,
    bind,
    port,
    network,
    interface,
    cert: Path,
    key: Path,
    quote_binary=None,
    top_status=None,
    watch_socket=None,
):
    ip = ipaddress.IPv4Address(bind)
    if (
        ip not in ipaddress.ip_network(network)
        or ip.is_unspecified
        or ip.is_multicast
        or not 1024 <= port <= 65535
        or not interface
    ):
        raise ValueError("请为监听端指定有效的网卡、网段和地址")
    original_index = socket.if_nametoindex(interface)
    app = application(
        catalog,
        devices,
        host=f"{ip}:{port}",
        network=network,
        quote_binary=quote_binary,
        top_status=top_status,
        watch_socket=watch_socket,
    )
    private_file(key)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(cert, keyfile=key)
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.setsockopt(
            socket.SOL_SOCKET, socket.SO_BINDTODEVICE, interface.encode() + b"\0"
        )
        sock.bind((str(ip), port))
        try:
            asyncio.run(_listen(app, sock, context, interface, original_index))
        except KeyboardInterrupt:
            pass
