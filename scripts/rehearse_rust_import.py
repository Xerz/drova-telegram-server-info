"""Rehearse the Python → Rust pair. Only synthetic stores ever reach a running service."""

from __future__ import annotations

import argparse
import os
import shutil
import sqlite3
import subprocess
import tempfile
from pathlib import Path

from cryptography.fernet import Fernet
from rehearsal_checks import Blocked, cli, digest, rejected, seal_pair, validate_feed, verify_pair
from rehearsal_delivery import BEARER, bot_env, fake_api, run_delivery
from rehearsal_fixtures import seeded_pair, verify_import
from rehearsal_private import check_private
from snapshot_rust_cutover import snapshot

from drova_bot.game_updates.models import PROVIDERS

BOT_FAILURES = {
    "bot_schema": "unsupported Python bot schema",
    "export": "unsettled exports",
    "draft": "active feedback setup drafts",
    "unattached": "game events not attached to an existing digest",
}
FEED_FAILURES = {
    "corrupt_payload": "corrupt journal payload",
    "mismatched_payload": "journal identity mismatch",
    "payload_stream": "journal identity mismatch",
    "ahead": "cursor ahead of journal",
    "foreign": "foreign cursor",
}


def prepare(
    bot: Path,
    watcher: Path,
    source: Path,
    output: Path,
    key: str,
    *,
    endpoint: str,
    case: str,
) -> tuple[Path, Path] | None:
    output.mkdir(mode=0o700)
    app = output / "drova_bot.rust.sqlite3"
    feed = output / "steam_watcher.sqlite3"
    src_bot = source / "bot.sqlite3"
    src_feed = source / "watcher.sqlite3"
    env = {"PATH": os.environ["PATH"], "DROVA_BASE_URL": endpoint, "TELEGRAM_API_BASE": endpoint}
    snapshot(src_feed, feed)
    settings = env | {
        "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{feed}",
        "STEAM_WATCHER_TOKEN": BEARER,
        "UPDATE_PROVIDERS": "steam",
    }
    if case == "platforms":
        # An accidental Steam-only configuration must not deactivate imported objects.
        cli(
            watcher,
            "--prepare-db",
            cwd=output,
            env=settings,
            error="watcher storage is not compatible",
        )
    if case in {"platforms", "unregistered"}:
        settings["UPDATE_PROVIDERS"] = ",".join(sorted(PROVIDERS))
    if case in {"watcher_schema", "active_provider", "unregistered"}:
        cli(
            watcher,
            "--prepare-db",
            cwd=output,
            env=settings,
            error="watcher storage is not compatible",
        )
        cli(
            watcher,
            "--check-db",
            feed,
            cwd=output,
            env=env,
            error="watcher database copy is not ready",
        )
        return None
    if case == "pass":
        cli(
            watcher,
            "--prepare-db",
            cwd=output,
            env=settings | {"UPDATE_PROVIDERS": "steam,unknown"},
            error="invalid UPDATE_PROVIDERS",
        )
        cli(
            bot,
            "--import-python",
            src_bot,
            app,
            cwd=output,
            env=env | {"BOT_SECRET_KEY": Fernet.generate_key().decode()},
            error="could not decrypt a snapshot token",
        )
        assert not app.exists()
    cli(watcher, "--prepare-db", cwd=output, env=settings)
    cli(watcher, "--check-db", feed, cwd=output, env=env)
    if case in FEED_FAILURES:
        with rejected(FEED_FAILURES[case]):
            validate_feed(src_bot, feed)
        return None
    if case not in BOT_FAILURES:
        validate_feed(src_bot, feed)
    cli(
        bot,
        "--import-python",
        src_bot,
        app,
        cwd=output,
        env=env | {"BOT_SECRET_KEY": key},
        error=BOT_FAILURES.get(case),
    )
    if case in BOT_FAILURES:
        assert not app.exists()
        return None
    cli(bot, "--check-migrated", app, cwd=output, env=env)
    if case == "pass":
        before = digest(app)
        cli(
            bot,
            "--import-python",
            src_bot,
            app,
            cwd=output,
            env=env | {"BOT_SECRET_KEY": key},
            error="destination must not already exist",
        )
        # A valid import key cannot stand in for the actual key used at startup.
        wrong = bot_env(app, Fernet.generate_key().decode(), endpoint, endpoint)
        cli(bot, cwd=output, env=wrong, error="BOT_SECRET_KEY does not match the imported profiles")
        assert digest(app) == before
    return app, feed


