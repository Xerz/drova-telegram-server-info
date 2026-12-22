"""Validate the public Windows registry as data, without importing candidate code."""

from __future__ import annotations

import json
import re
from typing import Any
from uuid import UUID

MAX_BYTES = 256 * 1024
MAX_OBJECTS = 512
MAX_LINKS = 256
COMMON = {"key", "account", "channel", "external_id", "title", "kind", "enabled"}
Record = dict[str, Any]


def _require(condition: object) -> None:
    if not condition:
        raise ValueError("public-registry")


def _unique(pairs: list[tuple[str, Any]]) -> Record:
    obj = dict(pairs)
    _require(len(obj) == len(pairs))
    return obj


def _text(value: object, limit: int) -> bool:
    return (
        isinstance(value, str)
        and 0 < len(value) <= limit
        and value.isprintable()
        and value == value.strip()
        and "://" not in value
        and "www." not in value.casefold()
    )


def _fields(row: Record) -> None:
    if row.get("kind") == "game":
        fields = COMMON | {"product_id"}
        _require(row.keys() == fields or row.keys() == fields | {"launchers"})
        pid = row["product_id"]
        _require(isinstance(pid, str) and str(UUID(pid)) == pid)
    else:
        _require(row.get("kind") == "launcher" and row.keys() == COMMON | {"games"})
    _require(type(row["enabled"]) is bool)
    _require(_text(row["title"], 100) and _text(row["account"], 64))
    _require(" ".join(row["account"].casefold().split()) not in ("steam", "epic games"))
    for name, pattern in (
        ("key", r"[a-z][a-z0-9_-]{0,32}"),
        ("channel", r"[a-z0-9][a-z0-9_-]{0,31}"),
        ("external_id", r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}"),
    ):
        _require(isinstance(row[name], str) and re.fullmatch(pattern, row[name]))


def _validate(records: list[Record], legacy: Record) -> None:
    # Validate edges after indexing all objects. File order has no effect on a link.
    targets: dict[str, tuple[str, str, str, bool]] = {}
    identities: set[tuple[str, str, str, str]] = set()
    products: set[str] = set()

    def register(provider: str, account: str, channel: str, entry: Record) -> None:
        kind = entry.get("kind", "game")
        name = f"{provider}:{entry['key']}"
        identity = (account, channel, kind, entry["external_id"])
        _require(name not in targets and identity not in identities)
        targets[name] = (account, channel, kind, entry.get("enabled", True))
        identities.add(identity)
        if "product_id" in entry:
            _require(entry["product_id"] not in products)
            products.add(entry["product_id"])

    _require("public" not in legacy)
    for provider, platform in legacy.items():
        for entry in platform["objects"]:
            register(provider, platform["account"], platform["channel"], entry)
    for row in records:
        _require(isinstance(row, dict))
        _fields(row)
        register("public", row["account"], row["channel"], row)

    for row in records:
        if row["kind"] == "game" and "launchers" not in row:
            continue
        game = row["kind"] == "game"
        links = row["launchers" if game else "games"]
        _require(isinstance(links, list) and 1 <= len(links) <= MAX_LINKS)
        _require(all(isinstance(link, str) for link in links) and len(links) == len(set(links)))
        for link in links:
            # A public-to-public edge is declared once, on the launcher.
            _require(link in targets and not (game and link.startswith("public:")))
            account, channel, kind, enabled = targets[link]
            _require((account, channel) == (row["account"], row["channel"]))
            _require(kind == ("launcher" if game else "game"))
            _require(not row["enabled"] or enabled)


def validate(raw: bytes, legacy: Record) -> list[Record]:
    """Return all records, including dormant identities retained for rollback."""
    _require(isinstance(raw, bytes) and len(raw) <= MAX_BYTES)
    try:
        records = json.loads(raw.decode("utf-8"), object_pairs_hook=_unique)
        if not isinstance(records, list) or len(records) > MAX_OBJECTS:
            raise ValueError("public-registry")
        _validate(records, legacy)
    except (ValueError, KeyError, TypeError, RecursionError, AttributeError):
        # Do not echo untrusted input into release logs.
        raise ValueError("public-registry") from None
    return records


def transition(before: bytes, after: bytes, legacy: Record) -> list[Record]:
    """Accept an append of dormant objects or a separate activation of existing ones."""
    old, new = validate(before, legacy), validate(after, legacy)
    if len(new) > len(old):
        _require(new[: len(old)] == old and all(not row["enabled"] for row in new[len(old) :]))
    else:
        _require(len(new) == len(old) and new != old)
        for previous, current in zip(old, new, strict=True):
            _require(current == previous or current == dict(previous, enabled=True))
    return new
