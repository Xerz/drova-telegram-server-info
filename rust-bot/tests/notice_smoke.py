"""Exercise opt-in, quiet first enable and duplicate suppression over loopback."""
import http.server
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import time

ME = 200
CHAT = 100
CHANNEL = -100123
KEY = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
events = []
polls = 0
watcher_polls = 0
boot_epoch = int(time.time() * 1000)
done = threading.Event()

def message(i, text):
    return {"update_id":i, "message":{"from":{"id":CHAT},"message_id":i,
        "chat":{"id":CHAT,"type":"private"},"text":text}}

def cb(i, data):
    return {"update_id":i,"callback_query":{"id":str(i),"data":data,"from":{"id":CHAT},
        "message":{"message_id":i,"chat":{"id":CHAT,"type":"private"}}}}

def review(i):
    return {"uuid":f"review-{i}","server_id":"station","created_on":boot_epoch-100000,
        "finished_on":boot_epoch,"score":4,"score_text":f"test-review-{i}"}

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
        global polls, watcher_polls
        path = self.path.split("?",1)[0]
        if path.startswith("/v2/"):
            assert self.headers["Authorization"] == "Bearer fake-watcher"
        response = {
            "/accounting/myaccount":{"uuid":"test-owner"},
            "/product-manager/product/listfull2":[],
            "/server-manager/servers":[{"uuid":"station","name":"Synthetic"}],
            "/v2/games":{"games":[{"id":"steam:1","title":"Synthetic game","provider":"steam"}]},
        }
        if path == "/session-manager/sessions":
            polls += 1
            self.send_body({"sessions":[review(1)] if polls == 1 else [review(1),review(2)]})
        elif path == "/v2/events":
            watcher_polls += 1
            self.send_body({"events":[] if watcher_polls == 1 else [{"id":"steam:1","title":"Synthetic game",
                "stream_id":"synthetic-stream","provider":"steam","seq":42,"buildid":"new"}],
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
            result = {"id":CHANNEL,"type":"channel"}
        elif action == "getChatMember":
            assert args["chat_id"] == CHANNEL and args["user_id"] in (ME,CHAT)
            result = {"status":"administrator","can_post_messages":True}
        elif action == "getUpdates":
            if args["offset"] == 0:
                result = [message(1,"/token fake-only"),message(2,f"/feedback_channel {CHANNEL}"),
                    cb(3,"fm|m=1"),cb(4,"fcm|m=1"),cb(5,"um|m=all")]
            else:
                time.sleep(.15)
                result = []
                if polls>=3 and watcher_polls>=3:
                    done.set()
        elif action == "sendMessage" or action == "editMessageText":
            events.append((args["chat_id"],args["text"]))
        elif action not in {"setMyCommands","deleteMessage","answerCallbackQuery"}:
            return self.send_error(404)
        self.send_body({"ok":True,"result":result})

with tempfile.TemporaryDirectory() as root:
    with http.server.ThreadingHTTPServer(("127.0.0.1",0), Stub) as server:
        server.daemon_threads = True
        url = f"http://127.0.0.1:{server.server_port}"
        threading.Thread(target=server.serve_forever,daemon=True).start()
        child=subprocess.Popen([str(pathlib.Path(sys.argv[1]).resolve())],cwd=root,
            env={**os.environ,"TELEGRAM_BOT_TOKEN":"123:synthetic","BOT_SECRET_KEY":KEY,
                "TELEGRAM_API_BASE":url,"DROVA_BASE_URL":url,"RUST_PORT_TEST_NOTICE_SECONDS":"1",
                "GAME_UPDATES_ENABLED":"true","STEAM_WATCHER_TOKEN":"fake-watcher","STEAM_WATCHER_URL":url},
            stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        try:
            assert done.wait(12), (polls,watcher_polls,events)
            assert not any("test-review-1" in body for _,body in events)
            assert [chat for chat,body in events if "test-review-2" in body] == [CHANNEL,CHAT] or sorted(
                chat for chat,body in events if "test-review-2" in body) == [CHANNEL,CHAT], events
            assert not any("Synthetic game: new" in body for _,body in events), events
            import sqlite3
            db=sqlite3.connect(pathlib.Path(root,"data/drova-rust.sqlite3"))
            jobs=db.execute("select event_key,body,due from notice_events where kind='games'").fetchall()
            assert len(jobs)==1 and jobs[0][0]=="synthetic-stream:42" and jobs[0][2]%3600==0, jobs
        finally:
            child.terminate()
            out,err=child.communicate(timeout=5)
            if out or err:
                print((out+err).decode(errors="replace"))
print("Offline feedback and watcher smoke passed")
