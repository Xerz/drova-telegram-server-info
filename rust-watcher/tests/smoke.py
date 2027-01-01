#!/usr/bin/env python3
"""Offline entry-point test: fake catalog, real PTY, SQLite carry-over, V1 and V2 HTTP."""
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
import urllib.error
import urllib.request
from datetime import UTC, datetime
from pathlib import Path

STREAM = "01ef0cf5-3ad7-44b0-b43a-f22b1760e158"
TOKEN = "loopback-test-only"
BIN = str(Path(sys.argv[1]).resolve())
BOT = str(Path(sys.argv[2]).resolve()) if len(sys.argv) > 2 else None


def process_alive(pid):
    # Signal 0 checks existence without delivering a signal, including on macOS.
    try:
        os.kill(int(pid), 0)
    except ProcessLookupError:
        return False
    return True


class Catalog(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        assert self.path == "/product-manager/product/listfull2?limit=500&offset=0"
        products = [
            {"productId": "b", "title": "B", "requiredAccount": "Steam", "inShopUrl":
             "https://store.steampowered.com/app/730/"},
            {"productId": "a", "title": "A", "requiredAccount": "Steam", "inShopUrl":
             "https://store.steampowered.com/app/570/"},
            {"productId": "c", "title": "C", "requiredAccount": "Steam", "inShopUrl":
             "https://store.steampowered.com/app/440/"},
            {"productId": "d", "title": "D", "requiredAccount": "Steam", "inShopUrl":
             "https://store.steampowered.com/app/500/"},
            {"productId": "d5f88d94-87d5-11e7-bb31-000000003778", "title": "Fortnite",
             "requiredAccount": "Epic Games"},
            {"productId": "invalid", "title": "Fake", "requiredAccount": "Steam", "inShopUrl":
             "https://not-steam.invalid/app/999/"},
        ]
        body = json.dumps(products).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def pair_with_bot(directory, port, event):
    """Use the real Rust v2 watcher as the Rust bot's feed, with fake Telegram."""
    deliveries = []
    ready = threading.Event()

    class Telegram(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            method = self.path.rsplit("/", 1)[-1]
            args = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if method == "getMe":
                result = {"id": 123, "username": "SyntheticPair"}
            elif method == "setMyCommands":
                result = True
                ready.set()
            elif method == "getUpdates":
                time.sleep(.025)
                result = []
            elif method == "sendMessage":
                deliveries.append((args["chat_id"], args["text"]))
                result = {"message_id": 1}
            else:
                raise AssertionError(method)
            body = json.dumps({"ok": True, "result": result}).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            try:
                self.wfile.write(body)
            except BrokenPipeError:
                pass

        def log_message(self, *_):
            pass

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Telegram) as telegram:
        threading.Thread(target=telegram.serve_forever, daemon=True).start()
        database = directory / "paired-bot.sqlite3"
        endpoint = f"http://127.0.0.1:{telegram.server_port}"
        env = {
            "PATH": os.environ.get("PATH", ""),
            "TZ": "UTC",
            "TELEGRAM_BOT_TOKEN": "123:synthetic-pair",
            "BOT_SECRET_KEY": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            "TELEGRAM_API_BASE": endpoint,
            "DROVA_BASE_URL": endpoint,
            "RUST_BOT_DB": str(database),
            "RUST_PORT_TEST_NOTICE_SECONDS": "1",
            "GAME_UPDATES_ENABLED": "false",
            "STEAM_WATCHER_TOKEN": TOKEN,
            "STEAM_WATCHER_URL": f"http://127.0.0.1:{port}",
        }
        def bot_process():
            return subprocess.Popen([BOT], cwd=directory, env=env)

        def stop(child):
            child.terminate()
            try:
                assert child.wait(timeout=8) == 0
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise

        with bot_process() as child:
            try:
                assert ready.wait(8)
            finally:
                stop(child)

        with contextlib.closing(sqlite3.connect(database)) as conn:
            conn.execute("INSERT INTO profiles(chat_id,owner) VALUES(42,'synthetic')")
            conn.execute(
                "INSERT INTO notice_subscriptions(chat_id,kind,target,mode,cursor,initialized)"
                " VALUES(42,'games',42,'all',?,1)",
                (f"{STREAM}:41",),
            )
            conn.commit()
            env["GAME_UPDATES_ENABLED"] = "true"
            with bot_process() as child:
                try:
                    def queued():
                        return conn.execute(
                            "SELECT event_key,body FROM notice_events WHERE kind='games'"
                        ).fetchall()

                    keys = wait_for(queued, child)
                    assert [key for key, _ in keys] == [f"{STREAM}:42"], keys
                    assert f"<code>{event['buildid']}</code>" in keys[0][1], keys
                    assert conn.execute(
                        "SELECT cursor FROM notice_subscriptions WHERE kind='games'"
                    ).fetchone() == (f"{STREAM}:42",)
                    # Only advance the synthetic test's scheduled delivery time.
                    conn.execute("UPDATE notice_events SET due=0 WHERE event_key=?", [keys[0][0]])
                    conn.commit()
                    observed = datetime.fromisoformat(event["observed_at"]).astimezone(UTC)
                    expected = (
                        "<b>Обновления игр в Steam</b>\n"
                        f"Обнаружены: {observed:%Y-%m-%d %H:%M}–{observed:%H:%M}\n\n"
                        '• <a href="https://store.steampowered.com/news/app/730">B</a>'
                        f" — {observed:%H:%M}"
                    )
                    assert wait_for(lambda: deliveries, child)[0] == (42, expected), deliveries
                    wait_for(
                        lambda: conn.execute(
                            "SELECT COUNT(*) FROM notice_events WHERE body IS NOT NULL"
                        ).fetchone()[0]
                        == 0,
                        child,
                    )
                    assert len(deliveries) == 1
                finally:
                    stop(child)
        telegram.shutdown()


def create_legacy(db):
    with sqlite3.connect(db) as conn:
        conn.executescript("""
            CREATE TABLE alembic_version(version_num VARCHAR(32) NOT NULL PRIMARY KEY);
            INSERT INTO alembic_version VALUES ('0001_watcher');
            CREATE TABLE watcher_meta(id INTEGER NOT NULL PRIMARY KEY,
                stream_id VARCHAR(36) NOT NULL, catalog_updated_at FLOAT, checked_at FLOAT);
            CREATE TABLE watched_apps(appid INTEGER NOT NULL, branch VARCHAR(32) NOT NULL,
                title TEXT NOT NULL, active BOOLEAN NOT NULL, buildid VARCHAR(64),
                last_success_at FLOAT, error_code VARCHAR(64), PRIMARY KEY(appid, branch));
            CREATE TABLE watcher_events(seq INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
                appid INTEGER NOT NULL, branch VARCHAR(32) NOT NULL, title TEXT NOT NULL,
                previous_buildid VARCHAR(64) NOT NULL,
                buildid VARCHAR(64) NOT NULL, observed_at FLOAT NOT NULL);
            INSERT INTO watched_apps VALUES (730,'public','B',1,'100',1700000000,NULL);
            INSERT INTO watcher_events VALUES (41,730,'public','B','99','100',1700000000);
        """)
        conn.execute("INSERT INTO watcher_meta VALUES (1,?,1700000000,1700000000)", [STREAM])


def api(port, path, *, auth=True):
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        headers={"Authorization": f"Bearer {TOKEN}"} if auth else {},
    )
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        response = opener.open(request, timeout=1)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        return response.status, json.load(response)


