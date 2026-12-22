"""Synthetic release host. This module never contacts the Docker daemon."""

from __future__ import annotations

import json
import subprocess
import time
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

import pytest

from scripts import rust_release_runtime as rt

OLD = {"bot": "sha256:" + "a" * 64, "watcher": "sha256:" + "b" * 64}
NEW = {"bot": "sha256:" + "c" * 64, "watcher": "sha256:" + "d" * 64}
TOKEN = "test-fixture-internal-only"
UID = {"bot": 10002, "watcher": 10001}
NAMES = {"bot": "drova-rust-bot", "watcher": "drova-rust-watcher"}
ENTRY = {"bot": "drova-telegram-rust", "watcher": "/usr/local/bin/steam-watcher-rust"}


class Host:
    def __init__(self, root: Path):
        self.root = root
        self.containers: dict[str, dict[str, Any]] = {}
        self.calls: list[list[str]] = []
        self.issue = ""
        self.next_id = 0
        self.head_user: int | None = None
        root.chmod(0o700)
        for role in UID:
            folder = root / (role + "-data")
            folder.mkdir(mode=0o700)
            name = "drova_bot.rust.sqlite3" if role == "bot" else "steam_watcher.sqlite3"
            (folder / name).write_bytes(b"synthetic")
            (folder / name).chmod(0o600)
            env = root / (role + ".env")
            env.write_text(
                f"STEAM_WATCHER_TOKEN={TOKEN}\n"
                + (
                    "TELEGRAM_BOT_TOKEN=123:fixture-only\nBOT_SECRET_KEY="
                    + "A" * 43
                    + "=\nGAME_UPDATES_ENABLED=true\n"
                    if role == "bot"
                    else "UPDATE_PROVIDERS=steam\n"
                )
            )
            env.chmod(0o600)
            self.mark(role)
        (root / "geoip").mkdir()
        for name in ("City", "ASN"):
            (root / f"geoip/GeoLite2-{name}.mmdb").write_bytes(b"test")

    def mark(self, role: str, drained: bool = False, **patch: Any) -> None:
        file = self.root / f"{role}-data/release.json"
        state = {
            "version": 1,
            "updated_at": int(time.time()),
            "ready": not drained,
            "drained": drained,
            "uncertain": False,
            "reason": "drained" if drained else ("polling" if role == "bot" else "ok"),
        }
        if role == "bot":
            state.update(next_offset=1, offset_at=int(time.time()))
        state.update(patch)
        # Match Rust's atomic rename.
        temp = file.with_suffix(".tmp")
        temp.write_text(json.dumps(state))
        temp.chmod(0o600)
        temp.replace(file)

    def info(self, name: str) -> dict[str, Any]:
        return next(v for k, v in self.containers.items() if k == name or v["Name"] == "/" + name)

    def create(
        self, name: str, role: str, image: str, env: dict[str, str], running: bool = False
    ) -> str:
        self.next_id += 1
        cid = f"{self.next_id:064x}"
        stamp = datetime.now(UTC).isoformat()
        mounts = [
            {
                "Type": "bind",
                "Source": str(self.root / f"{role}-data"),
                "Destination": "/data",
                "RW": True,
            }
        ]
        if role == "bot":
            for loc in ("City", "ASN"):
                path = f"geoip/GeoLite2-{loc}.mmdb"
                mounts.append(
                    {
                        "Type": "bind",
                        "Source": str(self.root / path),
                        "Destination": "/" + path,
                        "RW": False,
                    }
                )
        config = {
            "Image": image,
            "Labels": {"ru.drova.release.role": role},
            "User": f"{UID[role]}:{UID[role]}",
            "Env": [f"{k}={v}" for k, v in env.items()],
            "Entrypoint": [ENTRY[role]],
            "Cmd": None,
        }
        self.containers[cid] = {
            "Id": cid,
            "Name": "/" + name,
            "Image": image,
            "Config": config,
            "RestartCount": 0,
            "NetworkSettings": {
                "Networks": {
                    "drova-rust": {"Aliases": ["steam-watcher"] if role == "watcher" else []}
                }
            },
            "Mounts": mounts,
            "HostConfig": {
                "NetworkMode": "drova-rust",
                "RestartPolicy": {"Name": "no"},
                "Init": True,
                "Privileged": False,
                "CapDrop": ["ALL"],
                "CapAdd": None,
                "SecurityOpt": ["no-new-privileges"],
                "PortBindings": None,
                "ReadonlyRootfs": role == "bot",
                "AutoRemove": False,
            },
            "State": {
                "Running": running,
                "Status": "running" if running else "created",
                "ExitCode": 0,
                "StartedAt": stamp,
                "FinishedAt": stamp,
                "OOMKilled": False,
                "Paused": False,
                "Restarting": False,
                "Dead": False,
            },
        }
        return cid

    def fake(self, command: list[str], **options: Any) -> subprocess.CompletedProcess[str]:
        assert not options.get("shell") and options["timeout"] > 0
        if command[0] == "/usr/bin/head":
            self.head_user = options["user"]
            assert options["group"] == 10002 and options["extra_groups"] == []
            return subprocess.CompletedProcess(command, int(self.issue == "geo"), "", "")
        assert "docker" in command[0] and TOKEN not in " ".join(command)
        assert not any("TELEGRAM_BOT_TOKEN=" in item for item in command)
        assert "PUBLIC_AFTER_WATCHER" not in options["env"]
        assert "PUBLIC_AFTER_WATCHER" not in command
        assert "unix:///var/run/docker.sock" in command
        args = command[command.index("--config") + 2 :]
        self.calls.append(args)
        result: Any = ""

        def reply(data: Any) -> str:
            return json.dumps([data])

        if args[:2] == ["image", "inspect"]:
            role = "bot" if args[2] in {OLD["bot"], NEW["bot"]} else "watcher"
            result = reply(
                {
                    "Id": args[2],
                    "Os": "linux",
                    "Architecture": "amd64",
                    "Config": {
                        "Volumes": {"/data": {}},
                        "Entrypoint": [ENTRY[role]],
                        "Cmd": None,
                        "Env": [],
                    },
                }
            )
        elif args[:2] == ["network", "inspect"]:
            result = reply(
                {
                    "Name": "drova-rust",
                    "Driver": "bridge",
                    "Internal": False,
                    "Containers": {
                        k: {"Name": v["Name"][1:]}
                        for k, v in self.containers.items()
                        if v["State"]["Running"]
                    },
                }
            )
        elif args[:2] == ["container", "ls"]:
            assert "--all" in args and "--filter" in args
            result = "unexpected" if self.issue == "ambiguous-create" else ""
        elif args[0] == "inspect":
            result = reply(self.info(args[1]))
        elif args[0] == "stop":
            data = self.info(args[-1])
            role = data["Config"]["Labels"]["ru.drova.release.role"]
            data["State"].update(
                Running=False, Status="exited", ExitCode=137 if self.issue == "kill" else 0
            )
            if self.issue != "marker":
                self.mark(role, True, uncertain=self.issue == "uncertain")
        elif args[0] == "create":
            role = args[args.index("--label") + 1].split("=")[1]
            if role == "watcher" and self.issue in {"create", "ambiguous-create"}:
                return subprocess.CompletedProcess(command, 1, "", TOKEN)
            name = args[args.index("--name") + 1]
            env = {
                args[i + 1]: options["env"][args[i + 1]]
                for i, key in enumerate(args)
                if key == "--env"
            }
            assert (
                env["STEAM_WATCHER_TOKEN"] == TOKEN
                and env["RUST_RELEASE_STATE_FILE"] == "/data/release.json"
            )
            assert ("BOT_SECRET_KEY" in env) == (role == "bot")
            assert args.count("--mount") == (3 if role == "bot" else 1)
            assert all(x in args for x in ("--init", "--pull", "never", "--cap-drop", "ALL"))
            result = self.create(name, role, args[-1], env)
        elif args[0] == "rm":
            assert len(args) == 2 and not self.info(args[1])["State"]["Running"]
            del self.containers[args[1]]
        elif args[0] == "rename":
            self.info(args[1])["Name"] = "/" + args[2]
        elif args[0] == "start":
            if self.issue == "start":
                raise subprocess.TimeoutExpired(command, timeout=10)
            data = self.info(args[1])
            role = data["Config"]["Labels"]["ru.drova.release.role"]
            data["State"].update(
                Running=True, Status="running", StartedAt=datetime.now(UTC).isoformat()
            )
            self.mark(role)
        else:
            pytest.fail("unexpected Docker operation")
        return subprocess.CompletedProcess(command, 0, result, "")


