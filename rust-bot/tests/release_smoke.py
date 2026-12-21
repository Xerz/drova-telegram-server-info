"""Unix loopback contract tests for the opt-in release marker. No inherited bot settings."""

import base64
import http.server
import json
import secrets
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

BINARY = Path(sys.argv.pop(1)).resolve()
CHAT = {"id": 91234, "type": "private"}
KEY = base64.urlsafe_b64encode(secrets.token_bytes(32)).decode()
TOKEN = "123:test-only"


def command(seq, text):
    return {
        "update_id": seq,
        "message": {"chat": CHAT, "from": CHAT, "message_id": seq, "text": text},
    }


def callback(seq, data, message_id=1):
    return {
        "update_id": seq,
        "callback_query": {
            "from": CHAT,
            "id": str(seq),
            "data": data,
            "message": {"chat": CHAT, "message_id": message_id},
        },
    }


class Stub(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, body, status=200):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_GET(self):
        case = self.server.case
        route = self.path.partition("?")[0]
        if route == "/accounting/myaccount" and case.drop == "renewProxyToken":
            return self.reply({}, 401)
        if route.startswith("/accounting/prepaid/issue_promocodes/"):
            case.actions.append("issue")
            return  # Server received the request, but the reply is lost.
        self.reply(
            {
                "/accounting/myaccount": {"uuid": "fixture-owner"},
                "/server-manager/servers": [{"uuid": "test-station", "name": "Test"}],
                "/product-manager/product/listfull2": [],
                "/session-manager/sessions": {"sessions": []},
            }[route]
        )

    def do_POST(self):
        case = self.server.case
        action = self.path.rsplit("/", 1)[-1]
        case.actions.append(action)
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        if action in {"sendDocument", "renewProxyToken"}:
            return
        args = json.loads(raw)
        result = True
        if action == "getMe":
            result = {"id": 299, "username": "FixtureBot"}
        elif action == "getUpdates":
            offset = args["offset"]
            case.offsets.append(offset)
            if case.fail_poll:
                return self.reply({"ok": False}, 503)
            result = case.batches.get(offset, [])
            if not result:
                time.sleep(0.07)
        elif action in {"sendMessage", "editMessageText"}:
            case.sent.append(action)
            for row in args.get("reply_markup", {}).get("inline_keyboard", []):
                for button in row:
                    if button["text"] == "Подтвердить":
                        message_id = args.get("message_id", len(case.sent))
                        case.batches[3] = [callback(3, button["callback_data"], message_id)]
            if case.pause:
                case.entered.set()
                if not case.resume.wait(6):
                    return
            if action == case.drop:
                return
            result = {"message_id": len(case.sent)}
        self.reply({"ok": True, "result": result})


