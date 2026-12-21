"""Generate disposable keys locally. The transport in every test is a strict fake."""

from __future__ import annotations

import base64
import fcntl
import io
import json
import os
import stat
from datetime import UTC, datetime
from pathlib import Path
from typing import Any
from urllib.request import ProxyHandler, Request

import pytest
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import padding, rsa

from scripts import rust_release_github as gh
from scripts import rust_release_token as provider

NOW = 1_800_000_000
APP_ID = 101
INSTALLATION = 265
CLIENT = "Iv1.fixture"
OWNER = {"login": "Xerz", "type": "User", "id": 129}
REPOSITORY = {"id": 625133266, "full_name": "Xerz/drova-telegram-server-info", "owner": OWNER}
PERMISSIONS = {
    "actions": "read",
    "administration": "read",
    "contents": "read",
    "pull_requests": "read",
    "statuses": "write",
}
OLD = b"ghs_previous\n"
TOKEN = "ghs_" + "101_synthetic.payload.signature"


def expiry(seconds: int) -> str:
    return datetime.fromtimestamp(NOW + seconds, UTC).isoformat().replace("+00:00", "Z")


def decode(value: str) -> bytes:
    return base64.urlsafe_b64decode(value + "=" * (-len(value) % 4))


class Response(io.BytesIO):
    def __init__(self, status: int, body: bytes):
        super().__init__(body)
        self.status = status


class API:
    def __init__(self) -> None:
        self.calls: list[Request] = []
        self.config = {
            "app_id": APP_ID,
            "client_id": CLIENT,
            "installation_id": INSTALLATION,
            "autonomous": False,
        }
        self.app: dict[str, Any] = {
            "id": APP_ID,
            "client_id": CLIENT,
            "owner": OWNER,
            "permissions": PERMISSIONS | {"metadata": "read"},
        }
        self.installation: dict[str, Any] = {
            "id": INSTALLATION,
            "app_id": APP_ID,
            "client_id": CLIENT,
            "account": OWNER,
            "target_type": "User",
            "target_id": OWNER["id"],
            "suspended_at": None,
            "repository_selection": "selected",
            "permissions": PERMISSIONS | {"metadata": "read"},
        }
        self.token: dict[str, Any] = {
            "token": TOKEN,
            "expires_at": expiry(3600),
            "repository_selection": "selected",
            "permissions": PERMISSIONS,
            "repositories": [REPOSITORY],
        }
        self.statuses = [200, 200, 201]
        self.raw: bytes | None = None

    def opener(self, *handlers: Any) -> API:
        assert any(
            isinstance(handler, ProxyHandler) and vars(handler).get("proxies") == {}
            for handler in handlers
        )
        assert any(isinstance(handler, gh._NoRedirect) for handler in handlers)
        return self

    def open(self, request: Request, timeout: int) -> Response:
        index = len(self.calls)
        self.calls.append(request)
        assert 0 < timeout <= 30
        data = [self.app, self.installation, self.token][index]
        return Response(
            self.statuses[index], self.raw if self.raw is not None else json.dumps(data).encode()
        )


@pytest.fixture(scope="module")
def key() -> rsa.RSAPrivateKey:
    return rsa.generate_private_key(public_exponent=65537, key_size=2048)


def private(path: Path, data: bytes) -> None:
    path.write_bytes(data)
    path.chmod(0o600)


@pytest.fixture
def api(tmp_path: Path, key: rsa.RSAPrivateKey, monkeypatch: pytest.MonkeyPatch) -> API:
    f = API()
    root = tmp_path.resolve() / "state"
    etc = tmp_path.resolve() / "etc"
    root.mkdir(mode=0o700)
    etc.mkdir(mode=0o700)
    private(root / "controller.json", json.dumps(f.config).encode())
    private(root / "installation.token", OLD)
    private(
        etc / "github-app.pem",
        key.private_bytes(
            serialization.Encoding.PEM,
            serialization.PrivateFormat.TraditionalOpenSSL,
            serialization.NoEncryption(),
        ),
    )
    monkeypatch.setattr(provider, "STATE", root)
    monkeypatch.setattr(provider, "KEY", etc / "github-app.pem")
    monkeypatch.setattr(provider, "UID", os.geteuid())
    monkeypatch.setattr(provider, "_now", lambda: NOW)
    monkeypatch.setattr(provider, "build_opener", f.opener)
    return f


