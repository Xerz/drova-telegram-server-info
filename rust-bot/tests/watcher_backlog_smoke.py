"""Reproduce the 10,001-row paging stall and recover from a simulated process crash."""
import http.server
import json
import os
import pathlib
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

BINARY = str(pathlib.Path(sys.argv[1]).resolve())
STREAM = "00000000-0000-0000-0000-000000000001"
KEY = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
OBSERVED = "2026-01-02T00:00:00Z"
bootstrap = threading.Event()
first_budget = threading.Event()
release_page = threading.Event()
delivered = threading.Event()
deliveries = []
cursor_trace = []


class Stub(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send_json(self, doc):
        data = json.dumps(doc).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_GET(self):
        path = urllib.parse.urlsplit(self.path)
        if path.path == "/v2/events":
            assert self.headers["Authorization"] == "Bearer fixture-only"
            cursor = urllib.parse.parse_qs(path.query)["cursor"][0]
            start = int(cursor.rsplit(":", 1)[1])
            cursor_trace.append(start)
            end = min(start + 500, 10001)
            if start == 10000 and not release_page.is_set():
                first_budget.set()
                if not release_page.wait(12):
                    return self.send_error(503)
            rows = []
            for seq in range(start + 1, end + 1):
                chosen = seq in (1, 10001)
                rows.append({"id": "steam:1" if chosen else "steam:2", "provider": "steam",
                             "title": f"entry-{seq}", "seq": seq, "stream_id": STREAM,
                             "buildid": "123", "observed_at": OBSERVED,
                             "news_url": "https://store.steampowered.com/news/app/1"})
            return self.send_json({"events": rows, "has_more": end < 10001,
                                   "next_cursor": f"{STREAM}:{end}"})
        values = {"/accounting/myaccount": {"uuid": "fixture-owner"},
                  "/server-manager/servers": [],
                  "/product-manager/product/listfull2": []}
        if path.path not in values:
            return self.send_error(404)
        return self.send_json(values[path.path])

    def do_POST(self):
        action = self.path.rsplit("/", 1)[-1]
        args = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        result = True
        if action == "getMe":
            result = {"id": 123, "username": "BacklogFixture"}
        elif action == "getUpdates":
            if not bootstrap.is_set() and args["offset"] == 0:
                result = [{"update_id": 1, "message": {"from": {"id": 42}, "message_id": 1,
                    "chat": {"id": 42, "type": "private"}, "text": "/token fixture-only"}}]
            else:
                time.sleep(.025)
                result = []
        elif action == "sendMessage":
            if "Бот подключен" in args["text"]:
                bootstrap.set()
            if args["text"].startswith("<b>Обновления игр в Steam</b>"):
                deliveries.append(args["text"])
                delivered.set()
        elif action not in {"setMyCommands", "deleteMessage"}:
            return self.send_error(404)
        self.send_json({"ok": True, "result": result})


def close(child, crash=False):
    if child.poll() is None:
        child.kill() if crash else child.terminate()
    out, err = child.communicate(timeout=10)
    if not crash:
        assert child.returncode == 0, (out, err)


def wait_for(predicate, seconds=12):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        if predicate():
            return
        time.sleep(.05)
    assert predicate(), (cursor_trace, deliveries)


with tempfile.TemporaryDirectory() as root:
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub) as server:
        server.daemon_threads = True
        url = f"http://127.0.0.1:{server.server_port}"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        path = pathlib.Path(root, "fixture.sqlite3")
        env = {**os.environ, "TZ": "UTC", "TELEGRAM_BOT_TOKEN": "123:fixture-only",
               "BOT_SECRET_KEY": KEY,
               "TELEGRAM_API_BASE": url, "DROVA_BASE_URL": url,
               "STEAM_WATCHER_TOKEN": "fixture-only",
               "STEAM_WATCHER_URL": url, "RUST_PORT_TEST_NOTICE_SECONDS": "1",
               "RUST_BOT_REQUIRE_MIGRATED": "0", "RUST_BOT_DB": str(path)}

        def start(enabled):
            return subprocess.Popen([BINARY], cwd=root,
                env={**env, "GAME_UPDATES_ENABLED": str(enabled).lower()},
                stdout=subprocess.PIPE, stderr=subprocess.PIPE)

        first = start(False)
        try:
            assert bootstrap.wait(8), "missing initial fixture profile"
        finally:
            close(first)
        with sqlite3.connect(path) as db:
            db.execute(
                "INSERT INTO notice_subscriptions"
                "(chat_id,kind,target,mode,cursor,initialized,game_policy)"
                " VALUES(42,'games',42,'selected:steam:1',?,1,?)",
                (f"{STREAM}:0", json.dumps({"enabled_since": 0, "selected": {"steam:1": 0}})),
            )

        def saved():
            with sqlite3.connect(path) as db:
                return db.execute(
                    "SELECT cursor FROM notice_subscriptions WHERE kind='games'"
                ).fetchone()[0]

        middle = start(True)
        try:
            assert first_budget.wait(12), cursor_trace
            assert saved() == f"{STREAM}:10000", (saved(), cursor_trace)
            assert not deliveries
        finally:
            close(middle, crash=True)
            release_page.set()

        end = start(True)
        try:
            wait_for(lambda: saved() == f"{STREAM}:10001")
            with sqlite3.connect(path) as db:
                rows = db.execute(
                    "SELECT event_key FROM notice_events WHERE kind='games' ORDER BY rowid"
                ).fetchall()
                assert rows == [(f"{STREAM}:1",), (f"{STREAM}:10001",)], rows
                db.execute("UPDATE notice_events SET due=0 WHERE kind='games'")
            assert delivered.wait(5), "pending game events did not reach fake Telegram"
            assert deliveries == [
                "<b>Обновления игр в Steam</b>\nОбнаружены: 2026-01-02 00:00–00:00\n\n"
                '• <a href="https://store.steampowered.com/news/app/1">entry-10001</a>'
                " — 00:00 · обновлений: 2"
            ], deliveries
            def no_pending():
                with sqlite3.connect(path) as db:
                    return (
                        db.execute(
                            "SELECT COUNT(*) FROM notice_events WHERE body IS NOT NULL"
                        ).fetchone()[0]
                        == 0
                    )

            wait_for(no_pending)
            assert cursor_trace.count(0) == 1, cursor_trace
        finally:
            close(end)
print("Offline 10,001-event watcher backlog and crash recovery passed")
