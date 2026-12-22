"""Host-side Rust → Rust checks. Never expose a sealed DB or its key to a candidate."""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import math
import os
import re
import sqlite3
import sys
import time
from collections.abc import Callable, Iterator
from contextlib import closing, contextmanager
from datetime import datetime
from pathlib import Path
from typing import Any, NoReturn
from uuid import UUID, uuid4
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

from cryptography.fernet import Fernet, InvalidToken

BOT = "bot.sqlite3"
WATCHER = "watcher.sqlite3"
REGISTRY = Path(__file__).resolve().parents[1] / "rust-watcher/src/registry.json"
SCHEMA_ID = 0x44525253
SOURCE = "0005_feedback_channels"
REVISION = "0002_platforms"
# Python jobs have str(uuid4()) IDs. Sanitized copies use decimal row numbers.
LEGACY_DIGEST = re.compile(
    r"legacy-digest:(?:[0-9]+|[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})"
)

# Trusted DDL only. Do not copy pages, schema SQL, triggers or deleted values to a test DB.
BOT_SQL = """
PRAGMA application_id=1146245715;
CREATE TABLE profiles(
 chat_id INTEGER PRIMARY KEY, owner TEXT, encrypted_token TEXT, station TEXT,
 session_limit INTEGER NOT NULL DEFAULT 5 CHECK(session_limit BETWEEN 1 AND 100), timezone TEXT);
CREATE TABLE notice_subscriptions(
 chat_id INTEGER NOT NULL, kind TEXT NOT NULL, target INTEGER NOT NULL, mode TEXT NOT NULL,
 cursor TEXT, initialized INTEGER NOT NULL DEFAULT 0, revision TEXT,
 suspended INTEGER NOT NULL DEFAULT 0, game_policy TEXT, PRIMARY KEY(chat_id,kind),
 FOREIGN KEY(chat_id) REFERENCES profiles(chat_id) ON DELETE CASCADE);
CREATE UNIQUE INDEX single_channel ON notice_subscriptions(target) WHERE kind='channel';
CREATE TABLE notice_events(
 chat_id INTEGER NOT NULL, kind TEXT NOT NULL,event_key TEXT NOT NULL, body TEXT,
 due INTEGER NOT NULL, exact INTEGER NOT NULL DEFAULT 0, attempts INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(chat_id,kind,event_key),
 FOREIGN KEY(chat_id,kind) REFERENCES notice_subscriptions(chat_id,kind) ON DELETE CASCADE);
CREATE TABLE migration_info(name TEXT PRIMARY KEY, source_revision TEXT NOT NULL);
"""
WATCHER_SQL = """
CREATE TABLE alembic_version(version_num VARCHAR(32) NOT NULL PRIMARY KEY);
CREATE TABLE watcher_meta(
 id INTEGER NOT NULL PRIMARY KEY, stream_id VARCHAR(36) NOT NULL,
 catalog_updated_at FLOAT, checked_at FLOAT);
CREATE TABLE watched_apps(
 appid INTEGER NOT NULL, branch VARCHAR(32) NOT NULL, title TEXT NOT NULL,
 active BOOLEAN NOT NULL, buildid VARCHAR(64), last_success_at FLOAT, error_code VARCHAR(64),
 PRIMARY KEY(appid, branch));
CREATE TABLE watcher_events(
 seq INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, appid INTEGER NOT NULL,
 branch VARCHAR(32) NOT NULL, title TEXT NOT NULL, previous_buildid VARCHAR(64) NOT NULL,
 buildid VARCHAR(64) NOT NULL, observed_at FLOAT NOT NULL);
CREATE TABLE update_objects(
 id VARCHAR(40) NOT NULL PRIMARY KEY, provider VARCHAR(20) NOT NULL,
 active BOOLEAN NOT NULL, payload TEXT NOT NULL);
CREATE TABLE update_journal(seq INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, payload TEXT NOT NULL);
CREATE TABLE provider_status(id VARCHAR(20) NOT NULL PRIMARY KEY, payload TEXT NOT NULL);
"""


class Blocked(Exception):
    """Only literal, non-sensitive categories cross the CLI boundary."""


def require(ok: object, reason: str) -> None:
    if not ok:
        raise Blocked(reason)


