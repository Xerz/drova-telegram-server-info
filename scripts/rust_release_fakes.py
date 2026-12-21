"""Standard library only. Run in the trusted Python container with --network none."""

from __future__ import annotations

import http.server
import json
import sys
import time
from collections import Counter
from contextlib import closing
from datetime import datetime
from http.client import HTTPConnection
from typing import Any
from urllib.parse import urlsplit

HOST = "127.0.0.1"
PORT = 18080


class Server(http.server.HTTPServer):
    def __init__(self, address: tuple[str, int], handler: type[http.server.BaseHTTPRequestHandler]):
        self.calls: Counter[str] = Counter()
        super().__init__(address, handler)


class Handler(http.server.BaseHTTPRequestHandler):
    server: Server

    def log_message(self, *_: object) -> None:
        pass

    def reply(self, status: int, data: object) -> None:
        body = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def reject(self) -> None:
        self.server.calls["blocked"] += 1
        self.reply(403, {"ok": False})

    def send_error(self, code: int, message: str | None = None, explain: str | None = None) -> None:
        # Count unsupported HTTP methods rather than letting them disappear as 501s.
        self.reject()

    def do_GET(self) -> None:
        path = urlsplit(self.path).path
        if path == "/proof":
            self.reply(200, self.server.calls)
            return
        name = {
            "/product-manager/product/listfull2": "catalog",
            "/session-manager/sessions": "sessions",
            "/v2/events": "events",
        }.get(path)
        if name is None:
            self.reject()
            return
        self.server.calls[name] += 1
        self.reply(503, {"ok": False})

    def do_POST(self) -> None:
        action = self.path.removeprefix("/bot123:fixture-only/")
        if action == self.path or action not in {"getMe", "setMyCommands", "getUpdates"}:
            self.reject()
            return
        size = int(self.headers.get("Content-Length", "0"))
        if not 0 < size <= 65536:
            self.reject()
            return
        self.rfile.read(size)
        self.server.calls[action] += 1
        if action == "getUpdates":
            time.sleep(0.2)
        result = {
            "getMe": {"id": 123, "username": "SandboxFixture"},
            "setMyCommands": True,
            "getUpdates": [],
        }
        self.reply(200, {"ok": True, "result": result[action]})


def fetch(port: int, path: str) -> dict[str, Any]:
    with closing(HTTPConnection(HOST, port, timeout=2)) as conn:
        conn.request("GET", path, headers={"Authorization": "Bearer fixture-only"})
        response = conn.getresponse()
        if response.status != 200:
            raise RuntimeError("unavailable")
        data: dict[str, Any] = json.loads(response.read(65536))
        return data


def probe(port: int = PORT, watcher: int = 8080) -> dict[str, Any]:
    deadline = time.monotonic() + 5
    while True:
        try:
            proof = fetch(port, "/proof")
            break
        except ConnectionRefusedError:
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.1)
    try:
        data = fetch(watcher, "/health")
        if data.get("status") == "ok" and data.get("checked_at"):
            proof["checked"] = datetime.fromisoformat(data["checked_at"]).timestamp()
    except (OSError, ValueError, RuntimeError):
        pass
    return proof


if __name__ == "__main__":
    if sys.argv[1:] == ["probe"]:
        print(json.dumps(probe()))
    else:
        with Server((HOST, PORT), Handler) as server:
            server.serve_forever()
