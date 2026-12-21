"""Validate deployment fixtures with Compose, without credentials or running containers."""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main() -> None:
    cases = json.loads((ROOT / "specs/v2/fixtures/runtime/deployment.json").read_text())
    with tempfile.TemporaryDirectory(prefix="drova-compose-") as directory:
        project = Path(directory)
        (project / "compose.yml").write_text((ROOT / "docker-compose.yml").read_text())
        for case in cases:
            (project / ".env").write_text(
                "\n".join(f"{key}={value}" for key, value in case["environment"].items())
            )
            for steam in (False, True):
                result = subprocess.run(
                    [
                        "docker",
                        "compose",
                        "-f",
                        str(project / "compose.yml"),
                        *(["--profile", "steam"] if steam else []),
                        "config",
                        "--format",
                        "json",
                    ],
                    cwd=project,
                    env={"PATH": os.environ["PATH"]},
                    check=True,
                    capture_output=True,
                    text=True,
                )
                services = json.loads(result.stdout)["services"]
                expected = case["images"] if steam else {"drova-bot": case["images"]["drova-bot"]}
                assert {name: service["image"] for name, service in services.items()} == expected
                for service in services.values():
                    assert "build" not in service
                    assert service["platform"] == "linux/amd64"
                    assert not service.get("ports")
                if steam:
                    watcher = services["steam-watcher"]
                    assert watcher["environment"]["UPDATE_PROVIDERS"] == case["environment"].get(
                        "UPDATE_PROVIDERS", "steam"
                    )
                    for key in ("EPIC_CLIENT_ID", "EPIC_CLIENT_SECRET"):
                        assert watcher["environment"][key] == case["environment"].get(key, "")
                    assert "TELEGRAM_BOT_TOKEN" not in watcher["environment"]
                    assert "BOT_SECRET_KEY" not in watcher["environment"]
                    assert watcher["volumes"][0]["source"] == "steam-watcher-data"
            print(f"{case['name']}: both Compose profiles passed")


def rust_overlay() -> None:
    with tempfile.TemporaryDirectory(prefix="drova-rust-compose-") as directory:
        project = Path(directory)
        for name in ("docker-compose.yml", "docker-compose.rust.yml"):
            (project / name).write_bytes((ROOT / name).read_bytes())
        bot_image = "ghcr.io/example/bot@sha256:" + "a" * 64
        watcher_image = "ghcr.io/example/watcher@sha256:" + "b" * 64
        providers = "steam,hoyo,wuwa,endfield,battlenet,bsg,epic,wargaming,lesta,nte"
        for enabled in ("false", "true"):
            selected = providers if enabled == "true" else "steam"
            (project / ".env").write_text(
                f"RUST_BOT_IMAGE={bot_image}\n"
                f"RUST_WATCHER_IMAGE={watcher_image}\n"
                f"GAME_UPDATES_ENABLED={enabled}\n"
                f"UPDATE_PROVIDERS={selected}\n"
                "EPIC_CLIENT_ID=test-id\nEPIC_CLIENT_SECRET=test-secret\n"
            )
            result = subprocess.run(
                [
                    "docker",
                    "compose",
                    "-f",
                    "docker-compose.yml",
                    "-f",
                    "docker-compose.rust.yml",
                    "--profile",
                    "steam",
                    "config",
                    "--format",
                    "json",
                ],
                cwd=project,
                env={"PATH": os.environ["PATH"]},
                check=True,
                capture_output=True,
                text=True,
            )
            services = json.loads(result.stdout)["services"]
            bot, watcher = services["drova-bot"], services["steam-watcher"]
            assert bot["image"] == bot_image
            assert watcher["image"] == watcher_image
            assert bot["environment"]["GAME_UPDATES_ENABLED"] == enabled
            assert bot["environment"]["RUST_BOT_REQUIRE_MIGRATED"] == "1"
            assert bot["environment"]["RUST_BOT_DB"] == "/data/drova_bot.rust.sqlite3"
            assert watcher["environment"]["UPDATE_PROVIDERS"] == selected
            for key, value in (
                ("EPIC_CLIENT_ID", "test-id"),
                ("EPIC_CLIENT_SECRET", "test-secret"),
            ):
                assert watcher["environment"][key] == value
                assert bot["environment"][key] == ""
            assert watcher["environment"]["RUST_WATCHER_REQUIRE_PREPARED"] == "1"
            assert watcher["volumes"][0]["source"] == "rust-steam-watcher-data"
            assert all(
                "build" not in service and not service.get("ports") for service in services.values()
            )
        print("Rust overlay: both images, preserved flags and separate stores passed")


if __name__ == "__main__":
    main()
    rust_overlay()