def test_replaces_atomically_and_signs_minimal_scope(
    api: API, key: rsa.RSAPrivateKey, capsys: pytest.CaptureFixture[str]
) -> None:
    dest = provider.STATE / "installation.token"
    with dest.open("rb") as before:
        assert provider.main([]) == 0
        assert before.read() == OLD
    assert gh._token(dest) == TOKEN
    assert stat.S_IMODE(dest.stat().st_mode) == 0o600
    assert set(p.name for p in provider.STATE.iterdir()) == {
        "installation.token",
        "controller.json",
    }
    assert [(r.get_method(), r.full_url) for r in api.calls] == [
        ("GET", "https://api.github.com/app"),
        ("GET", "https://api.github.com/repos/Xerz/drova-telegram-server-info/installation"),
        ("POST", f"https://api.github.com/app/installations/{INSTALLATION}/access_tokens"),
    ]
    body = api.calls[-1].data
    assert isinstance(body, bytes)
    assert json.loads(body) == {
        "repository_ids": [625133266],
        "permissions": PERMISSIONS,
    }
    for request in api.calls:
        auth = request.unredirected_hdrs["Authorization"]
        assert auth.startswith("Bearer ")
        h, p, s = auth.removeprefix("Bearer ").split(".")
        assert json.loads(decode(h)) == {"alg": "RS256", "typ": "JWT"}
        assert json.loads(decode(p)) == {"iss": CLIENT, "iat": NOW - 60, "exp": NOW + 300}
        key.public_key().verify(decode(s), f"{h}.{p}".encode(), padding.PKCS1v15(), hashes.SHA256())
    output = capsys.readouterr()
    assert output.out == "PASS\n" and not output.err


@pytest.mark.parametrize(
    ("part", "field", "value"),
    [
        ("config", "app_id", True),
        ("config", "installation_id", 0),
        ("config", "client_id", ""),
        ("app", "id", APP_ID + 1),
        ("app", "client_id", "another"),
        ("app", "owner", OWNER | {"login": "other"}),
        ("app", "permissions", PERMISSIONS | {"checks": "write"}),
        ("installation", "id", INSTALLATION + 1),
        ("installation", "app_id", APP_ID + 1),
        ("installation", "client_id", "another"),
        ("installation", "target_type", "Organization"),
        ("installation", "target_id", 598),
        ("installation", "account", OWNER | {"type": "Organization"}),
        ("installation", "suspended_at", "2025-01-02T03:04:05Z"),
        ("installation", "repository_selection", "all"),
        ("installation", "permissions", PERMISSIONS | {"administration": "write"}),
        ("token", "token", "invalid"),
        ("token", "token", TOKEN + "\nsecondline"),
        ("token", "token", TOKEN + "x" * 4096),
        ("token", "expires_at", expiry(-1)),
        ("token", "expires_at", expiry(7200)),
        ("token", "expires_at", "2030-01-01"),
        ("token", "permissions", PERMISSIONS | {"workflows": "write"}),
        ("token", "permissions", {}),
        ("token", "permissions", PERMISSIONS | {"metadata": "write"}),
        ("token", "repository_selection", "all"),
        ("token", "repositories", []),
        ("token", "repositories", [REPOSITORY, REPOSITORY]),
        ("token", "repositories", [REPOSITORY | {"owner": OWNER | {"login": "other"}}]),
        ("token", "repositories", [REPOSITORY | {"full_name": "Xerz/other"}]),
        ("token", "repositories", [REPOSITORY | {"id": 625133267}]),
    ],
)
def test_bad_identity_or_grant_keeps_old_token(
    api: API, part: str, field: str, value: Any, capsys: pytest.CaptureFixture[str]
) -> None:
    getattr(api, part)[field] = value
    private(provider.STATE / "controller.json", json.dumps(api.config).encode())
    assert provider.main([]) == 1
    assert len(api.calls) == ["config", "app", "installation", "token"].index(part)
    assert (provider.STATE / "installation.token").read_bytes() == OLD
    output = capsys.readouterr()
    assert output.out.startswith("BLOCKED") and not output.err
    assert all(fragment not in output.out for fragment in (TOKEN, CLIENT, "Bearer", "-----BEGIN"))


