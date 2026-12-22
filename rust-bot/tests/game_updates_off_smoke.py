"""Turning off game alerts must work even when the watcher catalogue fails."""
import json
import os
import pathlib
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time

from game_updates_menu_smoke import FeedHandler, labels
from sessions_navigation_smoke import ROOT, Harness, click


def main():
    binary = pathlib.Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as directory, Harness() as server:
        server.RequestHandlerClass = FeedHandler
        feed = json.loads(
            (ROOT / "specs/v2/fixtures/ui/game-updates-feed.json").read_text()
        )
        server.feed = feed
        threading.Thread(target=server.serve_forever, daemon=True).start()
        local = f"http://127.0.0.1:{server.server_port}"
        db_path = pathlib.Path(directory) / "data/test.sqlite3"
        env = {
            "PATH": os.environ.get("PATH", ""),
            "TELEGRAM_BOT_TOKEN": "123:synthetic", "TELEGRAM_API_BASE": local,
            "DROVA_BASE_URL": local, "BOT_SECRET_KEY": "A" * 43 + "=",
            "RUST_BOT_REQUIRE_MIGRATED": "0", "RUST_BOT_DB": "data/test.sqlite3",
            "GAME_UPDATES_ENABLED": "true", "STEAM_WATCHER_URL": local,
            "STEAM_WATCHER_TOKEN": "fixture-watcher", "TZ": "Asia/Yekaterinburg",
            "RUST_PORT_TEST_NOTICE_SECONDS": "1",
        }
        child = subprocess.Popen(
            [binary], cwd=directory, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        choices = {"steam:13": 13.5}
        try:
            server.command("/token synthetic-token")
            for number, old_panel in enumerate((True, False)):
                server.feed = feed if old_panel else None
                with sqlite3.connect(db_path) as db:
                    db.execute(
                        "INSERT INTO notice_subscriptions(chat_id,kind,target,mode,cursor,"
                        "initialized,"
                        "suspended,game_policy) VALUES(100,'games',100,?, 'fixture:0',1,0,?) "
                        "ON CONFLICT(chat_id,kind) DO UPDATE SET mode=excluded.mode,"
                        "cursor=excluded.cursor,initialized=1,suspended=0,"
                        "game_policy=excluded.game_policy",
                        ("selected:steam:13", json.dumps({
                            "mode": "selected", "selected": choices, "enabled_since": 10.0,
                            "suspended": False,
                        })),
                    )
                    db.executemany(
                        "INSERT INTO notice_events(chat_id,kind,event_key,body,due,exact)"
                        "VALUES(100,'games',?,?,4102444800,?)",
                        [(f"fixture:ack-{number}", None, 1),
                         (f"fixture:pending-{number}", "Synthetic pending game update", 1),
                         (f"fixture:game-{number}", "Synthetic pending digest row", 0)],
                    )
                panel = server.command("/game_updates")
                assert "Режим: Выбранные игры" in panel["text"]
                if not old_panel:
                    assert "Данные обновлений пока недоступны" in panel["text"]
                assert "Выключено" in labels(panel), labels(panel)
                server.feed = None
                panel = click(server, panel, "Выключено")
                assert "Режим: Выключено" in panel["text"], panel["text"]
                assert "✓ Выключено" in labels(panel)
                assert "Выбрано игр: 1" in panel["text"]
                with sqlite3.connect(db_path) as db:
                    mode, cursor, initialized, suspended, raw = db.execute(
                        "SELECT mode,cursor,initialized,suspended,game_policy "
                        "FROM notice_subscriptions WHERE kind='games'"
                    ).fetchone()
                    assert (mode, cursor, initialized, suspended) == ("off", "fixture:0", 1, 0)
                    assert json.loads(raw)["selected"] == choices
                    expected = sorted(f"fixture:{name}-{number}"
                                      for name in ("ack", "pending", "game"))
                    actual = db.execute(
                        "SELECT event_key,body FROM notice_events WHERE kind='games'"
                        " AND event_key LIKE ? ORDER BY event_key", (f"%-{number}",),
                    ).fetchall()
                    assert actual == [(key, None) for key in expected], actual
                    # Even after their due time passes, cancelled parts cannot be sent.
                    db.execute("UPDATE notice_events SET due=0 WHERE kind='games'")
                time.sleep(2.2)
                assert server.output.empty(), "game alerts sent after explicit Off"
                server.feed = feed
                recovered = click(server, panel, "Обновить")
                assert "Режим: Выключено" in recovered["text"]
                assert "Выбрано игр: 1" in recovered["text"]
                assert "✓ Demo 13 · Steam" in labels(recovered)
                with sqlite3.connect(db_path) as db:
                    assert db.execute(
                        "SELECT mode,cursor FROM notice_subscriptions WHERE kind='games'"
                    ).fetchone() == ("off", "fixture:0")
        finally:
            child.terminate()
            out, err = child.communicate(timeout=10)
            if out or err:
                print((out + err).decode(errors="replace"))
            assert child.returncode == 0
            server.shutdown()
    print("Offline game alerts can be turned off with catalogue unavailable")


if __name__ == "__main__":
    main()
