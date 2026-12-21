"""Local JSON and transport doubles. No calls to GitHub and no real credentials."""

from __future__ import annotations

import hashlib
import io
from copy import deepcopy
from pathlib import Path
from typing import Any
from urllib.request import Request

import pytest

from scripts import rust_release_github as gh

REPO = {"full_name": "Xerz/drova-telegram-server-info", "id": 123}
BASE, HEAD, MERGE, BEFORE, AFTER = [x * 40 for x in "abcde"]
BODY = b"PK\x03\x04test"
DIGEST = "sha256:" + hashlib.sha256(BODY).hexdigest()
PR = "/pulls/7"
MAIN = "/git/ref/heads/main"
STORAGE = "https://productionresultssa42.blob.core.windows.net/test?sig=private"


def ref(sha: str, branch: str) -> dict[str, Any]:
    return {"repo": REPO.copy(), "ref": branch, "sha": sha}


def entry(path: str, content: str = HEAD, mode: str = "100644") -> dict[str, str]:
    return {"path": path, "mode": mode, "type": "blob", "sha": content}


def listing(run_id: int) -> str:
    return f"/actions/workflows/{run_id}/runs"


class Fake:
    def __init__(self) -> None:
        self.api: dict[str, Any] = {
            PR: {
                "user": {"login": "Xerz"},
                "state": "open",
                "draft": False,
                "number": 7,
                "merged": False,
                "head": ref(HEAD, "feature"),
                "base": ref(BASE, "main"),
            },
            MAIN: {"object": {"type": "commit", "sha": BASE}},
            f"/compare/{BASE}...{HEAD}": {
                "status": "ahead",
                "behind_by": 0,
                "merge_base_commit": {"sha": BASE},
            },
            f"/git/commits/{BASE}": {"sha": BASE, "tree": {"sha": BEFORE}},
            f"/git/commits/{HEAD}": {"sha": HEAD, "tree": {"sha": AFTER}},
            f"/git/commits/{MERGE}": {"sha": MERGE, "tree": {"sha": AFTER}},
            f"/git/trees/{BEFORE}": {
                "sha": BEFORE,
                "truncated": False,
                "tree": [entry("old.rs"), entry("unchanged"), entry("edited", BASE), entry("mode")],
            },
            f"/git/trees/{AFTER}": {
                "sha": AFTER,
                "truncated": False,
                "tree": [
                    entry("renamed.rs"),
                    entry("unchanged"),
                    entry("edited"),
                    entry("mode", mode="100755"),
                    {"path": "lib", "mode": "040000", "type": "tree", "sha": HEAD},
                    entry("lib/x", "f" * 40, "120000"),
                ],
            },
        }
        for workflow_id, file in enumerate(("ci.yml", "rust-candidate.yml"), 1):
            path = f".github/workflows/{file}"
            self.api[f"/actions/workflows/{file}"] = {
                "id": workflow_id,
                "path": path,
                "state": "active",
            }
            run = {
                "id": workflow_id + 10,
                "run_number": 400,
                "run_attempt": 2,
                "workflow_id": workflow_id,
                "path": path,
                "event": "pull_request",
                "status": "completed",
                "conclusion": "success",
                "head_sha": HEAD,
                "repository": REPO.copy(),
                "head_repository": REPO.copy(),
                "pull_requests": [
                    {"number": 7, "head": ref(HEAD, "feature"), "base": ref(BASE, "main")}
                ],
            }
            self.api[listing(workflow_id)] = {"total_count": 1, "workflow_runs": [run]}
            self.api[f"/actions/runs/{workflow_id + 10}"] = deepcopy(run)
        artifact = {
            "name": f"rust-pair-{HEAD}-12-2",
            "id": 13,
            "digest": DIGEST,
            "expired": False,
            "size_in_bytes": len(BODY),
            "workflow_run": {
                "id": 12,
                "head_sha": HEAD,
                "repository_id": 123,
                "head_repository_id": 123,
            },
        }
        self.api["/actions/runs/12/artifacts"] = {"total_count": 1, "artifacts": [artifact]}

    def get(self, path: str) -> dict[str, Any]:
        key, _, args = path.partition("?")
        if key.startswith("/git/trees/"):
            assert args == "recursive=1"
        if key.startswith("/actions/workflows/") and key.endswith("/runs"):
            assert f"head_sha={HEAD}" in args and "event=pull_request" in args
        return deepcopy(self.api[key])

    def merge(self) -> None:
        self.api[PR].update(merged=True, state="closed", merge_commit_sha=MERGE)
        self.api[MAIN]["object"]["sha"] = MERGE


