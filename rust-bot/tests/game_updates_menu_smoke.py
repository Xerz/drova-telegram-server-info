"""Loopback Telegram regression for the full game-update settings panel."""
import json
import os
import pathlib
import sqlite3
import subprocess
import sys
import tempfile
import threading
from datetime import UTC, datetime

from sessions_navigation_smoke import ROOT, Handler, Harness, click


class FeedHandler(Handler):
    def do_GET(self):
        path = self.path.split("?", 1)[0]
        if path.startswith("/v2/"):
            assert self.headers["Authorization"] == "Bearer fixture-watcher"
        if path == "/v2/games":
            if self.server.feed is None:
                self.send_error(503)
            else:
                self.reply(self.server.feed)
        elif path == "/v2/events":
            self.reply({"events": [], "next_cursor": "fixture:0", "has_more": False})
        else:
            super().do_GET()


def labels(view):
    return [button["text"] for row in view["reply_markup"]["inline_keyboard"] for button in row]


def main():
    binary = pathlib.Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as directory, Harness() as server:
        server.RequestHandlerClass = FeedHandler
        server.feed = json.loads(
            (ROOT / "specs/v2/fixtures/ui/game-updates-feed.json").read_text()
        )
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        local = f"http://127.0.0.1:{server.server_port}"
        env = {
            "PATH": os.environ.get("PATH", ""),
            "TELEGRAM_BOT_TOKEN": "123:synthetic", "TELEGRAM_API_BASE": local,
            "DROVA_BASE_URL": local, "BOT_SECRET_KEY": "A" * 43 + "=",
            "RUST_BOT_REQUIRE_MIGRATED": "0", "RUST_BOT_DB": "data/test.sqlite3",
            "GAME_UPDATES_ENABLED": "true", "STEAM_WATCHER_URL": local,
            "STEAM_WATCHER_TOKEN": "fixture-watcher", "TZ": "Asia/Yekaterinburg",
        }
        child = subprocess.Popen(
            [binary], cwd=directory, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        try:
            assert "подключите" in server.command("/game_updates")["text"]
            server.command("/token synthetic-token")
            panel = server.command("/game_updates")
            for part in (
                "<b>Обновления игр и лаунчеров</b>", "Режим: Выключено",
                "Часовая сводка · игры и связанные лаунчеры", "Выбрано игр: 0",
                "Отметьте игры", "Данные Steam: 12 из 13 игр",
                "Steam: 12/13 · без соответствия: 2 · данные устарели",
                "HoYoverse: 1/2 · без соответствия: 1 · данные устарели · есть ошибки",
                "BSG: 1/1 · без соответствия: 0 · данные устарели",
                "Каталог: 2025-01-02 23:30", "Последний обход: 2025-01-03 00:00",
                "Данные обновлений пока недоступны или устарели.",
                "Поиск: /game_updates название", "Страница 1/2",
                "A &lt;Resources&gt;: Отслеживаются только ресурсы",
                "B Launcher only: Отслеживается только BSG Launcher",
            ):
                assert part in panel["text"], (part, panel["text"])
            assert labels(panel)[:4] == [
                "✓ Выключено", "Выбранные игры", "Все Steam-игры",
                "Все поддерживаемые игры",
            ]
            assert "＋ A <Resources> · HoYoverse · только ресурсы" in labels(panel)
            assert "＋ B Launcher only · BSG · только BSG Launcher" in labels(panel)
            assert "＋ C Experimental · NTE · экспериментально · нет данных" in labels(panel)
            assert "＋ Demo 02 · Steam · нет данных" in labels(panel)
            assert len([label for label in labels(panel) if label.startswith("＋ ")]) == 10
            panel = click(server, panel, "Страница →")
            assert "Страница 2/2" in panel["text"] and "＋ Demo 13 · Steam" in labels(panel)
            assert "A &lt;Resources&gt;" not in panel["text"]
            panel = click(server, panel, "Обновить")
            assert "Страница 2/2" in panel["text"]
            panel = click(server, panel, "Назад")
            assert "Бот подключен" in panel["text"]
            panel = click(server, server.command("/account_menu"), "Обновления игр")
            assert "Страница 1/2" in panel["text"]
            assert "Меню аккаунта" in click(server, panel, "Назад")["text"]

            filtered = server.command("/game_updates DEMO")
            assert "Поиск: DEMO" in filtered["text"] and "Страница 1/2" in filtered["text"]
            assert "＋ A <Resources> · HoYoverse · только ресурсы" not in labels(filtered)
            filtered = click(server, filtered, "Страница →")
            assert "Поиск: DEMO" in filtered["text"] and "Страница 2/2" in filtered["text"]
            assert labels(filtered).count("＋ Demo 13 · Steam") == 1
            filtered = click(server, filtered, "＋ Demo 13 · Steam")
            assert "Выбрано игр: 1" in filtered["text"] and "Страница 2/2" in filtered["text"]
            assert "Режим: Выключено" in filtered["text"]
            filtered = click(server, filtered, "← Страница")
            assert "✓ Demo 13 · Steam" in labels(filtered)
            filtered = click(server, filtered, "✓ Demo 13 · Steam")
            filtered = click(server, filtered, "Страница →")
            assert "Выбрано игр: 0" in filtered["text"] and "Страница 2/2" in filtered["text"]

            filtered = click(server, filtered, "Все поддерживаемые игры")
            assert "Режим: Все поддерживаемые игры" in filtered["text"]
            assert "✓ Все поддерживаемые игры" in labels(filtered)
            # Synthetic persistent flag, not a live channel or delivery check.
            with sqlite3.connect(pathlib.Path(directory) / "data/test.sqlite3") as db:
                db.execute("UPDATE notice_subscriptions SET suspended=1 WHERE kind='games'")
            filtered = click(server, filtered, "Обновить")
            assert "Рассылка приостановлена." in filtered["text"]
            assert "Поиск: DEMO" in filtered["text"] and "Страница 2/2" in filtered["text"]

            feed = server.feed
            server.feed = None
            unavailable = click(server, filtered, "Обновить")
            assert "Данные обновлений пока недоступны или устарели." in unavailable["text"]
            assert "Выбрано игр: 0" in unavailable["text"] and "Поиск: DEMO" in unavailable["text"]
            assert "Данные Steam: 0 из 0" not in unavailable["text"]
            assert "Обновить" in labels(unavailable)
            with sqlite3.connect(pathlib.Path(directory) / "data/test.sqlite3") as db:
                assert db.execute(
                    "SELECT mode,suspended FROM notice_subscriptions WHERE kind='games'"
                ).fetchone() == ("all_supported", 1)
            now = datetime.now(UTC).isoformat()
            for status in feed["providers"].values():
                status["checked_at"] = now
            feed["checked_at"] = now
            server.feed = feed
            recovered = click(server, unavailable, "Обновить")
            assert "Данные обновлений пока недоступны или устарели." not in recovered["text"]
            assert "Поиск: DEMO" in recovered["text"]
            assert "Данные Steam: 12 из 13 игр" in recovered["text"]
            assert "Страница 2/2" in recovered["text"]
            missing = server.command("/game_updates <missing>")
            assert "Поиск: &lt;missing&gt;" in missing["text"]
            assert "Игры не найдены." in missing["text"]
        finally:
            child.terminate()
            out, err = child.communicate(timeout=10)
            if out or err:
                print((out + err).decode(errors="replace"))
            assert child.returncode == 0
            server.shutdown()
    print("Offline game updates menu parity smoke passed")


if __name__ == "__main__":
    main()
