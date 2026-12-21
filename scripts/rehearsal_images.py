"""Rehearse two locally built images in a private loopback-only network namespace."""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import tempfile
from contextlib import ExitStack
from pathlib import Path

from cryptography.fernet import Fernet
from rehearsal_checks import seal_pair, validate_feed, verify_pair
from rehearsal_delivery import bot_env, expected_game, wait_for, watcher_env, write_steamcmd
from rehearsal_fixtures import CHANNEL, CHAT, PARTS, seeded_pair, verify_import

from drova_bot.game_updates.models import PROVIDERS

SCRIPTS = Path(__file__).resolve().parent
BOT = Path("/data/drova_bot.rust.sqlite3")
WATCHER = Path("/data/steam_watcher.sqlite3")
# A Path always denotes a bind. A string is a private Docker volume name.
Mounts = dict[str, tuple[Path | str, bool]]


class Docker:
    def __init__(self, root: Path, cleanup: ExitStack) -> None:
        self.cleanup = cleanup
        host = (
            os.getenv("DOCKER_HOST")
            or subprocess.check_output(
                ["docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"],
                text=True,
                timeout=10,
            ).strip()
        )
        if not host.startswith("unix:///"):
            raise RuntimeError("rehearsal requires a local Docker socket")
        # Do not let Docker CLI proxy defaults inject credentials into the test containers.
        config = root / "docker-config"
        config.mkdir()
        self.cli = ["docker", "--host", host, "--config", str(config)]

    def run(self, *args: str, env: dict[str, str] | None = None) -> str:
        result = subprocess.run(
            [*self.cli, *args],
            env={"PATH": os.environ["PATH"], **(env or {})},
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT if args[0] == "logs" else subprocess.PIPE,
            timeout=40,
        )
        if result.returncode:
            raise RuntimeError(f"Docker {args[0]} failed (exit {result.returncode})")
        return result.stdout.strip()

    def image(self, image: str, executable: str, revision: str) -> None:
        if not re.fullmatch("sha256:[0-9a-f]{64}", image):
            raise ValueError("use full local image IDs, including sha256:")
        (info,) = json.loads(self.run("image", "inspect", image))
        config = info["Config"]
        if (
            info["Id"] != image
            or (info["Os"], info["Architecture"]) != ("linux", "amd64")
            or config["Entrypoint"] != [executable]
            or (config.get("Labels") or {}).get("org.opencontainers.image.revision") != revision
        ):
            raise AssertionError(f"wrong image identity, platform or revision for {executable}")
        print(f"{executable} {image} at {revision}")

    def container(
        self,
        image: str,
        mounts: Mounts,
        *command: str,
        network: str = "none",
        env: dict[str, str] | None = None,
        options: tuple[str, ...] = (),
    ) -> str:
        args = ["create", "--pull", "never", "--network", network, *options]
        for path, (source, writable) in mounts.items():
            kind = "bind" if isinstance(source, Path) else "volume"
            mount = f"type={kind},source={source},target={path}"
            args.extend(["--mount", mount if writable else mount + ",readonly"])
        variables = {k: v for k, v in (env or {}).items() if k != "PATH"}
        for name in variables:
            args.extend(["--env", name])
        cid = self.run(*args, image, *command, env=variables)
        self.cleanup.callback(self.run, "rm", "--force", cid)
        (info,) = json.loads(self.run("container", "inspect", cid))
        actual = {
            entry["Destination"]: (
                entry["Name"] if entry["Type"] == "volume" else Path(entry["Source"]),
                entry["RW"],
            )
            for entry in info["Mounts"]
        }
        if (
            info["Image"] != image
            or info["HostConfig"]["NetworkMode"] != network
            or actual != mounts
        ):
            raise AssertionError("image, network namespace or mounted paths differ from fixture")
        self.run("start", cid)
        return cid

    def completed(self, cid: str, expected_error: str | None = None) -> None:
        status = self.run("wait", cid)
        if status != ("1" if expected_error else "0"):
            raise AssertionError(f"unexpected container exit status {status}")
        if expected_error and expected_error not in self.run("logs", cid):
            raise AssertionError("wrong failure category")


