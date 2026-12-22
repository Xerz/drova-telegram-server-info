"""Drive session navigation through fake Telegram and Drova, using synthetic customer data."""

import http.server
import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import urllib.parse
from datetime import UTC, datetime, timedelta
from pathlib import Path

OWNER = 100
ROOT = Path(__file__).resolve().parents[2]
START = datetime(2026, 5, 18, 19, 1, tzinfo=UTC)


def fixture_sessions():
    rows = []
    for i in range(7):
        start = START - timedelta(minutes=i * 3)
        rows.append({
            "uuid": f"test-session-{i}",
            "server_id": "alpha",
            "merchant_id": "test-owner",
            "product_id": "game",
            "client_id": f"synthetic-client-{i}",
            "creator_ip": "2001:db8::1" if i == 0 else None,
            "created_on": int(start.timestamp() * 1000),
            "finished_on": int((start + timedelta(seconds=300 if i == 6 else 360)).timestamp()
                               * 1000),
            "billing_type": "prepaid",
            "status": "FINISHED",
            "score_text": "<good & safe>" if i == 0 else None,
        })
    return rows


class Harness(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.updates = []
        self.updates_ready = threading.Condition()
        self.output = queue.Queue()
        self.acked = queue.Queue()
        self.errors = queue.Queue()
        self.rows = fixture_sessions()
        self.session_calls = []
        self.calls = []
        self.update_number = 0
        self.message_number = 1000
        self.reject_next_edit = False
        self.catalog_requests = 0
        self.catalog_unavailable = False
        self.station_failures = 0
        self.long_dashboard = False
        self.dashboard_stations = None
        self.mutations = 0
        self.disabled_demo = False

    def update(self, payload):
        self.update_number += 1
        with self.updates_ready:
            self.updates.append({"update_id": self.update_number, **payload})
            self.updates_ready.notify_all()

    def command(self, text):
        self.update({"message": {
            "message_id": self.update_number + 1,
            "chat": {"type": "private", "id": OWNER},
            "from": {"id": OWNER},
            "text": text,
        }})
        return self.output.get(timeout=8)

    def callback(self, view, label, *, actor=OWNER, message_id=None):
        data = next(
            button["callback_data"]
            for row in view.get("reply_markup", {}).get("inline_keyboard", [])
            for button in row
            if button["text"] == label
        )
        self.update({"callback_query": {
            "id": str(self.update_number + 1),
            "from": {"id": actor},
            "data": data,
            "message": {
                "message_id": view["message_id"] if message_id is None else message_id,
                "chat": {"type": "private", "id": OWNER},
            },
        }})
        return self.update_number


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, body):
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_GET(self):
        target = urllib.parse.urlsplit(self.path)
        if target.path == "/session-manager/sessions":
            query = dict(urllib.parse.parse_qsl(target.query))
            self.server.session_calls.append(query)
            rows = [
                row for row in self.server.rows
                if not query.get("server_id") or row["server_id"] == query["server_id"]
            ]
            self.reply({"sessions": rows})
            return
        if target.path == "/server-manager/servers" and self.server.station_failures:
            self.server.station_failures -= 1
            self.send_error(503)
            return
        if target.path == "/server-manager/servers" and self.server.dashboard_stations is not None:
            self.reply(self.server.dashboard_stations)
            return
        if target.path == "/server-manager/servers" and self.server.long_dashboard:
            self.reply([
                {"uuid": f"test-long-{i}", "name": f"Станция {i} \n" + "<&>" * 25,
                 "state": "OFFLINE", "published": False}
                for i in range(45)
            ])
            return
        if (target.path == "/server-manager/serverproduct/list4edit2/alpha"
                and self.server.disabled_demo):
            self.reply([
                {"productId": "game", "name": "Game <demo>", "enabled": False,
                 "published": False, "available": True},
                {"productId": "other", "name": "A game", "enabled": True,
                 "published": True, "available": False},
            ])
            return
        if target.path == "/product-manager/product/listfull2":
            self.server.catalog_requests += 1
            if self.server.catalog_unavailable:
                self.send_error(404)
                return
        routes = {
            "/accounting/myaccount": {"uuid": "test-owner"},
            "/server-manager/servers": [
                {"uuid": "alpha", "name": "Альфа & <1>", "state": "BUSY",
                 "published": True, "allow_desktop": False, "city_name": "Тест-город",
                 "latitude": 0.0, "longitude": 0.0},
                {"uuid": "beta", "name": "Бета", "state": "UNVERIFIED", "published": False},
            ],
            "/server-manager/serverproduct/list4edit2/alpha": [
                {"productId": "game", "name": "Game <demo>", "enabled": True},
            ],
            "/server-manager/serverproduct/list4edit2/beta": [],
            "/accounting/prepaid/list_unused_promocodes/false": [],
            "/accounting/prepaid/prepaid_stats4merchant/test-owner": {},
            "/accounting/tinkoff/prepaid/getOpenedDeals": [],
            "/accounting/prepaid/list4merchant/test-owner": [],
            "/accounting/statistics/myserverusageprepared": {},
            "/server-manager/serverendpoint/list/alpha": [
                {"uuid": "e1", "server_id": "alpha", "ip": "192.0.2.1",
                 "base_port": 5000, "externally_routable": True},
                {"uuid": "e2", "server_id": "alpha", "ip": "10.1.2.3",
                 "base_port": 5001, "externally_routable": None},
                {"uuid": "e3", "server_id": "alpha", "ip": "198.51.100.30",
                 "base_port": 5002, "externally_routable": False},
                {"uuid": "e4", "server_id": "alpha", "ip": "<invalid>",
                 "base_port": 5003, "externally_routable": True},
            ],
            "/server-manager/serverendpoint/list/beta": [],
            "/server-manager/servers/alpha": {"description": "Синтетическое описание"},
            "/product-manager/product/listfull2": [{"productId": "game", "title": "Game <demo>"}],
        }
        if target.path not in routes:
            self.server.errors.put(target.path)
            self.send_error(404)
            return
        self.reply(routes[target.path])

    def do_POST(self):
        action = self.path.rsplit("/", 1)[-1]
        self.server.calls.append(action)
        args = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        result = True
        if self.path.startswith("/server-manager/") or self.path.startswith("/accounting/"):
            self.server.mutations += 1
            self.reply({})
            return
        if action == "getMe":
            result = {"id": 123, "username": "SyntheticBot"}
        elif action == "getChat":
            result = {"id": -100123, "type": "channel", "title": "Синтетический канал"}
        elif action == "getChatMember":
            result = {"status": "administrator", "can_post_messages": True}
        elif action == "getUpdates":
            offset = args.get("offset", 0)
            self.server.acked.put(offset)
            with self.server.updates_ready:
                self.server.updates_ready.wait_for(
                    lambda: any(update["update_id"] >= offset for update in self.server.updates),
                    timeout=0.1,
                )
                # Telegram keeps an update until a later request acknowledges its ID.
                result = [update for update in self.server.updates if update["update_id"] >= offset]
        elif action in {"sendMessage", "editMessageText"}:
            if len(args["text"].encode("utf-16-le")) // 2 > 4096 or (
                action == "editMessageText" and self.server.reject_next_edit
            ):
                self.server.reject_next_edit = False
                self.send_error(400)
                return
            if action == "sendMessage":
                self.server.message_number += 1
            mid = args.get("message_id", self.server.message_number)
            result = {"message_id": mid, "chat": {"id": OWNER, "type": "private"}}
            self.server.output.put({**args, "message_id": mid, "method": action})
        elif action not in {"answerCallbackQuery", "deleteMessage", "setMyCommands"}:
            self.server.errors.put(action)
            self.send_error(404)
            return
        self.reply({"ok": True, "result": result})


