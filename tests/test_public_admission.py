"""Simulate exact base/head responses and the independent installed data copy."""

import base64
import json
import sqlite3
from pathlib import Path
from typing import Any

import pytest

from scripts import rust_release_control as control
from scripts import rust_release_db as db

PATH = "rust-watcher/src/public_registry.json"
BASE, HEAD = "a" * 40, "b" * 40
GAME = {
    "key": "alpha",
    "account": "Synthetic",
    "channel": "global",
    "external_id": "alpha",
    "kind": "game",
    "title": "Synthetic",
    "enabled": False,
    "product_id": "11111111-2222-4333-8444-555555555555",
}
STAGE = [GAME]
ACTIVE = [dict(GAME, enabled=True)]
EVIDENCE = {
    "specs/v2/fixtures/platforms/public-alpha.json": "100644",
    "docs/update-sources/demo.md": "100644",
    "rust-watcher/src/adapters.rs": "100644",
}


class Fixture:
    def __init__(self, before: list[Any], after: list[Any]):
        self.files = {BASE: json.dumps(before).encode(), HEAD: json.dumps(after).encode()}

    def get(self, path: str) -> dict[str, Any]:
        ref = path.removeprefix(f"/contents/{PATH}?ref=")
        raw = self.files[ref]
        return dict(
            type="file",
            encoding="base64",
            path=PATH,
            size=len(raw),
            content=base64.b64encode(raw).decode(),
        )


def change(**other: str) -> dict[str, Any]:
    return dict(base=BASE, head=HEAD, changes={PATH: "100644", **other})


def test_only_separate_public_activation_is_autonomous() -> None:
    assert not control.manual(Fixture([], STAGE), change(**EVIDENCE))
    for path in ["rust-watcher/src/adapters/demo.rs", "rust-watcher/examples/probe_demo.rs"]:
        assert not control.manual(Fixture([], STAGE), change(**EVIDENCE, **{path: "100644"}))
    for path in [
        "rust-watcher/src/registry.json",
        "rust-watcher/src/epic.rs",
        "rust-watcher/src/public_source_tests.rs",
        "rust-bot/src/view.rs",
    ]:
        assert control.manual(Fixture([], STAGE), change(**EVIDENCE, **{path: "100644"}))
    assert control.manual(Fixture([], STAGE), change())
    assert not control.manual(Fixture(STAGE, ACTIVE), change())
    assert control.manual(Fixture(STAGE, ACTIVE), change(**EVIDENCE))
    assert control.manual(Fixture([], ACTIVE), change(**EVIDENCE))
    assert control.manual(Fixture(STAGE, []), change())
    assert control.manual(Fixture(STAGE, ACTIVE), change(**{"rust-watcher/src/main.rs": "100644"}))
    assert control.manual(Fixture([], STAGE), change(**EVIDENCE, **{PATH: "120000"}))


def test_host_registry_is_bound_to_exact_predecessor(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(db, "REGISTRY", tmp_path / "registry.json")
    db.REGISTRY.write_text("{}")
    local = tmp_path / "public_registry.json"
    local.write_text("[]")
    with pytest.raises(ValueError):
        control.registry_update(Fixture(STAGE, ACTIVE), change())
    local.write_text(json.dumps(STAGE))
    result = control.registry_update(Fixture(STAGE, ACTIVE), change())
    assert result == ACTIVE
    assert json.loads(local.read_text()) == STAGE
    control.save_registry(tmp_path / "recovery", result)
    assert json.loads(local.read_text()) == ACTIVE
    assert json.loads((tmp_path / "recovery/public_registry.json").read_text()) == STAGE


def test_archives_and_rehearsals_use_same_provider_set(tmp_path: Path) -> None:
    env = tmp_path / "watcher.env"
    env.write_text("UPDATE_PROVIDERS=steam,hoyo\nPUBLIC_AFTER_WATCHER=sha256:" + "a" * 64 + "\n")
    stores = control.Stores(tmp_path, "helper")
    assert control._setting(env, "UPDATE_PROVIDERS") == stores.providers == "steam,hoyo,public"


def test_activation_requires_a_fresh_baseline_for_each_new_object(tmp_path: Path) -> None:
    path = tmp_path / "watcher.sqlite3"
    ids = {"public:alpha"}
    con = sqlite3.connect(path)
    con.execute("CREATE TABLE update_objects(id, provider, active, payload)")
    con.execute("CREATE TABLE watcher_meta(id, catalog_updated_at)")
    con.execute("INSERT INTO watcher_meta VALUES(1, 200)")
    con.commit()
    assert not control.observed(path, ids, 150)
    row = dict(id="public:alpha", last_success_at="1970-01-01T00:03:00Z", version="1", buildid="a")
    con.execute(
        "INSERT INTO update_objects VALUES('public:alpha','public',1,?)", (json.dumps(row),)
    )
    con.commit()
    assert control.observed(path, ids, 150)
    assert not control.observed(path, ids | {"public:beta"}, 150)
    assert not control.observed(path, ids, 190)
    errors: list[dict[str, Any]] = [
        dict(error_code="invalid"),
        dict(buildid=None),
        dict(last_success_at=None),
    ]
    for field in errors:
        con.execute("UPDATE update_objects SET payload=?", (json.dumps({**row, **field}),))
        con.commit()
        assert not control.observed(path, ids, 150)
    con.execute("UPDATE update_objects SET payload=?,active=0", (json.dumps(row),))
    con.commit()
    assert not control.observed(path, ids, 150)
    con.close()


def test_independent_registry_archive(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(db, "REGISTRY", tmp_path / "registry.json")
    db.REGISTRY.write_text("{}")
    local = tmp_path / "public_registry.json"
    local.write_text(json.dumps(ACTIVE))
    backup = tmp_path / "backup"
    backup.mkdir()
    control.backup_registry(backup)
    local.write_text("[]")
    assert json.loads((backup / local.name).read_text()) == ACTIVE
    with pytest.raises(FileExistsError):
        control.backup_registry(backup)
