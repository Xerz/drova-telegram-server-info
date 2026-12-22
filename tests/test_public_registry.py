"""Public registry admission uses only trusted legacy mappings and synthetic data."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from scripts.public_registry import transition, validate

SRC = Path(__file__).resolve().parents[1] / "rust-watcher/src"
LEGACY = json.loads((SRC / "registry.json").read_bytes())
GAME: dict[str, Any] = {
    "key": "fixture",
    "account": "Battle.net",
    "channel": "eu",
    "kind": "game",
    "external_id": "game.TEST_1",
    "title": "Synthetic Game",
    "product_id": "12345678-9abc-4def-8abc-123456789abc",
    "launchers": ["battlenet:launcher-eu"],
    "enabled": False,
}
LAUNCHER: dict[str, Any] = {
    "key": "fixture-launcher",
    "account": "Battle.net",
    "channel": "eu",
    "kind": "launcher",
    "external_id": "launcher-TEST",
    "title": "Synthetic Launcher",
    "games": ["public:fixture", "battlenet:wow-eu"],
    "enabled": False,
}


def manifest(*records: Any) -> bytes:
    return json.dumps(records).encode()


def test_checkout_public_registry() -> None:
    raw = (SRC / "public_registry.json").read_bytes()
    assert validate(raw, LEGACY) == json.loads(raw)


def test_separate_enrollment_and_activation_preserve_earlier_records() -> None:
    pending = manifest(LAUNCHER, GAME)
    assert transition(b"[]", pending, LEGACY) == [LAUNCHER, GAME]
    active_game = dict(GAME, enabled=True)
    active_launcher = dict(LAUNCHER, enabled=True)
    active = manifest(active_launcher, active_game)
    assert transition(pending, active, LEGACY) == [active_launcher, active_game]
    partial = manifest(LAUNCHER, active_game)
    assert transition(pending, partial, LEGACY) == [LAUNCHER, active_game]
    assert transition(partial, active, LEGACY) == [active_launcher, active_game]
    assert transition(manifest(active_game), manifest(active_game, LAUNCHER), LEGACY) == [
        active_game,
        LAUNCHER,
    ]


def test_new_account_does_not_need_an_existing_launcher() -> None:
    game = {**GAME, "account": "Fixture Hub", "channel": "world_1"}
    del game["launchers"]
    launcher = {
        **LAUNCHER,
        "account": "Fixture Hub",
        "channel": "world_1",
        "games": ["public:fixture"],
    }
    assert validate(manifest(game, launcher), LEGACY) == [game, launcher]


@pytest.mark.parametrize(
    "after",
    [
        manifest(),
        manifest(GAME),
        manifest(LAUNCHER, GAME),
        manifest(dict(GAME, title="Edited"), LAUNCHER),
        manifest(dict(GAME, enabled=True, external_id="other"), LAUNCHER),
        manifest(dict(GAME, enabled=True), LAUNCHER, dict(LAUNCHER, key="two", external_id="two")),
        manifest(GAME, dict(LAUNCHER, enabled=True)),
    ],
)
def test_reject_mutations_reordering_removal_and_mixed_changes(after: bytes) -> None:
    with pytest.raises(ValueError):
        transition(manifest(GAME, LAUNCHER), after, LEGACY)


def test_no_direct_enable_disable_or_malformed_base() -> None:
    active = manifest(dict(GAME, enabled=True))
    for before, after in (
        (b"[]", active),
        (active, manifest(GAME)),
        (b"{}", active),
        (manifest(GAME), manifest(GAME, dict(LAUNCHER, enabled=True, games=["battlenet:wow-eu"]))),
    ):
        with pytest.raises(ValueError):
            transition(before, after, LEGACY)


@pytest.mark.parametrize(
    "raw",
    [
        b"{}",
        b"[[]]",
        b"[null]",
        b"[{}]",
        b"[NaN]",
        b"[\xff]",
        b"[]" + b" " * (256 * 1024),
        b"[" * 2000 + b"]" * 2000,
        manifest(GAME).replace(b'"enabled": false', b'"enabled": true, "enabled": false'),
    ],
)
def test_reject_bad_json_shape_encoding_or_size(raw: bytes) -> None:
    with pytest.raises(ValueError):
        validate(raw, LEGACY)


@pytest.mark.parametrize(
    "change",
    [
        {"key": "a" * 34},
        {"key": "bsg:launcher"},
        {"key": "Upper"},
        {"key": "9"},
        {"key": []},
        {"provider": "bsg"},
        {"kind": "resources"},
        {"enabled": 0},
        {"enabled": "true"},
        {"channel": " eu"},
        {"channel": "a" * 33},
        {"external_id": "https://example.invalid"},
        {"external_id": "../releases"},
        {"external_id": "a" * 129},
        {"title": "a" * 101},
        {"title": "line\nbreak"},
        {"title": "x\u202ey"},
        {"title": "\ud800"},
        {"title": "www.example.invalid"},
        {"account": "ePiC   Games"},
        {"account": "sTEaM"},
        {"account": "a" * 65},
        {"account": ""},
        {"account": " test"},
        {"product_id": "abcd"},
        {"product_id": GAME["product_id"].upper()},
        {"product_id": LEGACY["bsg"]["objects"][0]["product_id"]},
        {"external_id": "wow"},
        {"launchers": []},
        {"launchers": None},
        {"launchers": ["battlenet:wow-eu"]},
        {"launchers": ["bsg:launcher"]},
        {"launchers": ["battlenet:launcher-eu"] * 2},
        {"games": ["battlenet:wow-eu"]},
        {"coverage": "full"},
        {"news_url": "https://example.invalid"},
        {"token": "synthetic-unauthorized-field"},
    ],
)
def test_reject_invalid_game(change: dict[str, Any]) -> None:
    game = {**GAME, **change}
    if "account" in change or "channel" in change:
        del game["launchers"]
    with pytest.raises(ValueError):
        validate(manifest(game), LEGACY)


@pytest.mark.parametrize(
    "change",
    [
        {"games": []},
        {"games": [None]},
        {"games": ["public:unknown"]},
        {"games": ["public:fixture", "public:fixture"]},
        {"games": ["public:fixture-launcher"]},
        {"games": ["battlenet:launcher-eu"]},
        {"games": ["wargaming:wot-eu"]},
        {"games": ["public:fixture"], "channel": "us"},
        {"games": ["public:fixture"], "account": "battle.net"},
        {"external_id": "bna"},
        {"product_id": "87654321-9abc-4def-8abc-123456789abc"},
        {"launchers": ["battlenet:launcher-eu"]},
    ],
)
def test_reject_invalid_launcher(change: dict[str, Any]) -> None:
    with pytest.raises(ValueError):
        validate(manifest(GAME, {**LAUNCHER, **change}), LEGACY)


def test_reject_duplicates_including_dormant_entries_and_public_reverse_links() -> None:
    for second in (
        dict(LAUNCHER, key=GAME["key"]),
        dict(GAME, key="another", external_id="other"),
        dict(GAME, key="another", product_id="87654321-9abc-4def-8abc-123456789abc"),
    ):
        with pytest.raises(ValueError):
            validate(manifest(GAME, second), LEGACY)
    with pytest.raises(ValueError):
        validate(manifest(dict(GAME, launchers=["public:fixture-launcher"]), LAUNCHER), LEGACY)


def test_required_fields_and_no_implicit_defaults() -> None:
    for row in (GAME, LAUNCHER):
        for field in row.keys() - {"launchers"}:
            missing = {name: value for name, value in row.items() if name != field}
            others = [GAME] if row is LAUNCHER else []
            with pytest.raises(ValueError, match=r"^public-registry$"):
                validate(manifest(*others, missing), LEGACY)


def test_object_and_relationship_limits() -> None:
    games = [
        dict(GAME, key=f"t{i}", product_id=f"12345678-9abc-4def-8abc-{i:012x}", external_id=f"g{i}")
        for i in range(513)
    ]
    linked = [f"public:{row['key']}" for row in games]
    assert len(validate(manifest(*games[:512]), LEGACY)) == 512
    with pytest.raises(ValueError):
        validate(manifest(*games), LEGACY)
    assert len(validate(manifest(*games[:256], dict(LAUNCHER, games=linked[:256])), LEGACY)) == 257
    with pytest.raises(ValueError):
        validate(manifest(*games[:257], dict(LAUNCHER, games=linked[:257])), LEGACY)