def _json(value: Any) -> str:
    return json.dumps(value, separators=(",", ":"), sort_keys=True, allow_nan=False)


def _parse(text: str, reason: str) -> dict[str, Any]:
    def unique(items: list[tuple[str, Any]]) -> dict[str, Any]:
        obj = dict(items)
        require(len(items) == len(obj), reason)
        return obj

    try:
        require(isinstance(text, str), reason)
        value = json.loads(text, object_pairs_hook=unique)
        _json(value).encode()  # Reject non-finite numbers and lone surrogates.
    except (ValueError, RecursionError):
        raise Blocked(reason) from None
    if not isinstance(value, dict):
        raise Blocked(reason)
    return value


def _digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def _write(path: Path, data: str) -> None:
    with os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o400), "w") as f:
        f.write(data + "\n")


def _regular(path: Path, reason: str) -> None:
    require(not path.is_symlink() and path.is_file() and path.stat().st_nlink == 1, reason)


def _sealed(path: Path, reason: str) -> None:
    _regular(path, reason)
    require(not path.stat().st_mode & 0o222, reason)


def _key(path: Path) -> Fernet:
    _regular(path, "credentials")
    require(not path.stat().st_mode & 0o077 and path.stat().st_size <= 100, "credentials")
    value = path.read_bytes().strip().removeprefix(b"BOT_SECRET_KEY=")
    require(re.fullmatch(rb"[A-Za-z0-9_-]{43}=", value), "credentials")
    return Fernet(value)


def _connect(path: Path, *, standalone: bool = True) -> sqlite3.Connection:
    _regular(path, "snapshot")
    uri = path.absolute().as_uri() + "?mode=ro"
    if standalone:
        for ext in ("-wal", "-shm", "-journal"):
            require(not os.path.lexists(f"{path}{ext}"), "snapshot")
        uri += "&immutable=1"
    con = sqlite3.connect(uri, uri=True, timeout=3)
    con.execute("PRAGMA query_only=ON")
    con.execute("PRAGMA trusted_schema=OFF")
    return con


@contextmanager
def _new(path: Path) -> Iterator[sqlite3.Connection]:
    path.touch(exist_ok=False, mode=0o600)
    with closing(sqlite3.connect(path)) as con, con:
        con.execute("PRAGMA trusted_schema=OFF")
        con.execute("PRAGMA foreign_keys=ON")
        yield con


def _backup(src: sqlite3.Connection, path: Path, deadline: float) -> None:
    def progress(_status: int, _remaining: int, _total: int) -> None:
        require(time.monotonic() < deadline, "backup-timeout")

    with _new(path) as dst:
        src.backup(dst, pages=256, progress=progress, sleep=0.05)
        require(dst.execute("PRAGMA journal_mode=DELETE").fetchone() == ("delete",), "snapshot")
    path.chmod(0o400)


def _tables(con: sqlite3.Connection) -> list[str]:
    return [
        name
        for (name,) in con.execute(
            "SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name"
        )
    ]


def _schema(con: sqlite3.Connection, ddl: str, quick: bool) -> None:
    # Validate expected tables before interpolating trusted table names or reading payloads.
    with closing(sqlite3.connect(":memory:")) as ref:
        ref.executescript(ddl)
        tables = _tables(ref)
        require(_tables(con) == tables, "schema")
        require(
            not con.execute(
                "SELECT 1 FROM sqlite_schema WHERE type IN ('trigger','view')"
            ).fetchone(),
            "schema",
        )
        for table in tables:
            for info in ("table_xinfo", "foreign_key_list"):
                stmt = f"PRAGMA {info}({table})"
                require(con.execute(stmt).fetchall() == ref.execute(stmt).fetchall(), "schema")
    stmt = "PRAGMA quick_check" if quick else "PRAGMA integrity_check"
    require(con.execute(stmt).fetchall() == [("ok",)], "integrity")
    require(not con.execute("PRAGMA foreign_key_check").fetchone(), "integrity")


def _providers(raw: str) -> set[str]:
    names = {p.strip() for p in raw.split(",")}
    require(names <= {"steam", *_registry()}, "provider")
    return names


