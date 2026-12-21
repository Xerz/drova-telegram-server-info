"""Offline-only checks on an explicitly supplied pair. Never start a service on these stores."""

from __future__ import annotations

import json
import math
import os
import sqlite3
import tempfile
from contextlib import closing
from pathlib import Path

from cryptography.fernet import Fernet
from rehearsal_checks import Blocked, cli, digest, readonly, rejected, validate_feed, verify_pair
from snapshot_rust_cutover import snapshot

from drova_bot.game_updates.models import PROVIDERS

BOT_BLOCKERS = {
    "unsettled exports": """SELECT count(*) FROM export_jobs WHERE status NOT IN
        ('completed','done','failed','cancelled','success','succeeded')""",
    "active feedback setup drafts": """
        SELECT count(*) FROM feedback_channel_drafts WHERE expires_at > unixepoch()""",
    "game events not attached to an existing digest": """
        SELECT count(*) FROM pending_updates p WHERE NOT EXISTS (
            SELECT 1 FROM update_digest_parts j WHERE j.id=p.job_id AND j.chat_id=p.chat_id)""",
}


def compare_import(source: Path, candidate: Path) -> None:
    """Compare only in memory. An exception must never interpolate any row."""
    with closing(readonly(source)) as src, closing(readonly(candidate)) as dst:
        checks = {
            "profiles": (
                """SELECT telegram_chat_id,drova_user_id,selected_station_id,session_limit,
                          timezone,CAST(encrypted_proxy_token AS TEXT)
                   FROM chat_profiles ORDER BY 1""",
                """SELECT chat_id,owner,station,session_limit,timezone,encrypted_token
                   FROM profiles ORDER BY 1""",
            ),
            "feedback destinations": (
                """SELECT d.chat_id,d.kind,d.target_chat_id,d.enabled,d.initialized,
                          d.id||'-'||d.generation,d.suspended IS NOT NULL OR s.suspended IS NOT NULL
                   FROM feedback_destinations d JOIN feedback_subscriptions s
                   USING(chat_id,account_id) ORDER BY 1,2""",
                """SELECT chat_id,kind,target,mode='on',initialized,revision,suspended
                   FROM notice_subscriptions WHERE kind!='games' ORDER BY 1,2""",
            ),
            "game policies and cursors": (
                """SELECT chat_id,payload,(SELECT cursor FROM update_feed WHERE id=1)
                   FROM update_subscriptions ORDER BY 1""",
                """SELECT chat_id,game_policy,cursor FROM notice_subscriptions
                   WHERE kind='games' ORDER BY 1""",
            ),
            "seen feedback": (
                """SELECT f.chat_id,d.kind,f.session_id FROM feedback_seen f
                   JOIN feedback_destinations d ON f.destination_id=d.id ORDER BY 1,2,3""",
                """SELECT chat_id,kind,event_key FROM notice_events
                   WHERE kind!='games' AND body IS NULL ORDER BY 1,2,3""",
            ),
            "pending deliveries": (
                """SELECT f.chat_id,d.kind,'legacy-part:'||f.id,f.text,f.attempts,
                          f.next_attempt_at FROM feedback_parts f
                   JOIN feedback_destinations d ON f.destination_id=d.id WHERE f.status='pending'
                   UNION ALL SELECT chat_id,'games','legacy-digest:'||id,text,attempts,
                          next_attempt_at FROM update_digest_parts WHERE status='pending'
                   ORDER BY 1,2,3""",
                """SELECT chat_id,kind,event_key,body,attempts,due
                   FROM notice_events WHERE body IS NOT NULL AND exact=1 ORDER BY 1,2,3""",
            ),
        }
        counts = []
        for label, (original, migrated) in checks.items():
            rows = src.execute(original).fetchall()
            if label == "pending deliveries":
                rows = [(*r[:-1], math.ceil(r[-1])) for r in rows]
            if rows != dst.execute(migrated).fetchall():
                raise Blocked(f"bot mismatch in {label}")
            counts.append(f"{label}={len(rows)}")
        print("PASS offline bot import with test credentials, " + ", ".join(counts))


def check_bot(binary: Path, source: Path, root: Path) -> None:
    copy = root / "test-credentials.sqlite3"
    snapshot(source, copy)
    key = Fernet.generate_key()
    cipher = Fernet(key)
    with closing(sqlite3.connect(copy)) as db:
        db.execute("PRAGMA trusted_schema=OFF")
        if db.execute("SELECT version_num FROM alembic_version").fetchall() != [
            ("0005_feedback_channels",)
        ]:
            raise Blocked("unsupported Python bot schema")
        blocked = {
            name: count
            for name, sql in BOT_BLOCKERS.items()
            if (count := db.execute(sql).fetchone()[0])
        }

        # Never request the real key. Preserve NULLs and storage types in a disposable copy.
        def substitute(kind: str) -> bytes | str:
            encrypted = cipher.encrypt(b"offline-test-only")
            if kind not in {"blob", "text"}:
                raise ValueError("invalid credential storage type")
            return encrypted if kind == "blob" else encrypted.decode()

        db.create_function("test_secret", 1, substitute)
        replaced = db.execute("""UPDATE chat_profiles
                      SET encrypted_proxy_token=test_secret(typeof(encrypted_proxy_token))
                      WHERE encrypted_proxy_token IS NOT NULL""").rowcount
        db.commit()
    copy.chmod(0o400)
    before = digest(copy)
    candidate = root / "bot.rust.sqlite3"
    env = {"PATH": os.environ["PATH"]}
    if replaced and not blocked:
        cli(
            binary,
            "--import-python",
            copy,
            candidate,
            cwd=root,
            env=env | {"BOT_SECRET_KEY": Fernet.generate_key().decode()},
            error="could not decrypt a snapshot token",
        )
        if candidate.exists():
            raise Blocked("failed import left a candidate")
    cli(
        binary,
        "--import-python",
        copy,
        candidate,
        cwd=root,
        env=env | {"BOT_SECRET_KEY": key.decode()},
        error=next(iter(blocked), None),
    )
    if blocked:
        if candidate.exists():
            raise Blocked("blocked import left a candidate")
        raise Blocked(", ".join(f"{k}={v}" for k, v in blocked.items()))
    cli(binary, "--check-migrated", candidate, cwd=root, env=env)
    if digest(copy) != before:
        raise Blocked("bot import modified its input")
    compare_import(copy, candidate)