def until_processed(server, update):
    import time

    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        if server.acked.get(timeout=max(0.01, deadline - time.monotonic())) > update:
            return
    raise AssertionError(f"update {update} was not processed")


def click(server, view, label):
    server.callback(view, label)
    reply = server.output.get(timeout=8)
    assert reply["method"] == "editMessageText" and reply["message_id"] == view["message_id"]
    assert sum(
        button["text"] == "Назад"
        for row in reply.get("reply_markup", {}).get("inline_keyboard", [])
        for button in row
    ) <= 1
    return reply


def exercise(server):
    server.command("/token synthetic-token")
    server.command("/limit 10")
    menu = server.command("/start")
    first = click(server, menu, "Последние сессии")
    assert "стр. 1" in first["text"] and "все станции" in first["text"]
    assert "<b>1. Game &lt;demo&gt;</b>" in first["text"]
    assert "2001:db8::1" in first["text"] and "Пример &lt;Сеть&gt;" in first["text"]
    assert "&lt;good &amp; safe&gt;" in first["text"]
    short = click(server, first, "Скрыть короткие")
    before = len(server.session_calls)
    page2 = click(server, short, "Страница →")
    assert len(server.session_calls) > before
    assert "стр. 2" in page2["text"] and "<b>6." in page2["text"]
    assert "<b>7." not in page2["text"]
    picker = click(server, page2, "Выбрать станцию")
    back = click(server, picker, "Назад")
    assert "стр. 2" in back["text"] and "все станции" in back["text"]
    second = server.command("/sessions")
    assert second["message_id"] != back["message_id"]
    for actor, mid in [(OWNER + 1, back["message_id"]), (OWNER, second["message_id"])]:
        update = server.callback(back, "Назад", actor=actor, message_id=mid)
        until_processed(server, update)
        assert server.output.empty()
    current = click(server, back, "Обновить")
    update = server.callback(back, "Назад")  # Previous keyboard revision.
    until_processed(server, update)
    assert server.output.empty()
    returned = click(server, current, "Назад")
    assert "Бот подключен" in returned["text"]
    second = click(server, second, "Скрыть короткие")
    picker = click(server, second, "Выбрать станцию")
    selected = click(server, picker, "Альфа & <1>")
    assert "Альфа &amp; &lt;1&gt;" in selected["text"]
    assert server.session_calls[-1]["server_id"] == "alpha"
    assert any(
        button["text"] == "Показать все"
        for row in selected["reply_markup"]["inline_keyboard"] for button in row
    )
    second_page = click(server, selected, "Страница →")
    server.rows = server.rows[:2]
    clamped = click(server, second_page, "Обновить")
    assert "стр. 1" in clamped["text"] and "стр. 2" not in clamped["text"]
    catalog_requests = server.catalog_requests
    dashboard = server.command("/current")
    assert server.catalog_requests == catalog_requests
    for expected in (
        "1. 🌐 💳 ✅ Альфа &amp; &lt;1&gt; · Game &lt;demo&gt; · prepaid · finished"
        " · 00:01 · 6 мин",
        "Пример &lt;Сеть&gt; · …ient-0",
        "<i>2. 🔒 Бета · скрыта · UNVERIFIED · нет сессий</i>",
    ):
        assert expected in dashboard["text"], dashboard["text"]
    assert "2026-05-18" not in dashboard["text"]
    assert "<b>" not in dashboard["text"] and "<code>" not in dashboard["text"]
    assert "synthetic-client-0" not in dashboard["text"]
    assert "2001:db8::1" not in dashboard["text"]
    root = server.command("/start")
    inline = click(server, root, "Текущее состояние станций")
    assert "…ient-0" in inline["text"]
    server.rows[0]["client_id"] = "ш<&"
    short_id = click(server, dashboard, "Обновить")
    assert " · …&lt;&amp;" in short_id["text"]
    assert "ш&lt;&amp;" not in short_id["text"]
    server.rows[0]["client_id"] = None
    no_id = click(server, short_id, "Обновить")
    assert "…" not in no_id["text"]
    server.rows[0]["client_id"] = "synthetic-client-0"
    server.update({"message": {
        "message_id": server.update_number + 1,
        "chat": {"type": "group", "id": OWNER},
        "from": {"id": OWNER},
        "text": "/sessions",
    }})
    until_processed(server, server.update_number)
    assert server.output.empty()
    server.rows = []
    empty = click(server, clamped, "Обновить")
    assert "Сессии не найдены" in empty["text"] and "стр. 1" in empty["text"]
    assert server.errors.empty()
    remaining_menu_parity(server)
    direct_entry_cases(server)
    wizard_navigation(server)


