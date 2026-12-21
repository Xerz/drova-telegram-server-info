"""Owner approval for an exact release. Run only the installed, trusted copy."""

from __future__ import annotations

import argparse
import json
import os
import re
import secrets
import subprocess
import time
import tomllib
from pathlib import Path
from typing import Any

REPO = "Xerz/drova-telegram-server-info"
NAMESPACE = "drova-rust-release-v1"
TTL = 3600
SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
Pair = dict[str, str]
Record = dict[str, Any]
MANIFESTS = {
    f"rust-{service}/Cargo.{suffix}"
    for service in ("bot", "watcher")
    for suffix in ("toml", "lock")
}
APP = {
    "rust-bot/src/view.rs",
    "rust-bot/src/export.rs",
    "rust-bot/src/geoip.rs",
    "rust-bot/src/navigation.rs",
    "rust-bot/tests/contract.rs",
    "rust-watcher/src/metadata.rs",
    "rust-watcher/src/xml.rs",
    "specs/v2/telegram-ux.md",
    "specs/v2/tests.md",
}
FIXTURE = re.compile(
    r"(?:specs/v2/fixtures/ui/[a-zA-Z0-9_-]+\.(?:json|md)"
    r"|rust-(?:bot|watcher)/tests/(?:ui|geoip|render)_[a-z0-9_]+\.rs)"
)


def require(ok: object) -> None:
    if not ok:
        raise ValueError("release-policy")


def _dependency_change(path: str, original: bytes, updated: bytes) -> bool:
    try:
        before, after = (tomllib.loads(data.decode()) for data in (original, updated))
        if path.endswith(".lock"):
            root = "drova-telegram-rust" if path.startswith("rust-bot/") else "steam-watcher-rust"
            local = []
            for package in after["package"]:
                if "source" not in package:
                    local.append(package["name"])
                elif package["source"] != SOURCE or not re.fullmatch(
                    r"[a-f0-9]{64}", package["checksum"]
                ):
                    return False
            return local == [root] and after["version"] == before["version"]
        for group in ("dependencies", "dev-dependencies"):
            old = before.pop(group, {})
            new = after.pop(group, {})
            if not old.keys() <= new.keys():
                return False
            for key, dep in new.items():
                if isinstance(dep, str):
                    dep = {"version": dep}
                if not dep.keys() <= {"version", "features", "default-features"}:
                    return False
                if not re.fullmatch(r"[~^]?\d+(?:\.\d+){0,2}", dep["version"]):
                    return False
                if key in old:
                    old_dep = old[key]
                    if isinstance(old_dep, str):
                        old_dep = {"version": old_dep}
                    if dict(dep, version="") != dict(old_dep, version=""):
                        return False
        return before == after and "package" in after
    except (ValueError, KeyError, TypeError, AttributeError):
        return False


def sensitive(changes: Pair, manifests: dict[str, tuple[bytes, bytes]]) -> bool:
    if not changes:
        return True
    for path, mode in changes.items():
        if mode != "100644":
            return True
        if path in MANIFESTS and path in manifests:
            if _dependency_change(path, *manifests[path]):
                continue
        if path not in APP and not FIXTURE.fullmatch(path):
            return True
    return False


def validate(ticket: Record, now: int) -> None:
    require(
        set(ticket)
        == {
            "repo",
            "pr",
            "candidate",
            "images",
            "previous",
            "config",
            "manual",
            "nonce",
            "issued",
            "expires",
            "version",
        }
    )
    require(ticket["repo"] == REPO and ticket["version"] == 1)
    require(type(ticket["pr"]) is int and ticket["pr"] > 0)
    require(type(ticket["manual"]) is bool)
    require(type(ticket["issued"]) is int and type(ticket["expires"]) is int)
    require(ticket["issued"] <= now < ticket["expires"] == ticket["issued"] + TTL)
    require(re.fullmatch("[0-9a-f]{32}", ticket["nonce"]))
    require(re.fullmatch("[0-9a-f]{64}", ticket["config"]))
    candidate = ticket["candidate"]
    require(
        set(candidate)
        == {"head", "base", "tree", "artifact_id", "attempt", "run_id", "digest", "changes"}
    )
    for key in ("head", "base", "tree"):
        require(re.fullmatch("[a-f0-9]{40}", candidate[key]))
    require(candidate["head"] != candidate["base"])
    for key in ("run_id", "attempt", "artifact_id"):
        require(type(candidate[key]) is int and candidate[key] > 0)
    require(re.fullmatch("sha256:[a-f0-9]{64}", candidate["digest"]))
    require(isinstance(candidate["changes"], dict) and candidate["changes"])
    for role in ("images", "previous"):
        pair = ticket[role]
        require(set(pair) == {"bot", "watcher"} and pair["bot"] != pair["watcher"])
        for image in pair.values():
            require(re.fullmatch("sha256:[a-f0-9]{64}", image))


def encode(ticket: Record) -> bytes:
    return (
        json.dumps(ticket, sort_keys=True, separators=(",", ":"), allow_nan=False) + "\n"
    ).encode()


def issue(
    pr: int, candidate: Record, images: Pair, previous: Pair, config: str, manual: bool, *, now: int
) -> Record:
    ticket = dict(
        version=1,
        repo=REPO,
        pr=pr,
        candidate=candidate,
        images=images,
        previous=previous,
        config=config,
        manual=manual,
        issued=now,
        expires=now + TTL,
        nonce=secrets.token_hex(16),
    )
    validate(ticket, now)
    return ticket


def sign(request: Path, key: Path, *, now: int) -> Path:
    raw = request.read_bytes()
    ticket = json.loads(raw)
    validate(ticket, now)
    require(ticket["manual"] and raw == encode(ticket))
    result = subprocess.run(
        ["ssh-keygen", "-Y", "sign", "-n", NAMESPACE, "-f", str(key.resolve())],
        input=raw,
        stdout=subprocess.PIPE,
        check=True,
        timeout=120,
    )
    signature = request.with_suffix(".sig")
    with signature.open("xb") as file:
        file.write(result.stdout)
    return signature


def authorize(ticket: Record, signers: Path, signature: Path | None, *, now: int) -> None:
    validate(ticket, now)
    if ticket["manual"]:
        if signature is None:
            raise ValueError("owner-required")
        result = subprocess.run(
            [
                "ssh-keygen",
                "-Y",
                "verify",
                "-f",
                str(signers),
                "-I",
                "owner",
                "-n",
                NAMESPACE,
                "-s",
                str(signature),
            ],
            input=encode(ticket),
            capture_output=True,
            timeout=10,
        )
        require(result.returncode == 0)


def consume(root: Path, ticket: Record) -> None:
    nonce = ticket["nonce"]
    require(re.fullmatch("[0-9a-f]{32}", nonce))
    with (root / nonce).open("xb") as file:
        file.write(encode(ticket))
        file.flush()
        os.fsync(file.fileno())
    fd = os.open(root, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Review and sign a single Drova release on Mac")
    parser.add_argument("request", type=Path)
    parser.add_argument("--key", required=True, type=Path)
    args = parser.parse_args()
    preview = json.loads(args.request.read_bytes())
    validate(preview, int(time.time()))
    print(json.dumps(preview, indent=2, ensure_ascii=True))
    if (
        input("Type the full candidate SHA to approve this release > ")
        != preview["candidate"]["head"]
    ):
        raise SystemExit(1)
    require(args.request.read_bytes() == encode(preview))
    print(sign(args.request, args.key, now=int(time.time())))
