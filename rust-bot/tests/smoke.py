"""Start the Rust executable against local Telegram and Drova stubs."""
import email.parser
import email.policy
import http.server
import io
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import xml.etree.ElementTree as ET
import zipfile

FAKE_KEY = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
OWNER = 100
STATION = "station-1"
COMMANDS = """sessions current account_menu usage help start token logout station station_all
station_manage limit sessions_short account disabled stations games desktop_on desktop_off
updates_on updates_off server_source server_description promocode promocodes export_sessions
export_sessions_csv export_products export_product_time game_updates feedback_notifications
""".split()


def command(number, text, actor=OWNER):
    return {"update_id": number, "message": {"message_id": number,
        "chat": {"id": actor, "type": "private"}, "from": {"id": actor}, "text": text}}

def callback(number, value, actor=OWNER, message_id=4):
    return {"update_id": number, "callback_query": {"id": str(number), "data": value,
        "from": {"id": actor}, "message": {"message_id": message_id,
        "chat": {"id": OWNER, "type": "private"}}}}


def keyboard_button(label):
    return next((body["message_id"], b["callback_data"])
        for name, body in reversed(messages) if name in {"sendMessage", "editMessageText"}
        for row in body.get("reply_markup", {}).get("inline_keyboard", []) for b in row
        if b["text"] == label)


def confirm_update(number, actor=OWNER):
    mid, data = keyboard_button("Подтвердить")
    return callback(number, data, actor=actor, message_id=mid)


UPDATE_BATCH = [
    command(1, "/start"), command(2, "/token synthetic-only"),
    command(3, "/limit 9"), command(4, "/station"),
]
traffic = []
messages = []
complete = threading.Event()
state = {"allow_desktop": False, "mutations": 0, "api_calls": [], "mid": 1000}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_): pass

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
        traffic.append((path.path, dict(urllib.parse.parse_qsl(path.query)),
            self.headers.get("X-Auth-Token")))
        doc = {
            "/accounting/myaccount": {"uuid":"fake-merchant"},
            "/server-manager/servers": [{"uuid": STATION, "name": "Игровая <1>",
                "state": "ONLINE", "published": True, "allow_desktop": state["allow_desktop"]}],
            "/product-manager/product/listfull2": [{"productId":"p1","title":"Game"}],
            "/session-manager/sessions": {"sessions":[{"uuid":"s1","server_id":STATION,
                "created_on":1779102000000,"finished_on":1779102600000,"product_id":"p1"},
                {"uuid":"s2","server_id":STATION,
                "created_on":1779103000000,"finished_on":1779104200000,"product_id":"p1"}]},
        }
        if path.path not in doc:
            return self.send_error(404)
        self.send_json(doc[path.path])

    def do_POST(self):
        action = self.path.rsplit("/", 1)[-1]
        data = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        result = True
        state["api_calls"].append(action)
        if self.path == f"/server-manager/servers/{STATION}/set_allow_desktop/true":
            assert self.headers["X-Auth-Token"] == "synthetic-only"
            state["mutations"] += 1
            state["allow_desktop"] = True
            return self.send_json({})
        if action == "sendDocument":
            headers = ("Content-Type: " + self.headers["Content-Type"] + "\r\n\r\n").encode()
            file_part = next(part for part in email.parser.BytesParser(policy=email.policy.default)
                             .parsebytes(headers + data).iter_parts() if part.get_filename())
            messages.append(
                (action, (file_part.get_filename(), file_part.get_payload(decode=True)))
            )
        else:
            body = json.loads(data or b"{}")
            if action == "getMe":
                result = {"username":"SampleBot"}
            elif action == "getUpdates":
                offset=body["offset"]
                if offset == 0:
                    result = UPDATE_BATCH
                elif offset == 5:
                    mid, data = keyboard_button("Игровая <1> · ONLINE")
                    result = [callback(5, "ss|s=foreign"), callback(6, data, message_id=mid),
                              command(7, "/sessions"), command(8, "/export_sessions_csv"),
                              command(9, "/export_product_time"), callback(10, "rd|s=foreign|e=1"),
                              command(11, "/desktop_on")]
                elif offset == 12:
                    state["allow_desktop"] = True
                    result = [confirm_update(12), command(13,"/desktop_off")]
                elif offset == 14:
                    state["allow_desktop"] = False
                    result = [confirm_update(14), command(15,"/desktop_on")]
                elif offset == 16:
                    result = [confirm_update(16, 101), confirm_update(17), confirm_update(18),
                              command(19,"/logout"), command(20,"/start",101)]
                else:
                    result = []
                if not result:
                    complete.set()
                    time.sleep(.1)
            elif action in {"sendMessage","editMessageText","answerCallbackQuery"}:
                if action == "sendMessage":
                    state["mid"] += 1
                    body["message_id"] = state["mid"]
                if action != "answerCallbackQuery":
                    result = {"message_id": body["message_id"]}
                messages.append((action, body))
            elif action == "setMyCommands":
                assert [entry["command"] for entry in body["commands"]] == COMMANDS, body
            elif action != "deleteMessage":
                return self.send_error(404)
        self.send_json({"ok": True, "result": result})