def check_watcher(binary: Path, source: Path, root: Path) -> None:
    copy = root / "watcher.sqlite3"
    snapshot(source, copy)
    env = {"PATH": os.environ["PATH"]}
    settings = env | {
        "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{copy}",
        "STEAM_WATCHER_TOKEN": "fixture-only",
        "UPDATE_PROVIDERS": "steam",
    }
    with closing(readonly(source)) as db:
        versions = db.execute("SELECT version_num FROM alembic_version").fetchall()
        if versions != [("0002_platforms",)]:
            raise Blocked("unsupported or unprepared watcher schema")
        active = {
            provider
            for (provider,) in db.execute(
                "SELECT DISTINCT provider FROM update_objects WHERE active=1"
            )
        }
    unknown = active - PROVIDERS
    if unknown:
        raise Blocked(f"unsupported active providers={len(unknown)}")
    settings["UPDATE_PROVIDERS"] = ",".join(sorted(active)) or "steam"
    if active - {"steam"}:
        cli(
            binary,
            "--prepare-db",
            cwd=root,
            env=settings | {"UPDATE_PROVIDERS": "steam"},
            error="watcher storage is not compatible",
        )
    cli(binary, "--prepare-db", cwd=root, env=settings)
    cli(binary, "--check-db", copy, cwd=root, env=env)
    with closing(readonly(source)) as src, closing(readonly(copy)) as dst:
        for query in (
            "SELECT * FROM watcher_meta ORDER BY id",
            "SELECT id,provider,active,payload FROM update_objects ORDER BY id",
            "SELECT id,payload FROM provider_status ORDER BY id",
            "SELECT seq,payload FROM update_journal ORDER BY seq",
        ):
            if src.execute(query).fetchall() != dst.execute(query).fetchall():
                raise Blocked("watcher preparation changed metadata, objects, status or journal")
    print("PASS watcher preparation, objects, status and journal preservation")


def check_feed(bot: Path, watcher: Path, root: Path) -> None:
    """Run negative controls on disposable derivatives, even if a provider blocks import."""
    validate_feed(bot, watcher)
    with closing(readonly(watcher)) as db:
        stream = db.execute("SELECT stream_id FROM watcher_meta WHERE id=1").fetchone()[0]
        last = db.execute("SELECT max(seq) FROM update_journal").fetchone()[0]
    with closing(readonly(bot)) as db:
        row = db.execute("SELECT cursor FROM update_feed WHERE id=1").fetchone()
    print("PASS full journal and cursor")
    if not last or not row or row[0] is None:
        print("SKIP feed mutations, no populated journal and cursor")
        return
    app, feed = root / "probe-bot.sqlite3", root / "probe-watcher.sqlite3"
    snapshot(bot, app)
    snapshot(watcher, feed)
    foreign = ("0" if stream[0] != "0" else "1") + stream[1:]
    for cursor, expected in (
        (f"{stream}:{last - 1}", None),
        (f"{stream}:{last + 1}", "cursor ahead of journal"),
        (f"{stream}:-1", "malformed cursor"),
        (f"{foreign}:{last}", "foreign cursor"),
    ):
        with closing(sqlite3.connect(app)) as db:
            db.execute("UPDATE update_feed SET cursor=? WHERE id=1", (cursor,))
            db.commit()
        if expected:
            with rejected(expected):
                validate_feed(app, watcher)
        else:
            validate_feed(app, watcher)
    with closing(readonly(watcher)) as db:
        raw = db.execute("SELECT payload FROM update_journal WHERE seq=?", (last,)).fetchone()[0]
    original = json.loads(raw)
    for value, expected in (
        ("{", "corrupt journal payload"),
        (json.dumps(original | {"stream_id": foreign}), "journal identity mismatch"),
        (json.dumps(original | {"seq": last + 1}), "journal identity mismatch"),
    ):
        with closing(sqlite3.connect(feed)) as db:
            db.execute("UPDATE update_journal SET payload=? WHERE seq=?", (value, last))
            db.commit()
        with rejected(expected):
            validate_feed(bot, feed)
    print("PASS backlog, invalid cursors and corrupt or mismatched journal tail on copies")


def check_private(folder: Path, pin: str, bot: Path, watcher: Path) -> None:
    verify_pair(folder, pin)
    problems = []
    try:
        with tempfile.TemporaryDirectory(prefix="drova-offline-") as directory:
            root = Path(directory).resolve()
            src_bot, src_feed = folder / "bot.sqlite3", folder / "watcher.sqlite3"
            for check, args in (
                (check_bot, (bot, src_bot, root)),
                (check_watcher, (watcher, src_feed, root)),
                (check_feed, (src_bot, src_feed, root)),
            ):
                try:
                    check(*args)
                except Blocked as error:
                    problems.append(str(error))
                except sqlite3.Error:
                    problems.append("incompatible SQLite schema or data")
    finally:
        verify_pair(folder, pin)
    if problems:
        raise Blocked(", ".join(problems))
    print("PASS offline pair with test credentials, no services started")
