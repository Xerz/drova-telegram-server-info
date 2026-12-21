"""Trusted release controller. Read-only GitHub evidence for a single repository."""

from __future__ import annotations

import hashlib
import json
import os
import re
import stat
import tempfile
import time
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Protocol
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener

REPO = "Xerz/drova-telegram-server-info"
REPO_ID = 625133266
API = f"https://api.github.com/repos/{REPO}"
MAX_ARTIFACT = 350 * 1024**2
MAX_METADATA = 16 * 1024**2
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
STORAGE = re.compile(
    r"(?:productionresultssa[0-9]+|pipelinesactions[0-9]+)\.blob\.core\.windows\.net"
    r"|(?:[a-z0-9-]+\.)+actions\.githubusercontent\.com"
    r"|objects\.githubusercontent\.com"
)


class Blocked(Exception):
    """Report only fixed categories, never HTTP error bodies or signed download URLs."""


class Reader(Protocol):
    def get(self, path: str) -> dict[str, Any]: ...


def _require(condition: object, category: str) -> None:
    if not condition:
        raise Blocked(category)


def _number(value: Any) -> int:
    if type(value) is not int or value <= 0:
        raise Blocked("identifier")
    return value


def _sha(value: Any) -> str:
    if not isinstance(value, str) or not re.fullmatch(r"[a-f0-9]{40}", value):
        raise Blocked("commit")
    return value


