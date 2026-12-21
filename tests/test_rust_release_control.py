from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from scripts import rust_release_control as control


def pair(digits: str) -> dict[str, str]:
    return dict(zip(("bot", "watcher"), ("sha256:" + c * 64 for c in digits), strict=True))


OLD, NEW = pair("12"), pair("34")


class Pair:
    def __init__(self) -> None:
        self.active: dict[str, str] | None = OLD
        self.events: list[str] = []
        self.delivered = 0
        self.fail = ""
        self.backup_records: int | None = None

    def stop(self, images: dict[str, str]) -> None:
        self.events.append("stop")
        assert self.active == images
        self.active = None
        if self.fail == "uncertain" and images == NEW:
            raise OSError("no drain proof")

    def ready(self, images: dict[str, str]) -> None:
        self.events.append("ready")
        assert self.active == images
        if images == NEW and self.fail in {"uncertain", "subscription", "incompatible"}:
            self.delivered += 1
            raise OSError("readiness")

    def start(self, images: dict[str, str]) -> None:
        self.events.append("start")
        assert self.active is None
        self.active = images

    def backup(self) -> None:
        assert self.active is None
        self.events.append("backup")
        self.backup_records = self.delivered
        if self.fail == "backup":
            raise ValueError("backup")

    def compatible(self) -> None:
        assert self.active is None
        self.events.append("compatibility")
        if self.fail == "incompatible":
            raise ValueError("incompatible")

    def check(self) -> None:
        self.events.append("check")
        if self.fail == "preflight":
            raise ValueError("before stop")


@pytest.mark.parametrize(
    ("fault", "expected", "active"),
    [
        ("preflight", "blocked", OLD),
        ("backup", "rolled-back", OLD),
        ("subscription", "rolled-back", OLD),
        ("incompatible", "reconcile", None),
        ("uncertain", "reconcile", None),
        ("", "healthy", NEW),
    ],
)
def test_rollout(tmp_path: Path, fault: str, expected: str, active: dict[str, str] | None) -> None:
    pair = Pair()
    pair.fail = fault
    journal = tmp_path / "state.json"

    def run() -> str:
        return control.switch(
            journal, pair, OLD, NEW, pair.check, pair.backup, pair.compatible, pair.check
        )

    assert run() == expected
    assert pair.active == active
    assert json.loads(journal.read_text())["state"] == expected
    before = pair.events.copy()
    assert run() == expected
    assert pair.events == before
    if fault == "subscription":
        assert pair.delivered == 1 and pair.backup_records == 0
        assert "compatibility" in pair.events
    if fault == "preflight":
        assert "stop" not in pair.events
    if fault == "uncertain":
        assert "compatibility" not in pair.events and pair.events.count("start") == 1


def test_crash_and_concurrent_request_fail_closed(tmp_path: Path) -> None:
    pair = Pair()
    journal = tmp_path / "state.json"
    journal.write_text('{"state":"starting"}')
    assert (
        control.switch(
            journal, pair, OLD, NEW, pair.check, pair.backup, pair.compatible, pair.check
        )
        == "reconcile"
    )
    assert not pair.events
    with control.exclusive(tmp_path), pytest.raises(BlockingIOError), control.exclusive(tmp_path):
        pytest.fail("second request")


def test_full_diff_and_config_binding(tmp_path: Path) -> None:
    for name in control.CONFIG_FILES:
        p = tmp_path / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b"synthetic")
    digest = control.config_hash(tmp_path)
    assert len(digest) == 64
    (tmp_path / "bot.env").write_bytes(b"rotated")
    assert control.config_hash(tmp_path) != digest


def test_foreign_request_cannot_advance_state(tmp_path: Path) -> None:
    ticket: dict[str, Any] = {
        "candidate": {"base": "a" * 40},
        "previous": OLD,
        "config": "a" * 64,
        "manual": False,
    }
    with pytest.raises(ValueError):
        control.binding(ticket, {"main": "b" * 40, "images": OLD}, "a" * 64)
    with pytest.raises(ValueError):
        control.binding(ticket, {"main": "a" * 40, "images": NEW}, "a" * 64)
    with pytest.raises(ValueError):
        control.binding(ticket, {"main": "a" * 40, "images": OLD}, "f" * 64)