def prepare(
    docker: Docker, root: Path, bot: str, watcher: str, key: str, providers: str
) -> tuple[Mounts, Mounts]:
    sealed = root / "sealed"
    bind = root / "bot"
    bind.mkdir()
    volume = docker.run("volume", "create")
    docker.cleanup.callback(docker.run, "volume", "rm", volume)
    bot_mount: Mounts = {"/data": (bind, True)}
    watcher_mount: Mounts = {"/data": (volume, True)}
    source: Mounts = {"/snapshot": (sealed, False)}
    docker.completed(
        docker.container(
            bot,
            source | bot_mount,
            "--import-python",
            "/snapshot/bot.sqlite3",
            str(BOT),
            env={"BOT_SECRET_KEY": key},
        )
    )
    docker.completed(docker.container(bot, {"/data": (bind, False)}, "--check-migrated", str(BOT)))
    # Copy only the sealed, standalone SQLite backup into this fresh volume.
    docker.completed(
        docker.container(
            watcher,
            source | watcher_mount,
            "-ec",
            f"cp /snapshot/watcher.sqlite3 {WATCHER} && chmod 600 {WATCHER} && "
            f"chown 10001:10001 /data {WATCHER}",
            options=("--user", "0", "--entrypoint", "/bin/sh"),
        )
    )
    docker.completed(
        docker.container(
            watcher,
            watcher_mount,
            "--prepare-db",
            env={
                "STEAM_WATCHER_TOKEN": "fixture-only",
                "UPDATE_PROVIDERS": providers,
                "STEAM_DATABASE_URL": f"sqlite+aiosqlite:///{WATCHER}",
            },
        )
    )
    checker = docker.container(watcher, {"/data": (volume, False)}, "--check-db", str(WATCHER))
    docker.completed(checker)
    docker.run("cp", f"{checker}:{WATCHER}", str(root / WATCHER.name))
    verify_import(bind / BOT.name, root / WATCHER.name, key, source_bot=sealed / "bot.sqlite3")
    return bot_mount, watcher_mount


