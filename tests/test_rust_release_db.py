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


def seal(folder: Path) -> None:
    db.snapshot(folder / "bot", folder / "watcher", folder / "sealed", folder / "pin", PROVIDERS)


def prepare(folder: Path) -> Path:
    seal(folder)
    out = folder / "prepared"
    db.prepare(folder / "sealed", folder / "pin", PROVIDERS, out)
    return out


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
        [sys.executable, db.__file__, *args],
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
