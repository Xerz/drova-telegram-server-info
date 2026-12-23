"""Exercise opt-in, quiet first enable and duplicate suppression over loopback."""
import http.server
import json
import pathlib
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import closing
from datetime import UTC, datetime
from zoneinfo import ZoneInfo

ME = 200
CHAT = 100
CHANNEL = -100123
BINARY = str(pathlib.Path(sys.argv[1]).resolve())
FIXTURES = pathlib.Path(__file__).resolve().parents[2] / "specs/v2/fixtures/api"
AUTH = json.loads((FIXTURES / "token_renewal.json").read_text())
KEY = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
events = []
buttons = []
picker_ids = []
preview_nonces = []
LONG = "начало<&\"Ω😀" * 280 + "финал-отзыва"
polls = 0
watcher_polls = 0
watcher_observed = None
boot_epoch = int(time.time() * 1000)
done = threading.Event()
request_membership = threading.Event()
membership_processed = threading.Event()
request_wizard = threading.Event()
wizard_confirmed = threading.Event()
wizard_swap_checked = threading.Event()
allow_wizard_confirm = threading.Event()


def bot_env(server, database):
    url = f"http://127.0.0.1:{server.server_port}"
    return dict(TELEGRAM_API_BASE=url, DROVA_BASE_URL=url, STEAM_WATCHER_URL=url,
                TELEGRAM_BOT_TOKEN="123:synthetic", BOT_SECRET_KEY=KEY,
                STEAM_WATCHER_TOKEN="fake-watcher", GAME_UPDATES_ENABLED="true",
                RUST_BOT_DB=str(database), RUST_PORT_TEST_NOTICE_SECONDS="1",
                TZ="Asia/Yekaterinburg")


def message(i, text):
    return {"update_id":i, "message":{"from":{"id":CHAT},"message_id":i,
        "chat":{"id":CHAT,"type":"private"},"text":text}}

def cb(i, data):
    return {"update_id":i,"callback_query":{"id":str(i),"data":data,"from":{"id":CHAT},
        "message":{"message_id":i,"chat":{"id":CHAT,"type":"private"}}}}

def membership(i, can_post):
    return {"update_id":i, "my_chat_member":{
        "chat":{"id":CHANNEL,"type":"channel"},
        "from":{"id":CHAT}, "new_chat_member":{"status":"administrator",
        "user":{"id":ME},"can_post_messages":can_post}}}

def channel_input(i, actor=CHAT, **fields):
    return {"update_id":i, "message":{"from":{"id":actor},"message_id":i,
        "chat":{"id":CHAT,"type":"private"},**fields}}

def review(i):
    return {"uuid":f"review-{i}","server_id":"station","created_on":boot_epoch-100000,
        "finished_on":boot_epoch,"merchant_id":AUTH["owner"],"client_id":"test-customer","score":4,
        "score_text":f"test-review-{i}" + (LONG if i == 2 else "")}

