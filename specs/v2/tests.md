# Tests Spec

## Pipeline

Every feature follows:

```text
spec -> fixture -> failing test -> implementation -> passing test
```

No command handler is considered done without handler tests and renderer tests.

## Test Groups

- Domain unit tests: duration, state flags, product flags, station sorting, Geo fallback.
- Renderer snapshot tests: `/sessions`, `/current`, `/disabled`, `/stations`, errors.
- API client tests: request path/query/header, response parsing, token renewal, typed errors.
- Storage tests: migrations, token encryption, legacy import.
- Handler tests: command arguments, auth middleware, callback flows.
- Export tests: CSV columns, XLSX headers/formulas, async job behavior.
- Live contract tests: explicitly opt-in and use `.env.specing`.

## Fixture Usage

- `fixtures/api/` are live sanitized API fixtures copied from current sampling.
- `fixtures/ui/` are small deterministic fixtures for renderer and handler snapshots.
- Tests must not depend on raw live dumps.
- Tests must not require internet unless marked live contract.

## Required Acceptance Gates

- Feedback commands, callbacks, renderers, API parsing, storage and task lifecycle:
  the complete acceptance matrix is in `feedback-notifications.md`.

- `/token` valid and invalid flows.
- `/logout` removes token and selected station.
- `/station` paginated picker and all-stations selection.
- `/limit` valid and invalid inputs.
- `/sessions` full and short mode, including exactly 300 seconds, active elapsed time,
  empty results, day boundaries in a non-UTC timezone, and continuous page numbering.
- GeoIP tests use synthetic City and ASN files; cover IPv4/IPv6, single/malformed/missing
  databases, HTML escaping, absent IP, and no full IP outside the owner's private session view.
- Exercise main menu → sessions → station picker → Back → Back on one Telegram message.
  Cover independent messages, cross-user and stale callbacks, refresh without a history entry,
  shifted page bounds, and a persisted station choice without losing the filter.
  Refresh two independent current/session messages after process restart and cache loss;
  retain session page/filter/station, make fresh reads, and reject old revision, foreign
  message, changed merchant, and stale confirmation without writes.
- Open menu and confirmation flows through their slash commands, traverse all logical parents
  in place, and verify cancelling a preview never executes it. Test a retryable navigation
  failure and a dashboard that exceeds Telegram's single-message limit before bounding.
- `/sessions` renders city and ASN provider organization independently when available.
- `/sessions` station switcher for all-stations and one-station modes, preserving short mode.
- `/current` dashboard with mixed station states.
- `/current` renders city and ASN provider organization without exposing raw client IP.
- Publish confirmation success, cancel and stale-state failure.
- `/station_manage` station picker, station panel, publication, desktop/update toggles,
  games entrypoint, source preview and description draft callbacks.
- `/account_menu` button actions for billing, usage and unused promocodes, with account
  buttons kept under result messages.
- `/disabled` empty and non-empty states.
- `/stations` endpoint grouping.
- `/promocode <minutes>` validates integer minutes, issues one code and renders it monospace.
- `/promocodes` lists unused codes monospace.
- All export variants.
- Observe committed credentials from another connection before the only retry.
  Cover a subsequent 401, a failed read, an ambiguous refresh across restart,
  a stale credential and a second chat that must remain usable.
  Exercise HTTP 200 with a failed verification both with and without a
  conflicting token. Check secret removal, private reconnect instructions,
  and that neither the provider message nor the token reaches chat or logs.
- Verify same-owner reconnect and account change with queued feedback and game
  notifications, a suspended channel and a selected station.
- Telegram HTML fallback.
- BotFather command list starts with `/sessions`, `/current`, `/account_menu`, `/usage`,
  `/help`, contains every command once, and preserves all remaining commands.
- Telegram `message is not modified` skips HTML fallback and produces one
  `Ничего не изменилось.` callback toast.

## Live Contract Safety

- Read-only live tests can run for account, products, servers, sessions, server products,
  endpoints and unused promocodes.
- Write live tests must only target `TEST_STATION_UUID`.
- Station-product write live tests may use `TEST_PRODUCT_UUID` or any product returned for
  `TEST_STATION_UUID` when no product UUID is configured.
- Write live test must use `try/finally` rollback and fail if rollback verification fails.
- CI must not run live tests by default.

## Deployment Acceptance

- Compose uses published GHCR images for both services, with one shared tag and no builds.
- Check default images and custom repository/version interpolation against
  `fixtures/runtime/deployment.json` using `docker compose config` without starting services.
- CI publication depends on passing tests; main and published releases have explicit tag
  policies. Releases do not move latest, and branch/PR runs do not publish images.

## Steam Updates Acceptance

Every `/game_updates` command and mode/select/page callback requires auth, renderer and handler
tests. Test source/delivery atomicity, cursor reset, hourly catch-up, retries and cancellation.
Steam metadata live checks are opt-in; the full matrix is in `steam-updates.md`.

## Multi-platform game updates

See `platform-updates.md` for the API v2 extension, linked launcher subscriptions,
provider registry and backwards-compatible migration/delivery requirements.

Channel setup, independent recipient delivery, populated migration and shared polling acceptance are defined in `feedback-notifications.md`.
