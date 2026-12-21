"""Offline checks for a pair of sealed Python SQLite snapshots, before any activation."""

from __future__ import annotations

import hashlib
import json
import os
import sqlite3
import subprocess
import sys
from collections.abc import Iterator
from contextlib import closing, contextmanager
from pathlib import Path
from uuid import UUID

from drova_bot.game_updates.models import UpdateEvent

STORES = ("bot.sqlite3", "watcher.sqlite3")


class Blocked(RuntimeError):
    """Only safe, fixed categories belong in this exception."""


@contextmanager
def rejected(category: str) -> Iterator[None]:
    try:
        yield
    except Blocked as error:
        if str(error) != category:
            raise
    else:
        raise AssertionError(f"accepted invalid pair: {category}")


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def seal_pair(folder: Path, bot: Path, watcher: Path) -> str:
    """Snapshot committed WAL frames with the project's backup tool. Remember this run's pin."""
    subprocess.run(
        [
            sys.executable,
            str(Path(__file__).with_name("snapshot_rust_cutover.py").resolve()),
            "--bot",
            bot,
            "--watcher",
            watcher,
            "--out",
            folder,
        ],
        env={"PATH": os.environ["PATH"]},
        cwd=folder.parent,
        check=True,
        capture_output=True,
        timeout=60,
    )
    for name in (*STORES, "verified.json"):
        (folder / name).chmod(0o400)
    pin = digest(folder / "verified.json")
    verify_pair(folder, pin)
    return pin


def verify_pair(folder: Path, pin: str) -> None:
    manifest = folder / "verified.json"
    if manifest.is_symlink() or not manifest.is_file() or digest(manifest) != pin:
        raise Blocked("stale manifest")
    try:
        recorded = json.loads(manifest.read_bytes())
    except ValueError:
        raise Blocked("invalid manifest") from None
    expected = {}
    for name in STORES:
        path = folder / name
        if (
            path.is_symlink()
            or not path.is_file()
            or any(Path(f"{path}-{suffix}").exists() for suffix in ("wal", "shm", "journal"))
        ):
            raise Blocked("incomplete snapshot")
        expected[name] = {"sha256": digest(path), "bytes": path.stat().st_size}
    if expected != recorded:
        raise Blocked("mixed or modified snapshots")


def readonly(path: Path) -> sqlite3.Connection:
    # Only for standalone backups, never for a WAL database with active writers.
    db = sqlite3.connect(path.resolve(strict=True).as_uri() + "?mode=ro&immutable=1", uri=True)
    db.execute("PRAGMA trusted_schema=OFF")
    return db


def validate_feed(bot: Path, watcher: Path) -> None:
    """The two independent Rust CLIs cannot check the other database or the entire feed."""
    with closing(readonly(bot)) as app, closing(readonly(watcher)) as feed:
        meta = feed.execute("SELECT stream_id FROM watcher_meta WHERE id=1").fetchone()
        try:
            if not meta or str(UUID(meta[0])) != meta[0]:
                raise Blocked("invalid stream")
        except (ValueError, AttributeError, TypeError):
            raise Blocked("invalid stream") from None
        maximum = 0
        for seq, payload in feed.execute("SELECT seq,payload FROM update_journal ORDER BY seq"):
            try:
                raw = json.loads(payload)
                event = UpdateEvent.model_validate(raw)
                # Python coerces strings and epoch seconds that Rust will reject.
                if type(raw["seq"]) is not int or not isinstance(raw["observed_at"], str):
                    raise Blocked("corrupt journal payload")
                if raw.get("appid") is not None and type(raw["appid"]) is not int:
                    raise Blocked("corrupt journal payload")
            except (TypeError, ValueError):
                raise Blocked("corrupt journal payload") from None
            if (event.stream_id, event.seq) != (meta[0], seq):
                raise Blocked("journal identity mismatch")
            maximum = seq
        row = app.execute("SELECT cursor FROM update_feed WHERE id=1").fetchone()
        if row is None or row[0] is None:
            return
        stream, _, number = str(row[0]).partition(":")
        if not number.isascii() or not number.isdecimal() or len(number) > 100:
            raise Blocked("malformed cursor")
        if stream != meta[0]:
            raise Blocked("foreign cursor")
        # Holes and a backlog are valid, including a cursor below the first retained row.
        if int(number) > maximum:
            raise Blocked("cursor ahead of journal")


def cli(
    binary: Path, *args: str | Path, cwd: Path, env: dict[str, str], error: str | None = None
) -> None:
    result = subprocess.run([binary, *args], env=env, cwd=cwd, capture_output=True, timeout=30)
    if error is not None:
        if result.returncode != 1 or error.encode() not in result.stderr:
            raise AssertionError(f"expected rejection: {error}")
    elif result.returncode:
        # Never pass SQLite diagnostics or child stderr through to a private run.
        raise Blocked(f"{binary.name} {args[0]} failed")
