from __future__ import annotations

import sqlite3
from pathlib import Path

from alembic import command
from alembic.config import Config


def test_populated_0004_migration_preserves_personal_delivery_and_round_trip(
    tmp_path: Path,
) -> None:
    path = tmp_path / "migration.sqlite"
    config = Config()
    config.set_main_option("script_location", "src/drova_bot/storage/migrations")
    config.set_main_option("sqlalchemy.url", f"sqlite+aiosqlite:///{path}")
    command.upgrade(config, "0004_feedback_notifications")
    with sqlite3.connect(path) as db:
        db.execute(
            "INSERT INTO chat_profiles VALUES(101, 'owner', NULL, NULL, 5, 'UTC', "
            "'2026-01-01', '2026-01-01')"
        )
        db.execute(
            "INSERT INTO feedback_subscriptions VALUES(101, 'owner', 1, 1, 7, NULL, "
            "'example', 1234, 1235)"
        )
        db.execute("INSERT INTO feedback_seen VALUES(101, 'owner', 'review')")
        db.execute(
            "INSERT INTO feedback_parts VALUES(4, 101, 'owner', 'review', 0, "
            "'<b>old</b>', 'sent', 0, 1236)"
        )
        db.execute(
            "INSERT INTO feedback_parts VALUES(5, 101, 'owner', 'review', 1, "
            "'frozen &amp; text', 'pending', 3, 1500)"
        )
    command.upgrade(config, "head")
    command.upgrade(config, "head")
    with sqlite3.connect(path) as db:
        assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
        assert db.execute("SELECT example_text FROM feedback_subscriptions").fetchone() == (None,)
        assert db.execute(
            "SELECT kind, target_chat_id, enabled, initialized, generation "
            "FROM feedback_destinations"
        ).fetchall() == [("personal", 101, 1, 1, 7)]
        assert db.execute(
            "SELECT last_poll_at, last_success_at FROM feedback_subscriptions"
        ).fetchone() == (1234, 1235)
        assert db.execute(
            "SELECT id, text, status, attempts, next_attempt_at FROM feedback_parts ORDER BY id"
        ).fetchall() == [
            (4, "<b>old</b>", "sent", 0, 1236),
            (5, "frozen &amp; text", "pending", 3, 1500),
        ]
        assert db.execute("SELECT session_id FROM feedback_seen").fetchall() == [("review",)]
        assert db.execute("SELECT count(*) FROM feedback_channel_drafts").fetchone() == (0,)
    command.downgrade(config, "0004_feedback_notifications")
    with sqlite3.connect(path) as db:
        assert db.execute("SELECT enabled, initialized FROM feedback_subscriptions").fetchone() == (
            1,
            1,
        )
        assert db.execute("SELECT id, text FROM feedback_parts ORDER BY id").fetchall() == [
            (4, "<b>old</b>"),
            (5, "frozen &amp; text"),
        ]
    command.upgrade(config, "head")