@pytest.mark.parametrize("index", [0, 1, 2])
@pytest.mark.parametrize("code", [302, 307, 403, 503])
def test_refuse_redirect_or_failure_without_retry(api: API, index: int, code: int) -> None:
    api.statuses[index] = code
    assert provider.main([]) == 1 and len(api.calls) == index + 1
    assert (provider.STATE / "installation.token").read_bytes() == OLD


@pytest.mark.parametrize(
    "case",
    [
        "key_mode",
        "key_directory",
        "symlink",
        "hardlink",
        "state_mode",
        "config_mode",
        "token_link",
        "bad_key",
        "non_root",
        "duplicate",
        "repository",
        "arguments",
    ],
)
def test_no_transport_for_unsafe_input(
    api: API, case: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    key = provider.KEY
    dest = provider.STATE / "installation.token"
    if case == "key_mode":
        key.chmod(0o640)
    if case == "key_directory":
        key.parent.chmod(0o755)
    if case == "symlink":
        key.rename(key.with_suffix(".backup"))
        key.symlink_to(key.with_suffix(".backup"))
    if case == "hardlink":
        key.with_suffix(".link").hardlink_to(key)
    if case == "state_mode":
        provider.STATE.chmod(0o755)
    if case == "config_mode":
        (provider.STATE / "controller.json").chmod(0o644)
    if case == "token_link":
        dest.rename(dest.with_suffix(".backup"))
        dest.symlink_to(dest.with_suffix(".backup"))
    if case == "bad_key":
        private(key, b"not a key")
    if case == "non_root":
        monkeypatch.setattr(provider, "UID", os.geteuid() + 1)
    if case == "duplicate":
        cfg = provider.STATE / "controller.json"
        cfg.write_bytes(cfg.read_bytes()[:-1] + b',"app_id":101}')
    if case == "repository":
        monkeypatch.setattr(provider, "PROJECT", key.parent)
    assert provider.main(["--override"] if case == "arguments" else []) == 1
    assert api.calls == []
    assert dest.read_bytes() == OLD


def test_no_plaintext_leak_on_error(
    api: API, capsys: pytest.CaptureFixture[str], monkeypatch: pytest.MonkeyPatch
) -> None:
    def fail(*args: object, **kwargs: object) -> None:
        raise OSError("private diagnostic " + TOKEN)

    monkeypatch.setattr(os, "replace", fail)
    assert provider.main([]) == 1
    output = capsys.readouterr()
    assert "private" not in output.out and TOKEN not in output.out and not output.err
    assert (provider.STATE / "installation.token").read_bytes() == OLD
    assert len(list(provider.STATE.iterdir())) == 2


def test_initial_creation_with_read_only_metadata(api: API) -> None:
    dest = provider.STATE / "installation.token"
    dest.unlink()
    api.token["permissions"] = PERMISSIONS | {"metadata": "read"}
    assert provider.main([]) == 0
    assert gh._token(dest) == TOKEN


def test_reject_concurrent_rotation(api: API) -> None:
    directory = os.open(provider.STATE, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(directory, fcntl.LOCK_EX | fcntl.LOCK_NB)
        assert provider.main([]) == 1
    finally:
        os.close(directory)
    assert not api.calls
    assert (provider.STATE / "installation.token").read_bytes() == OLD


@pytest.mark.parametrize("data", [b"not-json", b'{"id":101,"id":101}', b"x" * (256 * 1024 + 1)])
def test_bad_response_never_reaches_token_endpoint(api: API, data: bytes) -> None:
    api.raw = data
    assert provider.main([]) == 1 and len(api.calls) == 1
    assert (provider.STATE / "installation.token").read_bytes() == OLD


def test_reject_concurrent_config_change(api: API, monkeypatch: pytest.MonkeyPatch) -> None:
    original = api.open

    def changed(request: Request, timeout: int) -> Response:
        if request.get_method() == "POST":
            private(provider.STATE / "controller.json", b"{}")
        return original(request, timeout)

    monkeypatch.setattr(api, "open", changed)
    assert provider.main([]) == 1 and len(api.calls) == 3
    assert (provider.STATE / "installation.token").read_bytes() == OLD