def test_discovery_and_merge() -> None:
    client = Fake()
    candidate = gh.discover(client, 7)
    assert candidate == {
        "base": BASE,
        "head": HEAD,
        "tree": AFTER,
        "run_id": 12,
        "attempt": 2,
        "artifact_id": 13,
        "digest": DIGEST,
        "changes": {
            "old.rs": "deleted",
            "renamed.rs": "100644",
            "edited": "100644",
            "mode": "100755",
            "lib/x": "120000",
        },
    }
    assert not gh.merged(client, 7, candidate)
    client.merge()
    assert gh.merged(client, 7, candidate)
    client.api[MAIN]["object"]["sha"] = HEAD
    assert not gh.merged(client, 7, candidate)
    client.merge()
    client.api[f"/git/commits/{MERGE}"]["tree"]["sha"] = BEFORE
    assert not gh.merged(client, 7, candidate)
    client.api[f"/git/commits/{MERGE}"]["tree"]["sha"] = AFTER
    client.api[PR]["head"]["sha"] = BASE
    assert not gh.merged(client, 7, candidate)


@pytest.mark.parametrize(
    ("resource", "key", "value"),
    [
        (PR, "draft", True),
        (PR, "state", "closed"),
        (PR, "user", {"login": "someone"}),
        (
            PR,
            "head",
            {"sha": HEAD, "repo": {"id": 666, "full_name": "another/fork"}, "ref": "test"},
        ),
        (PR, "base", ref(BASE, "other")),
        (MAIN, "object", {"type": "commit", "sha": HEAD}),
        (f"/compare/{BASE}...{HEAD}", "status", "diverged"),
        (f"/git/trees/{BEFORE}", "truncated", True),
        (f"/git/trees/{AFTER}", "sha", BEFORE),
        (f"/git/trees/{AFTER}", "tree", [entry("../hidden")]),
        (f"/git/trees/{AFTER}", "tree", [entry("foo"), entry("foo")]),
        (f"/git/trees/{AFTER}", "tree", [entry("foo", mode="040000")]),
        ("/actions/workflows/ci.yml", "state", "disabled_manually"),
        ("/actions/workflows/rust-candidate.yml", "path", ".github/workflows/other.yml"),
        (listing(1), "total_count", 200),
        ("/actions/runs/11", "event", "push"),
        ("/actions/runs/12", "head_repository", {"id": 666, "full_name": "another/fork"}),
        ("/actions/runs/11", "status", "waiting"),
        ("/actions/runs/12", "conclusion", "cancelled"),
        ("/actions/runs/12", "head_sha", BASE),
        ("/actions/runs/12", "workflow_id", 1),
        ("/actions/runs/12", "pull_requests", []),
        ("/actions/runs/12", "run_attempt", 3),
        ("/actions/runs/12/artifacts", "total_count", 2),
    ],
)
def test_closed_on_ambiguous_evidence(resource: str, key: str, value: Any) -> None:
    client = Fake()
    client.api[resource][key] = value
    with pytest.raises(gh.Blocked):
        gh.discover(client, 7)


def test_failed_newer_run_blocks_older_success() -> None:
    client = Fake()
    runs = client.api[listing(1)]
    runs["total_count"] = 2
    newer = dict(runs["workflow_runs"][0], id=81, run_number=401, conclusion="failure")
    runs["workflow_runs"].append(newer)
    client.api["/actions/runs/81"] = newer
    with pytest.raises(gh.Blocked):
        gh.discover(client, 7)


@pytest.mark.parametrize(
    ("key", "value"),
    [
        ("name", f"rust-pair-{HEAD}-12-1"),
        ("expired", True),
        ("digest", "sha256:123"),
        (
            "workflow_run",
            {"id": 11, "head_sha": HEAD, "repository_id": 123, "head_repository_id": 123},
        ),
        ("size_in_bytes", 350 * 1024**2 + 1),
        ("id", True),
    ],
)
def test_artifact_mismatch(key: str, value: Any) -> None:
    client = Fake()
    client.api["/actions/runs/12/artifacts"]["artifacts"][0][key] = value
    with pytest.raises(gh.Blocked):
        gh.discover(client, 7)


def test_race_at_discovery_end() -> None:
    class Moved(Fake):
        def get(self, path: str) -> dict[str, Any]:
            result = super().get(path)
            if path.startswith("/actions/"):
                self.api[PR]["head"]["sha"] = BASE
            return result

    with pytest.raises(gh.Blocked):
        gh.discover(Moved(), 7)


class Response(io.BytesIO):
    def __init__(self, status: int, contents: bytes = b"", **headers: str) -> None:
        super().__init__(contents)
        self.status = status
        self.headers = headers


@pytest.fixture
def client(tmp_path: Path) -> gh.Client:
    key = tmp_path / "test-installation"
    key.write_text("ghs_only_a_synthetic_fixture_value\n")
    key.chmod(0o600)
    return gh.Client(key)


