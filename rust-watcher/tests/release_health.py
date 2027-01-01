#!/usr/bin/env python3
"""Release evidence from a real watcher, a loopback catalog and a synthetic PTY."""

import contextlib
import http.server
import json
import os
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

if not __debug__:
    raise RuntimeError("release tests require assertions")

BIN = str(Path(sys.argv[1]).resolve())
HOST = "127.0.0.1"
TOKEN = "fixture-only"
KEYS = {"version", "ready", "drained", "uncertain", "updated_at", "reason"}


class Catalog(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        assert self.path == "/product-manager/product/listfull2?limit=500&offset=0"
        products = [
            {
                "productId": str(n),
                "title": f"game-{n}",
                "requiredAccount": "Steam",
                "inShopUrl": f"https://store.steampowered.com/app/{n}/",
            }
            for n in (100, 200)
        ]
        payload = json.dumps(products).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *_):
        pass


def state(path):
    data = json.loads(path.read_bytes())
    assert set(data) == KEYS and data["version"] == 1
    assert type(data["updated_at"]) is int
    assert 0 <= time.time() - data["updated_at"] < 15
    assert type(data["ready"]) is type(data["drained"]) is type(data["uncertain"]) is bool
    assert data["ready"] == (data["reason"] in ("ok", "partial"))
    assert data["drained"] == (data["reason"] == "drained")
    assert data["uncertain"] == (data["reason"] in ("storage_error", "stopping", "interrupted"))
    assert path.stat().st_mode & 0o777 == 0o600
    return data


def wait(proc, test, what, timeout=9):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        assert proc.poll() is None, f"early watcher exit waiting for {what}"
        if test():
            return
        time.sleep(0.04)
    raise AssertionError(f"no evidence of {what}")


@contextlib.contextmanager
def running(env, root):
    proc = subprocess.Popen([BIN], env=env, cwd=root)
    try:
        yield proc
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=9)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
                raise


