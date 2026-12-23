"""No production config, mounts or HTTP. Test only databases created under tmp_path."""

from __future__ import annotations

import hashlib
import json
import os
import sqlite3
import subprocess
import sys
from contextlib import closing
from pathlib import Path

import pytest
from cryptography.fernet import Fernet

from scripts import rust_release_db as db
from scripts.rehearsal_fixtures import CHAT, STREAM, seeded_pair

ROOT = Path(__file__).resolve().parents[1]
BOT = ROOT / "rust-bot/target/debug/drova-telegram-rust"
WATCHER = ROOT / "rust-watcher/target/debug/steam-watcher-rust"
PROVIDERS = "steam,hoyo,wuwa,endfield,battlenet,bsg,epic,wargaming,lesta,nte"
WITH_PUBLIC = PROVIDERS + ",public"
SECRET = "DO_NOT_COPY_THIS_TEST_VALUE"
DIGEST_ID = "12345678-9abc-4def-8abc-123456789abc"


def execute(path: Path, sql: str, *args: object) -> None:
    with closing(sqlite3.connect(path)) as con, con:
        con.execute(sql, args)


@pytest.fixture(scope="module")
def template(tmp_path_factory: pytest.TempPathFactory) -> Path:
    folder = tmp_path_factory.mktemp("template")
    key = Fernet.generate_key()
    (folder / "test.key").write_bytes(key)
    (folder / "test.key").chmod(0o600)
    with seeded_pair(folder, key.decode(), "platforms") as (_, watcher):
        with closing(sqlite3.connect(watcher)) as src:
            with closing(sqlite3.connect(folder / "watcher")) as dst:
                src.backup(dst)
    # Use the actual Rust DDL even on Python-only test runners.
    ddl = (ROOT / "rust-bot/src/store.rs").read_text().split("BEGIN IMMEDIATE;", 1)[1]
    with closing(sqlite3.connect(folder / "bot")) as con, con:
        con.executescript(ddl.split("COMMIT;", 1)[0])
        con.execute("INSERT INTO migration_info VALUES ('python','0005_feedback_channels')")
        for chat in [73, 88]:
            con.execute(
                "INSERT INTO profiles VALUES(?,?,?,?,7,'Europe/Moscow')",
                (chat, SECRET, Fernet(key).encrypt(b"test-token").decode(), "station"),
            )
            con.execute(
                "INSERT INTO notice_subscriptions VALUES(?,'games',?,?,?,1,NULL,0,?)",
                (
                    chat,
                    chat,
                    "selected:steam:730",
                    f"{STREAM}:{39 if chat == 73 else 42}",
                    json.dumps(
                        {"mode": "selected", "selected": {"steam:730": 1}, "search": SECRET}
                    ),
                ),
            )
        con.execute("INSERT INTO profiles(chat_id) VALUES (103)")
        con.execute(
            "INSERT INTO notice_subscriptions VALUES(73,'channel',-122,'on',NULL,1,?,0,NULL)",
            (SECRET,),
        )
        con.executemany(
            "INSERT INTO notice_events VALUES(?,?,?,?,?,?,?)",
            [
                (73, "channel", SECRET, SECRET, 120, 1, 2),
                (73, "channel", SECRET + ":part:1", SECRET, 100, 1, 0),
                (88, "games", f"{STREAM}:41", None, 100, 0, 0),
            ],
        )
    return folder


@pytest.fixture
def pair(tmp_path: Path, template: Path) -> Path:
    for name in ("bot", "watcher"):
        with closing(sqlite3.connect(template / name)) as src:
            with closing(sqlite3.connect(tmp_path / name)) as dst:
                src.backup(dst)
    return tmp_path


def seal(folder: Path, providers: str = PROVIDERS) -> None:
    db.snapshot(folder / "bot", folder / "watcher", folder / "sealed", folder / "pin", providers)


def prepare(folder: Path, providers: str = PROVIDERS) -> Path:
    seal(folder, providers)
    out = folder / "prepared"
    db.prepare(folder / "sealed", folder / "pin", providers, out)
    return out


