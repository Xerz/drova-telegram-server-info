"""Exercise both Rust offline entry points using real Python Alembic fixtures."""

from __future__ import annotations

import argparse
import os
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing
from pathlib import Path

from cryptography.fernet import Fernet

from drova_bot.steam_watcher.migrations import run_migrations as migrate_watcher
from drova_bot.storage.migrations.runner import run_migrations as migrate_bot

ROOT = Path(__file__).resolve().parents[1]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bot", required=True, type=Path)
    parser.add_argument("--watcher", required=True, type=Path)
    args = parser.parse_args()
    bot, watcher = args.bot.resolve(strict=True), args.watcher.resolve(strict=True)
    env = {"PATH": os.environ["PATH"], "BOT_SECRET_KEY": Fernet.generate_key().decode()}
    with tempfile.TemporaryDirectory(prefix="drova-rust-import-") as directory:
        folder = Path(directory)
        python_bot = folder / "python-bot.sqlite3"
        python_watcher = folder / "python-watcher.sqlite3"
        migrate_bot(f"sqlite+aiosqlite:///{python_bot}")
        migrate_watcher(f"sqlite+aiosqlite:///{python_watcher}")
        token = Fernet(env["BOT_SECRET_KEY"].encode()).encrypt(b"synthetic-token")
        with closing(sqlite3.connect(python_bot)) as db:
            db.execute("PRAGMA journal_mode=WAL")
            db.execute(
                """INSERT INTO chat_profiles
                  (telegram_chat_id,drova_user_id,encrypted_proxy_token,session_limit,
                   timezone,created_at,updated_at)
                  VALUES(42,'fixture',?,5,'Asia/Yekaterinburg',CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)""",
                (token,),
            )
            db.commit()
            subprocess.run(
                [
                    sys.executable,
                    str(ROOT / "scripts/snapshot_rust_cutover.py"),
                    "--bot",
                    str(python_bot),
                    "--watcher",
                    str(python_watcher),
                    "--out",
                    str(folder / "snapshots"),
                ],
                cwd=folder,
                env=env,
                check=True,
            )
        snapshots = folder / "snapshots"
        candidate_bot = folder / "candidate-bot.sqlite3"
        watcher_db = snapshots / "watcher.sqlite3"
        # The Python Alembic bootstrap does not create singleton stream state until
        # first runtime open. Prepare the writable fixture copy before checking it.
        subprocess.run(
            [watcher, "--prepare-db"],
            cwd=folder,
            env={
                **env,
                "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{watcher_db}",
                "STEAM_WATCHER_TOKEN": "fixture-watcher",
            },
            check=True,
        )
        subprocess.run([watcher, "--check-db", watcher_db], cwd=folder, env=env, check=True)
        subprocess.run(
            [bot, "--import-python", snapshots / "bot.sqlite3", candidate_bot],
            cwd=folder,
            env=env,
            check=True,
        )
        subprocess.run([bot, "--check-migrated", candidate_bot], cwd=folder, env=env, check=True)
        with closing(sqlite3.connect(candidate_bot)) as db:
            saved = db.execute("SELECT encrypted_token,timezone FROM profiles").fetchall()
            assert saved == [(token.decode(), "Asia/Yekaterinburg")]
    print("Both offline Rust checks passed on snapshots from the Python Alembic schemas")


if __name__ == "__main__":
    main()
