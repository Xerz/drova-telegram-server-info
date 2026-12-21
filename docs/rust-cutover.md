# Rust bot and Steam watcher: one Compose switch

This is a release candidate, not instructions to run against production immediately. Both services
switch together. Testing with copies does not require opening a live Drova or Telegram session.
Do not start a second Telegram poller using the production bot token.

## Preflight, before any downtime

- Build the two images from one tested Git revision. Record both immutable image digests (or use
  the two local image IDs for rehearsal). Confirm the images target the production host's platform.
- On the host, record the installed Python image IDs, Compose project name, relevant mount paths,
  database schema revisions, and the effective `UPDATE_PROVIDERS` and `GAME_UPDATES_ENABLED`.
  Do not dump the full container environment or `.env`. A running watcher does not mean game notices
  are enabled. Preserve the enabled providers. The default is `steam`. The complete set is
  `steam,hoyo,wuwa,endfield,battlenet,bsg,epic,wargaming,lesta,nte`. The watcher refuses
  unknown active objects and configurations that would silently drop an active provider.
  If Epic is enabled, verify its operator-supplied client credentials are available to the
  watcher. Missing credentials preserve the Fortnite baseline and report a coverage error.
- Preserve the original Python Compose configuration and both Python stores. The base Compose
  file is unchanged. The Rust overlay uses a different bot file and watcher volume: prevent a
  previous rehearsal from being confused with the final migrated files.
- Rehearse on isolated copies with fake APIs. Verify the paired images, profile/token handling,
  feedback destination and multipart retry ordering, Steam journal continuity, Telegram command
  menu and activation gating. Do not copy production data or keys off-host. If the private key
  is supplied through an environment file for offline import, use a protected local file with
  only the needed variable. Do not put its value on the command line.
- Do not schedule cutover if an import check fails. The current importer explicitly rejects
  unsettled exports, active channel setup drafts, and game events that Python has not attached
  to a digest. Leave Python in place; let work settle or reconcile the affected rows in a
  rehearsed maintenance procedure. Never delete rows just to make import succeed.

## At an approved maintenance window

1. Stop **both** old services with the original Docker Compose project, and verify neither SQLite
   DB still has active writers. Take both snapshots as one pair, using
   `python3 scripts/snapshot_rust_cutover.py --bot <host-bot-db> --watcher <host-watcher-db> --out <new-private-directory>`.
   If a named volume isn't readable on the host, mount it read-only in a temporary trusted
   container for the SQLite backup. Do not copy just the main file of a WAL-mode database.
2. Run the bot import using the Rust image, offline. For example, with read-only snapshots and a
   writable private destination mount:
   ```sh
   docker run --rm --network none --env-file "$BOT_KEY_ONLY_FILE" \
     -v "$SNAPSHOTS:/snapshot:ro" -v "$RUST_BOT_DIR:/destination" "$RUST_BOT_IMAGE" \
     --import-python /snapshot/bot.sqlite3 /destination/drova_bot.rust.sqlite3
   docker run --rm --network none -v "$RUST_BOT_DIR:/destination:ro" "$RUST_BOT_IMAGE" \
     --check-migrated /destination/drova_bot.rust.sqlite3
   ```
   `RUST_BOT_DIR` must resolve to the original bot's `/data` bind mount for that Compose project.
   Put the watcher snapshot at `/data/steam_watcher.sqlite3` in the **new** volume mounted by
   `docker-compose.rust.yml`, with ownership permitting UID 10001 to write. Do not populate
   it by starting the watcher on a blank volume. Check file permissions before startup.
   Use the watcher image with `--network none` and `--check-db /data/steam_watcher.sqlite3`
   against the standalone snapshot. Run `--prepare-db` on a writable copy with the intended
   `UPDATE_PROVIDERS` to validate enabled coverage or upgrade the older supported schema.
   Rerun the offline check. The overlay's watcher will not initialize an empty volume at startup.
3. Before activation, verify the prepared Compose configuration points to the two candidate images
   and both migrated stores, and retain the original images, files and verified checksums.
   Use the same Compose project name and the original non-secret settings. Start both together
   with `docker compose -f docker-compose.yml -f docker-compose.rust.yml --profile steam up -d --no-build`.
   Inspect startup errors and readiness; the two containers' existence alone doesn't prove the bot
   can read its profiles or advance the watcher journal.

## Rollback boundary

If readiness or import fails **before** starting the Rust pair, resume the stopped Python pair
using the original configuration and state. No Telegram requests were made by the offline import.

Once Rust has registered commands, polled or sent anything, stop both Rust services and preserve
both Rust files before deciding what to resume. Restoring SQLite does not rewind confirmed Telegram
updates, undo already delivered messages, or restore a custom Telegram menu. Reconcile command menu,
polling offset effects, outbox records and watcher cursor/journal before resuming the Python pair.
Do not restart Python blindly from the old outbox after a live send. The Python startup normally
re-registers its default command menu. No online rollback should be treated as lossless without a
successful rehearsal of the relevant case.