def _registry() -> dict[str, Any]:
    from scripts.public_registry import MAX_BYTES, validate

    registry = _parse(REGISTRY.read_text(), "registry")
    path = REGISTRY.with_name("public_registry.json")
    _regular(path, "registry")
    try:
        with path.open("rb") as stream:
            records = validate(stream.read(MAX_BYTES + 1), registry)
    except (OSError, ValueError):
        raise Blocked("registry") from None

    # Store only approved identities. A dormant binary may understand a future
    # identity for rollback, but the host must not admit its rows until activation.
    entries = {f"public:{row['key']}": row for row in records if row["enabled"]}
    edges: set[tuple[str, str]] = set()
    for name, row in entries.items():
        edges.update((name, launcher) for launcher in row.get("launchers", []))
        edges.update((game, name) for game in row.get("games", []))
    registry["public"] = {"entries": entries, "edges": edges}
    return registry


def _number(value: object) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def _date(value: object, reason: str) -> None:
    try:
        if isinstance(value, str) and datetime.fromisoformat(value).tzinfo is not None:
            return
    except ValueError:
        pass
    raise Blocked(reason)


def _game_id(value: object, reason: str) -> None:
    require(isinstance(value, str) and re.fullmatch(r"[a-z0-9:_-]{1,40}", value), reason)


def _object(obj: dict[str, Any], registry: dict[str, Any], reason: str) -> None:
    provider = obj.get("provider", "steam")
    name = obj.get("id")
    _game_id(name, reason)
    require(isinstance(obj.get("title"), str) and obj["title"], reason)
    require(obj.get("platform", "windows") == "windows", reason)
    for field in ("version", "buildid", "error_code", "last_success_at"):
        require(obj.get(field) is None or isinstance(obj[field], str), reason)
    if obj.get("last_success_at") is not None:
        _date(obj["last_success_at"], reason)
    for field in ("news_url", "external_id"):
        require(isinstance(obj.get(field, ""), str), reason)
    app = obj.get("appid")
    channel, kind, coverage = (
        obj.get("channel", "public"),
        obj.get("kind", "game"),
        obj.get("coverage", "full"),
    )
    # Historical events can contain only the subset present in that catalog.
    # Check both directions, including links on existing provider objects.
    for field, role in (("linked_objects", "game"), ("related_games", "launcher")):
        links = obj.get(field, [])
        require(isinstance(links, list), reason)
        seen: set[str] = set()
        for link in links:
            _game_id(link, reason)
            if provider == "public" or link.startswith("public:"):
                edge = (name, link) if role == "game" else (link, name)
                require(
                    kind == role and link not in seen and edge in registry["public"]["edges"],
                    reason,
                )
                seen.add(link)
    if provider == "steam":
        require(type(app) is int and 0 < app < 2**32 and name == f"steam:{app}", reason)
        require((channel, kind, coverage) == ("public", "game", "full"), reason)
        if obj.get("buildid") is not None:
            require(re.fullmatch(r"[0-9]{1,256}", obj["buildid"]) and int(obj["buildid"]), reason)
    elif provider == "public":
        entry = registry["public"]["entries"].get(name)
        require(
            entry is not None
            and app is None
            and coverage == "full"
            and not obj.get("news_url")
            and channel == entry["channel"]
            and kind == entry["kind"]
            and obj.get("external_id") == entry["external_id"]
            and (kind != "launcher" or obj.get("related_games")),
            reason,
        )
    else:
        require(isinstance(provider, str) and provider in registry and app is None, reason)
        platform = registry[provider]
        require(
            channel == platform["channel"]
            and any(
                name == f"{provider}:{entry['key']}"
                and obj.get("external_id") == entry["external_id"]
                and kind == entry.get("kind", "game")
                and coverage == entry.get("coverage", "full")
                for entry in platform["objects"]
            ),
            reason,
        )


def _stream(db: sqlite3.Connection) -> tuple[str, int]:
    rows = db.execute("SELECT id,stream_id FROM watcher_meta LIMIT 2").fetchall()
    require(len(rows) == 1 and rows[0][0] == 1, "stream")
    stream = rows[0][1]
    try:
        require(isinstance(stream, str) and str(UUID(stream)) == stream, "stream")
    except ValueError:
        raise Blocked("stream") from None
    return stream, db.execute("SELECT coalesce(max(seq),0) FROM update_journal").fetchone()[0]