def provenance(root: Path, current: Path, pin: str) -> None:
    # Both pairs have valid cursors. A whole older pair (even with its manifest)
    # and a single foreign store must be rejected for distinct reasons.
    old = root / "old"
    with seeded_pair(root, Fernet.generate_key().decode(), "gap") as sources:
        old_pin = seal_pair(old, *sources)
    verify_pair(old, old_pin)
    validate_feed(old / "bot.sqlite3", old / "watcher.sqlite3")
    with rejected("stale manifest"):
        verify_pair(old, pin)
    mixed = root / "mixed"
    mixed.mkdir()
    for name in ("bot.sqlite3", "watcher.sqlite3", "verified.json"):
        shutil.copy2((old if name == "watcher.sqlite3" else current) / name, mixed / name)
    validate_feed(mixed / "bot.sqlite3", mixed / "watcher.sqlite3")
    with rejected("mixed or modified snapshots"):
        verify_pair(mixed, pin)
    print("PASS stale pair, mixed files, valid backlog")


def exercise(bot: Path, watcher: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="drova-rust-import-") as directory, fake_api() as api:
        root = Path(directory).resolve()
        for case in (
            "bootstrap",
            *BOT_FAILURES,
            "watcher_schema",
            "active_provider",
            "unregistered",
            "platforms",
            *FEED_FAILURES,
            "pass",
            "gap",
        ):
            folder = root / case
            folder.mkdir()
            key = Fernet.generate_key().decode()
            sealed = folder / "sealed"
            with seeded_pair(folder, key, case) as sources:
                pin = seal_pair(sealed, *sources)
            try:
                if case == "pass":
                    provenance(root, sealed, pin)
                    check_private(sealed, pin, bot, watcher)
                elif case == "unattached":
                    with rejected("game events not attached to an existing digest=1"):
                        check_private(sealed, pin, bot, watcher)
                elif case == "platforms":
                    check_private(sealed, pin, bot, watcher)
                elif case == "active_provider":
                    with rejected("unsupported active providers=1"):
                        check_private(sealed, pin, bot, watcher)
                result = prepare(
                    bot, watcher, sealed, folder / "rust", key, case=case, endpoint=api.url
                )
                assert api.calls == 0, "offline or rejected activation called Telegram"
                if case == "bootstrap":
                    assert result is not None
                    print("PASS first initialization on an empty watcher copy")
                elif case == "platforms":
                    assert result is not None
                    verify_import(*result, key, case, source_bot=sealed / "bot.sqlite3")
                    print("PASS 25 registered objects, 22 baselines, 9 additional providers")
                elif case in {"pass", "gap"}:
                    assert result is not None
                    verify_import(*result, key, case, source_bot=sealed / "bot.sqlite3")
                    run_delivery(bot, watcher, *result, key, cursor=40 if case == "gap" else 41)
                    print(f"PASS {case}: imported, delivered 42 then 43, retried parts, no replay")
                else:
                    assert result is None
                    print(f"PASS rejected {case}")
            finally:
                verify_pair(sealed, pin)
        assert api.calls == 0
    print("PASS wrong keys, provider, destination reuse, zero Telegram calls on rejection")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bot", required=True, type=Path)
    parser.add_argument("--watcher", required=True, type=Path)
    parser.add_argument(
        "--snapshots", type=Path, help="offline only, sealed pair with verified.json"
    )
    parser.add_argument("--manifest-sha256", help="expected private snapshot manifest digest")
    args = parser.parse_args()
    if not __debug__:
        parser.error("run without Python optimization")
    bot, watcher = args.bot.resolve(strict=True), args.watcher.resolve(strict=True)
    if args.snapshots is None and args.manifest_sha256 is None:
        exercise(bot, watcher)
        return
    if not args.snapshots or not args.manifest_sha256:
        parser.error("--snapshots and --manifest-sha256 must be used together")
    try:
        check_private(args.snapshots.resolve(strict=True), args.manifest_sha256, bot, watcher)
    except Blocked as error:
        raise SystemExit(f"BLOCKED: {error}") from None
    except (OSError, sqlite3.Error, ValueError, subprocess.SubprocessError):
        raise SystemExit("BLOCKED: private store or offline CLI error") from None


if __name__ == "__main__":
    main()
