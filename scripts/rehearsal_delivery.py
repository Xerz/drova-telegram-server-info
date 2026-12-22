"""Loopback delivery checks for synthetic, already imported Rust stores."""

from __future__ import annotations

import argparse
import json
import os
import socket
import sqlite3
import subprocess
import tempfile
import threading
import time
from collections.abc import Callable, Iterator
from contextlib import closing, contextmanager
from datetime import UTC, datetime
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
from zoneinfo import ZoneInfo

from rehearsal_fixtures import CHANNEL, CHAT, OWNER, PARTS, STREAM, TITLE, TOKEN

if not __debug__:
    raise RuntimeError("rehearsal needs Python assertions enabled")

BEARER = "fixture-watcher"
BOT_ID = 123
HOST = "127.0.0.1"


def expected_game(observed_at: datetime = datetime(2026, 1, 2, 0, 0, 42, tzinfo=UTC)) -> str:
    local = observed_at.astimezone(ZoneInfo("Europe/Moscow"))
    return (
        "<b>Обновления игр в Steam</b>\n"
        f"Обнаружены: {local:%Y-%m-%d %H:%M}–{local:%H:%M}\n\n"
        f'• <a href="https://store.steampowered.com/news/app/730">{TITLE}</a> — {local:%H:%M}'
    )


def bot_env(bot_db: Path, key: str, endpoint: str, watcher_url: str) -> dict[str, str]:
    return {
        "PATH": os.environ["PATH"],
        "TZ": "UTC",
        "RUST_BOT_REQUIRE_MIGRATED": "1",
        "RUST_BOT_DB": str(bot_db),
        "BOT_SECRET_KEY": key,
        "TELEGRAM_BOT_TOKEN": f"{BOT_ID}:fixture-only",
        "TELEGRAM_API_BASE": endpoint,
        "DROVA_BASE_URL": endpoint,
        "RUST_PORT_TEST_NOTICE_SECONDS": "1",
        "GAME_UPDATES_ENABLED": "true",
        "STEAM_WATCHER_TOKEN": BEARER,
        "STEAM_WATCHER_URL": watcher_url,
    }


def watcher_env(watcher_db: Path, endpoint: str, port: int, steamcmd: Path) -> dict[str, str]:
    return {
        "PATH": os.environ["PATH"],
        "RUST_WATCHER_REQUIRE_PREPARED": "1",
        "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{watcher_db}",
        "STEAM_WATCHER_TOKEN": BEARER,
        "STEAM_API_HOST": HOST,
        "STEAM_API_PORT": str(port),
        "DROVA_BASE_URL": endpoint,
        "UPDATE_PROVIDERS": "steam",
        "STEAMCMD_PATH": str(steamcmd),
        "STEAM_POLL_SECONDS": "1",
        "STEAM_COMMAND_TIMEOUT": "3",
        "STEAM_STARTUP_TIMEOUT": "3",
    }


def write_steamcmd(path: Path) -> None:
    """Produce only the PTY protocol used by the watcher. Works in the slim image."""
    path.write_text(
        r"""#!/bin/sh
set -eu
printf 'Steam>'
while IFS= read -r command; do
    case "$command" in
        'login anonymous') echo 'Logged in OK' ;;
        'app_info_update 1') ;;
        'app_info_print 730')
            build=$(cat "$(dirname "$0")/build")
            printf '"730" { "depots" { "branches" { "public" { "buildid" "%s" } } } }\n' "$build"
            ;;
        *) exit 1 ;;
    esac
    printf 'Steam>'
done
""",
        encoding="utf-8",
    )
    path.chmod(0o755)


class FakeApi(HTTPServer):
    def __init__(self, *, retry: bool, log: Path | None) -> None:
        super().__init__((HOST, 0), Handler)
        self.url = f"http://{HOST}:{self.server_port}"
        self.calls = self.scans = self.menus = 0
        self.sends: list[tuple[int, str]] = []
        self.checked: set[int] = set()
        self.retry = retry
        self.log = log
        self.failed = False

    def handle_error(self, *_: object) -> None:
        # Surface request validation errors to the runner without printing request data.
        self.failed = True
        if self.log:
            self.log.with_suffix(".failed").touch()


