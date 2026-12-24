"""Loopback Telegram regression for the full game-update settings panel."""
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
from datetime import UTC, datetime

from sessions_navigation_smoke import ROOT, Handler, Harness, click, until_processed


class FeedHandler(Handler):
    def do_GET(self):
        path = self.path.split("?", 1)[0]
        if path.startswith("/v2/"):
            assert self.headers["Authorization"] == "Bearer fixture-watcher"
        if getattr(self.server, "station_products", None) is not None:
            query = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(self.path).query))
            if path == "/accounting/myaccount":
                self.server.bulk_account_tokens.append(self.headers.get("X-Auth-Token"))
            if path == "/server-manager/servers":
                assert query.get("user_id") == "test-owner"
                self.reply([
                    {"uuid": "alpha", "name": "Hidden", "state": "OFFLINE", "published": False,
                     "user_id": "test-owner"},
                    {"uuid": "beta", "name": "Public", "state": "BUSY", "published": True,
                     "user_id": getattr(self.server, "station_owner", "test-owner")},
                ])
                return
            if path.startswith("/server-manager/serverproduct/list4edit2/"):
                assert query.get("user_id") == "test-owner"
                station = path.rsplit("/", 1)[-1]
                self.server.bulk_station_calls.append(station)
                if station == getattr(self.server, "renew_station", None):
                    if self.headers.get("X-Auth-Token") == "synthetic-token":
                        self.send_error(401)
                        return
                if station == getattr(self.server, "slow_station", None):
                    time.sleep(self.server.slow_seconds)
                if station == self.server.fail_station:
                    self.send_error(503)
                else:
                    self.reply(self.server.station_products[station])
                return
        if path == "/v2/games":
            if self.server.feed is None:
                self.send_error(503)
            else:
                self.reply(self.server.feed)
        elif path == "/v2/events":
            self.reply({"events": [], "next_cursor": "fixture:0", "has_more": False})
        else:
            super().do_GET()

    def do_POST(self):
        if self.path == "/token-verifier/renewProxyToken":
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            assert body == {"proxy_token": "synthetic-token"}
            self.server.renewals += 1
            time.sleep(getattr(self.server, "renewal_delay", 0))
            outcome = getattr(self.server, "renewal_outcome", "success")
            if outcome == "denied":
                self.reply({"verificationStatus": "failed", "proxyToken": "synthetic-conflict"})
            elif outcome == "forbidden":
                self.send_error(403)
            elif outcome == "ambiguous":
                self.send_error(503)
            else:
                self.reply({"verificationStatus": "success", "proxyToken": "synthetic-renewed"})
            return
        super().do_POST()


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
            "RUST_PORT_TEST_GAME_SNAPSHOT_MS": "2000",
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
            # Existing subscription period and pending part must survive bulk edits.
            ids = {f"p{i}": f"00000000-0000-4000-8000-{i:012}" for i in range(1, 6)}
            # 21 games: selected-first order would hide new choices if bulk keeps page 2.
            while len(feed["games"]) < 21:
                i = len(feed["games"]) + 100
                feed["games"].append({
                    "id": f"steam:{i}", "title": f"Z Extra {i}", "provider": "steam",
                    "buildid": "1", "error_code": None,
                })
            feed["catalog_updated_at"] = datetime.now(UTC).isoformat()
            feed["drova_product_map"] = {
                ids["p1"]: "steam:13", ids["p2"]: "hoyo:test", ids["p3"]: "steam:2",
                ids["p4"]: "bsg:test",
            }
            server.station_products = {
                "alpha": [
                    {"productId": ids["p1"], "enabled": True, "published": False,
                     "available": False},
                    {"productId": ids["p3"], "enabled": False},
                ],
                "beta": [
                    {"productId": ids["p1"], "enabled": True},
                    {"productId": ids["p2"], "enabled": True},
                    {"productId": ids["p5"], "enabled": True},
                ],
            }
            server.fail_station = None
            server.bulk_account_tokens = []
            server.bulk_station_calls = []
            server.renewals = 0
            db_path = pathlib.Path(directory) / "data/test.sqlite3"
            with sqlite3.connect(db_path) as db:
                db.execute(
                    "UPDATE notice_subscriptions SET mode='all_supported',suspended=1,"
                    "cursor='fixture:42',initialized=1,game_policy=? WHERE kind='games'",
                    (json.dumps({"mode": "all_supported", "selected": {"steam:1": 13.5},
                                 "enabled_since": 12.5, "suspended": True}),),
                )
                db.execute(
                    "INSERT INTO notice_events(chat_id,kind,event_key,body,due,exact)"
                    "VALUES(100,'games','legacy-digest:fixture','accepted pending text',"
                    "4102444800,1)"
                )
            def snapshot():
                with sqlite3.connect(db_path) as db:
                    sub = db.execute(
                        "SELECT mode,cursor,initialized,suspended,game_policy"
                        " FROM notice_subscriptions WHERE kind='games'"
                    ).fetchone()
                    queue = db.execute(
                        "SELECT event_key,body,due,exact FROM notice_events WHERE kind='games'"
                        " ORDER BY event_key"
                    ).fetchall()
                    return sub, queue
            before, queue_before = snapshot()
            panel = click(server, server.command("/game_updates"), "Страница →")
            assert "Страница 2/3" in panel["text"]
            old_panel = panel
            panel = click(server, panel, "Добавить игры моих станций в выбранные")
            assert "Страница 1/3" in panel["text"], "bulk success did not return to first page"
            assert "Режим: Все поддерживаемые игры" in panel["text"]
            assert "Выбрано игр: 3" in panel["text"]
            assert labels(panel)[5:8] == [
                "✓ A <Resources> · HoYoverse · только ресурсы",
                "✓ Demo 01 · Steam", "✓ Demo 13 · Steam",
            ], labels(panel)
            sub, queued = snapshot()
            assert sub[:4] == before[:4] and queued == queue_before
            selected = json.loads(sub[4])
            assert selected["enabled_since"] == 12.5
            assert selected["selected"]["steam:1"] == 13.5
            assert set(selected["selected"]) == {"steam:1", "steam:13", "hoyo:test"}
            assert selected["selected"]["steam:13"] > 13.5
            counts = (len(server.bulk_account_tokens), len(server.bulk_station_calls))
            until_processed(
                server, server.callback(old_panel, "Добавить игры моих станций в выбранные")
            )
            assert server.output.empty() and snapshot() == (sub, queued)
            assert counts == (len(server.bulk_account_tokens), len(server.bulk_station_calls))
            panel = click(server, panel, "Обновить")
            assert "Страница 1/3" in panel["text"]
            panel = click(server, panel, "Назад")
            assert "Бот подключен" in panel["text"] and snapshot() == (sub, queued)
            assert counts == (len(server.bulk_account_tokens), len(server.bulk_station_calls))
            panel = click(server, server.command("/game_updates"), "Страница →")
            assert "Страница 2/3" in panel["text"]
            panel = click(server, panel, "Добавить игры моих станций в выбранные")
            assert "Страница 2/3" in panel["text"] and "Добавлено игр: 0" in panel["text"]
            assert snapshot() == (sub, queued)
            # One successful station and one 503 must produce no partial edit.
            server.station_products["alpha"].append({"productId": ids["p4"], "enabled": True})
            server.fail_station = "beta"
            panel = click(server, panel, "Добавить игры моих станций в выбранные")
            assert "Не удалось получить полный список игр на станциях" in panel["text"]
            assert snapshot() == (sub, queued)
            assert "Страница 2/3" in panel["text"]
            server.fail_station = None
            # The last read is slow after the earlier station found a new game.
            # A stalled GET must not hold the serial Telegram loop past the
            # merchant snapshot budget or commit any of the partial selection.
            server.slow_station = "beta"
            server.slow_seconds = 4
            started = time.monotonic()
            server.bulk_station_calls.clear()
            panel = click(server, panel, "Добавить игры моих станций в выбранные")
            assert "Не удалось получить полный список игр на станциях" in panel["text"]
            assert "Повторите попытку" in panel["text"]
            assert snapshot() == (sub, queued)
            assert server.bulk_station_calls == ["alpha", "beta"]
            assert "Бот подключен" in server.command("/start")["text"]
            assert time.monotonic() - started < 3.5, "slow read blocked next Telegram update"
            server.slow_station = None

            server.renew_station = "alpha"
            server.station_products["beta"].append({"productId": ids["p3"], "enabled": "true"})
            server.bulk_station_calls.clear()
            panel = click(server, panel, "Добавить игры моих станций в выбранные")
            assert "Не удалось получить полный список игр на станциях" in panel["text"]
            assert snapshot() == (sub, queued) and server.renewals == 1
            assert server.bulk_station_calls == ["alpha", "alpha", "beta"]
            server.station_products["beta"].pop()
            # Reconnect with the old synthetic credential to isolate the late-success case.
            server.command("/token synthetic-token")
            assert snapshot() == (sub, queued)

            # A renewal started before the deadline is a mutation. Let its
            # confirmed response arrive after expiry, persist it, and reject
            # the snapshot without issuing another read with the old token.
            panel = server.command("/game_updates")
            server.renew_station = "alpha"
            server.renewal_delay = 2.6
            server.bulk_station_calls.clear()
            panel = click(server, panel, "Добавить игры моих станций в выбранные")
            assert "Не удалось получить полный список игр на станциях" in panel["text"]
            assert snapshot() == (sub, queued) and server.renewals == 2
            assert server.bulk_station_calls == ["alpha"], server.bulk_station_calls
            server.renew_station = None
            server.station_products["beta"].append({"productId": ids["p3"], "enabled": "true"})
            panel = click(server, panel, "Добавить игры моих станций в выбранные")
            assert "Не удалось получить полный список игр на станциях" in panel["text"]
            assert snapshot() == (sub, queued)
            server.station_products["beta"].pop()
            assert server.bulk_account_tokens[-1] == "synthetic-renewed"
            assert server.renewals == 2
            # The prior callback is valid for this rendered view, but its source vanished.
            mapping = feed.pop("drova_product_map")
            counts = (len(server.bulk_account_tokens), len(server.bulk_station_calls))
            panel = click(server, panel, "Добавить игры моих станций в выбранные")
            assert "Не удалось получить полный список игр на станциях" in panel["text"]
            assert snapshot() == (sub, queued)
            assert counts == (len(server.bulk_account_tokens), len(server.bulk_station_calls))
            assert "Добавить игры моих станций в выбранные" not in labels(panel)
            panel = click(server, panel, "＋ Demo 02 · Steam · нет данных")
            assert "Выбрано игр: 4" in panel["text"]
            panel = click(server, panel, "✓ Demo 02 · Steam · нет данных")
            assert snapshot() == (sub, queued)
            feed["drova_product_map"] = ["invalid mapping"]
            panel = click(server, panel, "Обновить")
            assert "＋ Demo 02 · Steam · нет данных" in labels(panel)
            assert "Добавить игры моих станций в выбранные" not in labels(panel)
            feed["drova_product_map"] = mapping
            panel = click(server, panel, "Обновить")
            server.station_owner = "foreign-owner"
            panel = click(server, panel, "Добавить игры моих станций в выбранные")
            assert "Не удалось получить полный список игр на станциях" in panel["text"]
            assert snapshot() == (sub, queued)
            server.station_owner = "test-owner"
            panel = click(server, panel, "Обновить")
            panel = click(server, panel, "＋ Demo 02 · Steam · нет данных")
            added, added_queue = snapshot()
            assert added[:4] == sub[:4] and added_queue == queued
            assert json.loads(added[4])["selected"]["steam:1"] == 13.5
            assert "steam:2" in json.loads(added[4])["selected"]
            assert "Режим: Все поддерживаемые игры" in panel["text"]
            panel = click(server, panel, "✓ Demo 02 · Steam · нет данных")
            removed, removed_queue = snapshot()
            assert removed[:4] == sub[:4] and removed_queue == queued
            assert json.loads(removed[4])["selected"] == selected["selected"]
            # Explicit selected activation preserves the chosen list; old mode period
            # is discarded only now (not on bulk/manual selection).
            panel = click(server, panel, "Выбранные игры")
            activated, activated_queue = snapshot()
            assert activated[0] == "selected:hoyo:test,steam:1,steam:13"
            assert activated[1:3] == sub[1:3] and activated[3] == 0
            assert json.loads(activated[4])["selected"] == selected["selected"]
            assert all(body is None for _, body, _, _ in activated_queue)
            assert "Режим: Выбранные игры" in panel["text"]
            # A now-absent selection is still removable, and exact/unknown
            # already accepted parts are never guessed or discarded on removal.
            with sqlite3.connect(db_path) as db:
                policy = json.loads(activated[4])
                policy["selected"]["steam:999"] = 20.0
                policy["selected"]["steam:13"] = 12.0
                policy["selected"]["steam:1"] = 20.0
                policy["enabled_since"] = 10.0
                db.execute(
                    "UPDATE notice_subscriptions SET mode=?,game_policy=? WHERE kind='games'",
                    ("selected:hoyo:test,steam:1,steam:13,steam:999", json.dumps(policy)),
                )
                for key, body, exact in [
                    ("fixture:43", "• <b>Fixture</b> · <code>1</code>\n"
                     "<i>Обнаружено (UTC): 2025-01-02T18:45:00.000Z"
                     " · steam:13 · steam · game</i>", 0),
                    ("fixture:44", "• <b>Other</b> · <code>1</code>\n"
                     "<i>Обнаружено (UTC): 2025-01-02T18:45:00.000Z"
                     " · steam:1 · steam · game</i>", 0),
                    ("legacy-digest:other", "accepted exact part", 1),
                ]:
                    db.execute(
                        "INSERT INTO notice_events(chat_id,kind,event_key,body,due,exact)"
                        "VALUES(100,'games',?,?,4102444800,?)", (key, body, exact),
                    )
                # A shared launcher event was admitted via steam:13 before steam:1
                # was added. After removing 13, only a strictly later event remains.
                for seq, stamp in [(45, "19.999"), (46, "20.000"), (47, "20.001")]:
                    db.execute(
                        "INSERT INTO notice_events(chat_id,kind,event_key,body,due,exact)"
                        "VALUES(100,'games',?,?,4102444800,0)",
                        (f"fixture:{seq}", "• <b>Shared</b> · <code>1</code>\n"
                         f"<i>Обнаружено (UTC): 1970-01-01T00:00:{stamp}Z"
                         " · steam:hub · steam · launcher</i>"),
                    )
            feed.setdefault("objects", []).append(
                {"id": "steam:hub", "related_games": ["steam:13", "steam:1"]}
            )
            panel = server.command("/game_updates")
            assert "✓ steam:999 · Steam · нет в каталоге" in labels(panel)
            panel = click(server, panel, "✓ steam:999 · Steam · нет в каталоге")
            assert "✓ steam:999 · Steam · нет в каталоге" not in labels(panel)
            panel = click(server, panel, "✓ Demo 13 · Steam")
            _, pending = snapshot()
            bodies = {key: body for key, body, _, _ in pending}
            assert bodies["fixture:43"] is None
            assert "Other" in bodies["fixture:44"]
            assert bodies["legacy-digest:other"] == "accepted exact part"
            assert bodies["fixture:45"] is None and bodies["fixture:46"] is None
            assert "Shared" in bodies["fixture:47"]

            # Bound auth guard: denied HTTP 200 conflict, explicit 403 and ambiguous 503.
            # Rotation begins before the deadline and resolves after it, without a second
            # station GET. A following command must not silently retry the credential.
            for outcome in ("denied", "forbidden", "ambiguous"):
                server.command("/token synthetic-token")
                before = snapshot()
                panel = server.command("/game_updates")
                server.renew_station = "alpha"
                server.renewal_outcome = outcome
                server.renewal_delay = 2.2
                renewals = server.renewals
                server.bulk_station_calls.clear()
                panel = click(server, panel, "Добавить игры моих станций в выбранные")
                assert "Подключите аккаунт заново" in panel["text"], (outcome, panel)
                assert snapshot() == before and server.renewals == renewals + 1
                assert server.bulk_station_calls == ["alpha"]
                counts = (len(server.bulk_account_tokens), len(server.bulk_station_calls))
                fresh = server.command("/game_updates")
                assert "подключите" in fresh["text"].lower()
                assert server.renewals == renewals + 1
                assert counts == (len(server.bulk_account_tokens), len(server.bulk_station_calls))
                assert snapshot() == before
                server.renew_station = None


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
