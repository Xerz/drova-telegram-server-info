"""Rehearse local Rust images twice on a pair produced by rust_release_db.py prepare."""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path
from typing import NoReturn
from uuid import uuid4

SCRIPTS = Path(__file__).resolve().parent
ORIGIN = "http://127.0.0.1:18080"
BOT = "bot.sqlite3"
WATCHER = "watcher.sqlite3"
MARKER = "release.json"
PATH = "/usr/local/bin:/usr/bin:/bin"
PROBE = ("python", "-I", "-B", "/fixture/fake.py")
POLL_TIMEOUT = 120


class Blocked(Exception):
    """Only non-sensitive categories cross the CLI boundary."""


def require(ok: object, reason: str) -> None:
    if not ok:
        raise Blocked(reason)


class Docker(ExitStack):
    def __init__(self, root: Path) -> None:
        super().__init__()
        config = root / "docker-config"
        config.mkdir(mode=0o700)
        self.cli = ["docker", "--host", "unix:///var/run/docker.sock", "--config", str(config)]

    def call(self, *args: str, env: dict[str, str] | None = None) -> str:
        result = subprocess.run(
            [*self.cli, *args],
            env={"PATH": PATH, **(env or {})},
            capture_output=True,
            text=True,
            timeout=40,
            stdin=subprocess.DEVNULL,
        )
        require(result.returncode == 0, "docker-" + args[0])
        return result.stdout.strip()

    def images(self, bot: str, watcher: str, helper: str) -> None:
        for image, entry in [
            (bot, ["drova-telegram-rust"]),
            (watcher, ["/usr/local/bin/steam-watcher-rust"]),
            (helper, None),
        ]:
            (info,) = json.loads(self.call("image", "inspect", image))
            config = info["Config"]
            require(
                info["Id"] == image
                and (info["Os"], info["Architecture"]) == ("linux", "amd64")
                and config.get("Entrypoint") == entry,
                "image",
            )
            require(
                not (set(config.get("Volumes") or {}) - ({"/data"} if entry else set())), "volumes"
            )
            if entry:
                require(
                    all(
                        s.partition("=")[0] in {"PATH", "LANG", "LC_ALL", "TZ", "HOME"}
                        for s in config.get("Env") or []
                    ),
                    "image-environment",
                )

    def start(
        self,
        image: str,
        directory: Path,
        uid: int,
        env: dict[str, str],
        *command: str,
        network: str = "none",
        readonly: bool = False,
    ) -> str:
        target = "/fixture" if uid == 65534 else "/data"
        name = "rust-rehearsal-" + uuid4().hex
        mount = f"type=bind,source={directory},target={target}" + (",readonly" if readonly else "")
        args = [
            "create",
            "--name",
            name,
            "--pull",
            "never",
            "--network",
            network,
            "--user",
            f"{uid}:{uid}",
            "--init",
            "--read-only",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--memory",
            "384m",
            "--memory-swap",
            "384m",
            "--pids-limit",
            "96",
            "--cpus",
            "1",
            "--ulimit",
            "core=0",
            "--ulimit",
            "nofile=1024:1024",
            "--log-driver",
            "none",
            "--mount",
            mount,
        ]
        for key in env:
            args.extend(["--env", key])
        # A local create can time out after the daemon has allocated the container.
        self.callback(self.call, "rm", "--force", "--volumes", name)
        cid = self.call(*args, image, *command, env=env)
        require(re.fullmatch("[0-9a-f]{64}", cid), "container")
        (info,) = json.loads(self.call("inspect", cid))
        require(
            info["Image"] == image and info["HostConfig"]["NetworkMode"] == network, "isolation"
        )
        (actual,) = info["Mounts"]
        require(
            actual["Type"] == "bind"
            and actual["Source"] == str(directory)
            and actual["Destination"] == target
            and actual["RW"] is not readonly,
            "mounts",
        )
        self.call("start", cid)
        return cid

    def finish(self, cid: str, *, stop: bool = False) -> None:
        if stop:
            (info,) = json.loads(self.call("inspect", cid))
            state = info["State"]
            require(
                state["Running"] and not state["Paused"] and not state["OOMKilled"], "early-exit"
            )
            self.call("stop", "--time", "25", cid)
        require(self.call("wait", cid) == "0", "exit")