def remaining_menu_parity(server):
    stations = server.command("/stations")
    text = stations["text"]
    for expected in (
        "Альфа &amp; &lt;1&gt;\nТест-город\nВнешние:",
        "192.0.2.1:5000 · Тестоград, Пример &lt;Сеть&gt;, 111 км",
        "IP неизвестен:5003",
        "Внутренние:\n10.1.2.3:5001",
        "198.51.100.30:5002 · Testburg, Test &amp; Network",
        "Бета · скрыта · UNVERIFIED\nEndpoints не найдены.",
    ):
        assert expected in text, text
    assert "<invalid>" not in text and "192.0.2.1" in text
    assert server.command("/stationsInfo")["text"] == text
    assert server.command("/disabled")["text"] == "Проблемных продуктов нет."
    server.disabled_demo = True
    assert server.command("/disabled")["text"] == (
        "Альфа &amp; &lt;1&gt;\nA game: недоступен\n"
        "Game &lt;demo&gt;: отключен, не опубликован"
    )
    server.disabled_demo = False
    personal = server.command("/feedback_notifications")
    for expected in (
        "<b>Уведомления об отзывах</b>", "Сейчас: выключены",
        "Новые оценки и комментарии после сессий на всех ваших станциях.",
        "Канал: не подключён", "Демонстрационный пример · вымышленные данные",
        "Новый отзыв", "Все ваши станции:", "Эта станция:",
    ):
        assert expected in personal["text"], personal
    panel = click(server, personal, "Канал отзывов")
    assert "<b>Канал отзывов</b>" in panel["text"] and "Канал не подключён." in panel["text"]
    assert "Реакции можно включить в настройках канала." in panel["text"]
    assert "Все наши станции:" in panel["text"]
    restored = click(server, panel, "Назад")
    assert "Все ваши станции:" in restored["text"]
    help_text = server.command("/help")["text"]
    for expected in (
        "/token &lt;token&gt;", "/limit &lt;N&gt;", "/game_updates [название]",
        "/promocode &lt;minutes&gt;", "/server_description &lt;text&gt;", "Совместимость:",
    ):
        assert expected in help_text, help_text