class Handler(BaseHTTPRequestHandler):
    server: FakeApi
    timeout = 3

    def log_message(self, *_: object) -> None:
        pass

    def reply(self, body: object, status: int = 200) -> None:
        data = json.dumps(body).encode()
        try:
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass  # The bot cancels getUpdates on notice ticks and shutdown.

    def do_GET(self) -> None:
        url = urlsplit(self.path)
        if url.path == "/product-manager/product/listfull2":
            self.reply(
                [
                    {
                        "productId": "fixture",
                        "title": TITLE,
                        "requiredAccount": "Steam",
                        "inShopUrl": "https://store.steampowered.com/app/730/",
                    }
                ]
            )
        else:
            assert url.path == "/session-manager/sessions"
            assert parse_qs(url.query) == {"merchant_id": [OWNER], "limit": ["1000"]}
            assert self.headers["X-Auth-Token"] == TOKEN
            self.server.scans += 1
            self.reply({"sessions": []})

    def do_POST(self) -> None:
        api = self.server
        api.calls += 1
        method = self.path.rsplit("/", 1)[-1]
        args = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        result: object
        record: dict[str, object] = {"method": method, "ok": True}
        if method == "getMe":
            result = {"id": BOT_ID, "username": "FixtureBot"}
        elif method == "setMyCommands":
            names = [entry["command"] for entry in args["commands"]]
            assert names[:5] == ["sessions", "current", "account_menu", "usage", "help"]
            assert len(names) == len(set(names))
            assert {"game_updates", "feedback_notifications"} <= set(names)
            api.menus += 1
            result = True
        elif method == "getUpdates":
            time.sleep(0.05)
            result = []
        elif method == "getChat":
            assert args["chat_id"] == CHANNEL
            result = {"id": CHANNEL, "type": "channel", "title": "Synthetic"}
        elif method == "getChatMember":
            assert args["chat_id"] == CHANNEL and args["user_id"] in (CHAT, BOT_ID)
            api.checked.add(args["user_id"])
            result = {"status": "administrator", "can_post_messages": True}
        elif method == "sendMessage":
            assert args["parse_mode"] == "HTML"
            chat, body = args["chat_id"], args["text"]
            if chat == CHANNEL:
                assert api.checked == {CHAT, BOT_ID}
                api.checked.clear()
            api.sends.append((chat, body))
            if api.retry and body == PARTS[1]:
                api.retry = False
                self.reply({"ok": False}, 503)
                return
            record.update(chat_id=chat, text=body)
            result = {"message_id": len(api.sends)}
        else:
            raise AssertionError("unexpected Telegram request")
        if api.log:
            with api.log.open("a", encoding="utf-8") as log:
                log.write(json.dumps(record) + "\n")
        self.reply({"ok": True, "result": result})


@contextmanager
def fake_api(*, retry: bool = False, log: Path | None = None) -> Iterator[FakeApi]:
    with FakeApi(retry=retry, log=log) as api:
        thread = threading.Thread(target=api.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        try:
            yield api
        finally:
            api.shutdown()
            thread.join(timeout=4)
        assert not api.failed, "invalid request to loopback fixture"


@contextmanager
def service(binary: Path, env: dict[str, str], folder: Path) -> Iterator[subprocess.Popen[bytes]]:
    proc = subprocess.Popen(
        [binary], env=env, cwd=folder, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    )
    try:
        yield proc
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=8)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=3)
            raise
        assert proc.returncode == 0, f"{binary.name} did not shut down cleanly"


def wait_for(label: str, ready: Callable[[], bool], *children: subprocess.Popen[bytes]) -> None:
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        assert all(child.poll() is None for child in children), f"child exited during {label}"
        if ready():
            return
        time.sleep(0.05)
    raise AssertionError(f"timeout waiting for {label}")


def feed_ready(
    port: int, start: int, end: int, observed: dict[int, datetime] | None = None
) -> bool:
    with closing(HTTPConnection(HOST, port, timeout=1)) as conn:
        try:
            conn.request(
                "GET",
                f"/v2/events?cursor={STREAM}%3A{start}",
                headers={"Authorization": f"Bearer {BEARER}"},
            )
            response = conn.getresponse()
        except (ConnectionError, TimeoutError):
            return False
        assert response.status == 200
        page = json.load(response)
        assert page["next_cursor"] == f"{STREAM}:{end}" and not page["has_more"]
        assert [event["seq"] for event in page["events"]] == ([end] if start != end else [])
        for event in page["events"]:
            assert event["id"] == "steam:730" and event["buildid"] == str(100 + end)
            if observed is not None:
                observed[end] = datetime.fromisoformat(event["observed_at"])
        return True


def cursor_at(db: sqlite3.Connection, seq: int) -> bool:
    row: tuple[str] | None = db.execute(
        "SELECT cursor FROM notice_subscriptions WHERE kind='games' AND chat_id=?", (CHAT,)
    ).fetchone()
    return row == (f"{STREAM}:{seq}",)