with tempfile.TemporaryDirectory() as root:
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.daemon_threads = True
        local = "http://127.0.0.1:" + str(server.server_port)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        binary = str(pathlib.Path(sys.argv[1]).resolve())
        env = {**os.environ, "TELEGRAM_BOT_TOKEN": "123:fake-local-only",
               "BOT_SECRET_KEY": FAKE_KEY, "TELEGRAM_API_BASE": local,
               "DROVA_BASE_URL": local, "RUST_BOT_DB": "data/fresh.sqlite3",
               "RUST_BOT_REQUIRE_MIGRATED": "0", "GAME_UPDATES_ENABLED":"false"}
        bad_env = {**env, "GAME_UPDATES_ENABLED":"true"}
        bad_env.pop("STEAM_WATCHER_TOKEN", None)
        invalid = subprocess.run([binary], cwd=root, env=bad_env, capture_output=True, timeout=5)
        assert invalid.returncode != 0 and b"STEAM_WATCHER_TOKEN" in invalid.stderr, invalid.stderr
        assert not state["api_calls"] and not traffic, (state, traffic)
        child = subprocess.Popen([binary], cwd=root, env=env,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            assert complete.wait(7), "poller did not complete batch"
            texts = [body.get("text", "") for _, body in messages if isinstance(body, dict)]
            assert any("Бот Drova" in x for x in texts), texts
            assert any("Бот подключен" in x for x in texts), texts
            assert any("Лимит сессий: 9" in x for x in texts), texts
            assert any("Станция не найдена" in x for x in texts), texts
            assert any("Последние 9 сессий" in x and "Game" in x for x in texts), texts
            docs = {name: content for action, (name, content) in
                    ((action, doc) for action, doc in messages if action == "sendDocument")}
            assert any(name.endswith(".csv") for name in docs)
            xlsx = next(data for name, data in docs.items() if name.endswith(".xlsx"))
            with zipfile.ZipFile(io.BytesIO(xlsx)) as archive:
                sheet = ET.fromstring(archive.read("xl/worksheets/sheet1.xml"))
            ns = {"s":"http://schemas.openxmlformats.org/spreadsheetml/2006/main"}
            total = sheet.find(".//s:c[@r='C2']", ns)
            assert total.findtext("s:f", namespaces=ns) == "SUM(B2:B2)"
            assert abs(float(total.findtext("s:v", namespaces=ns)) * 86400 - 1800) < .001
            assert any("Токен и настройки чата удалены" in x for x in texts), texts
            assert sum("Состояние уже изменилось" in x for x in texts) == 3, texts
            assert sum("Состояние станции обновлено" in x for x in texts) == 1, texts
            assert state["mutations"] == 1, state
            assert (
                "/session-manager/sessions",
                {"server_id": STATION, "limit": "9"},
                "synthetic-only",
            ) in traffic
            assert all("foreign" not in repr(x) for x in traffic)
            assert b"synthetic-only" not in pathlib.Path(root,"data/fresh.sqlite3").read_bytes()
        finally:
            child.terminate()
            out, err = child.communicate(timeout=5)
            if out or err:
                print((out + err).decode(errors="replace"))
            assert child.returncode == 0, child.returncode
print("Offline Telegram/Drova smoke passed")

subprocess.run(
    [sys.executable, str(pathlib.Path(__file__).with_name("sessions_navigation_smoke.py")),
     sys.argv[1]],
    check=True,
)
