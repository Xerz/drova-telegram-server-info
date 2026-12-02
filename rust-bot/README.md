# Drova Rust port (experimental)

This crate is isolated from the deployed Python bot and Python steam-watcher. It must not be used with a production Telegram token or database while parity is under development.

Run offline:
```sh
cargo test --locked --manifest-path rust-bot/Cargo.toml
cargo build --locked --manifest-path rust-bot/Cargo.toml
python3 rust-bot/tests/smoke.py rust-bot/target/debug/drova-telegram-rust
```

The smoke test supplies local Telegram and Drova HTTP servers, a synthetic bot token and Fernet key, and a temporary SQLite directory. For isolated development use a separate working directory and set TELEGRAM_BOT_TOKEN, BOT_SECRET_KEY and RUST_BOT_DB. RUST_BOT_DB defaults to data/drova-rust.sqlite3. The application rejects populated non-Rust databases. TELEGRAM_API_BASE and DROVA_BASE_URL can select test origins; HTTP is limited to loopback.

Current implementation: onboarding, encrypted profiles, station selection, session views, several station/account commands, initial CSV/XLSX exports, and confirmation-gated changes. Export layouts and UI copy are not yet at Python parity. The original Python bot, production Compose, image publish logic and steam-watcher remain unchanged.