def compare(
    prepared: Path, providers: str, working: Path | None = None, *, after_start: bool = False
) -> None:
    cmd = [
        sys.executable,
        "-I",
        str(SCRIPTS / "rust_release_db.py"),
        "compare",
        "--prepared",
        str(prepared),
        "--providers",
        providers,
    ]
    if working:
        cmd.extend(
            ["--bot", str(working / "bot" / BOT), "--watcher", str(working / "watcher" / WATCHER)]
        )
    if after_start:
        cmd.append("--after-start")
    result = subprocess.run(cmd, capture_output=True, env={"PATH": PATH}, timeout=120)
    require(result.returncode == 0, "database-compare")


def marker(path: Path, expected: str, started: int) -> bool:
    if not path.exists():
        return False
    require(not path.is_symlink() and path.is_file() and path.stat().st_size <= 4096, "marker")
    state = json.loads(path.read_bytes())
    now = int(time.time())
    reason = state.get("reason")
    require(
        type(state.get("version")) is int
        and state["version"] == 1
        and type(state.get("updated_at")) is int
        and max(started, now - 15) <= state["updated_at"] <= now,
        "stale-marker",
    )
    if reason in {"starting", "notification", "stopping"} and expected != "drained":
        return False
    require(
        reason in {"polling", "no_data", "upstream_unavailable", "drained"}
        and state["uncertain"] is False
        and state["ready"] is (reason == "polling")
        and state["drained"] is (reason == "drained"),
        "unsafe-marker",
    )
    if expected == "unavailable":
        return reason in {"no_data", "upstream_unavailable"}
    return bool(reason == expected)


def offline(engine: Docker, root: Path, bot: str, watcher: str, settings: dict[str, str]) -> None:
    engine.finish(
        engine.start(
            bot, root / "bot", 10002, {}, "--check-migrated", f"/data/{BOT}", readonly=True
        )
    )
    engine.finish(engine.start(watcher, root / "watcher", 10001, settings, "--prepare-db"))
    engine.finish(
        engine.start(
            watcher, root / "watcher", 10001, {}, "--check-db", f"/data/{WATCHER}", readonly=True
        )
    )


def run_pair(
    engine: Docker,
    root: Path,
    bot: str,
    watcher: str,
    helper: str,
    settings: dict[str, str],
    key: str,
    legacy: bool,
) -> None:
    with ExitStack() as cleanup:
        # Retire this namespace before the next start, including the fake call counters.
        sidecar = engine.start(helper, root / "fixture", 65534, {}, *PROBE, readonly=True)
        cleanup.callback(engine.call, "stop", "--time", "2", sidecar)
        # Docker start returns before the fixture listens. The watcher requests
        # the catalog immediately and may not try again during this rehearsal.
        initial = json.loads(engine.call("exec", sidecar, *PROBE, "probe"))
        require(initial == {}, "fixture-startup")
        net = f"container:{sidecar}"
        release = {} if legacy else {"RUST_RELEASE_STATE_FILE": f"/data/{MARKER}"}
        start = time.time()
        watch = engine.start(watcher, root / "watcher", 10001, settings | release, network=net)
        bot_env = {
            "RUST_BOT_REQUIRE_MIGRATED": "1",
            "RUST_BOT_DB": f"/data/{BOT}",
            "BOT_SECRET_KEY": key,
            "TELEGRAM_BOT_TOKEN": "123:fixture-only",
            "TELEGRAM_API_BASE": ORIGIN,
            "DROVA_BASE_URL": ORIGIN,
            "STEAM_WATCHER_TOKEN": "fixture-only",
            "STEAM_WATCHER_URL": ORIGIN,
            "GAME_UPDATES_ENABLED": "true",
        }
        bot_state = root / "bot" / MARKER
        watch_state = root / "watcher" / MARKER
        # The first getMe must see a listening service.
        app = None
        deadline = time.monotonic() + POLL_TIMEOUT
        while time.monotonic() < deadline:
            proof = json.loads(engine.call("exec", sidecar, *PROBE, "probe"))
            require(not proof.get("blocked"), "unexpected-call")
            if app is None:
                app = engine.start(bot, root / "bot", 10002, bot_env | release, network=net)
            elif (
                proof.get("catalog", 0) > 0
                and proof.get("getMe") == proof.get("setMyCommands") == 1
                and proof.get("getUpdates", 0) > 0
                and proof.get("checked", 0) >= start
                and (
                    legacy
                    or (
                        marker(bot_state, "polling", int(start))
                        and marker(watch_state, "unavailable", int(start))
                    )
                )
            ):
                break
            time.sleep(0.5)
        else:
            raise Blocked("no-poll-proof")
        engine.call("exec", watch, "/usr/local/bin/steam-watcher-rust", "--check-health")
        engine.finish(app, stop=True)
        engine.finish(watch, stop=True)
        proof = json.loads(engine.call("exec", sidecar, *PROBE, "probe"))
        require(not proof.get("blocked"), "unexpected-call")
        if not legacy:
            for path in (bot_state, watch_state):
                require(marker(path, "drained", int(start)), "drain")