class Stub(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_): pass

    def send_body(self, value):
        body = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Length",str(len(body)))
        self.send_header("Content-Type","application/json")
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_GET(self):
        global polls, watcher_polls, watcher_observed
        path = self.path.split("?",1)[0]
        if path.startswith("/v2/"):
            assert self.headers["Authorization"] == "Bearer fake-watcher"
        response = {
            "/accounting/myaccount":{"uuid":AUTH["owner"]},
            "/product-manager/product/listfull2":[],
            "/server-manager/servers":[{"uuid":"station","name":"Synthetic"}],
            "/v2/games":{"games":[{"id":"steam:1","title":"Synthetic game","provider":"steam"}]},
        }
        if path == "/session-manager/sessions":
            polls += 1
            with sqlite3.connect(db_path) as db:
                ready = (
                    db.execute(
                        "SELECT COUNT(*) FROM notice_subscriptions "
                        "WHERE kind IN ('personal','channel') AND initialized=1 AND mode='all'"
                    ).fetchone()[0]
                    == 2
                )
            self.send_body({"sessions":[review(1),review(2)] if ready else [review(1)]})
        elif path == "/v2/events":
            watcher_polls += 1
            with sqlite3.connect(db_path) as db:
                ready = (
                    db.execute(
                        "SELECT 1 FROM notice_subscriptions "
                        "WHERE kind='games' AND initialized=1 AND mode='selected:steam:1'"
                    ).fetchone()
                    is not None
                )
            if ready and watcher_observed is None:
                watcher_observed = datetime.now(UTC)
            self.send_body({"events":[] if not ready else [{"id":"steam:1","title":"Synthetic game",
                "stream_id":"synthetic-stream","provider":"steam","seq":42,"buildid":"new",
                "observed_at":watcher_observed.isoformat(),
                "news_url":"https://store.steampowered.com/news/app/1"}],
                "next_cursor":f"stream:{watcher_polls}","has_more":False})
        elif path in response:
            self.send_body(response[path])
        else:
            self.send_error(404)

    def do_POST(self):
        action = self.path.rsplit("/", 1)[-1]
        args = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        result = True
        if action == "getMe":
            result = {"id": ME, "username":"DrovaBot"}
        elif action == "getChat":
            result = {"id":CHANNEL,"type":"channel","title":"Synthetic <channel>"}
        elif action == "getChatMember":
            assert args["chat_id"] == CHANNEL and args["user_id"] in (ME,CHAT)
            result = {"status":"administrator","can_post_messages":True}
        elif action == "getUpdates":
            assert args["allowed_updates"] == ["message", "callback_query", "my_chat_member"]
            if args["offset"] == 0:
                result = [message(1,"/token " + AUTH["initial"]),
                    message(2,f"/feedback_channel {CHANNEL}"),
                    cb(3,"fm|c=on"),cb(4,"fcm|d=wrong|c=on"),cb(5,"um|c=selected"),cb(6,"fc")]
            elif args["offset"] == 7:
                revisioned = next(
                    x for x in reversed(buttons) if x.startswith("fcm|") and x.endswith("c=on")
                )
                result = [cb(7,revisioned),cb(8,"fm|c=unexpected"),cb(9,"ua|g=1")]
            elif args["offset"] == 10 and request_membership.is_set():
                result = [membership(10, False), membership(11, True)]
            elif args["offset"] == 12 and request_wizard.is_set():
                result = [cb(12, "fcb")]
            elif args["offset"] == 13:
                requested = picker_ids[-1]
                result = [
                    channel_input(
                        13, chat_shared={"request_id": requested ^ 1, "chat_id": CHANNEL}
                    ),
                    channel_input(
                        14, actor=101, chat_shared={"request_id": requested, "chat_id": CHANNEL}
                    ),
                    channel_input(15, forward_origin={"type": "channel", "chat": {"id": CHANNEL}}),
                ]
            elif args["offset"] == 16:
                assert len(preview_nonces) == 1, preview_nonces
                result = [cb(16, "fcb")]
            elif args["offset"] == 17:
                assert len(picker_ids) == 2 and picker_ids[0] != picker_ids[1]
                result = [
                    channel_input(17, chat_shared={"request_id": picker_ids[1], "chat_id": CHANNEL})
                ]
            elif args["offset"] == 18:
                assert len(preview_nonces) == 2 and preview_nonces[0] != preview_nonces[1]
                result = [cb(18, preview_nonces[0])]
            elif args["offset"] == 19:
                wizard_swap_checked.set()
                result = [cb(19, preview_nonces[1])] if allow_wizard_confirm.is_set() else []
                if not result:
                    time.sleep(.025)
            else:
                time.sleep(.15)
                if args["offset"] == 12:
                    membership_processed.set()
                if args["offset"] == 20:
                    wizard_confirmed.set()
                result = []
                if polls>=3 and watcher_polls>=3:
                    if all(any(chat == target and "финал-отзыва" in body for chat,body in events)
                           for target in [CHAT, CHANNEL]):
                        done.set()
        elif action == "sendMessage" or action == "editMessageText":
            events.append((args["chat_id"],args["text"]))
            markup = args.get("reply_markup",{})
            if "keyboard" in markup:
                picker = markup["keyboard"][0][0]["request_chat"]
                assert (
                    picker["chat_is_channel"]
                    and picker["bot_administrator_rights"]["can_post_messages"]
                )
                picker_ids.append(picker["request_id"])
            inline = [b["callback_data"] for row in markup.get("inline_keyboard",[]) for b in row]
            buttons.extend(inline)
            for button in inline:
                if button.startswith("fcc|"):
                    assert "Synthetic &lt;channel&gt;" in args["text"]
                    preview_nonces.append(button)
        elif action not in {"setMyCommands","deleteMessage","answerCallbackQuery"}:
            return self.send_error(404)
        self.send_body({"ok":True,"result":result})