@pytest.fixture
def host(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Host:
    model = Host(tmp_path.resolve())
    monkeypatch.setattr(rt, "_owned", lambda path, uid: True)
    monkeypatch.setattr(rt.subprocess, "run", model.fake)
    monkeypatch.setattr(rt, "READY_WAIT", 0.0)
    # Bootstrap the fixture through the adapter's own environment generator.
    cfg = rt.Runtime(model.root)._settings()
    for role in UID:
        model.create(NAMES[role], role, OLD[role], cfg[role], True)
    return model


def test_full_transition_then_return_to_previous_ids(host: Host) -> None:
    runtime = rt.Runtime(host.root)
    for old, new in ((OLD, NEW), (NEW, OLD)):
        runtime.verify(old)
        runtime.verify(new)
        runtime.ready(old)
        runtime.stop(old)
        runtime.start(new)
        runtime.ready(new)
        assert all(host.info(NAMES[k])["Image"] == new[k] for k in UID)
    assert host.head_user == 10002
    assert len(host.containers) == 2
    assert [a[0] for a in host.calls].count("start") == 4


def _watcher_settings(host: Host, providers: str, pin: str | None = None) -> None:
    config = f"STEAM_WATCHER_TOKEN={TOKEN}\nUPDATE_PROVIDERS={providers}\n"
    if pin is not None:
        config += f"PUBLIC_AFTER_WATCHER={pin}\n"
    (host.root / "watcher.env").write_text(config)


def _replace_providers(host: Host, providers: str) -> None:
    env = host.info(NAMES["watcher"])["Config"]["Env"]
    index = next(i for i, setting in enumerate(env) if setting.startswith("UPDATE_PROVIDERS="))
    env[index] = "UPDATE_PROVIDERS=" + providers


@pytest.mark.parametrize(
    ("providers", "pin", "next_providers"),
    [
        ("wuwa,steam,bsg", OLD["watcher"], "wuwa,steam,bsg,public"),
        ("steam,public", None, "steam,public"),
        ("steam", None, "steam"),
    ],
)
def test_public_provider_handoff_and_rollback(
    host: Host, providers: str, pin: str | None, next_providers: str
) -> None:
    _watcher_settings(host, providers, pin)
    _replace_providers(host, providers)
    runtime = rt.Runtime(host.root)
    for old, new, expected in ((OLD, NEW, next_providers), (NEW, OLD, providers)):
        runtime.verify(old)
        runtime.verify(new)
        runtime.ready(old)
        runtime.stop(old)
        runtime.start(new)
        runtime.ready(new)
        env = host.info(NAMES["watcher"])["Config"]["Env"]
        assert f"UPDATE_PROVIDERS={expected}" in env
        assert all(not value.startswith("PUBLIC_AFTER_WATCHER=") for value in env)


@pytest.mark.parametrize(
    ("providers", "pin"),
    [
        ("steam,public", OLD["watcher"]),
        ("steam", ""),
        ("steam", "sha256:" + "A" * 64),
        ("steam", "sha256:" + "a" * 63),
        ("steam", "a" * 64),
        ("steam", OLD["watcher"] + "0"),
        ("steam", OLD["watcher"] + "\nPUBLIC_AFTER_WATCHER=" + NEW["watcher"]),
    ],
)
def test_invalid_public_provider_handoff_stops_before_docker(
    host: Host, providers: str, pin: str
) -> None:
    _watcher_settings(host, providers, pin)
    with pytest.raises(rt.Blocked):
        rt.Runtime(host.root).verify(NEW)
    assert not host.calls


def test_public_provider_must_match_each_running_image(host: Host) -> None:
    _watcher_settings(host, "steam", OLD["watcher"])
    runtime = rt.Runtime(host.root)
    _replace_providers(host, "steam,public")
    with pytest.raises(rt.Blocked, match="environment"):
        runtime.stop(OLD)
    assert not any(a[0] == "stop" for a in host.calls)
    _replace_providers(host, "steam")
    runtime.stop(OLD)
    runtime.start(NEW)
    _replace_providers(host, "steam")
    with pytest.raises(rt.Blocked, match="environment"):
        runtime.ready(NEW)


def test_public_provider_follows_watcher_even_if_only_bot_changes(host: Host) -> None:
    _watcher_settings(host, "steam", OLD["watcher"])
    runtime = rt.Runtime(host.root)
    bot_only = {**OLD, "bot": NEW["bot"]}
    later = {**NEW, "watcher": "sha256:" + "f" * 64}
    for old, new in ((OLD, bot_only), (bot_only, NEW), (NEW, later), (later, NEW)):
        runtime.stop(old)
        runtime.start(new)
        runtime.ready(new)
        expected = "steam" if new == bot_only else "steam,public"
        assert f"UPDATE_PROVIDERS={expected}" in host.info(NAMES["watcher"])["Config"]["Env"]


def test_public_pin_is_part_of_configuration_even_if_effective_env_is_unchanged(host: Host) -> None:
    _watcher_settings(host, "steam", OLD["watcher"])
    runtime = rt.Runtime(host.root)
    runtime.stop(OLD)
    _watcher_settings(host, "steam")
    with pytest.raises(rt.Blocked, match="configuration-changed"):
        runtime.start(NEW)
    assert not any(a[0] in ("create", "start", "rm") for a in host.calls)


def test_public_provider_failed_stage_can_restart_predecessor_unchanged(host: Host) -> None:
    _watcher_settings(host, "steam", OLD["watcher"])
    runtime = rt.Runtime(host.root)
    runtime.stop(OLD)
    host.issue = "create"
    with pytest.raises(rt.NeverStarted):
        runtime.start(NEW)
    host.issue = ""
    runtime.start(OLD)
    runtime.ready(OLD)
    assert "UPDATE_PROVIDERS=steam" in host.info(NAMES["watcher"])["Config"]["Env"]


@pytest.mark.parametrize("issue", ["kill", "marker", "uncertain"])
def test_failed_stop_never_allows_start(host: Host, issue: str) -> None:
    runtime = rt.Runtime(host.root)
    runtime.verify(NEW)
    host.issue = issue
    with pytest.raises(rt.Blocked):
        runtime.stop(OLD)
    with pytest.raises(rt.Blocked):
        runtime.start(NEW)
    assert not any(a[0] == "start" for a in host.calls)


def test_wrong_ids_labels_mounts_or_extras_leave_everything_untouched(host: Host) -> None:
    runtime = rt.Runtime(host.root)
    for key, bad in [("Image", NEW["bot"]), ("Mounts", []), ("RestartCount", 1)]:
        obj = host.info(NAMES["bot"])
        saved = obj[key]
        obj[key] = bad
        with pytest.raises(rt.Blocked):
            runtime.stop(OLD)
        obj[key] = saved
    host.info(NAMES["watcher"])["Config"]["Labels"] = {}
    with pytest.raises(rt.Blocked):
        runtime.stop(OLD)
    assert not any(a[0] in ("stop", "start", "rm") for a in host.calls)


def test_no_start_without_proven_stop_or_after_replacement(host: Host) -> None:
    runtime = rt.Runtime(host.root)
    runtime.verify(NEW)
    with pytest.raises(rt.Blocked):
        runtime.start(NEW)
    runtime.stop(OLD)
    host.info(NAMES["bot"])["Id"] = "f" * 64
    with pytest.raises(rt.Blocked):
        runtime.start(NEW)
    assert not any(a[0] in ("create", "start", "rm") for a in host.calls)


def test_preparation_fails_before_first_start(host: Host) -> None:
    runtime = rt.Runtime(host.root)
    runtime.verify(OLD)
    runtime.verify(NEW)
    runtime.stop(OLD)
    host.issue = "create"
    with pytest.raises(rt.NeverStarted) as exc:
        runtime.start(NEW)
    assert TOKEN not in str(exc.value)
    assert not any(a[0] == "start" for a in host.calls)
    host.issue = ""
    runtime.start(OLD)
    runtime.ready(OLD)


def test_timeout_after_attempt_cannot_be_retried(host: Host) -> None:
    runtime = rt.Runtime(host.root)
    runtime.verify(NEW)
    runtime.stop(OLD)
    host.issue = "start"
    with pytest.raises(rt.Blocked) as exc:
        runtime.start(NEW)
    assert not isinstance(exc.value, rt.NeverStarted)
    host.issue = ""
    with pytest.raises(rt.Blocked):
        runtime.start(NEW)
    assert [a[0] for a in host.calls].count("start") == 1


@pytest.mark.parametrize(
    "patch",
    [
        {"updated_at": 1},
        {"updated_at": 2**50},
        {"uncertain": True},
        {"ready": False},
        {"reason": "starting"},
        {"drained": True},
        {"offset_at": -1},
        {"version": True},
    ],
)
def test_unready_bot(host: Host, patch: dict[str, Any]) -> None:
    host.mark("bot", **patch)
    with pytest.raises(rt.Blocked):
        rt.Runtime(host.root).ready(OLD)


def test_geo_and_config_guard(host: Host) -> None:
    runtime = rt.Runtime(host.root)
    host.issue = "geo"
    with pytest.raises(rt.Blocked):
        runtime.verify(NEW)
    host.issue = ""
    runtime.verify(OLD)
    (host.root / "bot.env").write_text("HTTP_PROXY=not-allowed\n")
    with pytest.raises(rt.Blocked):
        runtime.verify(NEW)
    assert not any(a[0] in ("stop", "start", "rm") for a in host.calls)


def test_unconfirmed_creation_is_not_assumed_safe(host: Host) -> None:
    runtime = rt.Runtime(host.root)
    runtime.stop(OLD)
    host.issue = "ambiguous-create"
    with pytest.raises(rt.Blocked) as exc:
        runtime.start(NEW)
    assert not isinstance(exc.value, rt.NeverStarted)
    assert not any(a[0] == "start" for a in host.calls)


def test_refuse_foreign_network_or_missing_watcher_dns(host: Host) -> None:
    runtime = rt.Runtime(host.root)
    watcher = host.info(NAMES["watcher"])
    networks = watcher["NetworkSettings"]["Networks"]
    networks["shared"] = {}
    with pytest.raises(rt.Blocked):
        runtime.stop(OLD)
    del networks["shared"]
    networks["drova-rust"]["Aliases"] = []
    with pytest.raises(rt.Blocked):
        runtime.ready(OLD)
    assert not any(a[0] == "stop" for a in host.calls)


def test_stopped_marker_may_not_change_while_backing_up(host: Host) -> None:
    runtime = rt.Runtime(host.root)
    runtime.stop(OLD)
    host.mark("bot", True, next_offset=123)
    with pytest.raises(rt.Blocked):
        runtime.start(NEW)
    assert not any(a[0] in ("start", "rm", "create") for a in host.calls)


@pytest.mark.parametrize(
    "line",
    [
        "#comment",
        "TZ='UTC'",
        "TZ=contains whitespace",
        "TELEGRAM_BOT_TOKEN=duplicate",
        "DROVA_BASE_URL=https://untrusted.invalid",
        "EPIC_CLIENT_SECRET=wrong-role",
        "PUBLIC_AFTER_WATCHER=" + OLD["watcher"],
    ],
)
def test_isolated_credentials(host: Host, line: str) -> None:
    with (host.root / "bot.env").open("a") as out:
        out.write(line + "\n")
    with pytest.raises(rt.Blocked):
        rt.Runtime(host.root).verify(OLD)
    assert not host.calls
