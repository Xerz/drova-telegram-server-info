# Drova Rust candidate

This branch builds a native Rust Telegram bot and a separate native Rust Steam watcher.
The original Python Compose services remain the default. Do not start a second poller
with the real Telegram token. Read [the single-switch runbook](../docs/rust-cutover.md)
before preparing existing databases or starting a candidate service.

Tests from the repository root (Rust with edition 2024 support and Python 3):
```sh
cargo test --locked --manifest-path rust-bot/Cargo.toml
cargo test --locked --manifest-path rust-watcher/Cargo.toml
cargo build --locked --manifest-path rust-bot/Cargo.toml
cargo build --locked --manifest-path rust-watcher/Cargo.toml
python3 rust-bot/tests/smoke.py rust-bot/target/debug/drova-telegram-rust
python3 rust-bot/tests/notice_smoke.py rust-bot/target/debug/drova-telegram-rust
python3 rust-bot/tests/watcher_backlog_smoke.py rust-bot/target/debug/drova-telegram-rust
python3 rust-watcher/tests/smoke.py rust-watcher/target/debug/steam-watcher-rust rust-bot/target/debug/drova-telegram-rust
uv run python scripts/rehearse_rust_import.py --bot rust-bot/target/debug/drova-telegram-rust --watcher rust-watcher/target/debug/steam-watcher-rust
```

The smoke tests run the real binaries on loopback with synthetic secrets and data.
They cover stored profiles, callbacks and confirmation guards, CSV/XLSX, feedback in
DM and channels, journal continuity, catch-up over 10,001 watcher events, and actual
delivery from the paired Rust services to fake Telegram.

For an isolated fresh database, start the bot in its own working directory with
`TELEGRAM_BOT_TOKEN`, `BOT_SECRET_KEY` (Fernet) and optional `RUST_BOT_DB` (default
`data/drova-rust.sqlite3`). Populated foreign databases are refused. Configure
`TZ` if needed. `TELEGRAM_API_BASE` and `DROVA_BASE_URL` can select test origins;
HTTP is limited to loopback. Game notices are off unless `GAME_UPDATES_ENABLED=true`
with `STEAM_WATCHER_TOKEN` and `STEAM_WATCHER_URL`.

The migration command opens the Python snapshot read-only and refuses to overwrite an
existing output. The original snapshots remain the rollback inputs. The watcher handles
the Steam provider only. Optional GeoLite enrichment, some detailed Python formatting and
other UX behavior are not drop-in equivalent. Production configuration and deployment
require separate confirmation and verification.