def _watcher(db: sqlite3.Connection, providers: set[str], quick: bool) -> tuple[str, int]:
    require(
        db.execute("SELECT version_num FROM alembic_version").fetchall() == [(REVISION,)], "schema"
    )
    stream, maximum = _stream(db)
    require(
        all(
            t is None or _number(t)
            for t in db.execute("SELECT catalog_updated_at,checked_at FROM watcher_meta").fetchone()
        ),
        "stream",
    )
    registry = _registry()
    for name, provider, active, raw in db.execute("SELECT * FROM update_objects"):
        obj = _parse(raw, "provider")
        require(active in (0, 1) and (not active or provider in providers), "provider")
        require(name == obj.get("id") and provider == obj.get("provider", "steam"), "provider")
        _object(obj, registry, "provider")
    for provider, raw in db.execute("SELECT * FROM provider_status"):
        require(provider == "steam" or provider in registry, "provider")
        status = _parse(raw, "provider")
        for key in ("total", "covered", "unmapped"):
            require(type(status.get(key, 0)) is int and 0 <= status.get(key, 0) < 2**64, "provider")
        if status.get("checked_at") is not None:
            _date(status["checked_at"], "provider")
        require(
            status.get("error_code") is None or isinstance(status["error_code"], str), "provider"
        )
    sql = "SELECT seq,payload FROM update_journal"
    if quick:
        sql += (
            " WHERE seq IN ((SELECT min(seq) FROM update_journal),"
            "(SELECT max(seq) FROM update_journal))"
        )
    for seq, raw in db.execute(sql):
        event = _parse(raw, "journal")
        require(
            event.get("stream_id") == stream
            and type(event.get("seq")) is int
            and 0 < seq == event["seq"],
            "journal",
        )
        _object(event, registry, "journal")
        if event.get("provider") == "public":
            require(event.get("branch", "public") == event.get("channel", "public"), "journal")
        _date(event.get("observed_at"), "journal")
        old = event.get("previous_buildid")
        require(
            isinstance(old, str)
            and old
            and event.get("buildid")
            and isinstance(event.get("branch", "public"), str),
            "journal",
        )
        if event.get("provider", "steam") == "steam":
            require(
                isinstance(old, str) and re.fullmatch(r"[0-9]{1,256}", old) and int(old), "journal"
            )
    return stream, maximum


def _cursor(value: str, stream: str, maximum: int) -> int:
    require(isinstance(value, str) and len(value) <= 100, "cursor")
    prefix, _, number = value.partition(":")
    require(
        prefix == stream and number.isascii() and number.isdecimal() and int(number) <= maximum,
        "cursor",
    )
    return int(number)


def _policy(raw: str) -> dict[str, Any]:
    policy = _parse(raw, "policy")
    require(policy.get("mode") in ("off", "all", "all_supported", "selected"), "policy")
    require(
        type(policy.get("suspended", False)) is bool and _number(policy.get("enabled_since", 0)),
        "policy",
    )
    selected = policy.get("selected", {})
    require(isinstance(selected, dict), "policy")
    for name, since in selected.items():
        _game_id(name, "policy")
        require(_number(since), "policy")
    return policy


