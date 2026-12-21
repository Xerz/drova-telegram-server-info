from __future__ import annotations

from pathlib import Path


def test_only_read_only_pull_request_workflows_with_pinned_actions() -> None:
    import re

    workflows = Path(__file__).resolve().parents[1] / ".github/workflows"
    for name in ("ci.yml", "rust-candidate.yml"):
        workflow = (workflows / name).read_text()
        assert "pull_request:" in workflow and "branches: [main]" in workflow
        assert "pull_request_target" not in workflow
        assert "contents: read" in workflow
        assert "persist-credentials: false" in workflow
        assert "github.event.pull_request.head.sha" in workflow
        assert not re.search(r":\s*write\b", workflow)
        assert "secrets." not in workflow
        assert "self-hosted" not in workflow
        assert "--run-live" not in workflow
        actions = re.findall(r"uses: (\S+)", workflow)
        assert actions and all(re.fullmatch(r"[\w/-]+@[0-9a-f]{40}", a) for a in actions)
    ci = (workflows / "ci.yml").read_text()
    for gate in ("pytest", "ruff check", "mypy src tests", "python scripts/check_compose.py"):
        assert f"uv run --frozen {gate}" in ci
    assert "docker/login-action" not in ci and "ghcr.io" not in ci
    rust = (workflows / "rust-candidate.yml").read_text()
    for gate in (
        "cargo fmt --check",
        "cargo test --locked",
        "cargo build --locked",
        "docker build --platform linux/amd64",
        "org.opencontainers.image.revision",
    ):
        assert rust.count(gate) == 2
    for gate in (
        "check advisories sources",
        "release_health.py",
        "release_smoke.py",
        "rehearse_rust_import.py",
        "rust-pair-",
        "docker image save",
        "sha256sum",
    ):
        assert gate in rust
    assert rust.index("scripts/rehearsal_images.py") < rust.index("actions/upload-artifact")
    assert "continue-on-error" not in rust
    assert "docker push" not in rust and "docker login" not in rust


def test_dockerfile_keeps_runtime_contract() -> None:
    root = Path(__file__).resolve().parents[1]
    dockerfile = (root / "Dockerfile").read_text(encoding="utf-8")

    assert "FROM python:3.12-slim" in dockerfile
    assert "RUN pip install --no-cache-dir uv" in dockerfile
    assert "RUN uv sync --frozen --no-dev" in dockerfile
    assert 'VOLUME ["/data"]' in dockerfile
    assert "HEALTHCHECK" in dockerfile
    assert "python -m drova_bot.tools.healthcheck" in dockerfile
    assert 'CMD ["drova-bot"]' in dockerfile


def test_dockerignore_excludes_secrets_and_runtime_data() -> None:
    root = Path(__file__).resolve().parents[1]
    entries = set((root / ".dockerignore").read_text(encoding="utf-8").splitlines())

    assert {"build", "**/*.sqlite*", "**/*.mmdb", "content", ".playwright-mcp"} <= entries
    assert ".env" in entries
    assert ".env.specing" in entries
    assert "persistentData.json" in entries
    assert "data" in entries
    assert "GeoLite2-City.mmdb" in entries
    assert "specs/v2/fixtures/api/raw" in entries


def test_watcher_is_private_optional_and_has_separate_image() -> None:
    root = Path(__file__).resolve().parents[1]
    compose = (root / "docker-compose.yml").read_text()
    watcher = (root / "Dockerfile.steam-watcher").read_text()
    assert 'profiles: ["steam"]' in compose
    assert "steam-watcher-data:/data" in compose
    assert "GAME_UPDATES_ENABLED" in compose
    assert "ports:" not in compose
    assert "STEAM_WATCHER_TOKEN" in compose
    assert "steamcmd_linux.tar.gz" in watcher
    assert "USER steam" in watcher
    assert "drova_bot.steam_watcher.healthcheck" in watcher
    assert "build:" not in compose
    assert compose.count("platform: linux/amd64") == 2
    assert "image: ${IMAGE_REPOSITORY:-ghcr.io/xerz/drova-telegram-server-info}" in compose
    assert "}:${IMAGE_TAG:-latest}" in compose
    assert "}-steam-watcher:${IMAGE_TAG:-latest}" in compose