class RenewalStub(Stub):
    def do_GET(self):
        case = self.server
        path = self.path.partition("?")[0]
        if path == "/v2/events":
            # One watcher read witnesses each tick even when feedback is suspended.
            case.ticks += 1
            return self.send_body({"events": [], "next_cursor": "stream:42", "has_more": False})
        if path != "/session-manager/sessions":
            return super().do_GET()
        token = self.headers.get("X-Auth-Token")
        case.reads.append(token)
        if token == AUTH["initial"]:
            return self.send_error(401)
        if len(case.reads) == 2:
            return self.send_error(503)  # First read after a successful renewal.
        self.send_body({"sessions": []})

    def do_POST(self):
        case = self.server
        if self.path == "/token-verifier/renewProxyToken":
            case.renewals.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
            if case.mode == "lost":
                return
            if case.mode == "unavailable":
                return self.send_error(503)
            return self.send_body(AUTH["success"])
        if self.path.endswith("/getUpdates"):
            if case.ticks >= 2:
                case.complete.set()
            time.sleep(.025)
            return self.send_body({"ok": True, "result": []})
        super().do_POST()


def background_renewal(source, mode):
    with tempfile.TemporaryDirectory() as work, http.server.ThreadingHTTPServer(
        ("127.0.0.1", 0), RenewalStub
    ) as case, closing(sqlite3.connect(pathlib.Path(work, "bot.sqlite3"))) as db:
        # Start from the channel and encrypted profile created by the UI test.
        source.backup(db)
        db.execute("UPDATE notice_subscriptions SET mode='off' WHERE kind='personal'")
        db.execute("UPDATE notice_subscriptions SET initialized=1 WHERE kind='channel'")
        due = 2**40 if mode == "renewed" else 0
        db.execute("INSERT INTO notice_events VALUES(?, 'channel', 'pending', 'part', ?, 1, 2)",
                   (CHAT, due))
        db.commit()
        events.clear()
        case.mode, case.renewals, case.reads = mode, [], []
        marker = pathlib.Path(work, "release.json")
        env = bot_env(case, "bot.sqlite3")
        env["RUST_RELEASE_STATE_FILE"] = str(marker)
        threading.Thread(target=case.serve_forever, daemon=True).start()
        try:
            for _ in range(2):  # Repeat after a clean restart with the same DB and marker.
                case.ticks, case.complete = 0, threading.Event()
                with subprocess.Popen([BINARY], cwd=work, env=env,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE) as bot:
                    try:
                        assert case.complete.wait(6), (mode, "background polling stopped")
                    finally:
                        bot.terminate()
                        out, err = bot.communicate(timeout=5)
                        assert bot.returncode == 0, mode
                        assert json.loads(marker.read_text())["drained"]
                        for token in (AUTH["initial"], AUTH["success"]["proxyToken"]):
                            assert token.encode() not in out + err
        finally:
            case.shutdown()
        assert case.renewals == [{"proxy_token": AUTH["initial"]}], mode
        if mode == "renewed":
            assert case.reads[0] == AUTH["initial"] and len(case.reads) >= 5
            assert all(t == AUTH["success"]["proxyToken"] for t in case.reads[1:])
            assert not events
        else:
            assert case.reads == [AUTH["initial"]]
            assert [(chat, "/token" in text) for chat, text in events] == [(CHAT, True)]
        assert db.execute(
            "SELECT target,mode,initialized FROM notice_subscriptions "
            "WHERE chat_id=? AND kind='channel'", (CHAT,)
        ).fetchall() == [(CHANNEL, "all", 1)]
        assert db.execute(
            "SELECT body,due,exact,attempts FROM notice_events WHERE chat_id=? "
            "AND kind='channel' AND event_key='pending'", (CHAT,)
        ).fetchall() == [("part", due, 1, 2)]