def test_repository_metadata_uses_exact_fixed_api_url(
    client: gh.Client, monkeypatch: pytest.MonkeyPatch
) -> None:
    requests = []

    def send(request: Request, timeout: int) -> Response:
        assert request.get_method() == "GET"
        assert (request.get_header("Authorization") or "").startswith("Bearer ")
        requests.append(request.full_url)
        return Response(200, b'{"id":625133266}')

    monkeypatch.setattr(client._opener, "open", send)
    assert client.get("") == {"id": 625133266}
    for path in ("?owner=another", ".git", "/../other", "x", "//another.invalid"):
        with pytest.raises(gh.Blocked):
            client.get(path)
    assert requests == ["https://api.github.com/repos/Xerz/drova-telegram-server-info"]


def test_get_download_and_no_auth_after_redirect(
    tmp_path: Path, client: gh.Client, monkeypatch: pytest.MonkeyPatch
) -> None:
    requests = []
    replies = [Response(200, b'{"id":123}'), Response(302, Location=STORAGE), Response(200, BODY)]

    def send(request: Request, timeout: int) -> Response:
        assert 0 < timeout <= 60 and request.get_method() == "GET"
        requests.append(request)
        return replies.pop(0)

    monkeypatch.setattr(client._opener, "open", send)
    assert client.get(PR) == {"id": 123}
    dest = tmp_path / "new.zip"
    client.download(13, DIGEST, dest)
    assert dest.read_bytes() == BODY
    assert (
        requests[0].full_url
        == "https://api.github.com/repos/Xerz/drova-telegram-server-info/pulls/7"
    )
    assert requests[1].full_url.endswith("/actions/artifacts/13/zip")
    assert (requests[1].get_header("Authorization") or "").startswith("Bearer ")
    assert requests[2].full_url == STORAGE and not requests[2].has_header("Authorization")
    with pytest.raises(gh.Blocked):
        client.download(13, DIGEST, dest)
    assert len(requests) == 3 and dest.read_bytes() == BODY


@pytest.mark.parametrize(
    "redirect",
    [
        "http://productionresultssa2.blob.core.windows.net/a",
        "https://private@objects.githubusercontent.com/a",
        "https://objects.githubusercontent.com.untrusted.invalid/",
        "https://other.blob.core.windows.net/a",
        "//untrusted.invalid/",
        "https://api.github.com/foo",
        "https://objects.githubusercontent.com:777/a",
    ],
)
def test_redirect_enforced(
    client: gh.Client, monkeypatch: pytest.MonkeyPatch, tmp_path: Path, redirect: str
) -> None:
    sent = []

    def send(request: Request, timeout: int) -> Response:
        sent.append(request)
        return Response(302, Location=redirect)

    monkeypatch.setattr(client._opener, "open", send)
    with pytest.raises(gh.Blocked) as exc:
        client.download(13, DIGEST, tmp_path / "bad")
    assert len(sent) == 1 and not (tmp_path / "bad").exists() and redirect not in str(exc.value)


@pytest.mark.parametrize(
    "response",
    [
        Response(200, b"corrupt"),
        Response(200, BODY, **{"Content-Length": str(350 * 1024**2 + 1)}),
        Response(403, b"private"),
    ],
)
def test_download_failures(
    client: gh.Client, monkeypatch: pytest.MonkeyPatch, tmp_path: Path, response: Response
) -> None:
    replies = [Response(302, Location=STORAGE), response]
    monkeypatch.setattr(client._opener, "open", lambda *a, **kw: replies.pop(0))
    with pytest.raises(gh.Blocked) as exc:
        client.download(13, DIGEST, tmp_path / "bad")
    assert not (tmp_path / "bad").exists() and "private" not in str(exc.value)


def test_token_permissions_and_repository_scope(
    client: gh.Client, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    sent = []

    def never_send(request: Request, timeout: int) -> Response:
        sent.append(request)
        return Response(200, b"{}")

    monkeypatch.setattr(client._opener, "open", never_send)
    for path in (
        "/../private",
        "//outside.invalid/file",
        "https://outside.invalid/file",
        "/foo/%2e%2e/bar",
        "/test\r\n",
    ):
        with pytest.raises(gh.Blocked):
            client.get(path)
    token = tmp_path / "test-installation"
    token.chmod(0o644)
    with pytest.raises(gh.Blocked):
        client.get(PR)
    token.chmod(0o600)
    token.write_text("invalid")
    with pytest.raises(gh.Blocked):
        client.get(PR)
    assert not sent


def test_streaming_limit_and_secondary_redirect(
    client: gh.Client, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(gh, "MAX_ARTIFACT", len(BODY) - 1)
    replies = [
        Response(302, Location=STORAGE),
        Response(302, Location=STORAGE),
        Response(200, BODY),
    ]
    requests = []

    def send(request: Request, timeout: int) -> Response:
        requests.append(request)
        return replies.pop(0)

    monkeypatch.setattr(client._opener, "open", send)
    with pytest.raises(gh.Blocked, match="artifact-size"):
        client.download(13, DIGEST, tmp_path / "bad")
    assert len(requests) == 3
    assert all(not req.has_header("Authorization") for req in requests[1:])
    assert not (tmp_path / "bad").exists()