class Release(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.marker = self.root / "release.json"
        self.db = self.root / "fixture.sqlite3"
        self.actions, self.offsets, self.sent = [], [], []
        self.entered, self.resume = threading.Event(), threading.Event()
        self.pause = self.fail_poll = False
        self.drop = None
        self.batches = {}
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub)
        server.case = self
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, args=(0.03,), daemon=True).start()
        url = f"http://127.0.0.1:{server.server_port}"
        self.env = {
            "TELEGRAM_API_BASE": url,
            "DROVA_BASE_URL": url,
            "TELEGRAM_BOT_TOKEN": TOKEN,
            "BOT_SECRET_KEY": KEY,
            "RUST_BOT_DB": str(self.db),
            "RUST_RELEASE_STATE_FILE": str(self.marker),
        }

    def launch(self):
        child = subprocess.Popen(
            [str(BINARY)],
            cwd=self.root,
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )

        def finish():
            self.resume.set()
            if child.poll() is None:
                child.kill()
                child.communicate(timeout=3)

        self.addCleanup(finish)
        return child

    def exited(self, child, *, ok):
        out, err = child.communicate(timeout=5)
        self.assertEqual(child.returncode == 0, ok, "unexpected process status")
        for value in (TOKEN, KEY, "fake-drova-secret"):
            self.assertNotIn(value.encode(), out + err)

    def state(self):
        data = json.loads(self.marker.read_text())
        self.assertEqual(
            set(data),
            {
                "version",
                "ready",
                "drained",
                "uncertain",
                "reason",
                "updated_at",
                "next_offset",
                "offset_at",
            },
        )
        self.assertEqual(data["version"], 1)
        self.assertLessEqual(abs(data["updated_at"] - time.time()), 10)
        self.assertEqual(data["ready"], data["reason"] == "polling")
        self.assertEqual(data["drained"], data["reason"] == "drained")
        return data

    def wait_for(self, reason):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if self.marker.exists():
                data = self.state()
                if data["reason"] == reason:
                    return data
            time.sleep(0.015)
        self.fail(f"release marker never reached {reason}")

    def restart_blocked(self):
        count = len(self.actions)
        self.exited(self.launch(), ok=False)
        self.assertEqual(len(self.actions), count)
        self.assertTrue(self.state()["uncertain"])
        self.assertFalse(self.state()["drained"])

    def test_readiness_poll_failure_recovery_and_exclusion(self):
        self.fail_poll = True
        child = self.launch()
        self.wait_for("poll_failed")
        self.fail_poll = False
        self.assertFalse(self.wait_for("polling")["uncertain"])
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.actions.count("getMe"), 1)
        self.fail_poll = True
        self.wait_for("poll_failed")
        child.terminate()
        self.exited(child, ok=True)
        self.assertFalse(self.wait_for("drained")["uncertain"])

    def test_drain_finishes_only_current_update_and_recovers_offset(self):
        self.batches[0] = [command(41, "/start"), command(42, "/help")]
        self.pause = True
        child = self.launch()
        self.assertTrue(self.entered.wait(4))
        self.assertTrue(self.wait_for("update")["uncertain"])
        child.terminate()
        self.assertTrue(self.wait_for("stopping")["uncertain"])
        self.resume.set()
        self.exited(child, ok=True)
        self.assertEqual(self.wait_for("drained")["next_offset"], 42)
        self.assertEqual(self.sent, ["sendMessage"])
        self.batches[42] = self.batches[0]  # Deliberately include a duplicate.
        self.offsets.clear()
        child = self.launch()
        self.wait_for("polling")
        child.terminate()
        self.exited(child, ok=True)
        self.assertEqual(self.offsets[0], 42)
        self.assertEqual(self.sent, ["sendMessage", "sendMessage"])
        data = self.wait_for("drained")
        self.assertEqual(data["next_offset"], 43)
        data["offset_at"] -= 86401
        self.marker.write_text(json.dumps(data))
        self.batches.clear()
        self.offsets.clear()
        child = self.launch()
        self.wait_for("polling")
        child.terminate()
        self.exited(child, ok=True)
        self.assertEqual(self.offsets[0], 0)

    def test_sigkill_in_delivery_survives_restart(self):
        self.pause = True
        self.batches[0] = [command(1, "/help")]
        child = self.launch()
        self.assertTrue(self.entered.wait(4))
        child.kill()
        self.exited(child, ok=False)
        self.restart_blocked()
        self.wait_for("interrupted")

    def test_lost_edit_reply_no_duplicate_send(self):
        self.drop = "editMessageText"
        self.batches[0] = [callback(1, "sg"), command(2, "/help")]
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.sent, ["editMessageText"])
        self.wait_for("external_uncertain")
        self.restart_blocked()

    def test_lost_promocode_write_result_no_replay(self):
        self.batches[0] = [command(1, "/token fake-drova-secret"), command(2, "/promocode 7")]
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.actions.count("issue"), 1)
        self.wait_for("external_uncertain")
        self.restart_blocked()

    def test_lost_document_reply(self):
        self.batches[0] = [
            command(1, "/token fake-drova-secret"),
            command(2, "/export_sessions_csv"),
        ]
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.actions.count("sendDocument"), 1)
        self.wait_for("external_uncertain")
        self.restart_blocked()

    def test_lost_renewal_reply(self):
        self.drop = "renewProxyToken"
        self.batches[0] = [command(1, "/token fake-drova-secret")]
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.actions.count("renewProxyToken"), 1)
        self.wait_for("external_uncertain")
        self.restart_blocked()

    def test_lost_send_during_drain_is_never_safe(self):
        self.batches[0] = [command(1, "/start")]
        self.pause, self.drop = True, "sendMessage"
        child = self.launch()
        self.assertTrue(self.entered.wait(4))
        child.terminate()
        self.wait_for("stopping")
        self.resume.set()
        self.exited(child, ok=False)
        self.wait_for("external_uncertain")
        self.restart_blocked()

    def test_startup_error_clears_previous_ready(self):
        child = self.launch()
        self.wait_for("polling")
        child.kill()
        self.exited(child, ok=False)
        self.env.pop("BOT_SECRET_KEY")
        self.exited(self.launch(), ok=False)
        self.assertFalse(self.wait_for("starting")["ready"])

    def test_sent_but_outbox_not_marked(self):
        child = self.launch()
        self.wait_for("polling")
        child.terminate()
        self.exited(child, ok=True)
        with sqlite3.connect(self.db) as db:
            db.executescript("""
                INSERT INTO profiles(chat_id) VALUES (10);
                INSERT INTO notice_subscriptions(chat_id,kind,target,mode)
                  VALUES (10,'personal',10,'all');
                INSERT INTO notice_events(chat_id,kind,event_key,body,due,exact)
                  VALUES (10,'personal','one','fixture',0,1);
                CREATE TRIGGER reject_mark BEFORE UPDATE OF body ON notice_events
                  BEGIN SELECT RAISE(FAIL,'fixture mark failure'); END;
            """)
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.sent, ["sendMessage"])
        self.wait_for("external_uncertain")
        self.restart_blocked()

    def test_invalid_marker_and_relative_path_never_contact_telegram(self):
        self.marker.write_text("{bad fixture")
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.marker.read_text(), "{bad fixture")
        self.env["RUST_RELEASE_STATE_FILE"] = "relative.json"
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.actions, [])

    def test_marker_cannot_replace_database_or_its_sidecars(self):
        for suffix in ("", "-wal", "-journal", "-shm"):
            self.env["RUST_RELEASE_STATE_FILE"] = str(self.db) + suffix
            self.exited(self.launch(), ok=False)
            self.assertFalse(Path(str(self.db) + suffix).exists())
        self.assertEqual(self.actions, [])

    def test_vanished_marker_is_not_a_clean_start(self):
        child = self.launch()
        self.wait_for("polling")
        child.terminate()
        self.exited(child, ok=True)
        self.marker.rename(self.root / "missing.json")
        before = len(self.actions)
        self.exited(self.launch(), ok=False)
        self.assertEqual(len(self.actions), before)
        self.assertFalse(self.marker.exists())


if __name__ == "__main__":
    unittest.main()
