"""Start the Rust executable against local Telegram and Drova stubs."""
import http.server
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

FAKE_KEY = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
OWNER = 100
STATION = "station-1"

def command(number, text, actor=OWNER):
    return {"update_id": number, "message": {"message_id": number,
        "chat": {"id": actor, "type": "private"}, "from": {"id": actor}, "text": text}}

def callback(number, value, actor=OWNER):
    return {"update_id": number, "callback_query": {"id": str(number), "data": value,
        "from": {"id": actor}, "message": {"message_id": 4,
        "chat": {"id": OWNER, "type": "private"}}}}

UPDATE_BATCH = [
    command(1, "/start"), command(2, "/token synthetic-only"),
    command(3, "/limit 9"), command(4, "/station"), callback(5, "ss|s=foreign"),
    callback(6, "ss|s=" + STATION), command(7, "/sessions"),
    command(8, "/export_sessions_csv"), command(9, "/desktop_on"),
]
traffic = []
messages = []
complete = threading.Event()
state = {"allow_desktop": False, "mutations": 0}
def confirmation():
    return next(b["callback_data"]
        for name, body in reversed(messages) if name in {"sendMessage","editMessageText"}
        for row in body.get("reply_markup",{}).get("inline_keyboard",[]) for b in row
        if b["callback_data"].startswith("ry|"))


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_): pass

    def send_json(self, doc):
        data = json.dumps(doc).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        path = urllib.parse.urlsplit(self.path)
        traffic.append((path.path, dict(urllib.parse.parse_qsl(path.query)),
            self.headers.get("X-Auth-Token")))
        doc = {
            "/accounting/myaccount": {"uuid":"fake-merchant"},
            "/server-manager/servers": [{"uuid": STATION, "name": "Игровая <1>", "state": "ONLINE", "published": True, "allow_desktop":state["allow_desktop"]}],
            "/product-manager/product/listfull2": [{"productId":"p1","title":"Game"}],
            "/session-manager/sessions": {"sessions":[{"uuid":"s1","server_id":STATION,
                "created_on":1779102000000,"finished_on":1779102600000,"product_id":"p1"}]},
        }
        if path.path not in doc:
            return self.send_error(404)
        self.send_json(doc[path.path])

    def do_POST(self):
        action = self.path.rsplit("/", 1)[-1]
        data = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        result = True
        if self.path == f"/server-manager/servers/{STATION}/set_allow_desktop/true":
            assert self.headers["X-Auth-Token"] == "synthetic-only"
            state["mutations"] += 1
            state["allow_desktop"] = True
            return self.send_json({})
        if action == "sendDocument":
            messages.append((action, data))
        else:
            body = json.loads(data or b"{}")
            if action == "getMe":
                result = {"username":"SampleBot"}
            elif action == "getUpdates":
                offset=body["offset"]
                if offset == 0:
                    result = UPDATE_BATCH
                elif offset == 10:
                    state["allow_desktop"] = True
                    result = [callback(10,confirmation()), command(11,"/desktop_off")]
                elif offset == 12:
                    state["allow_desktop"] = False
                    result = [callback(12,confirmation()), command(13,"/desktop_on")]
                elif offset == 14:
                    ticket = confirmation()
                    result = [callback(14,ticket,101), callback(15,ticket), callback(16,ticket),
                              command(17,"/logout"), command(18,"/start",101)]
                else:
                    result = []
                if not result:
                    complete.set()
                    time.sleep(.1)
            elif action in {"sendMessage","editMessageText","answerCallbackQuery"}:
                messages.append((action, body))
            elif action not in {"setMyCommands", "deleteMessage"}:
                return self.send_error(404)
        self.send_json({"ok": True, "result": result})

with tempfile.TemporaryDirectory() as root:
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.daemon_threads = True
        local = "http://127.0.0.1:" + str(server.server_port)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        child = subprocess.Popen([str(pathlib.Path(sys.argv[1]).resolve())], cwd=root,
            env={**os.environ, "TELEGRAM_BOT_TOKEN": "123:fake-local-only",
                "BOT_SECRET_KEY": FAKE_KEY, "TELEGRAM_API_BASE": local,
                "DROVA_BASE_URL": local, "RUST_BOT_DB": "data/fresh.sqlite3"},
            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            assert complete.wait(7), "poller did not complete batch"
            texts = [body.get("text", "") for _, body in messages if isinstance(body, dict)]
            assert any("Бот Drova" in x for x in texts), texts
            assert any("Бот подключен" in x for x in texts), texts
            assert any("Лимит сессий: 9" in x for x in texts), texts
            assert any("Станция не найдена" in x for x in texts), texts
            assert any("Последние 9 сессий" in x and "Game" in x for x in texts), texts
            assert any(name == "sendDocument" and b".csv" in doc for name, doc in messages)
            assert any("Токен и настройки чата удалены" in x for x in texts), texts
            assert sum("Состояние уже изменилось" in x for x in texts) == 2, texts
            assert sum("Состояние станции обновлено" in x for x in texts) == 1, texts
            assert state["mutations"] == 1, state
            assert ("/session-manager/sessions", {"server_id":STATION,"limit":"9"}, "synthetic-only") in traffic
            assert all("foreign" not in repr(x) for x in traffic)
            assert b"synthetic-only" not in pathlib.Path(root,"data/fresh.sqlite3").read_bytes()
        finally:
            child.terminate()
            out, err = child.communicate(timeout=5)
            if out or err:
                print((out + err).decode(errors="replace"))
print("Offline Telegram/Drova smoke passed")