def cancel_after_station_change(server):
    # A pending action on Alpha can still be cancelled from its own message
    # after another message has selected Beta. Never revive it on return.
    preview = server.command("/desktop_on")
    assert "Подтвердите" in preview["text"]
    selected = click(server, server.command("/station"), "Бета")
    assert "Станция выбрана: Бета" in selected["text"]
    until_processed(server, server.callback(preview, "Отмена"))
    cancelled = None if server.output.empty() else server.output.get_nowait()
    selected = click(server, server.command("/station"), "Альфа & <1>")
    assert "Станция выбрана: Альфа" in selected["text"]
    until_processed(server, server.callback(preview, "Подтвердить"))
    assert server.mutations == 0, f"Cancelled request wrote to Drova {server.mutations} time(s)"
    assert server.output.empty()
    assert cancelled and cancelled["message_id"] == preview["message_id"]
    assert cancelled["method"] == "editMessageText" and "Отменено." in cancelled["text"]


def direct_entry_cases(server):
    # Each entry starts a distinct Telegram message, even when it opens the same screen.
    for command, parents in [
        ("/help", ["Бот подключен"]),
        ("/account_menu", ["Бот подключен"]),
        ("/account", ["Меню аккаунта", "Бот подключен"]),
        ("/usage", ["Меню аккаунта", "Бот подключен"]),
        ("/promocode 5", ["Меню аккаунта", "Бот подключен"]),
        ("/promocodes", ["Меню аккаунта", "Бот подключен"]),
        ("/station", ["Бот подключен"]),
        ("/stations", ["Бот подключен"]),
        ("/stationsInfo", ["Бот подключен"]),
        ("/disabled", ["Бот подключен"]),
        ("/station_manage", ["Управление станциями", "Бот подключен"]),
        ("/games", ["Игры", "Выберите станцию", "Управление станциями", "Бот подключен"]),
        ("/manage alpha", ["Выберите станцию", "Управление станциями", "Бот подключен"]),
        ("/game game", [
            "Выберите игру", "Игры", "Выберите станцию", "Управление станциями", "Бот подключен",
        ]),
        ("/server_source", ["Игры", "Выберите станцию", "Управление станциями", "Бот подключен"]),
        ("/feedback_notifications", ["Бот подключен"]),
        ("/game_updates", ["Бот подключен"]),
    ]:
        view = server.command(command)
        for parent in parents:
            view = click(server, view, "Назад")
            assert parent in str(view), (command, parent, view)

    preview = server.command("/desktop_on")
    assert "Подтвердите" in preview["text"], preview
    click(server, preview, "Назад")
    update = server.callback(preview, "Подтвердить")
    until_processed(server, update)
    assert server.mutations == 0 and server.output.empty()

    cancel_after_station_change(server)

    # A Telegram refusal must not disable the still-visible read-only button.
    dashboard = server.command("/current")
    server.station_failures = 3
    update = server.callback(dashboard, "Управление станциями")
    until_processed(server, update)
    assert server.output.empty()
    server.reject_next_edit = True
    update = server.callback(dashboard, "Управление станциями")
    until_processed(server, update)
    assert server.output.empty()
    picker = click(server, dashboard, "Управление станциями")
    assert "Выберите станцию" in picker["text"], picker

    scoped = server.command("/sessions")
    assert "Альфа &amp; &lt;1&gt;" in scoped["text"]
    server.reject_next_edit = True
    update = server.callback(scoped, "Все станции")
    until_processed(server, update)
    assert server.output.empty()
    assert "Альфа &amp; &lt;1&gt;" in server.command("/sessions")["text"]

    # Opening an oversized dashboard from /start must remain one editable message.
    server.long_dashboard = True
    menu = server.command("/start")
    dashboard = click(server, menu, "Текущее состояние станций")
    assert "Станция 0" in dashboard["text"] and "Станция 44" not in dashboard["text"]
    assert "<i><s>1. 🔒 Станция 0" in dashboard["text"]
    page = click(server, dashboard, "Текст →")
    while "Станция 44" not in page["text"]:
        page = click(server, page, "Текст →")
    assert "<i><s>40. 🔒 Станция 44" in page["text"], page
    returned = click(server, page, "← Текст")
    while "Станция 0" not in returned["text"]:
        returned = click(server, returned, "← Текст")
    assert "Бот подключен" in click(server, returned, "Назад")["text"]