def test_controller_requires_approval_and_rechecks_after_merge(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    from scripts import rust_release_github as gh
    from scripts import rust_release_images as images
    from scripts import rust_release_runtime as runtime
    from scripts import rust_release_status as status

    events: list[str] = []
    machine = Pair()
    evidence = dict(
        base="a" * 40,
        head="b" * 40,
        tree="c" * 40,
        run_id=5,
        attempt=2,
        artifact_id=1,
        digest="sha256:" + "d" * 64,
        changes={"rust-bot/src/view.rs": "100644"},
    )

    class Client:
        def get(self, path: str) -> dict[str, str]:
            assert path == "/pulls/7"
            return {"merge_commit_sha": "e" * 40}

        def download(self, artifact_id: int, digest: str, dest: Path) -> None:
            assert artifact_id == 1 and digest == evidence["digest"]
            dest.write_bytes(b"fixture")

    class Stores:
        def verify(self, ids: dict[str, str] | None = None) -> None:
            events.append("copy" if ids else "integrity")

        def backup(self, dest: Path, previous: dict[str, str]) -> None:
            machine.backup()

    for name in control.CONFIG_FILES:
        p = tmp_path / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b"synthetic")
    cfg = dict(app_id=12, helper="test", autonomous=True, activate=True)
    control.write(tmp_path / "controller.json", cfg)
    control.write(tmp_path / "accepted.json", dict(main=evidence["base"], images=OLD))
    monkeypatch.setattr(control, "space", lambda *_: None)
    monkeypatch.setattr(control, "keep_images", lambda *_: None)
    monkeypatch.setattr(control, "Stores", lambda *_: Stores())
    monkeypatch.setattr(gh, "Client", lambda *_: Client())
    monkeypatch.setattr(gh, "discover", lambda *_: evidence.copy())
    monkeypatch.setattr(gh, "merged", lambda *_: False)
    monkeypatch.setattr(images, "inspect_pair", lambda *_: NEW)
    monkeypatch.setattr(images, "import_pair", lambda *a, **kw: kw["expected"])
    monkeypatch.setattr(status, "verify_protection", lambda *_: events.append("protection"))
    monkeypatch.setattr(status, "publish", lambda _, head, state: events.append(state))
    monkeypatch.setattr(runtime, "Runtime", lambda _: machine)
    monkeypatch.setattr(machine, "verify", lambda *_: None, raising=False)
    app = control.Controller(tmp_path, 7)
    assert app.propose() == "proposed"
    evidence["attempt"] = 3
    with pytest.raises(ValueError):
        app.test()
    assert "success" not in events
    evidence["attempt"] = 2
    assert app.test() == "tested"
    assert events.index("copy") < events.index("success")
    with pytest.raises(ValueError):
        app.test()
    with pytest.raises(ValueError):
        app.activate()
    assert "stop" not in machine.events
    monkeypatch.setattr(gh, "merged", lambda *_: True)
    assert app.activate() == "healthy"
    assert control.read(tmp_path / "accepted.json") == dict(main="e" * 40, images=NEW)
    assert app.activate() == "healthy"
    assert machine.events.count("start") == 1
    evidence.update(base="e" * 40, changes={"deny.toml": "100644"})
    app2 = control.Controller(tmp_path, 8)
    assert app2.propose() == "owner-required"
    with pytest.raises((ValueError, FileNotFoundError)):
        app2.test()
    assert events[-1] != "success"


@pytest.mark.parametrize(("fail_at", "result"), [(1, "blocked"), (2, "rolled-back")])
def test_expiry_before_drain_or_start(tmp_path: Path, fail_at: int, result: str) -> None:
    pair = Pair()
    count = 0

    def guard() -> None:
        nonlocal count
        count += 1
        if count == fail_at:
            raise ValueError("expired")

    state = control.switch(
        tmp_path / "journal",
        pair,
        OLD,
        NEW,
        pair.check,
        pair.backup,
        pair.compatible,
        pair.check,
        reauthorize=guard,
    )
    assert state == result
    assert pair.active == OLD
    assert pair.events.count("stop") == fail_at - 1
    assert pair.events.count("start") == fail_at - 1
