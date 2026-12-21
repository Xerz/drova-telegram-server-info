"""All GitHub responses are synthetic. No network or real tokens."""

from __future__ import annotations

import io
import json
from pathlib import Path
from typing import Any
from urllib.request import Request

import pytest

from scripts import rust_release_github as gh
from scripts import rust_release_status as status

SHA = "a" * 40
APP = 901
CHECK = "drova/release-gate"


class Protection:
    def __init__(self) -> None:
        self.repo: dict[str, Any] = {
            "id": 625133266,
            "full_name": "Xerz/drova-telegram-server-info",
            "owner": {"type": "User", "login": "Xerz"},
        }
        self.calls: list[str] = []
        self.payload: dict[str, Any] = {
            "required_status_checks": {
                "strict": True,
                "contexts": [CHECK, "ci"],
                "checks": [{"context": CHECK, "app_id": APP}, {"context": "ci", "app_id": None}],
            },
            "enforce_admins": {"enabled": True},
            "allow_deletions": {"enabled": False},
            "allow_force_pushes": {"enabled": False},
            "required_pull_request_reviews": {
                "required_approving_review_count": 0,
                "bypass_pull_request_allowances": {"users": [], "teams": [], "apps": []},
            },
        }

    def get(self, path: str) -> dict[str, Any]:
        self.calls.append(path)
        if path == "":
            return self.repo
        assert path == "/branches/main/protection"
        return self.payload


def test_missing_bypass_only_for_confirmed_personal_repository() -> None:
    client = Protection()
    del client.payload["required_pull_request_reviews"]["bypass_pull_request_allowances"]
    status.verify_protection(client, APP)
    assert client.calls == ["/branches/main/protection", ""]
    with pytest.raises(gh.Blocked):
        status.verify_protection(client, APP + 1)
    client.payload["enforce_admins"]["enabled"] = False
    with pytest.raises(gh.Blocked):
        status.verify_protection(client, APP)


@pytest.mark.parametrize(
    "changes",
    [
        {"owner": {"type": "Organization", "login": "Xerz"}},
        {"owner": {"type": "User", "login": "someone-else"}},
        {"owner": {}},
        {"owner": None},
        {"id": 625133267},
        {"id": "625133266"},
        {"id": 625133266.0},
        {"full_name": "someone-else/drova-telegram-server-info"},
        {"full_name": "Xerz/other"},
    ],
)
def test_missing_bypass_rejects_unverified_repository(changes: dict[str, Any]) -> None:
    client = Protection()
    del client.payload["required_pull_request_reviews"]["bypass_pull_request_allowances"]
    client.repo.update(changes)
    with pytest.raises(gh.Blocked):
        status.verify_protection(client, APP)


def test_missing_bypass_requires_available_repository_metadata() -> None:
    class Unavailable(Protection):
        def get(self, path: str) -> dict[str, Any]:
            if path == "":
                raise gh.Blocked("github-unavailable")
            return super().get(path)

    client = Unavailable()
    del client.payload["required_pull_request_reviews"]["bypass_pull_request_allowances"]
    with pytest.raises(gh.Blocked, match="github-unavailable"):
        status.verify_protection(client, APP)


def test_only_pinned_source_is_accepted() -> None:
    client = Protection()
    status.verify_protection(client, APP)
    assert client.calls == ["/branches/main/protection"]
    for app in [APP + 1, 0, -1, True]:
        with pytest.raises(gh.Blocked):
            status.verify_protection(client, app)
    checks = client.payload["required_status_checks"]["checks"]
    checks.append({"context": CHECK, "app_id": APP + 1})
    with pytest.raises(gh.Blocked):
        status.verify_protection(client, APP)


