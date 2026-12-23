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
from contextlib import closing
from pathlib import Path

BINARY = Path(sys.argv.pop(1)).resolve()
CHAT = {"id": 91234, "type": "private"}
OTHER = {"id": 91235, "type": "private"}
AUTH = json.loads(
    (Path(__file__).resolve().parents[2] / "specs/v2/fixtures/api/token_renewal.json").read_text()
)
OLD = AUTH["initial"]
FRESH = AUTH["success"]["proxyToken"]
OTHER_TOKEN = "fixture-other"
KEY = base64.urlsafe_b64encode(secrets.token_bytes(32)).decode()
TOKEN = "123:test-only"


def command(seq, text, chat=CHAT):
    return {
        "update_id": seq,
        "message": {"chat": chat, "from": chat, "message_id": seq, "text": text},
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
        token = self.headers.get("X-Auth-Token")
        if token == OLD:
            case.old_reads.append(route)
        if route == "/server-manager/servers" and case.renewal == 429:
            return self.reply(
                [{"uuid": "first", "name": "First"}, {"uuid": "second", "name": "Second"}]
            )
        if route == "/accounting/myaccount":
            if case.drop == "renewProxyToken" and token == OLD:
                return self.reply({}, 401)
            owner = AUTH["other_owner"] if token == OTHER_TOKEN else AUTH["owner"]
            return self.reply({"uuid": owner})
        if route == "/session-manager/sessions" and case.renewal is not None:
            case.session_reads.append(token)
            if token == OLD:
                case.before_renewal = case.stored_token()
                return self.reply({}, 401)
            if token == FRESH:
                case.before_retry.append(case.stored_token())
                if case.retry_status != 200:
                    return self.reply({}, case.retry_status)
        if route.startswith("/accounting/prepaid/issue_promocodes/"):
            case.actions.append("issue")
            return  # Server received the request, but the reply is lost.
        self.reply(
            {
                "/server-manager/servers": [{"uuid": AUTH["station"], "name": "Test"}],
                "/product-manager/product/listfull2": [],
                "/session-manager/sessions": {"sessions": []},
            }[route]
        )

    def do_POST(self):
        case = self.server.case
        action = self.path.rsplit("/", 1)[-1]
        case.actions.append(action)
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        if action == "sendDocument":
            return
        args = json.loads(raw)
        if action == "renewProxyToken":
            case.valid_renewal = (
                self.path == "/token-verifier/renewProxyToken"
                and "X-Auth-Token" not in self.headers
                and args == {"proxy_token": OLD}
            )
            case.during_renewal = case.stored_token()
            if case.drop == action or case.renewal == "lost":
                return
            if case.renewal == "replaced":
                with closing(sqlite3.connect(case.db, timeout=1)) as db, db:
                    db.execute(
                        "UPDATE profiles SET (owner, encrypted_token) = "
                        "(SELECT owner, encrypted_token FROM profiles WHERE chat_id=?) "
                        "WHERE chat_id=?",
                        (OTHER["id"], CHAT["id"]),
                    )
                case.replacement = case.stored_token()
                return self.reply(AUTH["success"])
            if isinstance(case.renewal, int):
                return self.reply({}, case.renewal)
            return self.reply(AUTH[case.renewal])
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
            case.messages.append((args["chat_id"], args["text"]))
            for row in args.get("reply_markup", {}).get("inline_keyboard", []):
                for button in row:
                    if button["text"] == "Подтвердить":
                        message_id = args.get("message_id", len(case.sent))
                        case.batches[3] = [callback(3, button["callback_data"], message_id)]
            if case.pause:
                case.entered.set()
                if not case.resume.wait(6):
                    return
            if action == case.drop or (case.drop == "prompt" and "/token" in args["text"]):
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
        self.messages, self.session_reads, self.before_retry, self.old_reads = [], [], [], []
        self.renewal, self.retry_status, self.valid_renewal = None, 200, False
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

    def stored_token(self):
        # A separate connection sees only committed credentials at each HTTP boundary.
        with closing(sqlite3.connect(self.db, timeout=1)) as db:
            row = db.execute(
                "SELECT encrypted_token FROM profiles WHERE chat_id=?", (CHAT["id"],)
            ).fetchone()
            return row[0] if row else None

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
        private_values = (
            TOKEN, KEY, "fake-drova-secret", OLD, FRESH, OTHER_TOKEN,
            AUTH["rejected"]["message"], AUTH["success"]["client_id"],
        )
        for value in private_values:
            self.assertNotIn(value.encode(), out + err)
            self.assertTrue(all(value not in text for _, text in self.messages))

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

    def wait_for(self, reason, *, offset=None):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if self.marker.exists():
                data = self.state()
                if data["reason"] == reason and (offset is None or data["next_offset"] == offset):
                    return data
                if offset is not None and data["reason"] == "external_uncertain":
                    self.fail("authorization failure stopped the worker")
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

    def run_batch(self, next_offset):
        child = self.launch()
        self.assertFalse(self.wait_for("polling", offset=next_offset)["uncertain"])
        child.terminate()
        self.exited(child, ok=True)
        self.assertEqual(self.wait_for("drained")["next_offset"], next_offset)

    def test_lost_candidate_renewal_preserves_existing_connection(self):
        self.drop = "renewProxyToken"
        self.batches[0] = [
            command(1, f"/token {OTHER_TOKEN}"),
            command(2, f"/token {OLD}"),
            command(3, "/sessions"),
        ]
        self.run_batch(4)
        self.assertEqual(self.actions.count("renewProxyToken"), 1)
        self.assertTrue(self.valid_renewal)
        self.assertTrue(self.during_renewal)
        self.assertTrue(self.stored_token() == self.during_renewal)
        self.assertIn("/token", self.messages[1][1])
        self.assertIn("Последние", self.messages[2][1])

    def test_resubmitted_stored_token_cannot_repeat_lost_renewal(self):
        self.batches[0] = [command(1, f"/token {OLD}")]
        self.run_batch(2)
        self.old_reads.clear()
        self.drop = "renewProxyToken"
        self.renewal = "lost"
        self.batches[2] = [command(2, f"/token {OLD}")]
        self.run_batch(3)
        self.batches[3] = [command(3, "/sessions")]
        self.run_batch(4)
        self.assertEqual(self.actions.count("renewProxyToken"), 1)
        self.assertEqual(self.old_reads, ["/accounting/myaccount"])
        self.assertIn("/token", self.messages[-1][1])

    def two_chats(self, renewal, retry_status=200):
        self.renewal, self.retry_status = renewal, retry_status
        self.batches[0] = [
            command(1, f"/token {OLD}"),
            command(2, f"/token {OTHER_TOKEN}", OTHER),
            command(3, "/sessions"),
            command(4, "/sessions", OTHER),
        ]

    def check_renewal(self, renewal, retry_status=200):
        self.two_chats(renewal, retry_status)
        self.run_batch(5)
        self.assertEqual(self.actions.count("renewProxyToken"), 1)
        self.assertTrue(self.valid_renewal)
        self.assertTrue(self.before_renewal and self.during_renewal)
        self.assertTrue(self.before_renewal != self.during_renewal, "POST not guarded on disk")
        self.assertEqual([chat for chat, _ in self.messages], [CHAT["id"], OTHER["id"]] * 2)
        self.assertIn("Последние", self.messages[-1][1])
        success = renewal in ("success", "legacy")
        if success:
            self.assertEqual(self.session_reads, [OLD, FRESH, OTHER_TOKEN])
            self.assertEqual(len(self.before_retry), 1)
            self.assertTrue(self.before_retry[0])
            self.assertTrue(
                self.before_retry[0] not in (self.before_renewal, self.during_renewal),
                "new credential not committed before retry",
            )
            self.assertFalse(FRESH in self.before_retry[0])
        else:
            self.assertEqual(self.session_reads, [OLD, OTHER_TOKEN])

        # Reopen the store. A suspended credential must never trigger another renewal.
        self.retry_status = 200
        self.batches[5] = [command(5, "/sessions")]
        self.run_batch(6)
        self.assertEqual(self.actions.count("renewProxyToken"), 1)
        if success and retry_status != 401:
            self.assertEqual(self.session_reads, [OLD, FRESH, OTHER_TOKEN, FRESH])
            self.assertTrue(self.stored_token() == self.before_retry[0])
            self.assertIn("Последние", self.messages[-1][1])
        else:
            self.assertEqual(self.session_reads[-1], OTHER_TOKEN)
            self.assertIn("/token", self.messages[2][1])
            self.assertIn("/token", self.messages[-1][1])

    def test_renewal_persists_before_only_retry(self):
        self.check_renewal("success")

    def test_legacy_renewal_without_status(self):
        self.check_renewal("legacy")

    def test_failed_retry_keeps_new_credential(self):
        self.check_renewal("success", 503)

    def test_second_401_affects_only_one_chat(self):
        self.check_renewal("success", 401)

    def test_rejected_renewal_affects_only_one_chat(self):
        self.check_renewal(401)

    def test_forbidden_renewal_affects_only_one_chat(self):
        self.check_renewal(403)

    def test_explicit_rejection_in_http_200_revokes_the_secret(self):
        self.check_renewal("rejected")
        # Revocation must replace the in-flight marker containing the old secret.
        self.assertTrue(self.stored_token() and self.stored_token() != self.during_renewal)

    def test_failed_verification_cannot_install_a_conflicting_token(self):
        self.check_renewal("conflict")
        self.assertTrue(self.stored_token() and self.stored_token() != self.during_renewal)

    def test_missing_token_without_a_verdict_stays_ambiguous(self):
        self.check_renewal("missing")
        self.assertTrue(self.stored_token() == self.during_renewal)

    def test_unknown_status_blocks_a_conflicting_token(self):
        self.check_renewal("unknown")
        self.assertTrue(self.stored_token() == self.during_renewal)

    def test_null_status_is_not_a_legacy_success(self):
        self.check_renewal("null_status")
        self.assertTrue(self.stored_token() == self.during_renewal)

    def test_success_without_a_token_stays_ambiguous(self):
        self.check_renewal("missing_on_success")
        self.assertTrue(self.stored_token() == self.during_renewal)

    def test_unavailable_renewal_affects_only_one_chat(self):
        self.check_renewal(503)

    def test_lost_renewal_affects_only_one_chat(self):
        self.check_renewal("lost")

    def test_malformed_renewal_affects_only_one_chat(self):
        self.check_renewal("malformed")

    def test_empty_renewal_affects_only_one_chat(self):
        self.check_renewal("invalid")

    def test_rate_limit_defers_renewal_until_next_command(self):
        self.two_chats(429)
        self.run_batch(5)
        self.assertEqual(self.actions.count("renewProxyToken"), 1)
        self.assertNotIn("/token", self.messages[2][1])
        self.renewal = "success"
        self.batches[5] = [command(5, "/sessions")]
        self.run_batch(6)
        self.assertEqual(self.session_reads, [OLD, OTHER_TOKEN, OLD, FRESH])
        self.assertEqual(self.actions.count("renewProxyToken"), 2)
        self.assertIn("Последние", self.messages[-1][1])

    def test_rate_limit_on_first_station_does_not_sign_out_the_chat(self):
        self.renewal = 429
        self.batches[0] = [command(1, f"/token {OLD}"), command(2, "/current")]
        self.run_batch(3)
        self.assertEqual(self.actions.count("renewProxyToken"), 1)
        self.assertNotIn("/token", self.messages[-1][1])
        self.assertEqual(self.session_reads, [OLD])

    def test_reconnect_after_rejected_renewal_keeps_queued_work(self):
        self.batches[0] = [command(1, f"/token {OLD}")]
        self.run_batch(2)
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute(
                "INSERT INTO notice_subscriptions(chat_id,kind,target,mode,cursor,initialized) "
                "VALUES (?, 'games', ?, 'all', 'fixture:42', 1)",
                (CHAT["id"], CHAT["id"]),
            )
            db.execute(
                "INSERT INTO notice_events VALUES(?, 'games', 'fixture:42', 'pending', ?, 0, 0)",
                (CHAT["id"], 2**40),
            )
        self.renewal = 401
        self.batches[2] = [
            command(2, "/sessions"),
            command(3, f"/token {FRESH}"),
            command(4, "/sessions"),
        ]
        self.run_batch(5)
        self.assertIn("/token", self.messages[1][1])
        self.assertIn("Последние", self.messages[-1][1])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(
                db.execute(
                    "SELECT cursor,body FROM notice_subscriptions "
                    "JOIN notice_events USING(chat_id,kind)"
                ).fetchall(),
                [("fixture:42", "pending")],
            )

    def test_account_replaced_during_renewal_prevents_retry(self):
        self.two_chats("replaced")
        self.run_batch(5)
        self.assertEqual(self.actions.count("renewProxyToken"), 1)
        self.assertEqual(self.session_reads, [OLD, OTHER_TOKEN])
        self.assertTrue(self.stored_token() == self.replacement)

    def test_lost_telegram_reply_to_auth_error_still_blocks(self):
        self.two_chats(401)
        self.drop = "prompt"
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.actions.count("renewProxyToken"), 1)
        self.assertEqual(self.session_reads, [OLD])
        self.assertEqual(len(self.messages), 3)
        self.assertIn("/token", self.messages[-1][1])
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
        self.batches[0] = [command(1, f"/token {OLD}")]
        self.run_batch(2)
        self.assertTrue(self.stored_token())
        with closing(sqlite3.connect(self.db)) as db:
            db.executescript("""
                INSERT INTO notice_subscriptions(chat_id,kind,target,mode)
                  SELECT chat_id,'personal',chat_id,'all' FROM profiles;
                INSERT INTO notice_events(chat_id,kind,event_key,body,due,exact)
                  SELECT chat_id,'personal','one','fixture',0,1 FROM profiles;
                CREATE TRIGGER reject_mark BEFORE UPDATE OF body ON notice_events
                  BEGIN SELECT RAISE(FAIL,'fixture mark failure'); END;
            """)
        self.exited(self.launch(), ok=False)
        self.assertEqual(self.sent, ["sendMessage", "sendMessage"])
        self.assertEqual(self.messages[-1], (CHAT["id"], "fixture"))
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