def delivery(
    docker: Docker,
    root: Path,
    bot: str,
    watcher: str,
    key: str,
    bot_mount: Mounts,
    watcher_mount: Mounts,
) -> None:
    fixture = root / "fixture"
    fixture.mkdir()
    for module in ("rehearsal_delivery.py", "rehearsal_fixtures.py"):
        shutil.copyfile(SCRIPTS / module, fixture / module)
    command = root / "steamcmd"
    command.mkdir()
    command.chmod(0o755)
    write_steamcmd(command / "fake")
    (command / "build").write_text("142")
    (command / "build").chmod(0o644)
    python = docker.run("image", "inspect", "--format", "{{.Id}}", "python:3.12-slim")
    fake = docker.container(
        python,
        {"/fixture": (fixture, True)} | bot_mount,
        "python",
        "-B",
        "rehearsal_delivery.py",
        "--sidecar",
        "/fixture",
        options=("--workdir", "/fixture"),
    )
    ready = fixture / "ready"
    wait_for("isolated loopback server", lambda: ready.exists() and ready.stat().st_size > 0)
    endpoint = ready.read_text().strip()
    network = f"container:{fake}"
    bot_config = bot_env(BOT, key, endpoint, "http://127.0.0.1:8080")
    watcher_config = watcher_env(WATCHER, endpoint, 8080, Path("/steamcmd/fake"))
    watcher_mount = watcher_mount | {"/steamcmd": (command, False)}
    log = fixture / "calls.jsonl"
    invalid = fixture / "calls.failed"
    docker.completed(
        docker.container(
            watcher,
            watcher_mount,
            network=network,
            env=watcher_config | {"UPDATE_PROVIDERS": "steam,unknown"},
        ),
        "invalid UPDATE_PROVIDERS",
    )
    docker.completed(
        docker.container(
            bot,
            bot_mount,
            network=network,
            env=bot_config | {"BOT_SECRET_KEY": Fernet.generate_key().decode()},
        ),
        "BOT_SECRET_KEY does not match the imported profiles",
    )
    if invalid.exists() or log.exists():
        raise AssertionError("rejected activation reached fake Telegram")
    print("Bad provider and effective runtime key rejected with zero Telegram calls")

    watch = docker.container(watcher, watcher_mount, env=watcher_config, network=network)
    docker.run(
        "exec",
        watch,
        "sh",
        "-ec",
        f'test "$(id -u)" = 10001 && test -w {WATCHER} && : > /data/uid-10001.writable',
    )
    docker.run(
        "exec",
        fake,
        "python",
        "-B",
        "-c",
        "from rehearsal_delivery import feed_ready, wait_for; "
        "wait_for('restored journal', lambda: feed_ready(8080, 41, 42))",
    )
    app = docker.container(bot, bot_mount, env=bot_config, network=network)
    # Touch SQLite from the same Docker VM as the bot, avoiding cross-OS lock races.
    docker.run(
        "exec",
        fake,
        "python",
        "-B",
        "-c",
        "import sqlite3; from rehearsal_delivery import release_game, wait_for; "
        f"db = sqlite3.connect('file:{BOT}?mode=rw', uri=True, isolation_level=None); "
        "wait_for('cursor 42', lambda: release_game(db)); "
        "wait_for('outbox', lambda: not db.execute("
        "'SELECT 1 FROM notice_events WHERE body IS NOT NULL').fetchone())",
    )
    for service in (app, watch):
        docker.run("stop", "--time", "10", service)
        docker.completed(service)
    calls = [json.loads(line) for line in log.read_text().splitlines()]
    sends = [(c["chat_id"], c["text"]) for c in calls if c["method"] == "sendMessage"]
    if (
        invalid.exists()
        or any(not c["ok"] for c in calls)
        or [c["method"] for c in calls].count("setMyCommands") != 1
        or len(sends) != 3
        or [body for chat, body in sends if chat == CHANNEL] != list(PARTS[1:])
        or [body for chat, body in sends if chat == CHAT] != [expected_game(42)]
    ):
        raise AssertionError("unexpected Telegram calls or delivery order")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bot-image", required=True)
    parser.add_argument("--watcher-image", required=True)
    args = parser.parse_args()
    bot, watcher = args.bot_image, args.watcher_image
    revision = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=SCRIPTS, text=True, timeout=10
    ).strip()
    with tempfile.TemporaryDirectory(prefix="drova-images-") as directory, ExitStack() as cleanup:
        root = Path(directory).resolve()
        docker = Docker(root, cleanup)
        docker.image(bot, "drova-telegram-rust", revision)
        docker.image(watcher, "/usr/local/bin/steam-watcher-rust", revision)
        key = Fernet.generate_key().decode()
        for case, providers in (("platforms", ",".join(sorted(PROVIDERS))), ("pass", "steam")):
            folder = root / case
            folder.mkdir()
            sealed = folder / "sealed"
            with seeded_pair(folder, key, case) as sources:
                pin = seal_pair(sealed, *sources)
            verify_pair(sealed, pin)
            validate_feed(sealed / "bot.sqlite3", sealed / "watcher.sqlite3")
            try:
                mounts = prepare(docker, folder, bot, watcher, key, providers)
                if case == "platforms":
                    print("Offline Docker preparation with 25 non-Steam objects passed")
                else:
                    delivery(docker, folder, bot, watcher, key, *mounts)
            finally:
                verify_pair(sealed, pin)
    print("Paired Docker import, UID 10001, mounts and loopback delivery passed")


if __name__ == "__main__":
    main()