def main(root, endpoint):
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        port = sock.getsockname()[1]
    db = root / "synthetic.db"
    path = root / "release.json"
    mode = root / "mode"
    steam = root / "fake"
    steam.write_text(f"""#!{sys.executable}
import sys, time
from pathlib import Path
print("Steam>", end="", flush=True)
for raw in sys.stdin:
    command = raw.strip()
    if command == "login anonymous":
        print("OK")
    elif command.startswith("app_info_print "):
        ident = command.split()[-1]
        mode = Path("mode")
        if ident == "200" and mode.read_text() == "hold":
            Path("held").touch()
            while mode.read_text() == "hold":
                time.sleep(0.025)
        action = mode.read_text()
        if action != "none" and (ident == "100" or action != "partial"):
            build = "2" if action == "change" else "1"
            print('"' + ident + '" {{ "depots" {{ "branches" {{ "public" {{ '
                  + '"buildid" "' + build + '" }} }} }} }}')
    print("Steam>", end="", flush=True)
""")
    steam.chmod(0o700)
    env = {
        "PATH": os.environ["PATH"],
        "STEAM_API_HOST": HOST,
        "STEAM_API_PORT": str(port),
        "STEAM_WATCHER_TOKEN": TOKEN,
        "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{db}",
        "STEAMCMD_PATH": str(steam),
        "STEAM_STARTUP_TIMEOUT": "3",
        "STEAM_COMMAND_TIMEOUT": "30",
        "STEAM_POLL_SECONDS": "1",
        "DROVA_BASE_URL": endpoint,
        "RUST_RELEASE_STATE_FILE": str(path),
    }

    def cli(*args, expected=0, settings=env):
        result = subprocess.run(
            [BIN, *args], env=settings, cwd=root, timeout=8, capture_output=True
        )
        assert result.returncode == expected
        assert TOKEN.encode() not in result.stderr

    def journal():
        with contextlib.closing(sqlite3.connect(db)) as conn:
            return conn.execute("SELECT count(*) FROM update_journal").fetchone()[0]

    def reason(name):
        return path.exists() and state(path)["reason"] == name

    cli("--prepare-db")
    assert not path.exists()
    for suffix in ("", "-wal", "-shm", "-journal"):
        protected = Path(f"{db}{suffix}")
        cli(expected=1, settings=env | {"RUST_RELEASE_STATE_FILE": str(protected)})
        if suffix:
            assert not protected.exists()
    cli("--check-db", str(db))
    env["RUST_WATCHER_REQUIRE_PREPARED"] = "1"
    mode.write_text("hold")
    with running(env, root) as proc:
        wait(proc, lambda: (root / "held").exists(), "unfinished Steam scan")
        wait(proc, lambda: reason("ok"), "one committed observation before end of scan")
        assert journal() == 0
        first = state(path)["updated_at"]
        cli("--check-health")
        # A colliding second launch must not replace the first process's marker.
        cli(expected=1)
        assert state(path)["ready"]
        wait(proc, lambda: state(path)["updated_at"] > first, "heartbeat")
        assert state(path)["ready"] and journal() == 0
    assert proc.returncode == 0 and reason("drained")
    print("PASS first commit, heartbeat and shutdown during a blocked scan")

    mode.write_text("none")
    with running(env, root) as proc:
        wait(
            proc, lambda: reason("upstream_unavailable"), "all sources failed despite old baseline"
        )
        cli("--check-health")
        assert reason("upstream_unavailable")
        mode.write_text("partial")
        wait(proc, lambda: reason("partial"), "partial recovery with unchanged build")
        assert journal() == 0
        mode.write_text("change")
        wait(proc, lambda: reason("ok") and journal() == 1, "full recovery and update")
        with contextlib.closing(sqlite3.connect(db)) as conn:
            conn.execute(
                "CREATE TRIGGER broken BEFORE UPDATE ON update_objects "
                "BEGIN SELECT RAISE(FAIL,'fixture-only'); END"
            )
        wait(proc, lambda: reason("storage_error"), "SQLite write failure")
        with contextlib.closing(sqlite3.connect(db)) as conn:
            conn.execute("DROP TRIGGER broken")
        wait(proc, lambda: reason("ok"), "successful recheck after storage recovery")
    assert proc.returncode == 0 and reason("drained")
    print("PASS stale data rejected, partial recovery, update and SQLite fault")

    bad = env | {"STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{root / 'missing.db'}"}
    cli(expected=1, settings=bad)
    assert reason("storage_error")
    cli(expected=1, settings=env | {"STEAM_WATCHER_TOKEN": ""})
    assert reason("interrupted")
    with running(env, root) as proc:
        wait(proc, lambda: reason("ok"), "fresh unchanged observation after restart")
        assert journal() == 1
        with contextlib.closing(sqlite3.connect(db)) as conn:
            conn.execute("UPDATE update_journal SET payload='{}'")
            conn.commit()
        wait(proc, lambda: reason("storage_error"), "malformed journal tail")
    assert proc.returncode != 0 and reason("storage_error")
    print("PASS startup failures and unhealthy storage never report drained")

    empty = env | {
        "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{root / 'empty.db'}",
        "UPDATE_PROVIDERS": "epic",
    }
    cli("--prepare-db", settings=empty)
    with running(empty, root) as proc:
        wait(proc, lambda: reason("no_data"), "empty catalog is not readiness")
        proc.kill()
        assert proc.wait(timeout=5) != 0
    assert not state(path)["drained"]
    print("PASS forced exit never reports drained")


if __name__ == "__main__":
    with (
        tempfile.TemporaryDirectory() as work,
        http.server.ThreadingHTTPServer((HOST, 0), Catalog) as server,
    ):
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            main(Path(work).resolve(), f"http://{HOST}:{server.server_port}")
        finally:
            server.shutdown()
