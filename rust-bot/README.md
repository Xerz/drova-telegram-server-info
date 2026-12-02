# Drova Rust port (experimental)

A native Rust implementation using a **fresh** SQLite database. It lives alongside the Python bot; the production Compose setup and Python steam-watcher are unchanged. Do not start it with a production token or database as part of this experiment.

Check it from the repository root (Rust with edition 2024 support, Python 3 for the local stubs):
```sh
cargo fmt --manifest-path rust-bot/Cargo.toml -- --check
cargo test --locked --manifest-path rust-bot/Cargo.toml
cargo build --locked --manifest-path rust-bot/Cargo.toml
python3 rust-bot/tests/smoke.py rust-bot/target/debug/drova-telegram-rust
python3 rust-bot/tests/notice_smoke.py rust-bot/target/debug/drova-telegram-rust
```

The smoke tests run the actual executable against loopback-only fake APIs. They cover linking/unlinking, station selection, sessions, CSV, change confirmation (foreign callback, stale state, replay), feedback in DM and channel, and game digest queuing via watcher API v2. The tests use temporary databases and synthetic secrets.

For isolated development, launch the executable from a separate working directory. Supply its own TELEGRAM_BOT_TOKEN, BOT_SECRET_KEY (Fernet) and optional RUST_BOT_DB. RUST_BOT_DB defaults to data/drova-rust.sqlite3; populated foreign databases are refused. Configure TZ as needed. TELEGRAM_API_BASE and DROVA_BASE_URL can select test origins; HTTP is limited to loopback. Game notifications are off unless GAME_UPDATES_ENABLED=true with a STEAM_WATCHER_TOKEN and STEAM_WATCHER_URL. The watcher is not part of this crate.

Implemented: Telegram onboarding and encrypted profiles, station and session commands, scoped confirmation gates, account and prepaid reads, CSV/XLSX exports, feedback routing and separate channel opt-in, watcher-based game subscriptions and hourly digest queuing.

Not a drop-in replacement yet. No data migration is included by design. Some Telegram copy and keyboard flows differ, including channel binding by numeric ID and inline confirmations for actions. Optional GeoLite enrichment and some legacy command/UX details are not reproduced. Production API behavior, deployment packaging and feature-by-feature parity have not been verified.