def wizard_preview(server, panel, label, stale=None):
    server.callback(panel, label)
    replies = [server.output.get(timeout=8) for _ in range(2)]
    keyboard = next(m for m in replies if "keyboard" in m.get("reply_markup", {}))
    screen = next(m for m in replies if m["method"] == "editMessageText")
    assert screen["message_id"] == panel["message_id"] != keyboard["message_id"]
    request_id = keyboard["reply_markup"]["keyboard"][0][0]["request_chat"]["request_id"]

    if stale is not None:
        until_processed(server, server.callback(stale, "Выбрать другой"))
        assert server.output.empty(), "An older wizard replaced the current channel picker"

    def share():
        server.update({"message": {
            "message_id": server.update_number + 1,
            "chat": {"type": "private", "id": OWNER},
            "from": {"id": OWNER},
            "chat_shared": {"request_id": request_id, "chat_id": -100123},
        }})

    share()
    replies = [server.output.get(timeout=8) for _ in range(2)]
    preview = next(m for m in replies if m["method"] == "editMessageText")
    assert preview["message_id"] == panel["message_id"]
    assert "Синтетический канал" in preview["text"]
    return preview


def wizard_navigation(server):
    older = wizard_preview(server, server.command("/feedback_channel"), "Подключить канал")
    panel = server.command("/feedback_channel")
    assert panel["message_id"] != older["message_id"]
    current = wizard_preview(server, panel, "Подключить канал", stale=older)
    preview = wizard_preview(server, current, "Выбрать другой")
    server.callback(preview, "Назад")
    replies = [server.output.get(timeout=8) for _ in range(2)]
    returned = next(m for m in replies if m["method"] == "editMessageText")
    assert returned["message_id"] == panel["message_id"]
    assert "не подключён" in returned["text"]
    update = server.callback(preview, "Включить публикацию")
    until_processed(server, update)
    assert server.output.empty()
    until_processed(server, server.callback(older, "Выбрать другой"))
    assert server.output.empty(), "An orphaned wizard reopened the channel picker"
    assert "не подключён" in server.command("/feedback_notifications")["text"]


