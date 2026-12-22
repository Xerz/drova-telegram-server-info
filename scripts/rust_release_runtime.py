"""Privileged host adapter for a previously enrolled, single Rust release pair."""

from __future__ import annotations

import hashlib
import json
import os
import re
import stat
import subprocess
import tempfile
import time
from datetime import datetime
from pathlib import Path
from typing import Any
from uuid import uuid4

UID = {"bot": 10002, "watcher": 10001}
NAME = {"bot": "drova-rust-bot", "watcher": "drova-rust-watcher"}
ENTRY = {"bot": "drova-telegram-rust", "watcher": "/usr/local/bin/steam-watcher-rust"}
DATABASE = {"bot": "drova_bot.rust.sqlite3", "watcher": "steam_watcher.sqlite3"}
NETWORK = "drova-rust"
LABEL = "ru.drova.release.role"
GEO = ("GeoLite2-City.mmdb", "GeoLite2-ASN.mmdb")
READY_WAIT = 180.0
IMAGE_ID = re.compile(r"sha256:[0-9a-f]{64}")
REQUIRED = {
    "bot": {"TELEGRAM_BOT_TOKEN", "BOT_SECRET_KEY", "STEAM_WATCHER_TOKEN", "GAME_UPDATES_ENABLED"},
    "watcher": {"STEAM_WATCHER_TOKEN", "UPDATE_PROVIDERS"},
}
OPTIONAL = {
    "bot": {"TZ"},
    "watcher": {
        "EPIC_CLIENT_ID",
        "EPIC_CLIENT_SECRET",
        "STEAM_POLL_SECONDS",
        "STEAM_CATALOG_SECONDS",
        "PUBLIC_AFTER_WATCHER",
    },
}
PROVIDERS = {
    "steam",
    "hoyo",
    "wuwa",
    "endfield",
    "battlenet",
    "bsg",
    "epic",
    "wargaming",
    "lesta",
    "nte",
    "public",
}
BASE_ENV = {"LANG", "LC_ALL", "PATH", "HOME", "TZ"}


class Blocked(Exception):
    """No secrets, Docker inspect responses or local paths in diagnostics."""


class _CreateRejected(Blocked):
    """Docker returned a nonzero exit status for create."""


class NeverStarted(Blocked):
    """Both prior containers remain stopped and no candidate start was attempted."""


def _require(ok: object, category: str) -> None:
    if not ok:
        raise Blocked(category)


def _owned(path: Path, uid: int) -> bool:
    return os.geteuid() == 0 and path.lstat().st_uid == uid


def _file(path: Path, uid: int, *, directory: bool = False, public: bool = False) -> os.stat_result:
    try:
        info = path.lstat()
        mode = info.st_mode
        _require(_owned(path, uid) and not mode & (0o022 if public else 0o077), "file-permission")
        if directory:
            _require(stat.S_ISDIR(mode) and (mode & 0o700) == 0o700, "directory")
        else:
            _require(stat.S_ISREG(mode) and info.st_nlink == 1 and info.st_size > 0, "file")
        return info
    except OSError:
        raise Blocked("file") from None


def _read(path: Path, uid: int, limit: int = 4096) -> bytes:
    _require(_file(path, uid).st_size <= limit, "file-size")
    try:
        with os.fdopen(os.open(path, os.O_NOFOLLOW | os.O_NONBLOCK | os.O_RDONLY), "rb") as f:
            value = f.read(limit + 1)
            _require(len(value) <= limit, "file-size")
            return value
    except OSError:
        raise Blocked("file") from None


def _env(path: Path, role: str) -> dict[str, str]:
    result = {}
    try:
        text = _read(path, 0, 16384).decode("ascii")
    except UnicodeError:
        raise Blocked("env") from None
    for line in text.removesuffix("\n").split("\n"):
        key, sep, value = line.partition("=")
        _require(
            sep
            and key in REQUIRED[role] | OPTIONAL[role]
            and key not in result
            and value
            and not any(ch in "\"'#`" or ord(ch) <= 32 or ord(ch) == 127 for ch in value),
            "env",
        )
        result[key] = value
    _require(REQUIRED[role] <= result.keys(), "env")
    return result