def wait_for(predicate, proc, seconds=12):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise AssertionError(f"watcher exited with status {proc.returncode}")
        try:
            if result := predicate():
                return result
        except (urllib.error.URLError, ConnectionError):
            pass
        time.sleep(0.06)
    raise AssertionError("watcher did not reach expected condition")


@contextlib.contextmanager
def run(config):
    with subprocess.Popen([BIN], env=config) as proc:
        try:
            yield proc
        finally:
            proc.terminate()
            try:
                assert proc.wait(timeout=6) == 0
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise


def exercise(directory, catalog):
    db = directory / "watcher.sqlite"
    create_legacy(db)
    fake_script = directory / "fake_steamcmd"
    session_log = directory / "steamcmd.log"
    build_target = directory / "build"
    build_target.write_text("200")
    fake_script.write_text(f"""#!{sys.executable}
import os, sys, time
from datetime import UTC, datetime
from pathlib import Path
log = Path({str(session_log)!r})
target = Path({str(build_target)!r})
def line(value):
    with log.open("a") as out:
        print(os.getpid(), value, file=out)
assert not (set(os.environ) & {{"EPIC_CLIENT_ID", "EPIC_CLIENT_SECRET", "STEAM_WATCHER_TOKEN"}})
line("start")
assert all(os.isatty(fd) for fd in (0,1,2))
print("Steam>", end="", flush=True)
cold = True
for command in sys.stdin:
    command = command.strip()
    line(command)
    if command == "login anonymous":
        print("Logged in OK")
    elif command == "app_info_update 1":
        pass
    elif command == "app_info_print 570":
        print('"570" {{ "depots" {{ "branches" {{}} }} }}')
    elif command == "app_info_print 730":
        if cold:
            print("No app info in cache")
            cold = False
        else:
            print('"730" {{ "depots" {{ "branches" {{ "public" {{ "buildid" "'
                  + target.read_text() + '" }} }} }} }}')
    elif command == "app_info_print 440":
        time.sleep(40)
    else:
        raise AssertionError(command)
    print("Steam>", end="", flush=True)
""")
    fake_script.chmod(0o755)
    with socket.socket() as available:
        available.bind(("127.0.0.1", 0))
        port = available.getsockname()[1]
    config = {
        "PATH": os.environ.get("PATH", ""),
        "STEAM_WATCHER_TOKEN": TOKEN,
        "EPIC_CLIENT_ID": "fixture",
        "EPIC_CLIENT_SECRET": "fixture",
        "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{db}",
        "DROVA_BASE_URL": f"http://127.0.0.1:{catalog.server_port}",
        "STEAM_API_HOST": "127.0.0.1",
        "STEAM_API_PORT": str(port),
        "STEAMCMD_PATH": str(fake_script),
        "STEAM_POLL_SECONDS": "120",
        "STEAM_COMMAND_TIMEOUT": "0.5",
        "STEAM_STARTUP_TIMEOUT": "5",
    }

    assert (
        subprocess.run(
            [BIN, "--prepare-db"], env={**config, "UPDATE_PROVIDERS": "steam,unknown"}
        ).returncode
        != 0
    )
    with sqlite3.connect(db) as conn:
        assert (
            conn.execute("SELECT version_num FROM alembic_version").fetchone()[0] == "0001_watcher"
        )
    subprocess.run([BIN, "--prepare-db"], env=config, check=True)
    check_env = {"PATH": config["PATH"]}
    original = db.read_bytes()
    subprocess.run([BIN, "--check-db", str(db)], env=check_env, check=True)
    assert db.read_bytes() == original
    wal = db.with_name(db.name + "-wal")
    wal.touch()
    assert subprocess.run([BIN, "--check-db", str(db)], env=check_env).returncode != 0
    wal.unlink()
    assert not session_log.exists()
    with sqlite3.connect(db) as conn:
        assert (
            conn.execute("SELECT version_num FROM alembic_version").fetchone()[0]
            == "0002_platforms"
        )

    config["RUST_WATCHER_REQUIRE_PREPARED"] = "1"
    unprepared = directory / "missing.sqlite"
    invalid = {**config, "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{unprepared}"}
    assert subprocess.run([BIN], env=invalid).returncode != 0
    assert not unprepared.exists()

    with run(config) as proc:
        wait_for(lambda: api(port, "/health", auth=False)[0] == 401, proc)
        subprocess.run([BIN, "--check-health"], env=config, check=True)
        status, page = api(port, "/v1/events?limit=1")
        assert status == 200 and page["events"][0]["seq"] == 41
        assert set(page["events"][0]) == {
            "appid", "title", "branch", "stream_id", "seq",
            "previous_buildid", "buildid", "observed_at"
        }
        assert api(port, "/v2/events?cursor=nonsense")[0] == 400
        assert api(port, "/v2/events?limit=501")[0] == 400

        def changed():
            status, body = api(port, f"/v2/events?cursor={STREAM}%3A41")
            assert status == 200
            return body if body["events"] else None
        page = wait_for(changed, proc)
        event, = page["events"]
        assert (event["seq"], event["previous_buildid"], event["buildid"]) == (42, "100", "200")
        assert (event["id"], event["provider"]) == ("steam:730", "steam")
        assert page["next_cursor"] == f"{STREAM}:42"
        assert api(port, f"/v2/events?cursor={STREAM}%3A999999999999999999999999") == (
            409, {"error": "stream_reset", "next_cursor": f"{STREAM}:0"}
        )
        status, first = api(port, "/v2/events?limit=1")
        assert status == 200 and first["has_more"] and first["next_cursor"] == f"{STREAM}:41"

        def transport_failed():
            status, feed = api(port, "/v2/games")
            assert status == 200
            by_id = {game["appid"]: game for game in feed["games"]}
            return by_id if by_id.get(440, {}).get("error_code") == "steamcmd_transport" else None
        by_id = wait_for(transport_failed, proc)
        assert sorted(by_id) == [440, 500, 570, 730]
        assert by_id[570]["error_code"] == "metadata_unavailable"
        assert by_id[730]["error_code"] is None
        assert by_id[500]["error_code"] == "steamcmd_transport"
        commands = [line.split(" ", 1)[1] for line in session_log.read_text().splitlines()]
        assert commands == ["start", "login anonymous", "app_info_update 1", "app_info_print 730",
                            "app_info_print 730", "app_info_print 570", "app_info_print 570",
                            "app_info_print 570", "app_info_print 440"], commands
        # Failed metadata must keep the original session for the migrated object.
        pids = {line.split()[0] for line in session_log.read_text().splitlines()}
        assert len(pids) == 1
        assert not process_alive(next(iter(pids)))
        if BOT is not None:
            pair_with_bot(directory, port, event)

    build_target.write_text("100")
    with run(config) as proc:
        def rolled_back():
            status, body = api(port, f"/v2/events?cursor={STREAM}%3A42")
            assert status == 200
            return body if body["events"] else None
        page = wait_for(rolled_back, proc)
        event, = page["events"]
        assert (event["seq"], event["previous_buildid"], event["buildid"]) == (43, "200", "100")
        second_pid = session_log.read_text().splitlines()[-1].split()[0]
        assert process_alive(second_pid)
    assert not process_alive(second_pid)

    # Missing credentials fail locally before OAuth. The Steam loop must still run.
    mixed = {**config, "UPDATE_PROVIDERS": "steam,epic", "EPIC_CLIENT_SECRET": ""}
    with run(mixed) as proc:
        def checked_both():
            _, feed = api(port, "/v2/games")
            epic = feed["providers"].get("epic", {})
            return feed if epic.get("error_code") == "epic_credentials_missing" else None

        feed = wait_for(checked_both, proc)
        assert feed["providers"]["steam"]["unmapped"] == 1
        assert feed["providers"]["epic"]["total"] == 1
        game, = (g for g in feed["games"] if g["provider"] == "epic")
        assert game["id"] == "epic:fortnite" and game["buildid"] is None
        assert game["error_code"] == "epic_credentials_missing"
        assert len(api(port, "/v1/games")[1]["games"]) == 4
        wait_for(lambda: session_log.read_text().splitlines()[-1].split()[0] != second_pid, proc)
    assert subprocess.run([BIN, "--prepare-db"], env=config).returncode != 0
    subprocess.run([BIN, "--check-db", str(db)], env=check_env, check=True)
    subprocess.run([BIN, "--prepare-db"], env=mixed, check=True)
    with sqlite3.connect(db) as conn:
        conn.execute("INSERT INTO update_objects VALUES ('epic:test','epic',1,'{}')")
    assert subprocess.run([BIN, "--prepare-db"], env=config).returncode != 0
    assert subprocess.run([BIN, "--check-db", str(db)], env=check_env).returncode != 0
    with sqlite3.connect(db) as conn:
        assert conn.execute(
            "SELECT active FROM update_objects WHERE id='epic:test'"
        ).fetchone() == (1,)
        assert conn.execute("SELECT max(seq) FROM update_journal").fetchone() == (43,)


with (
    tempfile.TemporaryDirectory() as path,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Catalog) as server,
):
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        exercise(Path(path), server)
    finally:
        server.shutdown()
print("Rust watcher loopback/PTY/SQLite smoke passed")