def _bot(
    db: sqlite3.Connection,
    watcher: sqlite3.Connection,
    stream: str,
    maximum: int,
    key: Fernet | None,
) -> None:
    require(db.execute("PRAGMA application_id").fetchone() == (SCHEMA_ID,), "schema")
    require(db.execute("SELECT * FROM migration_info").fetchall() == [("python", SOURCE)], "schema")
    require(
        db.execute(
            "SELECT 1 FROM pragma_index_list('notice_subscriptions') "
            "WHERE name='single_channel' AND \"unique\"=1 AND partial=1"
        ).fetchone(),
        "schema",
    )
    for chat, owner, token, station, limit, timezone in db.execute("SELECT * FROM profiles"):
        require(chat > 0 and type(limit) is int and 1 <= limit <= 100, "profile")
        for value in (owner, station):
            require(value is None or (isinstance(value, str) and value), "profile")
        if timezone is not None:
            try:
                ZoneInfo(timezone)
            except (TypeError, ValueError, ZoneInfoNotFoundError):
                raise Blocked("profile") from None
        require((token is None) == (owner is None), "profile")
        if token is not None:
            try:
                require(isinstance(token, str), "credentials")
                decoded = base64.b64decode(token, altchars=b"-_", validate=True)
                require(
                    len(decoded) >= 73 and len(decoded) % 16 == 9 and decoded[0] == 128,
                    "credentials",
                )
                if key:
                    require(key.decrypt(token.encode()).decode(), "credentials")
            except (ValueError, InvalidToken):
                raise Blocked("credentials") from None
    cursors: dict[int, int] = {}
    for chat, kind, target, mode, cursor, initialized, revision, suspended, raw in db.execute(
        "SELECT * FROM notice_subscriptions"
    ):
        require(
            type(target) is int
            and (target < 0 if kind == "channel" else target == chat)
            and initialized in (0, 1)
            and suspended in (0, 1),
            "subscription",
        )
        require(revision is None or isinstance(revision, str), "subscription")
        if kind == "games":
            if mode.startswith("selected:"):
                ids = mode.removeprefix("selected:")
                for name in ids.split(",") if ids else []:
                    _game_id(name, "policy")
            else:
                require(mode in ("all", "all_supported", "off"), "policy")
            if raw is not None:
                _policy(raw)
            if cursor is not None:
                cursors[chat] = _cursor(cursor, stream, maximum)
            else:
                require(not initialized, "cursor")
        else:
            require(
                kind in ("channel", "personal")
                and mode in ("on", "off")
                and cursor is None
                and raw is None,
                "subscription",
            )
    for chat, kind, identifier, body, due, exact, attempts in db.execute(
        "SELECT * FROM notice_events"
    ):
        require(
            isinstance(identifier, str)
            and identifier
            and type(due) is int
            and exact in (0, 1)
            and type(attempts) is int
            and 0 <= attempts < 2**32
            and (body is None or (isinstance(body, str) and body)),
            "queue",
        )
        if kind == "games":
            if exact:
                require(LEGACY_DIGEST.fullmatch(identifier), "queue")
            else:
                seq = _cursor(identifier, stream, cursors.get(chat, -1))
                require(
                    watcher.execute("SELECT 1 FROM update_journal WHERE seq=?", (seq,)).fetchone(),
                    "queue",
                )


def _validate(
    bot: sqlite3.Connection,
    watcher: sqlite3.Connection,
    providers: set[str],
    quick: bool = False,
    key: Fernet | None = None,
) -> None:
    _schema(bot, BOT_SQL, quick)
    _schema(watcher, WATCHER_SQL, quick)
    stream, maximum = _watcher(watcher, providers, quick)
    _bot(bot, watcher, stream, maximum, key)


def _files(pair: Path) -> dict[str, dict[str, int | str]]:
    result: dict[str, dict[str, int | str]] = {}
    for name in (BOT, WATCHER):
        path = pair / name
        _sealed(path, "snapshot")
        result[name] = {"bytes": path.stat().st_size, "sha256": _digest(path)}
    return result


def _fresh(out: Path) -> None:
    require(not os.path.lexists(out), "destination")
    out.mkdir(mode=0o700)


def _manifest(pair: Path, pin_file: Path, providers: set[str]) -> str:
    require(
        not pair.is_symlink() and not pin_file.resolve().is_relative_to(pair.resolve()), "manifest"
    )
    file = pair / "verified.json"
    _sealed(file, "manifest")
    _regular(pin_file, "manifest")
    pin = _digest(file)
    require(pin_file.stat().st_size <= 65 and pin_file.read_text().strip() == pin, "manifest")
    data = _parse(file.read_text(), "manifest")
    require(
        data.get("format") == "rust-pair-v1" and data.get("run") and data.get("created"), "manifest"
    )
    require(data["files"] == _files(pair), "snapshot")
    require(data["providers"] == sorted(providers), "provider")
    return pin