def _one(raw: str) -> dict[str, Any]:
    try:
        data = json.loads(raw)
    except ValueError:
        raise Blocked("inspect") from None
    if not isinstance(data, list) or len(data) != 1 or not isinstance(data[0], dict):
        raise Blocked("inspect")
    return data[0]


def _marker(path: Path, role: str, since: int, *, drained: bool) -> bool:
    try:
        data = json.loads(_read(path, UID[role]))
        expected = {"version", "ready", "drained", "uncertain", "updated_at", "reason"}
        if role == "bot":
            expected |= {"next_offset", "offset_at"}
            offset, stamp = data["next_offset"], data["offset_at"]
            _require(
                type(offset) is int
                and type(stamp) is int
                and 0 <= offset < 2**63
                and 0 <= stamp <= data["updated_at"]
                and (offset == 0) == (stamp == 0),
                "offset",
            )
        updated = data["updated_at"]
        now = int(time.time())
        _require(
            data.keys() == expected
            and type(data["version"]) is int
            and data["version"] == 1
            and type(updated) is int
            and updated <= now,
            "marker",
        )
        fresh = updated >= since and now - updated <= (65 if role == "bot" else 15)
        reason = data["reason"]
        if drained:
            return (
                fresh
                and reason == "drained"
                and data["drained"] is True
                and data["ready"] is False
                and data["uncertain"] is False
            )
        _require(reason not in ("external_uncertain", "interrupted", "storage_error"), "uncertain")
        accepted = {"polling"} if role == "bot" else {"ok", "partial"}
        return (
            fresh
            and reason in accepted
            and data["drained"] is False
            and data["ready"] is True
            and data["uncertain"] is False
        )
    except (ValueError, TypeError, KeyError, AttributeError):
        raise Blocked("marker") from None


