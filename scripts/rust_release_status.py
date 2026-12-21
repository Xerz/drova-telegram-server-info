"""Publish one external release gate status and check the classic main protection rule."""

from __future__ import annotations

import json
from pathlib import Path
from urllib.request import ProxyHandler, Request, build_opener

from scripts import rust_release_github as gh

CONTEXT = "drova/release-gate"
DESCRIPTIONS = {
    "pending": "Release verification in progress",
    "success": "Release verification passed",
    "failure": "Release verification failed",
    "error": "Release verification unavailable",
}


def verify_protection(client: gh.Reader, app_id: int) -> None:
    """Require the named check from exactly this App, with no administrative or PR bypass."""
    gh._number(app_id)
    try:
        rule = client.get("/branches/main/protection")
        status = rule["required_status_checks"]
        checks = status["checks"]
        reviews = rule["required_pull_request_reviews"]
        count = reviews["required_approving_review_count"]
        if "bypass_pull_request_allowances" in reviews:
            gh._require(
                reviews["bypass_pull_request_allowances"] == {"users": [], "teams": [], "apps": []},
                "protection",
            )
        else:
            # Classic bypass lists apply only to organization-owned repositories.
            repo = client.get("")
            gh._require(
                gh._number(repo["id"]) == gh.REPO_ID
                and repo["full_name"] == gh.REPO
                and repo["owner"]["type"] == "User"
                and repo["owner"]["login"] == gh.REPO.partition("/")[0],
                "repository-owner",
            )
        gh._require(
            rule["enforce_admins"]["enabled"] is True
            and rule["allow_force_pushes"]["enabled"] is False
            and rule["allow_deletions"]["enabled"] is False
            and type(count) is int
            and count >= 0
            and status["strict"] is True
            and isinstance(checks, list),
            "protection",
        )
        selected = [check for check in checks if check["context"] == CONTEXT]
        gh._require(
            len(selected) == 1 and gh._number(selected[0]["app_id"]) == app_id,
            "required-status",
        )
    except gh.Blocked:
        raise
    except Exception:
        raise gh.Blocked("protection-unavailable") from None


def publish(token_file: Path, head: str, state: str) -> None:
    """One POST. An unconfirmed write requires reconciliation by the caller."""
    gh._sha(head)
    gh._require(isinstance(state, str) and state in DESCRIPTIONS, "status-state")
    body = {"context": CONTEXT, "state": state, "description": DESCRIPTIONS[state]}
    try:
        request = Request(
            f"{gh.API}/statuses/{head}",
            method="POST",
            data=json.dumps(body).encode("utf-8"),
            headers={
                "Accept": "application/vnd.github+json",
                "Content-Type": "application/json",
                "Accept-Encoding": "identity",
                "User-Agent": "drova-release-verifier",
                "X-GitHub-Api-Version": "2022-11-28",
            },
        )
        request.add_unredirected_header("Authorization", "Bearer " + gh._token(token_file))
        opener = build_opener(ProxyHandler({}), gh._NoRedirect())
        with opener.open(request, timeout=30) as response:
            gh._require(response.status == 201, "status-response")
            raw = response.read(65537)
            gh._require(len(raw) <= 65536, "status-size")
            created = json.loads(raw)
            gh._require(
                gh._number(created["id"])
                and all(created[key] == value for key, value in body.items()),
                "status-mismatch",
            )
    except gh.Blocked:
        raise
    except Exception:
        raise gh.Blocked("status-unconfirmed") from None