def snapshot(
    bot: Path,
    watcher: Path,
    out: Path,
    pin_file: Path,
    providers: str,
    *,
    quick: bool = False,
    key_file: Path | None = None,
) -> None:
    enabled = _providers(providers)
    require(
        not pin_file.resolve().is_relative_to(out.resolve()) and not os.path.lexists(pin_file),
        "manifest",
    )
    key = _key(key_file) if key_file else None
    require(not bot.samefile(watcher), "snapshot")
    original = [path.stat() for path in (bot, watcher)]
    deadline = time.monotonic() + 60
    _fresh(out)
    with (
        closing(_connect(bot, standalone=False)) as app,
        closing(_connect(watcher, standalone=False)) as feed,
    ):
        stream, old = _stream(feed)
        _backup(app, out / BOT, deadline)
        _backup(feed, out / WATCHER, deadline)
        with closing(_connect(out / BOT)) as a, closing(_connect(out / WATCHER)) as b:
            copied, maximum = _stream(b)
            current, last = _stream(feed)
            require(stream == copied == current and old <= maximum <= last, "stream")
            require(
                all(
                    os.path.samestat(before, path.stat())
                    for before, path in zip(original, (bot, watcher), strict=True)
                ),
                "snapshot",
            )
            _validate(a, b, enabled, quick, key)
    manifest = out / "verified.json"
    _write(
        manifest,
        _json(
            {
                "format": "rust-pair-v1",
                "run": uuid4().hex,
                "created": time.time_ns(),
                "providers": sorted(enabled),
                "files": _files(out),
            }
        ),
    )
    _write(pin_file, _digest(manifest))


def check(
    pair: Path, pin_file: Path, providers: str, *, quick: bool = False, key_file: Path | None = None
) -> None:
    enabled = _providers(providers)
    pin = _manifest(pair, pin_file, enabled)
    with closing(_connect(pair / BOT)) as a, closing(_connect(pair / WATCHER)) as b:
        _validate(a, b, enabled, quick, _key(key_file) if key_file else None)
    require(pin == _manifest(pair, pin_file, enabled), "snapshot")


def _copy_bot(src: sqlite3.Connection, dst: sqlite3.Connection, key: Fernet, stream: str) -> None:
    dst.executescript(BOT_SQL)
    dst.execute("INSERT INTO migration_info VALUES('python',?)", (SOURCE,))
    chats: dict[int, int] = {}
    names: dict[str, str] = {}

    def name(value: str | None) -> str | None:
        if value is None:
            return None
        if value not in names:
            names[value] = uuid4().hex
        return names[value]

    for chat, owner, token, station, limit, timezone in src.execute(
        "SELECT * FROM profiles ORDER BY chat_id"
    ):
        chats[chat] = 10_000_000_000 + len(chats)
        secret = None if token is None else key.encrypt(b"fixture-only").decode()
        dst.execute(
            "INSERT INTO profiles VALUES(?,?,?,?,?,?)",
            (chats[chat], name(owner), secret, name(station), limit, timezone),
        )
    for chat, kind, target, mode, cursor, initialized, revision, suspended, raw in src.execute(
        "SELECT * FROM notice_subscriptions ORDER BY rowid"
    ):
        if target not in chats:
            chats[target] = -10_000_000_000 - len(chats)
        if cursor:
            cursor = stream + ":" + cursor.partition(":")[2]
        if raw is not None:
            policy = _policy(raw)
            raw = _json(
                {
                    k: policy[k]
                    for k in ("mode", "enabled_since", "selected", "suspended")
                    if k in policy
                }
            )
        dst.execute(
            "INSERT INTO notice_subscriptions VALUES (?,?,?,?,?,?,?,?,?)",
            (
                chats[chat],
                kind,
                chats[target],
                mode,
                cursor,
                initialized,
                name(revision),
                suspended,
                raw,
            ),
        )
    # Preserve ordering and equal deadlines without replaying pending traffic on startup.
    due_rank = {
        due: 4102444800 + i
        for i, (due,) in enumerate(
            src.execute("SELECT DISTINCT due FROM notice_events ORDER BY due")
        )
    }
    for n, (chat, kind, identifier, body, due, exact, attempts) in enumerate(
        src.execute("SELECT * FROM notice_events ORDER BY rowid"), 1
    ):
        if kind == "games":
            event_key = (
                f"legacy-digest:{n}" if exact else stream + ":" + identifier.partition(":")[2]
            )
        else:
            base, sep, part = identifier.rpartition(":part:")
            event_key = (
                f"{name(base)}:part:{int(part)}"
                if sep and part.isascii() and part.isdecimal()
                else name(identifier)
            )
        dst.execute(
            "INSERT INTO notice_events VALUES(?,?,?,?,?,?,?)",
            (
                chats[chat],
                kind,
                event_key,
                None if body is None else f"Test part {n}",
                due_rank[due],
                exact,
                attempts,
            ),
        )