@pytest.mark.parametrize(
    ("path", "replacement"),
    [
        ("required_status_checks.strict", False),
        ("required_status_checks.checks", []),
        ("required_status_checks.checks", [{"context": CHECK, "app_id": None}]),
        ("required_status_checks.checks", [{"context": CHECK, "app_id": -1}]),
        ("required_status_checks.checks", [{"context": CHECK, "app_id": str(APP)}]),
        ("required_status_checks.checks", [{"context": "other", "app_id": APP}]),
        ("enforce_admins.enabled", False),
        ("allow_force_pushes.enabled", True),
        ("allow_deletions.enabled", True),
        ("allow_deletions", None),
        ("required_pull_request_reviews", None),
        ("required_pull_request_reviews", {}),
        ("required_pull_request_reviews.bypass_pull_request_allowances", {}),
        ("required_pull_request_reviews.bypass_pull_request_allowances", None),
        ("required_pull_request_reviews.bypass_pull_request_allowances", {"users": [], "apps": []}),
        ("required_pull_request_reviews.bypass_pull_request_allowances.teams", None),
        ("required_pull_request_reviews.bypass_pull_request_allowances.users", [{}]),
        ("required_pull_request_reviews.bypass_pull_request_allowances.apps", [{}]),
        ("required_pull_request_reviews.bypass_pull_request_allowances.teams", [{}]),
    ],
)
def test_incomplete_or_bypassable_protection_is_blocked(path: str, replacement: object) -> None:
    client = Protection()
    cursor = client.payload
    *prefix, last = path.split(".")
    for field in prefix:
        cursor = cursor[field]
    cursor[last] = replacement
    with pytest.raises(gh.Blocked):
        status.verify_protection(client, APP)


class Response(io.BytesIO):
    status = 201


class Transport:
    def __init__(self) -> None:
        self.calls: list[Request] = []
        self.code = 201
        self.invalid = False

    def open(self, request: Request, *, timeout: float) -> Response:
        assert 0 < timeout <= 30
        self.calls.append(request)
        assert isinstance(request.data, bytes)
        payload = json.loads(request.data)
        if self.invalid:
            payload["context"] = "not-the-check"
        response = Response(json.dumps({"id": 123, **payload}).encode())
        response.status = self.code
        return response


@pytest.fixture
def transport(monkeypatch: pytest.MonkeyPatch) -> Transport:
    client = Transport()

    def opener(*handlers: object) -> Transport:
        assert any(isinstance(handler, gh._NoRedirect) for handler in handlers)
        return client

    monkeypatch.setattr(status, "build_opener", opener)
    return client


def token_file(folder: Path) -> Path:
    path = folder / "installation"
    path.write_text("ghs_opaqueFixture\n")
    path.chmod(0o600)
    return path


def test_publish_exact_sha_and_rotated_token(transport: Transport, tmp_path: Path) -> None:
    file = token_file(tmp_path)
    for index, state in enumerate(("pending", "success", "failure", "error")):
        file.write_text(f"ghs_opaqueFixture{index}")
        status.publish(file, SHA, state)
        req = transport.calls[-1]
        assert req.full_url == f"{gh.API}/statuses/{SHA}"
        assert req.method == "POST"
        assert req.unredirected_hdrs["Authorization"] == f"Bearer ghs_opaqueFixture{index}"
        assert isinstance(req.data, bytes) and b"opaqueFixture" not in req.data
        payload = json.loads(req.data)
        assert set(payload) == {"state", "context", "description"}
        assert payload["context"] == CHECK and payload["state"] == state and payload["description"]
    assert len(transport.calls) == 4


def test_invalid_arguments_and_file_rejected_before_publication(
    transport: Transport, tmp_path: Path
) -> None:
    file = token_file(tmp_path)
    for head, state in [(SHA[:7], "success"), (SHA + "/redirect", "success"), (SHA, "unknown")]:
        with pytest.raises(gh.Blocked):
            status.publish(file, head, state)
    file.chmod(0o644)
    with pytest.raises(gh.Blocked):
        status.publish(file, SHA, "pending")
    file.chmod(0o600)
    link = tmp_path / "link"
    link.symlink_to(file)
    with pytest.raises(gh.Blocked):
        status.publish(link, SHA, "pending")
    assert not transport.calls


@pytest.mark.parametrize("code", [200, 302, 307, 403, 429, 500, 201])
def test_unknown_outcome_never_retries(transport: Transport, tmp_path: Path, code: int) -> None:
    transport.code = code
    transport.invalid = code == 201
    with pytest.raises(gh.Blocked) as exc:
        status.publish(token_file(tmp_path), SHA, "success")
    assert len(transport.calls) == 1
    assert "opaqueFixture" not in str(exc.value)