@pytest.fixture
def manifest(pair: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    legacy = pair / "registry.json"
    legacy.write_bytes(db.REGISTRY.read_bytes())
    monkeypatch.setattr(db, "REGISTRY", legacy)
    return pair / "public_registry.json"


@pytest.fixture
def public_pair(pair: Path, manifest: Path) -> Path:
    game = dict(
        key="fixture",
        account="Battle.net",
        kind="game",
        channel="eu",
        title="Synthetic game",
        external_id="TEST_1",
        product_id=DIGEST_ID,
        launchers=["battlenet:launcher-eu"],
        enabled=True,
    )
    launcher = dict(
        key="app",
        account="Battle.net",
        kind="launcher",
        channel="eu",
        title="Synthetic launcher",
        external_id="TEST_2",
        games=["public:fixture", "battlenet:wow-eu"],
        enabled=True,
    )
    manifest.write_text(json.dumps([game, launcher]))
    feed = pair / "watcher"
    common = dict(provider="public", title=SECRET, channel="eu", buildid="new")
    obj = dict(
        common,
        id="public:fixture",
        kind="game",
        external_id="TEST_1",
        linked_objects=["battlenet:launcher-eu", "public:app"],
    )
    app = dict(
        common,
        id="public:app",
        kind="launcher",
        external_id="TEST_2",
        related_games=launcher["games"],
    )
    for row in (obj, app):
        execute(
            feed, "INSERT INTO update_objects VALUES(?,'public',1,?)", row["id"], json.dumps(row)
        )
    execute(feed, "INSERT INTO provider_status VALUES('public','{}')")
    execute(
        feed,
        "UPDATE update_objects SET payload=json_insert(payload,'$.linked_objects[#]','public:app') "
        "WHERE id='battlenet:wow-eu'",
    )
    execute(
        feed,
        "UPDATE update_objects SET payload=json_insert(payload,'$.related_games[#]',"
        "'public:fixture') WHERE id='battlenet:launcher-eu'",
    )
    # A previous catalog had just one of this launcher's games.
    event = dict(
        app,
        related_games=["public:fixture"],
        seq=100,
        stream_id=STREAM,
        previous_buildid="old",
        branch="eu",
        observed_at="2026-01-01T00:00:00Z",
    )
    execute(feed, "INSERT INTO update_journal VALUES(100,?)", json.dumps(event))
    return pair


@pytest.mark.parametrize("data", [None, "{}", '[{"key":"incomplete"}]'])
def test_public_registry_is_required_even_without_provider(
    pair: Path, manifest: Path, data: str | None
) -> None:
    if data is not None:
        manifest.write_text(data)
    with pytest.raises(db.Blocked, match="registry"):
        seal(pair)


def test_empty_public_registry_is_a_valid_provider(pair: Path, manifest: Path) -> None:
    manifest.write_text("[]")
    seal(pair, WITH_PUBLIC)


def test_public_registry_scrub_preserves_identity_and_historical_links(public_pair: Path) -> None:
    out = prepare(public_pair, WITH_PUBLIC)
    db.compare(out, WITH_PUBLIC)
    with closing(sqlite3.connect(out / db.WATCHER)) as con:
        event = json.loads(
            con.execute("SELECT payload FROM update_journal WHERE seq=100").fetchone()[0]
        )
    assert event["title"] == "Fixture" and event["stream_id"] != STREAM
    assert event["id"] == "public:app" and event["external_id"] == "TEST_2"
    assert event["branch"] == event["channel"] == "eu"
    assert event["related_games"] == ["public:fixture"]


def test_public_provider_requires_opt_in(public_pair: Path) -> None:
    with pytest.raises(db.Blocked, match="provider"):
        seal(public_pair)


@pytest.mark.parametrize("disabled", [True, False])
@pytest.mark.parametrize("keep", ["public:fixture", "battlenet:wow-eu", ""])
def test_unapproved_public_id_in_inactive_row_legacy_link_or_history(
    public_pair: Path, manifest: Path, disabled: bool, keep: str
) -> None:
    records = [dict(row, enabled=False) for row in json.loads(manifest.read_text())]
    manifest.write_text(json.dumps(records if disabled else []))
    feed = public_pair / "watcher"
    execute(feed, "DELETE FROM update_objects WHERE id<>?", keep)
    if keep == "public:fixture":
        execute(
            feed,
            "UPDATE update_objects SET active=0,payload=json_remove(payload,'$.linked_objects')",
        )
    with pytest.raises(db.Blocked, match="provider" if keep else "journal"):
        seal(public_pair, WITH_PUBLIC)


@pytest.mark.parametrize(
    ("name", "field", "value"),
    [
        ("public:fixture", "channel", "global"),
        ("public:fixture", "coverage", "partial"),
        ("public:fixture", "platform", "linux"),
        ("public:fixture", "appid", 730),
        ("public:fixture", "news_url", "https://example.invalid/"),
        ("public:fixture", "external_id", "TEST_2"),
        ("public:fixture", "kind", "launcher"),
        ("public:fixture", "related_games", ["battlenet:wow-eu"]),
        ("public:fixture", "linked_objects", ["wargaming:launcher-eu"]),
        ("public:app", "related_games", []),
        ("public:app", "related_games", ["battlenet:d3-eu"]),
        ("public:app", "related_games", ["public:fixture", "public:fixture"]),
        ("public:app", "linked_objects", ["public:fixture"]),
        ("battlenet:d3-eu", "linked_objects", ["public:app"]),
        ("battlenet:launcher-eu", "related_games", ["public:unknown"]),
        ("steam:730", "linked_objects", ["public:app"]),
    ],
)
def test_public_object_identity_and_both_directions_of_links(
    public_pair: Path, name: str, field: str, value: object
) -> None:
    execute(
        public_pair / "watcher",
        "UPDATE update_objects SET payload=json_set(payload,?,json(?)) WHERE id=?",
        "$." + field,
        json.dumps(value),
        name,
    )
    with pytest.raises(db.Blocked, match="provider"):
        seal(public_pair, WITH_PUBLIC)


@pytest.mark.parametrize(
    ("field", "value"),
    [
        ("id", "public:unknown"),
        ("channel", "global"),
        ("branch", "global"),
        ("external_id", "TEST_1"),
        ("related_games", ["battlenet:d3-eu"]),
    ],
)
def test_public_history_is_checked_without_current_rows(
    public_pair: Path, field: str, value: object
) -> None:
    feed = public_pair / "watcher"
    execute(feed, "DELETE FROM update_objects")
    execute(
        feed,
        "UPDATE update_journal SET payload=json_set(payload,?,json(?)) WHERE seq=100",
        "$." + field,
        json.dumps(value),
    )
    with pytest.raises(db.Blocked, match="journal"):
        seal(public_pair, WITH_PUBLIC)


@pytest.mark.parametrize("body", [SECRET, None])
def test_uuid_digest_is_accepted_and_scrubbed(pair: Path, body: str | None) -> None:
    execute(
        pair / "bot",
        "INSERT INTO notice_events VALUES(88,'games',?,?,101,1,3)",
        f"legacy-digest:{DIGEST_ID}",
        body,
    )
    out = prepare(pair)
    db.compare(out, PROVIDERS)
    with closing(sqlite3.connect(out / db.BOT)) as con:
        key, text, attempts = con.execute(
            "SELECT event_key, body, attempts FROM notice_events WHERE kind='games' AND exact=1"
        ).fetchone()
    assert key.startswith("legacy-digest:") and key.removeprefix("legacy-digest:").isdecimal()
    assert (text is None) == (body is None) and text != SECRET and attempts == 3
    assert DIGEST_ID.encode() not in (out / db.BOT).read_bytes()


@pytest.mark.parametrize(
    "identifier",
    [
        DIGEST_ID,
        "legacy-digest:",
        "legacy-digest:bad",
        "legacy-digest:" + DIGEST_ID.upper(),
        "legacy-digest:" + DIGEST_ID.replace("-", ""),
        "legacy-digest:" + DIGEST_ID.replace("-4def", "-1def"),
        "legacy-digest:" + DIGEST_ID.replace("-8abc", "-7abc"),
        "legacy-digest:" + DIGEST_ID + ":1",
    ],
)
def test_reject_invalid_legacy_digest(pair: Path, identifier: str) -> None:
    execute(pair / "bot", "INSERT INTO notice_events VALUES(88,'games',?,NULL,0,1,0)", identifier)
    with pytest.raises(db.Blocked, match="queue"):
        seal(pair)


@pytest.mark.parametrize("mode", ["off", "all", "all_supported", "selected"])
def test_manual_game_choices_survive_existing_release_contract(pair: Path, mode: str) -> None:
    policy = {
        "mode": mode,
        "enabled_since": 10.0,
        "selected": {"steam:730": 15.0, "hoyo:genshin-global": 20.0},
        "suspended": False,
    }
    # This is the existing policy shape now used for the manual union, not
    # a new database schema or unrecognised mode.
    encoded = "selected:hoyo:genshin-global,steam:730" if mode == "selected" else mode
    execute(
        pair / "bot",
        "UPDATE notice_subscriptions SET mode=?,game_policy=? WHERE chat_id=88 AND kind='games'",
        encoded,
        json.dumps(policy),
    )
    out = prepare(pair)
    db.compare(out, PROVIDERS)
    with closing(sqlite3.connect(out / db.BOT)) as con:
        saved = con.execute(
            "SELECT mode,cursor,game_policy FROM notice_subscriptions WHERE kind='games'"
        ).fetchall()
    assert any(value == encoded and cursor.endswith(":42") and json.loads(raw) == policy
               for value, cursor, raw in saved)


def test_legacy_digest_does_not_replace_game_cursor(pair: Path) -> None:
    execute(
        pair / "bot",
        "INSERT INTO notice_events VALUES(88,'games',?,NULL,0,0,0)",
        f"legacy-digest:{DIGEST_ID}",
    )
    with pytest.raises(db.Blocked, match="cursor"):
        seal(pair)


def test_seal_wal_full_check_then_private_copy(pair: Path, template: Path) -> None:
    with (
        closing(sqlite3.connect(pair / "bot")) as bot,
        closing(sqlite3.connect(pair / "watcher")) as watcher,
    ):
        for writer in (bot, watcher):
            writer.execute("PRAGMA journal_mode=WAL")
            writer.execute("PRAGMA wal_autocheckpoint=0")
        bot.execute("UPDATE profiles SET session_limit=13 WHERE chat_id=73")
        bot.commit()
        watcher.execute("UPDATE watcher_meta SET checked_at=123")
        watcher.commit()
        out = prepare(pair)
    sealed, pin = pair / "sealed", pair / "pin"
    assert all(not path.stat().st_mode & 0o222 for path in sealed.iterdir())
    before = {p: hashlib.sha256(p.read_bytes()).digest() for p in sealed.iterdir()}
    assert pin.read_text().strip() == before[sealed / "verified.json"].hex()
    db.check(sealed, pin, PROVIDERS, quick=True)
    db.check(sealed, pin, PROVIDERS, key_file=template / "test.key")
    with closing(sqlite3.connect(out / "bot.sqlite3")) as con:
        assert con.execute("PRAGMA foreign_key_check").fetchall() == []
        key = (out / "bot-key.env").read_bytes().strip().removeprefix(b"BOT_SECRET_KEY=")
        assert key != (template / "test.key").read_bytes()
        profiles = con.execute(
            "SELECT chat_id,owner,encrypted_token,session_limit FROM profiles ORDER BY chat_id"
        ).fetchall()
        assert len(profiles) == 3
        assert {p[0] for p in profiles}.isdisjoint({73, 88, 103})
        assert len({p[1] for p in profiles if p[1]}) == 1
        assert sorted(p[3] for p in profiles) == [5, 7, 13]
        assert sum(p[2] is None for p in profiles) == 1
        assert all(Fernet(key).decrypt(p[2]) != b"test-token" for p in profiles if p[2])
        rows = con.execute(
            "SELECT attempts,due,body FROM notice_events WHERE kind='channel' ORDER BY rowid"
        ).fetchall()
        assert [r[0] for r in rows] == [2, 0] and rows[0][1] > rows[1][1] > 4_000_000_000
        assert all(row[2] and row[2] != SECRET for row in rows)
        assert con.execute("SELECT count(*) FROM notice_events WHERE body IS NULL").fetchone() == (
            1,
        )
    with closing(sqlite3.connect(sealed / "watcher.sqlite3")) as con:
        assert con.execute("SELECT checked_at FROM watcher_meta").fetchone() == (123,)
    for path in out.iterdir():
        data = path.read_bytes()
        assert SECRET.encode() not in data and STREAM.encode() not in data
        assert (template / "test.key").read_bytes() not in data
    db.compare(out, PROVIDERS)
    assert all(hashlib.sha256(p.read_bytes()).digest() == h for p, h in before.items())


@pytest.mark.parametrize(
    ("target", "sql", "reason"),
    [
        ("bot", "UPDATE profiles SET session_limit=5,owner=NULL WHERE chat_id=88", "profile"),
        ("bot", "DELETE FROM migration_info", "schema"),
        ("bot", "CREATE TABLE private_data(secret TEXT)", "schema"),
        ("bot", "DELETE FROM profiles WHERE chat_id=73", "integrity"),
        ("bot", "UPDATE notice_events SET attempts=-1", "queue"),
        ("bot", "UPDATE notice_subscriptions SET game_policy='{' WHERE kind='games'", "policy"),
        ("bot", f"UPDATE notice_subscriptions SET cursor='{STREAM}:44' WHERE chat_id=88", "cursor"),
        ("bot", "UPDATE notice_subscriptions SET cursor='other:1' WHERE chat_id=88", "cursor"),
        ("watcher", "UPDATE update_journal SET payload='{' WHERE seq=41", "journal"),
        ("watcher", "UPDATE update_journal SET payload=json_set(payload,'$.seq',99)", "journal"),
        ("watcher", "UPDATE update_journal SET payload=json_set(payload,'$.appid','7')", "journal"),
        (
            "watcher",
            "UPDATE update_journal SET payload=json_set(payload,'$.stream_id','x')",
            "journal",
        ),
        ("watcher", "UPDATE update_objects SET provider='unregistered'", "provider"),
        (
            "watcher",
            "UPDATE update_objects SET payload=json_set(payload,'$.external_id','bad') "
            "WHERE provider='epic'",
            "provider",
        ),
        ("watcher", "UPDATE alembic_version SET version_num='9999'", "schema"),
    ],
)
def test_blocked(pair: Path, target: str, sql: str, reason: str) -> None:
    execute(pair / target, sql)
    with pytest.raises(db.Blocked, match=reason):
        seal(pair)
    assert not (pair / "pin").exists()


def test_check_all_keys_providers_and_do_not_reuse(pair: Path, template: Path) -> None:
    execute(
        pair / "bot",
        "UPDATE profiles SET encrypted_token=? WHERE chat_id=88",
        Fernet(Fernet.generate_key()).encrypt(b"different-key").decode(),
    )
    seal(pair)
    with pytest.raises(db.Blocked, match="credential"):
        db.check(pair / "sealed", pair / "pin", PROVIDERS, key_file=template / "test.key")
    with pytest.raises(db.Blocked, match="provider"):
        db.check(pair / "sealed", pair / "pin", "steam")
    with pytest.raises(db.Blocked):
        seal(pair)
    with pytest.raises(db.Blocked):
        db.snapshot(pair / "bot", pair / "watcher", pair / "second", pair / "pin", PROVIDERS)
    with pytest.raises(db.Blocked):
        db.snapshot(pair / "bot", pair / "watcher", pair / "other", pair / "other/pin", PROVIDERS)


def test_partial_whole_or_mixed_swap(pair: Path) -> None:
    seal(pair)
    source = pair / "sealed"
    execute(pair / "bot", "UPDATE profiles SET session_limit=99")
    db.snapshot(pair / "bot", pair / "watcher", pair / "another", pair / "pin2", PROVIDERS)
    with pytest.raises(db.Blocked, match="manifest"):
        db.check(pair / "another", pair / "pin", PROVIDERS)
    (source / "bot.sqlite3-wal").touch()
    with pytest.raises(db.Blocked):
        db.check(source, pair / "pin", PROVIDERS)
    (source / "bot.sqlite3-wal").unlink()
    (pair / "another/bot.sqlite3").replace(source / "bot.sqlite3")
    with pytest.raises(db.Blocked, match="snapshot"):
        db.prepare(source, pair / "pin", PROVIDERS, pair / "new")
    assert not (pair / "new/bot-key.env").exists()


def test_compare_is_strict_except_offline_observation_errors(pair: Path) -> None:
    out = prepare(pair)
    execute(out / "watcher.sqlite3", "UPDATE watcher_meta SET checked_at=456")
    execute(
        out / "watcher.sqlite3",
        """UPDATE update_objects SET payload=json_set(
            payload,'$.error_code','metadata_unavailable') WHERE provider='epic'""",
    )
    with pytest.raises(db.Blocked):
        db.compare(out, PROVIDERS)
    db.compare(out, PROVIDERS, after_start=True)
    execute(
        out / "watcher.sqlite3",
        "UPDATE update_journal SET payload=json_set(payload,'$.buildid','888')",
    )
    with pytest.raises(db.Blocked):
        db.compare(out, PROVIDERS, after_start=True)


@pytest.mark.parametrize(
    "sql",
    [
        "UPDATE notice_events SET body=NULL WHERE attempts=2",
        "UPDATE notice_events SET attempts=3 WHERE attempts=2",
        "UPDATE notice_events SET rowid=rowid+5 WHERE attempts=2",
        "UPDATE profiles SET session_limit=1",
        "UPDATE notice_subscriptions SET cursor=NULL WHERE kind='games'",
    ],
)
def test_compare_rejects_queue_and_state_changes(pair: Path, sql: str) -> None:
    out = prepare(pair)
    execute(out / "bot.sqlite3", sql)
    with pytest.raises(db.Blocked):
        db.compare(out, PROVIDERS, after_start=True)


def cli(cwd: Path, *args: str | Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, "-I", db.__file__, *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        timeout=20,
        env={"PATH": os.environ["PATH"]},
    )


def test_cli_sanitizes_errors(pair: Path) -> None:
    execute(pair / "watcher", "UPDATE update_journal SET payload=?", SECRET)
    result = cli(
        pair,
        "snapshot",
        "--providers",
        PROVIDERS,
        "--bot",
        "bot",
        "--watcher",
        "watcher",
        "--out",
        SECRET,
        "--pin-file",
        "pin",
    )
    assert result.returncode != 0 and result.stdout == "BLOCKED journal\n"
    assert not result.stderr
    result = cli(pair, "check", "--providers", PROVIDERS, "--bad", SECRET)
    assert result.returncode != 0 and SECRET not in result.stderr + result.stdout


@pytest.mark.skipif(not (BOT.exists() and WATCHER.exists()), reason="build both Rust binaries")
def test_real_import_and_repeat_offline_check(tmp_path: Path) -> None:
    key = Fernet.generate_key().decode()
    env = {"PATH": os.environ["PATH"], "BOT_SECRET_KEY": key}

    def run(*args: Path | str) -> None:
        subprocess.run(args, cwd=tmp_path, check=True, env=env, timeout=15, capture_output=True)

    with seeded_pair(tmp_path, key, "platforms") as (source, watcher):
        execute(
            source,
            "INSERT INTO update_digest_parts "
            "(id,chat_id,text,status,attempts,next_attempt_at,created_at,part_number) "
            "VALUES(?,?,?,'pending',2,100,1,0)",
            DIGEST_ID,
            CHAT,
            SECRET,
        )
        run(BOT, "--import-python", source, "bot")
        with closing(sqlite3.connect(tmp_path / "bot")) as con:
            assert con.execute(
                "SELECT event_key,attempts FROM notice_events WHERE kind='games' AND exact=1"
            ).fetchall() == [(f"legacy-digest:{DIGEST_ID}", 2)]
        with (
            closing(sqlite3.connect(watcher)) as src,
            closing(sqlite3.connect(tmp_path / "watcher")) as dst,
        ):
            src.backup(dst)
    options = ["--providers", PROVIDERS]
    for args in [
        [
            "snapshot",
            "--bot",
            "bot",
            "--watcher",
            "watcher",
            "--pin-file",
            "pin",
            "--out",
            "sealed",
        ],
        ["check", "--pair", "sealed", "--pin-file", "pin"],
        ["prepare", "--pair", "sealed", "--pin-file", "pin", "--out", "out"],
    ]:
        result = cli(tmp_path, *args, *options)
        assert result.returncode == 0, result.stdout
    out = tmp_path / "out"
    env = {
        "PATH": os.environ["PATH"],
        "STEAM_WATCHER_TOKEN": "fixture",
        "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{out / 'watcher.sqlite3'}",
        "UPDATE_PROVIDERS": PROVIDERS,
    }
    for _ in range(2):
        run(BOT, "--check-migrated", out / "bot.sqlite3")
        run(WATCHER, "--prepare-db")
        run(WATCHER, "--check-db", out / "watcher.sqlite3")
        assert cli(tmp_path, "compare", "--prepared", out, *options).returncode == 0
