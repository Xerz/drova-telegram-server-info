from __future__ import annotations

import json
import subprocess
from pathlib import Path
from typing import Any

import pytest

from scripts import rust_release_policy as policy


def candidate() -> dict[str, Any]:
    return dict(
        base="a" * 40,
        head="b" * 40,
        tree="c" * 40,
        run_id=123,
        attempt=1,
        artifact_id=321,
        digest="sha256:" + "d" * 64,
        changes={"rust-bot/src/view.rs": "100644"},
    )


def images(digits: str = "12") -> dict[str, str]:
    return dict(zip(("bot", "watcher"), ("sha256:" + c * 64 for c in digits), strict=True))


@pytest.mark.parametrize(
    "path",
    [
        ".github/workflows/ci.yml",
        "rust-bot/build.rs",
        "rust-bot/src/migration.rs",
        "rust-bot/src/drova.rs",
        "rust-bot/src/store.rs",
        "scripts/rust_release_policy.py",
        "rust-watcher/src/store.rs",
        "rust-watcher/src/metadata.rs",
        "rust-watcher/src/xml.rs",
        "rust-bot/.cargo/config.toml",
        "docs/unexpected",
        "rust-bot/src/../main.rs",
        "docker-compose.rust.yml",
        "deny.toml",
        "rust-bot/tests/release_smoke.py",
        "rust-watcher/src/registry.json",
    ],
)
def test_mixed_pr_always_needs_owner(path: str) -> None:
    assert policy.sensitive({**candidate()["changes"], path: "100644"}, {})


def test_dependency_sources_and_content_must_be_verified() -> None:
    path = "rust-bot/Cargo.toml"
    before = b'[package]\nname="app"\n[dependencies]\nserde="1"'
    after = before + b'\nmaxminddb="0.27"'
    assert not policy.sensitive({path: "100644"}, {path: (before, after)})
    for changed in (
        after + b'\nbad={git="fake"}',
        after + b'\n[build-dependencies]\nx="1"',
        after + b'\n[patch.crates-io]\nx={path="."}',
        b"[broken",
        b"",
    ):
        assert policy.sensitive({path: "100644"}, {path: (before, changed)})
    assert policy.sensitive({path: "100644"}, {})
    assert policy.sensitive({"rust-bot/src/view.rs": "120000"}, {})
    assert policy.sensitive({"rust-bot/src/view.rs": "deleted"}, {})
    assert policy.sensitive({}, {})
    assert not policy.sensitive(candidate()["changes"], {})


def test_mac_authority_expiry_and_exact_release(tmp_path: Path) -> None:
    key = tmp_path / "owner"
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(key)], check=True)
    signers = tmp_path / "trusted"
    signers.write_text("owner " + key.with_suffix(".pub").read_text())
    ticket = policy.issue(42, candidate(), images(), images("34"), "f" * 64, True, now=100)
    output = tmp_path / "request.json"
    output.write_bytes(policy.encode(ticket))
    reviewed = output.read_bytes()
    output.write_bytes(policy.encode(dict(ticket, pr=43)))
    sig = policy.sign(output, key, reviewed, now=103)
    policy.authorize(ticket, signers, sig, now=110)
    for field, value in (
        ("config", "a" * 64),
        ("images", images("56")),
        ("previous", images("78")),
        ("pr", 43),
        ("nonce", "a" * 32),
        ("candidate", dict(candidate(), attempt=2)),
    ):
        with pytest.raises(ValueError):
            policy.authorize(dict(ticket, **{field: value}), signers, sig, now=110)
    for when in (98, 100 + policy.TTL):
        with pytest.raises(ValueError):
            policy.authorize(ticket, signers, sig, now=when)
    with pytest.raises(ValueError):
        policy.authorize(ticket, signers, None, now=110)
    plain = policy.issue(42, candidate(), images(), images("34"), "e" * 64, False, now=100)
    policy.authorize(plain, signers, None, now=110)
    assert json.loads(policy.encode(plain)) == plain
    policy.consume(tmp_path, plain)
    with pytest.raises(FileExistsError):
        policy.consume(tmp_path, plain)
