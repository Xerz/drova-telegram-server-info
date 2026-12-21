"""Synthetic Python stores and expected Rust import state for one migration rehearsal."""

from __future__ import annotations

import sqlite3
from collections.abc import Iterator
from contextlib import closing, contextmanager
from datetime import UTC, datetime
from pathlib import Path

# The loopback server can import these constants using only the standard library.
CHAT = 42
CHANNEL = -10042
STREAM = "00000000-0000-0000-0000-000000000001"
_FOREIGN = "00000000-0000-0000-0000-000000000002"
OWNER = "fixture-owner"
TOKEN = "synthetic-token"
TITLE = "Fixture Game"
PARTS = ("already-sent", "pending-A", "pending-B")
_PROFILE = (CHAT, OWNER, "fixture-station", 7, "Europe/Moscow")
_START = datetime(2026, 1, 1, tzinfo=UTC)
_TIMESTAMP = _START.timestamp()


def _seed_profile(db: sqlite3.Connection, key: str) -> None:
    from cryptography.fernet import Fernet

    encrypted = Fernet(key.encode()).encrypt_at_time(TOKEN.encode(), int(_TIMESTAMP))
    db.execute(
        """INSERT INTO chat_profiles
           (telegram_chat_id,drova_user_id,selected_station_id,session_limit,timezone,
            encrypted_proxy_token,created_at,updated_at)
           VALUES(?,?,?,?,?,?,?,?)""",
        (*_PROFILE, encrypted, _START.isoformat(), _START.isoformat()),
    )
    db.execute("INSERT INTO feedback_subscriptions(chat_id,account_id) VALUES(?,?)", (CHAT, OWNER))
    db.executemany(
        """INSERT INTO feedback_destinations
           (id,chat_id,account_id,kind,target_chat_id,enabled,initialized,generation)
           VALUES(?,?,?,?,?,1,1,?)""",
        [(1, CHAT, OWNER, "personal", CHAT, 5), (2, CHAT, OWNER, "channel", CHANNEL, 3)],
    )
    db.executemany(
        """INSERT INTO feedback_seen(destination_id,chat_id,account_id,session_id)
           VALUES(?,?,?,'seen-review')""",
        [(1, CHAT, OWNER), (2, CHAT, OWNER)],
    )
    # The retry is due *after* its successor. Import must retain part order and round up.
    db.executemany(
        """INSERT INTO feedback_parts
           (id,destination_id,chat_id,account_id,session_id,part_number,text,status,
            attempts,next_attempt_at)
           VALUES(?,2,?,?,'seen-review',?,?,?,?,?)""",
        [
            (1, CHAT, OWNER, 0, PARTS[0], "sent", 0, 100),
            (2, CHAT, OWNER, 1, PARTS[1], "pending", 2, 150.5),
            (3, CHAT, OWNER, 2, PARTS[2], "pending", 0, 100),
        ],
    )


def _policy() -> str:
    from drova_bot.game_updates.models import Subscription

    return Subscription(
        mode="selected", enabled_since=_TIMESTAMP, selected={"steam:730": _TIMESTAMP}
    ).model_dump_json()