def _token(file: Path) -> str:
    # Each API call can pick up a freshly rotated installation token.
    with os.fdopen(os.open(file, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as f:
        info = os.fstat(f.fileno())
        _require(
            stat.S_ISREG(info.st_mode)
            and not info.st_mode & 0o077
            and info.st_uid == os.geteuid()
            and info.st_nlink == 1
            and info.st_size <= 4096,
            "token",
        )
        value = f.read(4097).strip()
    _require(re.fullmatch(rb"ghs_[A-Za-z0-9._-]+", value), "token")
    return value.decode("ascii")


class _NoRedirect(HTTPRedirectHandler):
    """Expose 302 responses for manual handling, including each storage hop."""

    def http_error_302(self, req: Any, fp: Any, code: int, msg: str, headers: Any) -> Any:
        return fp

    http_error_301 = http_error_302
    http_error_303 = http_error_302
    http_error_307 = http_error_302
    http_error_308 = http_error_302


def _storage_url(url: str) -> str:
    parts = urlsplit(url)
    _require(
        parts.scheme == "https"
        and parts.hostname
        and STORAGE.fullmatch(parts.hostname)
        and parts.netloc == parts.hostname
        and not parts.fragment
        and not any(ord(ch) <= 32 or ord(ch) == 127 for ch in url),
        "artifact-redirect",
    )
    return url


class Client:
    def __init__(self, token_file: Path):
        self._file = token_file
        self._opener = build_opener(ProxyHandler({}), _NoRedirect())

    @contextmanager
    def _open(self, url: str, *, api: bool) -> Iterator[Any]:
        try:
            request = Request(
                url, headers={"User-Agent": "drova-release-verifier", "Accept-Encoding": "identity"}
            )
            if api:
                _require(url == API or url.startswith(API + "/"), "api-url")
                request.add_unredirected_header("Authorization", "Bearer " + _token(self._file))
                request.add_header("Accept", "application/vnd.github+json")
                request.add_header("X-GitHub-Api-Version", "2022-11-28")
            else:
                _storage_url(url)
            with self._opener.open(request, timeout=30) as response:
                yield response
        except Blocked:
            raise
        except Exception:
            raise Blocked("github-unavailable") from None

    def get(self, path: str) -> dict[str, Any]:
        """An empty path reads metadata for this exact repository."""
        _require(
            path == ""
            or (
                re.fullmatch(r"/[A-Za-z0-9_.\-/]+(?:\?[A-Za-z0-9_=&.-]+)?", path)
                and all(part not in (".", "..") for part in path.partition("?")[0].split("/"))
                and "//" not in path
            ),
            "api-url",
        )
        with self._open(API + path, api=True) as response:
            _require(response.status == 200, "github-response")
            raw = response.read(MAX_METADATA + 1)
            _require(len(raw) <= MAX_METADATA, "metadata-size")
            value = json.loads(raw)
            if not isinstance(value, dict):
                raise Blocked("metadata")
            return value

    def download(self, artifact_id: int, digest: str, dest: Path) -> None:
        """Publish a new private ZIP only once its exact bytes have been verified."""
        _require(DIGEST.fullmatch(digest) and not os.path.lexists(dest), "artifact-destination")
        url = f"{API}/actions/artifacts/{_number(artifact_id)}/zip"
        deadline = time.monotonic() + 300
        for hop in range(4):
            with self._open(url, api=hop == 0) as response:
                if response.status in (301, 302, 303, 307, 308):
                    url = _storage_url(response.headers["Location"])
                    continue
                _require(hop and response.status == 200, "artifact-response")
                length = response.headers.get("Content-Length")
                if length is not None:
                    _require(0 < int(length) <= MAX_ARTIFACT, "artifact-size")
                total = 0
                sha = hashlib.sha256()
                with tempfile.NamedTemporaryFile(dir=dest.parent) as tmp:
                    while chunk := response.read(1024**2):
                        total += len(chunk)
                        _require(
                            total <= MAX_ARTIFACT and time.monotonic() < deadline, "artifact-size"
                        )
                        sha.update(chunk)
                        tmp.write(chunk)
                    _require(
                        total > 0 and (length is None or total == int(length)), "artifact-size"
                    )
                    _require("sha256:" + sha.hexdigest() == digest, "artifact-digest")
                    tmp.flush()
                    os.link(tmp.name, dest)
                return
        raise Blocked("artifact-redirect")


def _main(client: Reader) -> str:
    commit = client.get("/git/ref/heads/main")["object"]
    _require(commit["type"] == "commit", "main")
    return _sha(commit["sha"])


def _pr(client: Reader, number: int, *, closed: bool = False) -> dict[str, Any]:
    pr = client.get(f"/pulls/{_number(number)}")
    _require(
        pr["number"] == number
        and pr["user"]["login"] == "Xerz"
        and pr["draft"] is False
        and pr["merged"] is closed
        and pr["state"] == ("closed" if closed else "open"),
        "pr",
    )
    head, base = pr["head"], pr["base"]
    _require(
        head["repo"]["full_name"] == base["repo"]["full_name"] == REPO
        and head["repo"]["id"] == _number(base["repo"]["id"])
        and base["ref"] == "main"
        and head["ref"]
        and head["ref"] != "main",
        "pr-repository",
    )
    _sha(head["sha"])
    _sha(base["sha"])
    return pr


def _tree(client: Reader, sha: str) -> str:
    commit = client.get(f"/git/commits/{_sha(sha)}")
    _require(commit["sha"] == sha, "commit")
    return _sha(commit["tree"]["sha"])


def _files(client: Reader, tree: str) -> dict[str, tuple[str, str]]:
    payload = client.get(f"/git/trees/{tree}?recursive=1")
    _require(
        payload["truncated"] is False
        and payload["sha"] == tree
        and isinstance(payload["tree"], list),
        "tree",
    )
    files = {}
    seen = set()
    for entry in payload["tree"]:
        path, mode, kind = entry["path"], entry["mode"], entry["type"]
        sha = _sha(entry["sha"])
        _require(
            isinstance(path, str)
            and path not in seen
            and "\\" not in path
            and not any(ord(char) < 32 or ord(char) == 127 for char in path)
            and all(part not in ("", ".", "..") for part in path.split("/")),
            "tree-path",
        )
        seen.add(path)
        if kind == "tree":
            _require(mode == "040000", "tree-mode")
        else:
            _require(
                (kind == "blob" and mode in ("100644", "100755", "120000"))
                or (kind == "commit" and mode == "160000"),
                "tree-mode",
            )
            files[path] = (mode, sha)
    return files


def _list(data: dict[str, Any], key: str) -> list[dict[str, Any]]:
    rows = data[key]
    if (
        not isinstance(rows, list)
        or type(data["total_count"]) is not int
        or data["total_count"] != len(rows)
    ):
        raise Blocked("listing-incomplete")
    return rows


def _run(client: Reader, pr: dict[str, Any], filename: str) -> tuple[int, int]:
    expected = f".github/workflows/{filename}"
    workflow = client.get(f"/actions/workflows/{filename}")
    _require(workflow["path"] == expected and workflow["state"] == "active", "workflow")
    workflow_id = _number(workflow["id"])
    number = pr["number"]
    head = pr["head"]["sha"]
    base = pr["base"]["sha"]
    repo_id = pr["base"]["repo"]["id"]

    def bound(run: dict[str, Any]) -> bool:
        return (
            run["event"] == "pull_request"
            and run["workflow_id"] == workflow_id
            and run["path"] == expected
            and run["head_sha"] == head
            and run["repository"]["full_name"] == run["head_repository"]["full_name"] == REPO
            and run["repository"]["id"] == run["head_repository"]["id"] == repo_id
            and any(
                p["number"] == number
                and p["head"]["sha"] == head
                and p["base"]["sha"] == base
                and p["head"]["repo"]["id"] == p["base"]["repo"]["id"] == repo_id
                and p["base"]["ref"] == "main"
                and p["head"]["ref"] == pr["head"]["ref"]
                for p in run["pull_requests"]
            )
        )

    runs = _list(
        client.get(
            f"/actions/workflows/{workflow_id}/runs?event=pull_request&head_sha={head}&per_page=100"
        ),
        "workflow_runs",
    )
    matches = [r for r in runs if bound(r)]
    _require(matches, "workflow-binding")
    _require(len({_number(r["run_number"]) for r in matches}) == len(matches), "workflow-binding")
    newest = max(matches, key=lambda r: _number(r["run_number"]))
    run_id, attempt = _number(newest["id"]), _number(newest["run_attempt"])
    current = client.get(f"/actions/runs/{run_id}")
    _require(
        bound(current)
        and current["id"] == run_id
        and current["run_attempt"] == attempt
        and current["run_number"] == newest["run_number"]
        and all(
            r["status"] == "completed" and r["conclusion"] == "success" for r in (newest, current)
        ),
        "workflow-result",
    )
    return run_id, attempt


def discover(client: Reader, pr_number: int) -> dict[str, Any]:
    """Collect evidence only. Re-run immediately before approving a merge."""
    try:
        pr = _pr(client, pr_number)
        base, head = pr["base"]["sha"], pr["head"]["sha"]
        _require(base == _main(client) and base != head, "main")
        history = client.get(f"/compare/{base}...{head}")
        _require(
            history["status"] == "ahead"
            and history["behind_by"] == 0
            and history["merge_base_commit"]["sha"] == base,
            "ancestry",
        )
        tree = _tree(client, head)
        before, after = _files(client, _tree(client, base)), _files(client, tree)
        changes = {
            path: after[path][0] if path in after else "deleted"
            for path in sorted(before.keys() | after.keys())
            if before.get(path) != after.get(path)
        }
        _require(changes, "empty-diff")
        _run(client, pr, "ci.yml")
        run_id, attempt = _run(client, pr, "rust-candidate.yml")
        items = _list(client.get(f"/actions/runs/{run_id}/artifacts?per_page=100"), "artifacts")
        name = f"rust-pair-{head}-{run_id}-{attempt}"
        found = [a for a in items if a["name"] == name]
        _require(len(found) == 1, "artifact")
        artifact = found[0]
        source = artifact["workflow_run"]
        _require(
            source["id"] == run_id
            and source["head_sha"] == head
            and source["repository_id"] == source["head_repository_id"] == pr["base"]["repo"]["id"]
            and artifact["expired"] is False
            and _number(artifact["size_in_bytes"]) <= MAX_ARTIFACT
            and DIGEST.fullmatch(artifact["digest"]),
            "artifact",
        )
        now = _pr(client, pr_number)
        _require(
            now["head"]["sha"] == head and now["base"]["sha"] == base == _main(client), "stale"
        )
        return {
            "base": base,
            "head": head,
            "tree": tree,
            "changes": changes,
            "run_id": run_id,
            "attempt": attempt,
            "artifact_id": _number(artifact["id"]),
            "digest": artifact["digest"],
        }
    except Blocked:
        raise
    except (ValueError, TypeError, KeyError, AttributeError):
        raise Blocked("evidence-incomplete") from None


def merged(client: Reader, pr_number: int, candidate: dict[str, Any]) -> bool:
    """Any missing or conflicting evidence stops activation."""
    try:
        pr = _pr(client, pr_number, closed=True)
        sha = _sha(pr["merge_commit_sha"])
        return (
            pr["head"]["sha"] == _sha(candidate["head"])
            and _tree(client, sha) == _sha(candidate["tree"])
            and _main(client) == sha
        )
    except (Blocked, ValueError, TypeError, KeyError, AttributeError):
        return False