with tempfile.TemporaryDirectory() as root:
    db_path = pathlib.Path(root,"data/drova-rust.sqlite3")
    with http.server.ThreadingHTTPServer(("127.0.0.1",0), Stub) as server:
        server.daemon_threads = True
        threading.Thread(target=server.serve_forever,daemon=True).start()
        child=subprocess.Popen([BINARY],cwd=root, env=bot_env(server, db_path),
            stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        try:
            assert done.wait(12), (polls,watcher_polls,events)
            assert not any("test-review-1" in body for _,body in events)
            assert [chat for chat, body in events if "test-review-2" in body] == [
                CHANNEL,
                CHAT,
            ] or sorted(chat for chat, body in events if "test-review-2" in body) == [
                CHANNEL,
                CHAT,
            ], events
            assert not any("Обновления игр в Steam" in body for _, body in events), events
            for target in [CHANNEL,CHAT]:
                parts = [
                    body
                    for chat, body in events
                    if chat == target and ("test-review-2" in body or "продолжение" in body)
                ]
                assert len(parts) >= 2 and "финал-отзыва" in parts[-1]
                assert all(len(body.encode("utf-16-le")) // 2 <= 3500 for body in parts)
                assert '<a href="https://drova.io/stations/station">' in parts[0]
                assert "Эта станция:" in parts[0]
            assert any("Состояние уже изменилось" in body for _,body in events)
            assert any("Канал: Synthetic &lt;channel&gt;" in body and "Все ваши станции:" in body
                       for _, body in events)
            assert any("<b>Канал отзывов</b>" in body and "Все наши станции:" in body
                       for _, body in events)
            db=sqlite3.connect(db_path)
            jobs = db.execute(
                "select event_key,body,due from notice_events where kind='games'"
            ).fetchall()
            assert len(jobs)==1 and jobs[0][0]=="synthetic-stream:42" and jobs[0][2]%3600==0, jobs
            assert (
                db.execute("SELECT mode FROM notice_subscriptions WHERE kind='games'").fetchone()[0]
                == "selected:steam:1"
            )
            db.execute("UPDATE notice_events SET due=0 WHERE kind='games'")
            db.commit()
            observed = watcher_observed.astimezone(ZoneInfo("Asia/Yekaterinburg"))
            expected_digest = (
                f"<b>Обновления игр в Steam</b>\nОбнаружены: {observed:%Y-%m-%d %H:%M}–"
                f"{observed:%H:%M}\n\n"
                '• <a href="https://store.steampowered.com/news/app/1">Synthetic game</a>'
                f" — {observed:%H:%M}"
            )
            until = time.monotonic() + 8
            while time.monotonic() < until:
                if any(body == expected_digest for _, body in events):
                    break
                time.sleep(.05)
            assert [(chat, body) for chat, body in events if body == expected_digest] == [
                (CHAT, expected_digest)
            ], events

            request_membership.set()
            assert membership_processed.wait(5)
            assert db.execute(
                "SELECT kind,mode,suspended FROM notice_subscriptions "
                "WHERE kind IN ('personal','channel') ORDER BY kind"
            ).fetchall() == [("channel", "all", 1), ("personal", "all", 0)]
            request_wizard.set()
            assert wizard_swap_checked.wait(8), (picker_ids, preview_nonces)
            assert (
                db.execute(
                    "SELECT suspended FROM notice_subscriptions WHERE kind='channel'"
                ).fetchone()[0]
                == 1
            )
            allow_wizard_confirm.set()
            assert wizard_confirmed.wait(5)
            assert db.execute(
                "SELECT mode,suspended FROM notice_subscriptions WHERE kind='channel'"
            ).fetchone() == ("all", 0)
        finally:
            child.terminate()
            out,err=child.communicate(timeout=5)
            if out or err:
                print((out+err).decode(errors="replace"))
            assert child.returncode == 0, child.returncode
        server.shutdown()
        with closing(db):
            for outcome in ("lost", "unavailable", "renewed"):
                background_renewal(db, outcome)
print("Offline feedback and watcher smoke passed")
subprocess.run(
    [sys.executable, str(pathlib.Path(__file__).with_name("game_updates_menu_smoke.py")),
     sys.argv[1]],
    check=True,
)
subprocess.run(
    [sys.executable, str(pathlib.Path(__file__).with_name("game_updates_off_smoke.py")),
     sys.argv[1]],
    check=True,
)