def _seed_stream(bot: sqlite3.Connection, watcher: sqlite3.Connection, case: str) -> None:
    from drova_bot.game_updates.models import GameFeed, UpdateEvent, UpdateObject

    cursor = 40 if case == "gap" else 41
    game = UpdateObject(appid=730, title=TITLE, buildid="142")
    feed = GameFeed(games=[game], objects=[game])
    bot.execute(
        "INSERT INTO update_feed(id,cursor,payload,fetched_at) VALUES(1,?,?,?)",
        (f"{STREAM}:{cursor}", feed.model_dump_json(), _TIMESTAMP),
    )
    bot.execute("INSERT INTO update_subscriptions(chat_id,payload) VALUES(?,?)", (CHAT, _policy()))
    watcher.execute("INSERT INTO watcher_meta(id,stream_id) VALUES(1,?)", (STREAM,))
    watcher.execute(
        "INSERT INTO update_objects(id,provider,active,payload) VALUES(?,'steam',1,?)",
        (game.id, game.model_dump_json()),
    )
    if case == "platforms":
        from drova_bot.domain.models import CatalogProduct
        from drova_bot.steam_watcher.registry import ACCOUNTS, ENTRIES, catalog_objects

        products = [
            CatalogProduct(pid, key, None, ACCOUNTS[name])
            for name, entries in ENTRIES.items()
            for pid, key, _, _ in entries
        ]
        objects, unmapped = catalog_objects(products, set(ACCOUNTS))
        assert not any(unmapped.values())
        assert len(objects) == 25 and sum(o.coverage == "full" for o in objects) == 22
        for obj in objects:
            if obj.coverage == "full":
                obj.buildid, obj.version = "fixture-fingerprint", "1.2.3"
            watcher.execute(
                "INSERT INTO update_objects(id,provider,active,payload) VALUES(?,?,1,?)",
                (obj.id, obj.provider, obj.model_dump_json()),
            )
    if case == "active_provider":
        watcher.execute("INSERT INTO update_objects VALUES('unknown:game','unknown',1,'{}')")
    if case == "unregistered":
        other = UpdateObject(
            id="epic:fixture", provider="epic", external_id="fixture", title="Other Game"
        )
        watcher.execute(
            "INSERT INTO update_objects(id,provider,active,payload) VALUES(?,?,1,?)",
            (other.id, other.provider, other.model_dump_json()),
        )
    for seq, build in [(cursor, 141), (42, 142)]:
        event = UpdateEvent(
            appid=730,
            title=TITLE,
            stream_id=STREAM,
            seq=seq,
            previous_buildid=str(build - 1),
            buildid=str(build),
            observed_at=datetime(2026, 1, 2, 0, 0, seq, tzinfo=UTC),
        )
        payload = event.model_dump_json()
        if seq == cursor:
            bot.execute(
                "INSERT INTO accepted_updates(stream_id,seq,payload) VALUES(?,?,?)",
                (STREAM, seq, payload),
            )
            if case == "unattached":
                bot.execute(
                    "INSERT INTO pending_updates(chat_id,stream_id,seq,payload) VALUES(?,?,?,?)",
                    (CHAT, STREAM, seq, payload),
                )
        elif case == "corrupt_payload":
            payload = "{"
        elif case == "mismatched_payload":
            payload = event.model_copy(update={"seq": 43}).model_dump_json()
        elif case == "payload_stream":
            payload = event.model_copy(update={"stream_id": _FOREIGN}).model_dump_json()
        watcher.execute("INSERT INTO update_journal(seq,payload) VALUES(?,?)", (seq, payload))


def _mutate(bot: sqlite3.Connection, watcher: sqlite3.Connection, case: str) -> None:
    if case in {"bot_schema", "watcher_schema"}:
        db = bot if case == "bot_schema" else watcher
        db.execute("UPDATE alembic_version SET version_num='9999_unsupported'")
    elif case == "ahead":
        bot.execute("UPDATE update_feed SET cursor=?", (f"{STREAM}:43",))
    elif case == "foreign":
        bot.execute("UPDATE update_feed SET cursor=?", (f"{_FOREIGN}:41",))
    elif case == "export":
        bot.execute(
            """INSERT INTO export_jobs(id,telegram_chat_id,kind,status,created_at)
               VALUES('unfinished',?,'sessions','running',?)""",
            (CHAT, _START.isoformat()),
        )
    elif case == "draft":
        bot.execute(
            """INSERT INTO feedback_channel_drafts
               (chat_id,user_id,account_id,nonce,request_id,expires_at)
               VALUES(?,?,?,'fixture',1,253402300799)""",
            (CHAT, CHAT, OWNER),
        )
    elif case not in {
        "pass",
        "gap",
        "unattached",
        "corrupt_payload",
        "mismatched_payload",
        "payload_stream",
        "active_provider",
        "unregistered",
        "platforms",
    }:
        raise ValueError("unrecognized rehearsal case")