def release_game(db: sqlite3.Connection, seq: int = 42) -> bool:
    """Advance the synthetic hourly deadline only after the bot persisted the event."""
    if not cursor_at(db, seq):
        return False
    result = db.execute(
        "UPDATE notice_events SET due=0 WHERE chat_id=? AND kind='games' AND event_key=?",
        (CHAT, f"{STREAM}:{seq}"),
    )
    assert result.rowcount == 1, "cursor advanced without a matching game event"
    return True


def run_delivery(
    bot: Path, watcher: Path, bot_db: Path, watcher_db: Path, key: str, *, cursor: int = 41
) -> None:
    """Exercise only the writable synthetic candidates, including both service restarts."""
    with (
        tempfile.TemporaryDirectory(prefix="drova-fixture-") as directory,
        fake_api(retry=True) as api,
        closing(
            sqlite3.connect(bot_db.as_uri() + "?mode=rw", uri=True, isolation_level=None)
        ) as db,
    ):
        folder = Path(directory)
        steamcmd = folder / "steamcmd"
        write_steamcmd(steamcmd)
        build = folder / "build"
        build.write_text("142")
        with socket.socket() as available:
            available.bind((HOST, 0))
            port = available.getsockname()[1]
        watch_config = watcher_env(watcher_db, api.url, port, steamcmd)
        bot_config = bot_env(bot_db, key, api.url, f"http://{HOST}:{port}")

        def pending() -> bool:
            return bool(db.execute("SELECT 1 FROM notice_events WHERE body IS NOT NULL").fetchone())

        def deferred() -> bool:
            row: tuple[int] | None = db.execute(
                "SELECT attempts FROM notice_events WHERE kind='channel' AND body=?",
                (PARTS[1],),
            ).fetchone()
            return row == (3,)

        observed: dict[int, datetime] = {}

        def check_sends() -> None:
            assert [text for chat, text in api.sends if chat == CHANNEL] == [
                PARTS[1],
                PARTS[1],
                PARTS[2],
            ]
            assert [text for chat, text in api.sends if chat == CHAT] == [
                expected_game(),
                expected_game(observed[43]),
            ]
            assert len(api.sends) == 5
            assert not pending() and cursor_at(db, 43)
            assert db.execute(
                "SELECT event_key FROM notice_events WHERE kind='games' ORDER BY rowid"
            ).fetchall() == [(f"{STREAM}:42",), (f"{STREAM}:43",)]

        assert cursor_at(db, cursor) and pending()
        with service(watcher, watch_config, folder) as watch:
            wait_for("restored journal", lambda: feed_ready(port, cursor, 42), watch)
            with service(bot, bot_config, folder) as app:
                wait_for("multipart retry", deferred, watch, app)
                wait_for("cursor 42", lambda: release_game(db), watch, app)
                # The failed channel part blocks its own queue, not the personal game digest.
                scans = api.scans
                wait_for("deferred poll", lambda: api.scans >= scans + 2, watch, app)
                assert [text for chat, text in api.sends if chat == CHANNEL] == [PARTS[1]]
                personal = [text for chat, text in api.sends if chat == CHAT]
                assert personal == [expected_game()], personal
                db.execute("UPDATE notice_events SET due=0 WHERE body=?", (PARTS[1],))
                wait_for("acknowledged parts and 42", lambda: not pending(), watch, app)

                # The watcher must append the next event itself, through its PTY.
                (folder / "next").write_text("143")
                (folder / "next").replace(build)
                wait_for("cursor 43", lambda: release_game(db, 43), watch, app)
                assert feed_ready(port, 42, 43, observed)
                wait_for("acknowledged 43", lambda: not pending(), watch, app)
        check_sends()
        scans = api.scans
        with service(watcher, watch_config, folder) as watch:
            wait_for("restored end of journal", lambda: feed_ready(port, 43, 43), watch)
            with service(bot, bot_config, folder) as app:
                wait_for("post-restart polls", lambda: api.scans >= scans + 2, watch, app)
        assert api.menus == 2
        check_sends()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Run the Docker fixture's loopback server")
    parser.add_argument("--sidecar", type=Path, required=True)
    root = parser.parse_args().sidecar
    with fake_api(log=root / "calls.jsonl") as server:
        (root / "ready").write_text(server.url)
        while not server.failed:
            time.sleep(0.1)
        raise SystemExit("invalid request to loopback fixture")