def current_after_restart(server):
    server.rows = fixture_sessions()
    server.long_dashboard = False
    dashboard = server.command("/current")
    sessions = server.command("/sessions")
    title = "Game &lt;demo&gt;"
    assert title in sessions["text"], sessions["text"]
    assert title in dashboard["text"], dashboard["text"]
    assert "Неизвестная игра" not in dashboard["text"]
    dashboard = click(server, dashboard, "Обновить")
    for view in (
        dashboard,
        click(server, server.command("/start"), "Текущее состояние станций"),
    ):
        assert title in view["text"] and "…ient-0" in view["text"], view["text"]
        assert "synthetic-client-0" not in view["text"]
        assert "2001:db8::1" not in view["text"]

    # Independent row styles: active, offline, hidden, combined, and missing status.
    variants = [
        ("BUSY", True, "ACTIVE", "prepaid"),
        ("OFFLINE", True, "ABORTED", "subscription"),
        ("LISTEN", False, "FINISHED", "trial"),
        ("OFFLINE", False, "ACTIVE", "prepaid"),
        ("BUSY", True, None, None),
        ("OFFLINE", True, None, None),
    ]
    server.dashboard_stations = [
        {"uuid": f"style-{i}", "name": f"Station {i} <&>", "state": state, "published": published}
        for i, (state, published, _, _) in enumerate(variants, 1)
    ]
    original = server.rows
    server.rows = [
        {**original[0], "uuid": f"style-session-{i}", "server_id": f"style-{i}",
         "status": status, "billing_type": billing,
         "finished_on": None if status in ("ACTIVE", None) else original[0]["finished_on"]}
        for i, (_, _, status, billing) in enumerate(variants[:-1], 1)
    ]
    lines = server.command("/current")["text"].splitlines()
    prefixes = (
        "<b>1. 🌐 💳 🟢 Station 1 &lt;&amp;&gt; · Game &lt;demo&gt; · prepaid · active · ",
        "<s>2. 🌐 🔁 ⛔ Station 2 &lt;&amp;&gt; · OFFLINE · Game &lt;demo&gt;"
        " · subscription · aborted · ",
        "<i>3. 🔒 🧪 ✅ Station 3 &lt;&amp;&gt; · скрыта · Game &lt;demo&gt; · trial · finished · ",
        "<i><s><b>4. 🔒 💳 🟢 Station 4 &lt;&amp;&gt; · скрыта · OFFLINE · Game &lt;demo&gt;"
        " · prepaid · active · ",
        "<b>5. 🌐 🟢 Station 5 &lt;&amp;&gt; · Game &lt;demo&gt; · active · ",
        "<s>6. 🌐 Station 6 &lt;&amp;&gt; · OFFLINE · нет сессий",
    )
    suffixes = (
        "…ient-0</b>", "…ient-0</s>", "…ient-0</i>",
        "…ient-0</b></s></i>", "…ient-0</b>", "нет сессий</s>",
    )
    for line, prefix, suffix in zip(lines, prefixes, suffixes, strict=True):
        assert line.startswith(prefix) and line.endswith(suffix), line
        assert "<code>" not in line and "synthetic-client" not in line and "2001:db8::1" not in line
    server.dashboard_stations = None
    server.rows = original

    server.catalog_unavailable = True
    failed = click(server, dashboard, "Обновить")
    assert "Неизвестная игра" in failed["text"]
    assert "…ient-0" in failed["text"]
    assert "synthetic-client-0" not in failed["text"]
    assert "2001:db8::1" not in failed["text"]
    server.catalog_unavailable = False
    recovered = click(server, failed, "Обновить")
    assert title in recovered["text"], recovered["text"]


def main():
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as directory, Harness() as server:
        server_thread = threading.Thread(target=server.serve_forever, daemon=True)
        server_thread.start()
        fixtures = json.loads(subprocess.check_output([
            sys.executable, str(ROOT / "scripts/geoip_fixtures.py"), str(Path(directory) / "geo"),
        ], text=True))
        local = f"http://127.0.0.1:{server.server_port}"
        env = {
            "PATH": os.environ.get("PATH", ""),
            "TELEGRAM_BOT_TOKEN": "123:synthetic", "TELEGRAM_API_BASE": local,
            "DROVA_BASE_URL": local, "BOT_SECRET_KEY": "A" * 43 + "=",
            "RUST_BOT_REQUIRE_MIGRATED": "0", "RUST_BOT_DB": "data/test.sqlite3",
            "GAME_UPDATES_ENABLED": "false", **fixtures,
        }
        for scenario in (exercise, current_after_restart):
            with subprocess.Popen([binary], cwd=directory, env=env, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE) as child:
                try:
                    scenario(server)
                except BaseException:
                    print(f"Fixture calls: {server.calls[-20:]}", file=sys.stderr)
                    raise
                finally:
                    child.terminate()
                    _, err = child.communicate(timeout=10)
                    if err:
                        print(err.decode(errors="replace"), file=sys.stderr)
                    assert child.returncode == 0
            # Telegram has already consumed the first process's updates.
            with server.updates_ready:
                server.updates.clear()
        server.shutdown()
    print("Offline session cards and navigation smoke passed")


if __name__ == "__main__":
    main()
