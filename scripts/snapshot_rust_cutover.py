"""Make verified SQLite snapshots of the two stopped Compose services."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sqlite3
from contextlib import closing
from pathlib import Path


def snapshot(source: Path, destination: Path) -> dict[str, int | str]:
    fd = os.open(destination, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    os.close(fd)
    with (
        closing(sqlite3.connect(source.absolute().as_uri() + "?mode=ro", uri=True)) as src,
        closing(sqlite3.connect(destination)) as dst,
    ):
        src.execute("PRAGMA query_only=ON")
        src.backup(dst)
        if dst.execute("PRAGMA quick_check").fetchall() != [("ok",)]:
            raise RuntimeError("SQLite snapshot integrity check failed")
        if dst.execute("PRAGMA journal_mode=DELETE").fetchone() != ("delete",):
            raise RuntimeError("could not seal snapshot without sidecars")
    with destination.open("rb") as stream:
        return {
            "sha256": hashlib.file_digest(stream, "sha256").hexdigest(),
            "bytes": destination.stat().st_size,
        }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bot", required=True, type=Path)
    parser.add_argument("--watcher", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    if args.bot.resolve(strict=True).samefile(args.watcher.resolve(strict=True)):
        parser.error("bot and watcher must be separate SQLite files")
    args.out.mkdir(mode=0o700, exist_ok=False)
    bot_path = args.out / "bot.sqlite3"
    watcher_path = args.out / "watcher.sqlite3"
    manifest_path = args.out / "verified.json"
    try:
        manifest = {
            "bot.sqlite3": snapshot(args.bot, bot_path),
            "watcher.sqlite3": snapshot(args.watcher, watcher_path),
        }
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    except Exception:
        # Keep a partial pair unmistakably unusable; the next attempt needs a new path.
        manifest_path.unlink(missing_ok=True)
        raise
    print("Both snapshots passed quick_check; verified.json contains their SHA-256 digests.")


if __name__ == "__main__":
    main()