def _copy_watcher(src: sqlite3.Connection, dst: sqlite3.Connection, stream: str) -> None:
    dst.executescript(WATCHER_SQL)
    dst.execute("INSERT INTO alembic_version VALUES(?)", (REVISION,))
    dst.execute("INSERT INTO watcher_meta VALUES(1,?,NULL,NULL)", (stream,))
    builds: dict[str, str] = {}

    def build(value: str | None) -> str | None:
        return None if value is None else builds.setdefault(value, str(len(builds) + 1))

    def scrub(raw: str) -> dict[str, Any]:
        obj = _parse(raw, "journal")
        clean = dict(
            id=obj["id"],
            appid=obj.get("appid"),
            provider=obj.get("provider", "steam"),
            platform="windows",
            channel=obj.get("channel", "public"),
            kind=obj.get("kind", "game"),
            coverage=obj.get("coverage", "full"),
            linked_objects=obj.get("linked_objects", []),
            related_games=obj.get("related_games", []),
            title="Fixture",
            last_success_at=None,
            buildid=build(obj.get("buildid")),
            version=build(obj.get("version")),
            external_id=str(obj["appid"]) if obj.get("appid") else obj["external_id"],
            news_url="",
            error_code="metadata_unavailable" if obj.get("error_code") else None,
        )
        return clean

    for name, provider, active, raw in src.execute("SELECT * FROM update_objects ORDER BY rowid"):
        dst.execute(
            "INSERT INTO update_objects VALUES(?,?,?,?)",
            (name, provider, active, _json(scrub(raw))),
        )
    for seq, raw in src.execute("SELECT * FROM update_journal ORDER BY seq"):
        obj = scrub(raw)
        obj.update(
            seq=seq,
            stream_id=stream,
            previous_buildid=build(_parse(raw, "journal")["previous_buildid"]),
            observed_at="2026-01-01T00:00:00Z",
            branch=obj.get("channel", "public"),
        )
        dst.execute("INSERT INTO update_journal VALUES(?,?)", (seq, _json(obj)))
    for provider, raw in src.execute("SELECT * FROM provider_status ORDER BY id"):
        status = _parse(raw, "provider")
        dst.execute(
            "INSERT INTO provider_status VALUES(?,?)",
            (provider, _json({k: status.get(k, 0) for k in ("total", "covered", "unmapped")})),
        )
    # Legacy Steam tables remain in both the SQLAlchemy and native schemas.
    for app, active, buildid in src.execute("SELECT appid,active,buildid FROM watched_apps"):
        require(type(app) is int and active in (0, 1), "provider")
        dst.execute(
            "INSERT INTO watched_apps VALUES(?,'public','Fixture',?,?,NULL,NULL)",
            (app, active, build(buildid)),
        )
    for seq, app, previous, current in src.execute(
        "SELECT seq,appid,previous_buildid,buildid FROM watcher_events ORDER BY seq"
    ):
        require(type(app) is int, "journal")
        dst.execute(
            "INSERT INTO watcher_events VALUES(?,?,'public','Fixture',?,?,0)",
            (seq, app, build(previous), build(current)),
        )


def _state(
    bot: sqlite3.Connection, watcher: sqlite3.Connection, providers: set[str]
) -> dict[str, object]:
    strict, started = hashlib.sha256(), hashlib.sha256()
    for db in (bot, watcher):
        for table in ["sqlite_schema", *_tables(db)]:
            for row in db.execute(f"SELECT rowid,* FROM {table} ORDER BY rowid"):
                raw = _json((table, row)).encode() + b"\n"
                strict.update(raw)
                if table == "watcher_meta":
                    raw = _json((table, row[:-1])).encode() + b"\n"
                elif table == "provider_status" and row[1] in providers:
                    # New status rows start with zero counts. Existing rows must survive.
                    continue
                elif table == "update_objects" and row[3]:
                    obj = _parse(row[4], "provider")
                    obj.pop("error_code", None)
                    raw = _json((table, *row[:4], obj)).encode() + b"\n"
                started.update(raw)
    status = {}
    for provider, raw in watcher.execute("SELECT * FROM provider_status"):
        if provider in providers:
            entry = _parse(raw, "provider")
            status[provider] = [entry.get(k, 0) for k in ("total", "covered", "unmapped")]
    return {
        "providers": sorted(providers),
        "strict": strict.hexdigest(),
        "started": started.hexdigest(),
        "status": status,
    }