def rehearse(
    prepared: Path, providers: str, bot: str, watcher: str, helper: str, legacy: bool = False
) -> None:
    ids = (bot, watcher, helper)
    require(
        len(set(ids)) == 3 and all(re.fullmatch("sha256:[0-9a-f]{64}", x) for x in ids), "image"
    )
    require(
        os.geteuid() == 0 and not prepared.is_symlink() and not prepared.stat().st_mode & 0o077,
        "private-directory",
    )
    compare(prepared, providers)
    keyfile = prepared / "bot-key.env"
    key = keyfile.read_text().strip().removeprefix("BOT_SECRET_KEY=")
    require(re.fullmatch("[A-Za-z0-9_-]{43}=", key), "fixture-key")
    settings = {
        "STEAM_WATCHER_TOKEN": "fixture-only",
        "STEAM_API_HOST": "127.0.0.1",
        "STEAM_DATABASE_URL": f"sqlite+aiosqlite:////data/{WATCHER}",
        "STEAMCMD_PATH": "/bin/false",
        "DROVA_BASE_URL": ORIGIN,
        "RUST_WATCHER_REQUIRE_PREPARED": "1",
        "UPDATE_PROVIDERS": providers,
    }
    with tempfile.TemporaryDirectory(prefix="rust-sandbox-") as directory:
        root = Path(directory).resolve()
        for name, uid, source in [
            ("bot", 10002, prepared / BOT),
            ("watcher", 10001, prepared / WATCHER),
            ("fixture", 65534, SCRIPTS / "rust_release_fakes.py"),
        ]:
            folder = root / name
            folder.mkdir(mode=0o700)
            dest = folder / ("fake.py" if name == "fixture" else source.name)
            shutil.copyfile(source, dest)
            dest.chmod(0o600)
            os.chown(dest, uid, uid)
            os.chown(folder, uid, uid)
        compare(prepared, providers, root)
        with Docker(root) as engine:
            engine.images(*ids)
            offline(engine, root, bot, watcher, settings)
            compare(prepared, providers, root)
            for _ in range(2):
                run_pair(engine, root, bot, watcher, helper, settings, key, legacy)
                compare(prepared, providers, root, after_start=True)


class Parser(argparse.ArgumentParser):
    def error(self, message: str) -> NoReturn:
        raise Blocked("arguments")


def main() -> int:
    try:
        parser = Parser(description=__doc__, allow_abbrev=False)
        parser.add_argument("--prepared", type=Path, required=True)
        parser.add_argument("--providers", required=True)
        for role in ("bot", "watcher", "helper"):
            parser.add_argument(f"--{role}-image", dest=role, required=True)
        parser.add_argument("--legacy", action="store_true")
        args = parser.parse_args()
        rehearse(**vars(args))
    except Blocked as error:
        print("BLOCKED", error)
        return 1
    except Exception:
        print("BLOCKED unavailable")
        return 1
    print("PASS sandbox restart", "legacy" if args.legacy else "release")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
