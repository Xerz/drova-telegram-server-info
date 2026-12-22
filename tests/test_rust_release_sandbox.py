"""Synthetic release rehearsal. Real Docker is explicitly opt-in on a trusted Linux host."""

from __future__ import annotations

import json
import os
import socket
import sqlite3
import subprocess
import threading
import time
from contextlib import closing
from http.client import HTTPConnection
from pathlib import Path

import pytest
from cryptography.fernet import Fernet

from scripts import rust_release_db as db
from scripts import rust_release_fakes as fakes
from scripts import rust_release_sandbox as sandbox
from scripts.rehearsal_fixtures import seeded_pair

IDS = ("sha256:" + "a" * 64, "sha256:" + "b" * 64, "sha256:" + "c" * 64)
PROVIDERS = "steam,hoyo,wuwa,endfield,battlenet,bsg,epic,wargaming,lesta,nte,public"
ROOT = Path(__file__).resolve().parents[1]
BINARY = {
    IDS[0]: ROOT / "rust-bot/target/debug/drova-telegram-rust",
    IDS[1]: ROOT / "rust-watcher/target/debug/steam-watcher-rust",
}


def test_fakes_do_not_accept_sends_or_return_real_data() -> None:
    with fakes.Server(("127.0.0.1", 0), fakes.Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()

        def request(method: str, url: str, status: int) -> dict[str, object]:
            with closing(HTTPConnection("127.0.0.1", server.server_port, timeout=2)) as conn:
                conn.request(method, url, b"{}" if method == "POST" else None)
                response = conn.getresponse()
                assert response.status == status
                data: dict[str, object] = json.loads(response.read())
                return data

        try:
            for action in ["getMe", "setMyCommands", "getUpdates"]:
                body = request("POST", f"/bot123:fixture-only/{action}", 200)
                assert body["ok"] is True
            assert body["result"] == []
            for path in [
                "/product-manager/product/listfull2",
                "/v2/events",
                "/session-manager/sessions",
            ]:
                request("GET", path + "?s=redacted", 503)
            request("POST", "/bot123:fixture-only/sendMessage", 403)
            request("PATCH", "/unexpected", 403)
            result = request("GET", "/proof", 200)
            assert result["blocked"] == 2
            assert result["catalog"] == result["getUpdates"] == 1
            assert "redacted" not in json.dumps(result)
        finally:
            server.shutdown()
            thread.join(2)


def test_marker_rejects_stale_unknown_or_unsafe(tmp_path: Path) -> None:
    marker = tmp_path / "state.json"
    clean = dict(
        version=1,
        ready=False,
        drained=True,
        uncertain=False,
        updated_at=int(time.time()),
        reason="drained",
    )
    marker.write_text(json.dumps(clean))
    assert sandbox.marker(marker, "drained", int(time.time()) - 1)
    changes: list[dict[str, object]] = [
        {"version": 2},
        {"updated_at": 1},
        {"ready": True},
        {"uncertain": True},
        {"drained": False},
        {"reason": "unknown"},
        {"updated_at": int(time.time()) + 60},
    ]
    for override in changes:
        marker.write_text(json.dumps(clean | override))
        with pytest.raises(sandbox.Blocked):
            sandbox.marker(marker, "drained", 1)
    link = tmp_path / "link"
    link.symlink_to(marker)
    with pytest.raises(sandbox.Blocked):
        sandbox.marker(link, "drained", 1)


def test_docker_hardening_and_cleanup(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    calls: list[tuple[str, ...]] = []
    fake_id = "1" * 64
    directory = tmp_path / "work"
    directory.mkdir()

    def fake(self: sandbox.Docker, *args: str, env: dict[str, str] | None = None) -> str:
        calls.append(args)
        assert "test-secret" not in " ".join(args)
        if args[0] == "create":
            assert env == {"BOT_SECRET_KEY": "test-secret"}
            return fake_id
        if args[0] == "inspect":
            return json.dumps(
                [
                    {
                        "Image": IDS[0],
                        "HostConfig": {"NetworkMode": "bridge"},
                        "Mounts": [],
                    }
                ]
            )
        assert args[0] == "rm"
        return ""

    monkeypatch.setattr(sandbox.Docker, "call", fake)
    with pytest.raises(sandbox.Blocked):
        with sandbox.Docker(tmp_path) as engine:
            engine.start(IDS[0], directory, 10002, {"BOT_SECRET_KEY": "test-secret"})
    assert [c[0] for c in calls] == ["create", "inspect", "rm"]
    create = calls[0]
    for flag in [
        "--read-only",
        "--cap-drop",
        "ALL",
        "--memory",
        "--pids-limit",
        "--cpus",
        "--security-opt",
        "no-new-privileges",
        "--pull",
        "never",
    ]:
        assert flag in create
    assert create[create.index("--network") + 1] == "none"
    assert "docker.sock" not in " ".join(create)


@pytest.mark.parametrize("existing", [{}, {"catalog": 1}, {"blocked": 1}])
def test_fresh_helper_required_before_first_catalog_request(
    tmp_path: Path, existing: dict[str, int]
) -> None:
    calls: list[str] = []

    class Engine(sandbox.Docker):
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
            if image == IDS[2]:
                return "sidecar"
            assert image == IDS[1]
            calls.append("watcher")
            raise sandbox.Blocked("test-stop")

        def call(self, *args: str, env: dict[str, str] | None = None) -> str:
            if args[0] == "stop":
                calls.append("cleanup")
                return ""
            assert args == ("exec", "sidecar", *sandbox.PROBE, "probe")
            calls.append("probe")
            return json.dumps(existing)

    with (
        Engine(tmp_path) as engine,
        pytest.raises(sandbox.Blocked, match="fixture-startup" if existing else "test-stop"),
    ):
        sandbox.run_pair(engine, tmp_path, *IDS, {}, "fixture", False)
    assert calls == (["probe", "cleanup"] if existing else ["probe", "watcher", "cleanup"])


def test_runner_two_rounds_and_rejects_wrong_image(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    prepared = tmp_path / "prepared"
    prepared.mkdir(mode=0o700)
    for name in ("bot.sqlite3", "watcher.sqlite3"):
        (prepared / name).write_bytes(b"synthetic database")
    (prepared / "bot-key.env").write_bytes(b"BOT_SECRET_KEY=" + Fernet.generate_key() + b"\n")
    (prepared / "bot-key.env").chmod(0o400)
    calls: list[str] = []

    def check(*args: object, after_start: bool = False, **kwargs: object) -> None:
        calls.append("after" if after_start else "compare")

    def round_(*args: object, **kwargs: object) -> None:
        calls.append("round")
        for path in args:
            if isinstance(path, Path) and path.is_dir():
                assert not (path / "bot-key.env").exists()
                assert not (path / "baseline.json").exists()

    monkeypatch.setattr(sandbox, "compare", check)
    monkeypatch.setattr(sandbox, "run_pair", round_)
    monkeypatch.setattr(sandbox, "offline", lambda *a, **kw: calls.append("offline"))
    monkeypatch.setattr(sandbox.Docker, "images", lambda *a: None)
    monkeypatch.setattr(os, "chown", lambda *args, **kw: None)
    monkeypatch.setattr(os, "geteuid", lambda: 0)
    sandbox.rehearse(prepared, "steam", *IDS)
    assert calls == ["compare", "compare", "offline", "compare", "round", "after", "round", "after"]
    with pytest.raises(sandbox.Blocked):
        sandbox.rehearse(prepared, "steam", "latest", *IDS[1:])
    assert calls[-1] == "after"


def prepared_pair(tmp_path: Path, providers: str) -> Path:
    key = Fernet.generate_key().decode()
    with seeded_pair(tmp_path, key, "pass" if providers == "steam" else "platforms") as (
        bot_db,
        watch_db,
    ):
        subprocess.run(
            [
                BINARY[IDS[0]],
                "--import-python",
                bot_db,
                tmp_path / "bot",
            ],
            env={"PATH": os.environ["PATH"], "BOT_SECRET_KEY": key},
            cwd=tmp_path,
            check=True,
            capture_output=True,
            timeout=20,
        )
        with (
            closing(sqlite3.connect(watch_db)) as src,
            closing(sqlite3.connect(tmp_path / "watcher")) as dst,
        ):
            src.backup(dst)
            if "public" in providers.split(","):
                public = db._registry()["public"]
                with dst:
                    for oid, row in public["entries"].items():
                        payload = dict(
                            id=oid,
                            provider="public",
                            title="Fixture",
                            channel=row["channel"],
                            kind=row["kind"],
                            external_id=row["external_id"],
                            related_games=row.get("games", []),
                            linked_objects=sorted(b for a, b in public["edges"] if a == oid),
                        )
                        dst.execute(
                            "INSERT INTO update_objects VALUES(?,'public',1,?)",
                            (oid, json.dumps(payload)),
                        )
    db.snapshot(
        tmp_path / "bot", tmp_path / "watcher", tmp_path / "sealed", tmp_path / "pin", providers
    )
    dest = tmp_path / "prepared"
    db.prepare(tmp_path / "sealed", tmp_path / "pin", providers, dest)
    return dest


@pytest.mark.skipif(not os.getenv("RUST_SANDBOX_TEST_IMAGES"), reason="explicit local Docker only")
def test_real_images(tmp_path: Path) -> None:
    bot, watcher, helper = os.environ["RUST_SANDBOX_TEST_IMAGES"].split(",")
    dest = prepared_pair(tmp_path, PROVIDERS)
    sandbox.rehearse(dest, PROVIDERS, bot, watcher, helper)
    db.compare(dest, PROVIDERS)


@pytest.mark.skipif(not all(p.exists() for p in BINARY.values()), reason="build both Rust binaries")
@pytest.mark.parametrize("legacy", [False, True])
def test_loopback_binaries_restart(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, legacy: bool
) -> None:
    """Same startup, drain and comparison, with no Docker and Steam-only fake traffic."""
    dest = prepared_pair(tmp_path, "steam")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        watch_port = sock.getsockname()[1]
    with fakes.Server(("127.0.0.1", 0), fakes.Handler) as http:
        thread = threading.Thread(target=http.serve_forever, daemon=True)
        thread.start()
        monkeypatch.setattr(sandbox, "ORIGIN", f"http://127.0.0.1:{http.server_port}")
        monkeypatch.setattr(os, "chown", lambda *a, **kw: None)
        monkeypatch.setattr(os, "geteuid", lambda: 0)
        children: dict[str, subprocess.Popen[bytes]] = {}

        class Local(sandbox.Docker):
            def images(self, bot: str, watcher: str, helper: str) -> None:
                assert (bot, watcher, helper) == IDS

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
                if image == IDS[2]:
                    http.calls.clear()
                    assert network == "none" and readonly
                    return "sidecar"
                assert network == ("none" if command else "container:sidecar")
                if not command:
                    assert ("RUST_RELEASE_STATE_FILE" in env) != legacy
                assert len(list(directory.glob("*.sqlite3"))) == 1
                assert env.get("UPDATE_PROVIDERS", "steam") == "steam"
                cfg = {k: v.replace("/data/", f"{directory}/") for k, v in env.items()}
                cfg["STEAM_API_PORT"] = str(watch_port)
                cfg["PATH"] = os.environ["PATH"]
                args = [v.replace("/data/", f"{directory}/") for v in command]
                child = subprocess.Popen([BINARY[image], *args], cwd=directory, env=cfg)
                children[image] = child
                return image

            def call(self, *args: str, env: dict[str, str] | None = None) -> str:
                if args[0] == "stop":
                    assert args[-1] == "sidecar"
                    return ""
                if args[0] == "inspect":
                    return json.dumps(
                        [
                            {
                                "State": {
                                    "Running": children[args[1]].poll() is None,
                                    "Paused": False,
                                    "OOMKilled": False,
                                }
                            }
                        ]
                    )
                if args[-1] == "--check-health":
                    assert children[IDS[1]].poll() is None
                    return ""
                assert args[1] == "sidecar"
                return json.dumps(fakes.probe(http.server_port, watch_port))

            def finish(self, cid: str, *, stop: bool = False) -> None:
                if stop:
                    children[cid].terminate()
                assert children[cid].wait(timeout=12) == 0

        monkeypatch.setattr(sandbox, "Docker", Local)
        monkeypatch.setattr(sandbox, "POLL_TIMEOUT", 16)
        try:
            sandbox.rehearse(dest, "steam", *IDS, legacy=legacy)
            db.compare(dest, "steam")
        finally:
            for child in children.values():
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=3)
            http.shutdown()
            thread.join(2)