def prepare(pair: Path, pin_file: Path, providers: str, out: Path) -> None:
    enabled = _providers(providers)
    pin = _manifest(pair, pin_file, enabled)
    require(not out.resolve().is_relative_to(pair.resolve()), "destination")
    secret = Fernet.generate_key()
    key = Fernet(secret)
    stream = str(uuid4())
    with closing(_connect(pair / BOT)) as app, closing(_connect(pair / WATCHER)) as feed:
        _validate(app, feed, enabled)
        _fresh(out)
        with _new(out / BOT) as bot, _new(out / WATCHER) as watcher:
            _copy_bot(app, bot, key, stream)
            _copy_watcher(feed, watcher, stream)
    require(pin == _manifest(pair, pin_file, enabled), "snapshot")
    with closing(_connect(out / BOT)) as bot, closing(_connect(out / WATCHER)) as watcher:
        _validate(bot, watcher, enabled, key=key)
        state = _state(bot, watcher, enabled)
    _write(out / "bot-key.env", "BOT_SECRET_KEY=" + secret.decode())
    _write(out / "baseline.json", _json(state))


def compare(
    prepared: Path,
    providers: str,
    *,
    bot: Path | None = None,
    watcher: Path | None = None,
    after_start: bool = False,
) -> None:
    require((bot is None) == (watcher is None), "arguments")
    baseline = prepared / "baseline.json"
    _sealed(baseline, "baseline")
    expected = _parse(baseline.read_text(), "baseline")
    enabled = _providers(providers)
    require(expected.get("providers") == sorted(enabled), "provider")
    with (
        closing(_connect(bot or prepared / BOT)) as app,
        closing(_connect(watcher or prepared / WATCHER)) as feed,
    ):
        _validate(app, feed, enabled, key=_key(prepared / "bot-key.env"))
        actual = _state(app, feed, enabled)
    if after_start:
        require(expected.get("started") == actual["started"], "state")
        old = expected["status"]
        new = actual["status"]
        require(
            isinstance(new, dict)
            and old.keys() <= new.keys()
            and all(value == old.get(k, [0, 0, 0]) for k, value in new.items()),
            "state",
        )
    else:
        require(expected == actual, "state")


class _Parser(argparse.ArgumentParser):
    def error(self, message: str) -> NoReturn:
        raise Blocked("arguments")


def main() -> int:
    try:
        parser = _Parser(description=__doc__, allow_abbrev=False)
        actions = parser.add_subparsers(dest="action", required=True)
        for action in ("snapshot", "check", "prepare", "compare"):
            cmd = actions.add_parser(action, allow_abbrev=False)
            cmd.add_argument("--providers", required=True)
            if action in ("snapshot", "compare"):
                for name in ("--bot", "--watcher"):
                    cmd.add_argument(name, type=Path, required=action == "snapshot")
            if action in ("snapshot", "prepare"):
                cmd.add_argument("--out", type=Path, required=True)
            if action in ("snapshot", "check"):
                cmd.add_argument("--key-file", type=Path)
                cmd.add_argument("--quick", action="store_true")
            if action in ("check", "prepare"):
                cmd.add_argument("--pair", type=Path, required=True)
            if action == "compare":
                cmd.add_argument("--prepared", type=Path, required=True)
                cmd.add_argument("--after-start", action="store_true")
            else:
                cmd.add_argument("--pin-file", type=Path, required=True)
        options = vars(parser.parse_args())
        action = options.pop("action")
        commands: dict[str, Callable[..., None]] = {
            "snapshot": snapshot,
            "check": check,
            "prepare": prepare,
            "compare": compare,
        }
        commands[action](**options)
    except Blocked as exc:
        print("BLOCKED", exc)
        return 1
    except Exception:
        # Never pass SQLite messages, filesystem paths, malformed payloads or secrets to logs.
        print("BLOCKED unavailable")
        return 1
    print("PASS", action + "-quick" if options.get("quick") else action)
    return 0


if __name__ == "__main__":
    # The sandbox invokes this trusted checkout with python -I from another cwd.
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    raise SystemExit(main())