@contextmanager
def seeded_pair(folder: Path, key: str, case: str = "pass") -> Iterator[tuple[Path, Path]]:
    """Keep both SQLite writers open until the caller has taken the two backups."""
    from drova_bot.steam_watcher.migrations import run_migrations as migrate_watcher
    from drova_bot.storage.migrations.runner import run_migrations as migrate_bot

    bot_path = folder / "python-bot.sqlite3"
    watcher_path = folder / "python-watcher.sqlite3"
    for path in (bot_path, watcher_path):
        path.touch(mode=0o600, exist_ok=False)
    migrate_bot(f"sqlite+aiosqlite:///{bot_path}")
    migrate_watcher(f"sqlite+aiosqlite:///{watcher_path}")
    with (
        closing(sqlite3.connect(bot_path)) as bot,
        closing(sqlite3.connect(watcher_path)) as watcher,
    ):
        for db in (bot, watcher):
            db.execute("PRAGMA journal_mode=WAL")
            db.execute("PRAGMA wal_autocheckpoint=0")
        _seed_profile(bot, key)
        if case != "bootstrap":
            _seed_stream(bot, watcher, case)
            _mutate(bot, watcher, case)
        bot.commit()
        watcher.commit()
        for path in (bot_path,) if case == "bootstrap" else (bot_path, watcher_path):
            if Path(f"{path}-wal").stat().st_size <= 32:
                raise RuntimeError("expected committed SQLite WAL frames")
        yield bot_path, watcher_path


def _read_only(path: Path) -> sqlite3.Connection:
    return sqlite3.connect(path.resolve(strict=True).as_uri() + "?mode=ro", uri=True)


def verify_import(
    bot_path: Path,
    watcher_path: Path,
    key: str,
    case: str = "pass",
    *,
    source_bot: Path | None = None,
) -> None:
    """Check the migrated stores before any worker can advance the cursor or the outbox."""
    from cryptography.fernet import Fernet

    from drova_bot.game_updates.models import Subscription, UpdateEvent

    with closing(_read_only(bot_path)) as bot, closing(_read_only(watcher_path)) as watcher:
        if bot.execute(
            "SELECT chat_id,owner,station,session_limit,timezone FROM profiles"
        ).fetchall() != [_PROFILE]:
            raise AssertionError("profile settings changed")
        token = bot.execute("SELECT encrypted_token FROM profiles").fetchone()[0]
        if Fernet(key.encode()).decrypt(token) != TOKEN.encode():
            raise AssertionError("unexpected encrypted profile credential")
        if source_bot:
            with closing(_read_only(source_bot)) as source:
                original = source.execute("SELECT encrypted_proxy_token FROM chat_profiles")
                if original.fetchone()[0] != token.encode():
                    raise AssertionError("import replaced the encrypted credential")
        cursor = 40 if case == "gap" else 41
        subscriptions = bot.execute(
            """SELECT chat_id,kind,target,mode,initialized,suspended,revision,cursor,game_policy
               FROM notice_subscriptions ORDER BY kind"""
        ).fetchall()
        if subscriptions != [
            (CHAT, "channel", CHANNEL, "on", 1, 0, "2-3", None, None),
            (
                CHAT,
                "games",
                CHAT,
                "selected:steam:730",
                1,
                0,
                None,
                f"{STREAM}:{cursor}",
                _policy(),
            ),
            (CHAT, "personal", CHAT, "on", 1, 0, "1-5", None, None),
        ]:
            raise AssertionError("notice subscription or cursor changed")
        events = bot.execute(
            """SELECT chat_id,kind,event_key,body,exact,attempts,due
               FROM notice_events ORDER BY kind,rowid"""
        ).fetchall()
        if events != [
            (CHAT, "channel", "seen-review", None, 0, 0, 0),
            (CHAT, "channel", "legacy-part:2", PARTS[1], 1, 2, 151),
            (CHAT, "channel", "legacy-part:3", PARTS[2], 1, 0, 100),
            (CHAT, "personal", "seen-review", None, 0, 0, 0),
        ]:
            raise AssertionError("feedback history, multipart order or retry state changed")
        if watcher.execute("SELECT stream_id FROM watcher_meta").fetchall() != [(STREAM,)]:
            raise AssertionError("watcher stream changed")
        journal = watcher.execute("SELECT seq,payload FROM update_journal ORDER BY seq").fetchall()
        if [seq for seq, _ in journal] != [cursor, 42]:
            raise AssertionError("watcher journal sequence changed")
        policy = Subscription.model_validate_json(_policy())
        for seq, payload in journal:
            event = UpdateEvent.model_validate_json(payload)
            if event.seq != seq or event.stream_id != STREAM:
                raise AssertionError("watcher journal identity changed")
            if seq == 42 and (event.buildid != "142" or not policy.accepts(event)):
                raise AssertionError("expected an eligible unread Steam update")
