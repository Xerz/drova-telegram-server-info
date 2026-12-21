"""Owner-installed, short-lived GitHub App credentials for the trusted release gate."""

from __future__ import annotations

import base64
import fcntl
import json
import os
import re
import stat
import sys
import tempfile
import time
from datetime import datetime
from pathlib import Path
from typing import Any
from urllib.request import ProxyHandler, Request, build_opener

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import padding, rsa

from scripts import rust_release_github as gh

STATE = Path("/var/lib/drova-release")
KEY = Path("/etc/drova-release/github-app.pem")
PROJECT = Path(__file__).resolve().parents[1]
UID = 0
PERMISSIONS = {
    "actions": "read",
    "administration": "read",
    "contents": "read",
    "pull_requests": "read",
    "statuses": "write",
}
MAX_RESPONSE = 256 * 1024
Record = dict[str, Any]


def _now() -> int:
    return int(time.time())


def _check(ok: object, category: str) -> None:
    if not ok:
        raise gh.Blocked(category)


def _unique(items: list[tuple[str, Any]]) -> Record:
    result = dict(items)
    _check(len(result) == len(items), "duplicate-field")
    return result


def _document(raw: bytes) -> Record:
    obj = json.loads(raw, object_pairs_hook=_unique)
    if not isinstance(obj, dict):
        raise gh.Blocked("document")
    return obj


def _directory(path: Path) -> None:
    meta = path.lstat()
    _check(
        path.is_absolute()
        and path.resolve() == path
        and not path.is_relative_to(PROJECT)
        and stat.S_ISDIR(meta.st_mode)
        and stat.S_IMODE(meta.st_mode) == 0o700
        and meta.st_uid == UID,
        "directory",
    )


def _private(meta: os.stat_result) -> None:
    _check(
        stat.S_ISREG(meta.st_mode)
        and stat.S_IMODE(meta.st_mode) in (0o400, 0o600)
        and meta.st_uid == UID
        and meta.st_nlink == 1,
        "private-file",
    )


def _read(path: Path) -> bytes:
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as f:
        _private(os.fstat(f.fileno()))
        raw = f.read(16385)
        _check(0 < len(raw) <= 16384, "file-size")
        return raw


def _encode(data: bytes) -> bytes:
    return base64.urlsafe_b64encode(data).rstrip(b"=")


def _jwt(client: str) -> str:
    key = serialization.load_pem_private_key(_read(KEY), password=None)
    if not isinstance(key, rsa.RSAPrivateKey) or key.key_size < 2048:
        raise gh.Blocked("app-key")
    now = _now()
    header = _encode(b'{"alg":"RS256","typ":"JWT"}')
    claims = _encode(
        json.dumps(
            {"iss": client, "iat": now - 60, "exp": now + 300}, separators=(",", ":")
        ).encode()
    )
    data = header + b"." + claims
    signature = key.sign(data, padding.PKCS1v15(), hashes.SHA256())
    return (data + b"." + _encode(signature)).decode("ascii")


def _request(jwt: str, path: str, body: Record | None = None) -> Record:
    headers = {
        "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "drova-release-verifier",
        "Accept-Encoding": "identity",
    }
    if body is not None:
        headers["Content-Type"] = "application/json"
    req = Request(
        "https://api.github.com" + path,
        data=json.dumps(body).encode() if body is not None else None,
        headers=headers,
    )
    req.add_unredirected_header("Authorization", "Bearer " + jwt)
    opener = build_opener(ProxyHandler({}), gh._NoRedirect())
    try:
        with opener.open(req, timeout=20) as response:
            _check(response.status == (201 if body is not None else 200), "response")
            raw = response.read(MAX_RESPONSE + 1)
            _check(len(raw) <= MAX_RESPONSE, "response-size")
            return _document(raw)
    except Exception:
        raise gh.Blocked("github-response") from None


def _permissions(record: Record) -> bool:
    return record["permissions"] in (PERMISSIONS, PERMISSIONS | {"metadata": "read"})


def _owner(data: Record) -> int:
    _check(data["type"] == "User" and data["login"] == "Xerz", "owner")
    return gh._number(data["id"])


def _issue(config: Record) -> bytes:
    app_id = gh._number(config["app_id"])
    installation_id = gh._number(config["installation_id"])
    client = config["client_id"]
    _check(isinstance(client, str) and re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", client), "client")
    jwt = _jwt(client)
    app = _request(jwt, "/app")
    owner = _owner(app["owner"])
    _check(
        gh._number(app["id"]) == app_id and app["client_id"] == client and _permissions(app), "app"
    )
    install = _request(jwt, f"/repos/{gh.REPO}/installation")
    _check(
        gh._number(install["id"]) == installation_id
        and gh._number(install["app_id"]) == app_id
        and install.get("client_id", client) == client
        and _owner(install["account"]) == owner == gh._number(install["target_id"])
        and install["target_type"] == "User"
        and install["repository_selection"] == "selected"
        and install["suspended_at"] is None
        and _permissions(install),
        "installation",
    )
    response = _request(
        jwt,
        f"/app/installations/{installation_id}/access_tokens",
        {"repository_ids": [gh.REPO_ID], "permissions": PERMISSIONS},
    )
    repos = response["repositories"]
    _check(
        response["repository_selection"] == "selected"
        and _permissions(response)
        and isinstance(repos, list)
        and len(repos) == 1
        and gh._number(repos[0]["id"]) == gh.REPO_ID
        and repos[0]["full_name"] == gh.REPO
        and _owner(repos[0]["owner"]) == owner,
        "scope",
    )
    expiry = datetime.fromisoformat(response["expires_at"])
    _check(expiry.tzinfo is not None and 60 < expiry.timestamp() - _now() <= 3660, "expiry")
    value: str = response["token"]
    _check(
        isinstance(value, str)
        and len(value) <= 4095
        and re.fullmatch(r"ghs_[A-Za-z0-9._-]+", value),
        "token",
    )
    return value.encode("ascii") + b"\n"


def _rotate() -> None:
    _check(os.geteuid() == UID, "user")
    _directory(STATE)
    _directory(KEY.parent)
    directory = os.open(STATE, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(directory, fcntl.LOCK_EX | fcntl.LOCK_NB)
        dest = STATE / "installation.token"
        try:
            _private(dest.lstat())
        except FileNotFoundError:
            pass
        cfg = _read(STATE / "controller.json")
        token = _issue(_document(cfg))
        _check(cfg == _read(STATE / "controller.json"), "config-changed")
        with tempfile.NamedTemporaryFile(dir=STATE, delete=False) as out:
            try:
                os.fchmod(out.fileno(), 0o600)
                out.write(token)
                out.flush()
                os.fsync(out.fileno())
                os.replace(out.name, dest)
                os.fsync(directory)
            finally:
                Path(out.name).unlink(missing_ok=True)
    finally:
        os.close(directory)


def main(argv: list[str]) -> int:
    try:
        _check(not argv, "arguments")
        _rotate()
    except gh.Blocked as err:
        print("BLOCKED", err)
        return 1
    except Exception:
        print("BLOCKED token-refresh")
        return 1
    print("PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