class Runtime:
    def __init__(self, root: Path):
        self.root = root
        self._fingerprint: str | None = None
        self._stopped: tuple[dict[str, str], dict[str, str], dict[str, bytes]] | None = None
        self._active: dict[str, str] | None = None

    def _call(self, *args: str, env: dict[str, str] | None = None) -> str:
        try:
            with tempfile.TemporaryDirectory(prefix="drova-cli-") as config:
                result = subprocess.run(
                    [
                        "/usr/bin/docker",
                        "--host",
                        "unix:///var/run/docker.sock",
                        "--config",
                        config,
                        *args,
                    ],
                    env={"PATH": "/usr/bin:/bin", **(env or {})},
                    text=True,
                    capture_output=True,
                    stdin=subprocess.DEVNULL,
                    timeout=120 if args[0] == "stop" else 30,
                )
            if args[0] == "create" and result.returncode:
                raise _CreateRejected("docker-create")
            _require(result.returncode == 0, "docker-" + args[0])
            return result.stdout.strip()
        except (OSError, subprocess.SubprocessError, UnicodeError):
            raise Blocked("docker-" + args[0]) from None

    def _settings(self, watcher_image: str | None = None) -> dict[str, dict[str, str]]:
        root = self.root
        _require(
            root.is_absolute()
            and root.resolve() == root
            and not any(ch in str(root) for ch in ',\n\r"'),
            "root",
        )
        _file(root, 0, directory=True)
        env = {role: _env(root / f"{role}.env", role) for role in UID}
        bot, watcher = env["bot"], env["watcher"]
        _require(
            bot["STEAM_WATCHER_TOKEN"] == watcher["STEAM_WATCHER_TOKEN"]
            and bot["GAME_UPDATES_ENABLED"] in ("true", "false")
            and re.fullmatch(r"[A-Za-z0-9_-]{43}=", bot["BOT_SECRET_KEY"])
            and re.fullmatch(r"[0-9]+:[A-Za-z0-9_-]+", bot["TELEGRAM_BOT_TOKEN"]),
            "configuration",
        )
        providers = set(watcher["UPDATE_PROVIDERS"].split(","))
        predecessor = watcher.get("PUBLIC_AFTER_WATCHER")
        if predecessor is not None:
            _require(
                IMAGE_ID.fullmatch(predecessor)
                and isinstance(watcher_image, str)
                and IMAGE_ID.fullmatch(watcher_image)
                and "public" not in providers,
                "provider-handoff",
            )
        _require(
            providers <= PROVIDERS
            and all(
                (key in watcher) == ("epic" in providers)
                for key in ("EPIC_CLIENT_ID", "EPIC_CLIENT_SECRET")
            ),
            "provider",
        )
        for key in ("STEAM_POLL_SECONDS", "STEAM_CATALOG_SECONDS"):
            if key in watcher:
                _require(re.fullmatch(r"[1-9][0-9]{0,5}", watcher[key]), "interval")
        bot.update(
            RUST_BOT_REQUIRE_MIGRATED="1",
            RUST_BOT_DB="/data/" + DATABASE["bot"],
            STEAM_WATCHER_URL="http://steam-watcher:8080",
            GEOLITE_CITY_DB="/geoip/" + GEO[0],
            GEOLITE_ASN_DB="/geoip/" + GEO[1],
        )
        watcher.update(
            RUST_WATCHER_REQUIRE_PREPARED="1",
            STEAM_DATABASE_URL="sqlite+aiosqlite:////data/" + DATABASE["watcher"],
        )
        signature = hashlib.sha256()
        for role, uid in UID.items():
            env[role]["RUST_RELEASE_STATE_FILE"] = "/data/release.json"
            directory = root / f"{role}-data"
            _file(directory, uid, directory=True)
            file = _file(directory / DATABASE[role], uid)
            _require(file.st_mode & 0o600 == 0o600, "database-permission")
            signature.update(str((file.st_dev, file.st_ino)).encode())
        _file(root / "geoip", 0, public=True, directory=True)
        for name in GEO:
            info = _file(root / "geoip" / name, 0, public=True)
            signature.update(
                str((info.st_dev, info.st_ino, info.st_size, info.st_ctime_ns)).encode()
            )
        signature.update(json.dumps(env, sort_keys=True).encode())
        _require(self._fingerprint in (None, signature.hexdigest()), "configuration-changed")
        self._fingerprint = signature.hexdigest()
        # Pin the complete host configuration above. Only the derived provider
        # list belongs in Docker, including on a return to the exact old image.
        if predecessor is not None:
            del watcher["PUBLIC_AFTER_WATCHER"]
            if watcher_image != predecessor:
                watcher["UPDATE_PROVIDERS"] += ",public"
        return env

    def _network(self) -> None:
        info = _one(self._call("network", "inspect", NETWORK))
        members = info.get("Containers")
        _require(
            info.get("Name") == NETWORK
            and info.get("Driver") == "bridge"
            and info.get("Internal") is False
            and isinstance(members, dict)
            and len(members) <= 2
            and all(member.get("Name") in NAME.values() for member in members.values()),
            "network",
        )

    def verify(self, images: dict[str, str]) -> None:
        _require(
            images.keys() == UID.keys()
            and len(set(images.values())) == 2
            and all(IMAGE_ID.fullmatch(value) for value in images.values()),
            "image",
        )
        self._settings(images["watcher"])
        self._network()
        for role, image in images.items():
            info = _one(self._call("image", "inspect", image))
            config = info.get("Config") or {}
            _require(
                info.get("Id") == image
                and info.get("Architecture") == "amd64"
                and info.get("Os") == "linux"
                and config.get("Entrypoint") == [ENTRY[role]]
                and not config.get("Cmd")
                and set(config.get("Volumes") or {}) <= {"/data"}
                and all(v.partition("=")[0] in BASE_ENV for v in config.get("Env") or []),
                "image",
            )
        try:
            result = subprocess.run(
                ["/usr/bin/head", "-c", "1", *GEO],
                cwd=self.root / "geoip",
                user=UID["bot"],
                group=UID["bot"],
                extra_groups=[],
                timeout=5,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                env={},
            )
            _require(result.returncode == 0, "geoip")
        except (OSError, subprocess.SubprocessError):
            raise Blocked("geoip") from None

    def _mounts(self, role: str) -> dict[str, tuple[str, bool]]:
        result = {"/data": (str(self.root / f"{role}-data"), True)}
        if role == "bot":
            result.update(
                {"/geoip/" + name: (str(self.root / "geoip" / name), False) for name in GEO}
            )
        return result

    def _inspect(
        self,
        role: str,
        image: str,
        env: dict[str, str],
        status: str,
        *,
        name: str | None = None,
        expected: str | None = None,
    ) -> dict[str, Any]:
        name = name or NAME[role]
        data = _one(self._call("inspect", name))
        try:
            cid, host, config, state = data["Id"], data["HostConfig"], data["Config"], data["State"]
            _require(
                re.fullmatch("[0-9a-f]{64}", cid)
                and expected in (None, cid)
                and data["Name"] == "/" + name
                and data["Image"] == image == config["Image"]
                and config["Labels"][LABEL] == role
                and config["User"] == f"{UID[role]}:{UID[role]}"
                and config["Entrypoint"] == [ENTRY[role]]
                and not config["Cmd"],
                "identity",
            )
            _require(
                host["NetworkMode"] == NETWORK
                and host["RestartPolicy"]["Name"] == "no"
                and host["Privileged"] is False
                and not host["CapAdd"]
                and host["CapDrop"] == ["ALL"]
                and host["Init"] is True
                and not host["PortBindings"]
                and not host["AutoRemove"]
                and host["ReadonlyRootfs"] is (role == "bot")
                and host["SecurityOpt"] in (["no-new-privileges"], ["no-new-privileges:true"]),
                "isolation",
            )
            if status == "running":
                networks = data["NetworkSettings"]["Networks"]
                _require(
                    set(networks) == {NETWORK}
                    and (
                        role != "watcher"
                        or "steam-watcher" in (networks[NETWORK].get("Aliases") or [])
                    ),
                    "network",
                )
            actual = {
                m["Destination"]: (m["Source"], m["RW"])
                for m in data["Mounts"]
                if m["Type"] == "bind"
            }
            _require(len(data["Mounts"]) == len(actual) and actual == self._mounts(role), "mounts")
            values = dict(item.split("=", 1) for item in config["Env"])
            _require(
                len(values) == len(config["Env"])
                and values.keys() - env.keys() <= BASE_ENV
                and all(values.get(k) == v for k, v in env.items()),
                "environment",
            )
            _require(
                state["Status"] == status
                and state["Running"] is (status == "running")
                and not any(state[k] for k in ("Paused", "Restarting", "OOMKilled", "Dead"))
                and data["RestartCount"] == 0
                and state["ExitCode"] == 0,
                "container-state",
            )
        except (KeyError, ValueError, TypeError, AttributeError):
            raise Blocked("inspect") from None
        return data

    def _pair(
        self, images: dict[str, str], status: str, expected: dict[str, str] | None = None
    ) -> dict[str, dict[str, Any]]:
        _require(images.keys() == UID.keys(), "images")
        env = self._settings(images["watcher"])
        pair = {
            role: self._inspect(
                role, images[role], env[role], status, expected=expected[role] if expected else None
            )
            for role in UID
        }
        _require(pair["bot"]["Id"] != pair["watcher"]["Id"], "identity")
        return pair

    def _path(self, role: str) -> Path:
        return self.root / f"{role}-data/release.json"

    def stop(self, images: dict[str, str]) -> None:
        _require(self._stopped is None, "already-stopped")
        self._network()
        pair = self._pair(images, "running", self._active)
        ids = {k: v["Id"] for k, v in pair.items()}
        before = {r: _read(self._path(r), UID[r]) for r in UID}
        since = int(time.time())
        for role in ("bot", "watcher"):
            self._call("stop", "--time", "95" if role == "bot" else "35", ids[role])
        self._pair(images, "exited", ids)
        markers = {}
        for role, uid in UID.items():
            markers[role] = _read(self._path(role), uid)
            _require(
                markers[role] != before[role]
                and _marker(self._path(role), role, since, drained=True),
                "drain",
            )
        self._stopped = (images.copy(), ids, markers)
        self._active = None

    def _create(self, role: str, image: str, env: dict[str, str], name: str) -> str:
        args = [
            "create",
            "--name",
            name,
            "--label",
            f"{LABEL}={role}",
            "--pull",
            "never",
            "--restart",
            "no",
            "--init",
            "--network",
            NETWORK,
            "--user",
            f"{UID[role]}:{UID[role]}",
            "--security-opt",
            "no-new-privileges",
            "--cap-drop",
            "ALL",
            "--ulimit",
            "core=0",
        ]
        if role == "bot":
            args.append("--read-only")
        else:
            args.extend(["--network-alias", "steam-watcher"])
        for target, (source, writable) in self._mounts(role).items():
            args.extend(
                [
                    "--mount",
                    f"type=bind,source={source},target={target}"
                    + ("" if writable else ",readonly"),
                ]
            )
        for key in env:
            args.extend(["--env", key])
        cid = self._call(*args, image, env=env)
        _require(re.fullmatch("[0-9a-f]{64}", cid), "container-id")
        return cid

    def start(self, images: dict[str, str]) -> None:
        if self._stopped is None:
            raise Blocked("unconfirmed-stop")
        old, ids, markers = self._stopped
        self._pair(old, "exited", ids)
        _require(
            all(_read(self._path(k), uid) == markers[k] for k, uid in UID.items()), "marker-changed"
        )
        self.verify(images)
        if images != old:
            env = self._settings(images["watcher"])
            created: dict[str, tuple[str, str]] = {}
            # Consume the one-shot handoff before the first ambiguous Docker command.
            proof = self._stopped
            self._stopped = None
            for role in UID:
                name = NAME[role] + "-staged-" + uuid4().hex
                try:
                    cid = self._create(role, images[role], env[role], name)
                except _CreateRejected:
                    # Even a nonzero exit can leave a created container. Never guess.
                    found = self._call(
                        "container",
                        "ls",
                        "--all",
                        "--filter",
                        f"name=^/{name}$",
                        "--no-trunc",
                        "--format",
                        "{{.ID}}",
                    )
                    _require(not found, "creation-uncertain")
                    for previous, (staged, owned) in created.items():
                        self._inspect(
                            previous,
                            images[previous],
                            env[previous],
                            "created",
                            name=staged,
                            expected=owned,
                        )
                        self._call("rm", owned)
                    self._pair(old, "exited", ids)
                    self._stopped = proof
                    raise NeverStarted("prepare") from None
                self._inspect(role, images[role], env[role], "created", name=name, expected=cid)
                created[role] = (name, cid)
            self._pair(old, "exited", ids)
            for role in UID:
                self._call("rm", ids[role])
                self._call("rename", created[role][1], NAME[role])
            ids = {role: created[role][1] for role in UID}
            self._pair(images, "created", ids)
        self._stopped = None
        self._active = ids
        for role in ("watcher", "bot"):
            self._call("start", ids[role])

    def ready(self, images: dict[str, str]) -> None:
        self._network()
        deadline = time.monotonic() + READY_WAIT
        while True:
            pair = self._pair(images, "running", self._active)
            self._active = {k: v["Id"] for k, v in pair.items()}
            try:
                starts = {
                    k: int(datetime.fromisoformat(v["State"]["StartedAt"]).timestamp())
                    for k, v in pair.items()
                }
            except (TypeError, ValueError, KeyError):
                raise Blocked("started-at") from None
            if all(_marker(self._path(r), r, starts[r], drained=False) for r in UID):
                return
            _require(time.monotonic() < deadline, "readiness-timeout")
            time.sleep(2)
