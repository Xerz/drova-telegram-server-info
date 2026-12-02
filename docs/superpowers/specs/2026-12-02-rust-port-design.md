# Drova Telegram bot Rust port

Port the current Telegram bot from Python revision `d3961a5` on the experimental `rust-port` branch. Keep `main`, deployed images and the Python Steam watcher unchanged. The Rust executable starts from a fresh SQLite database. It does not import the Python database, credentials, or subscriptions. It preserves the Telegram command/callback contract and talks to the existing watcher API.

Use a separate Rust crate while porting. This keeps the Python implementation runnable as a behavioral baseline and avoids switching Compose or publication jobs prematurely. An in-place cutover would make it harder to compare behavior and risk selecting the wrong image; reuse of the production database would couple the experiment to migration and rollback work that is out of scope.

Verify behavior against existing fixtures and simulated external APIs. Never contact live Telegram or Drova in automated tests, publish an image, or deploy from this branch. Fail closed for writes until owner, expected state, and confirmation contracts are verified. No plaintext secrets in storage or logs.
