# Feedback notifications

## Product and UX

`/feedback_notifications` requires a connected chat. Append it to the command list,
preserving all existing command ordering, and include it in `/help`.
The panel contains `Уведомления об отзывах`, `Сейчас: выключены/включены`,
`Новые оценки и комментарии после сессий на всех ваших станциях.`, a notification
example, a control row `Включить`, `Выключить`, channel status and `Канал отзывов`.
Desired-state callbacks are
idempotent and edit the same message. A suspended subscription explains the required
token update or explicit enable. Off always works without a Drova request.

Examples contain only that account's previously fetched data; before a snapshot is
available use a clearly labelled synthetic demonstration. Never embed pilot account
data in production examples or committed fixtures.

Notification: `Новый отзыв`, station, game, last six client ID characters, local
start/end dates and times, duration, billing, score, comment, client usage for
all owned stations and this station over 30 days. Ratings are five positions,
`⭐` filled and `☆` empty (3 = `⭐⭐⭐☆☆`). Missing score: `Оценка не указана`;
missing/whitespace-only comment: `Комментарий не оставлен`. Escape dynamic HTML.
Preserve the complete comment across independently valid messages under 3500 UTF-16
units including markup. Panel examples may use the first part of a long review.

Only finished sessions (`finished_on` present) with integer score 1..5 or a nonblank
comment qualify. Booleans, strings, floats and out-of-range scores normalize to null.
Send only the first observation per destination/account/session; edits or later comments
never produce another event. Freeze the first observed content for delivery retries.

## Polling and statistics

Run inside the bot, independently of game-update notifications, using saved encrypted
chat credentials. One task per enabled chat, at most four concurrent scans. Persist
poll start time: starts for a chat must be at least 60 seconds apart, also after
restart or off/on. No overlapping scans for a chat. A supervisor reconciles tasks
every five seconds; API and delivery failures must not stop other chats or polling.

Each scan uses `GET /session-manager/sessions?merchant_id=<owner>&limit=1000`, never
selected station or `/limit`. No per-station fallback or historical pagination. The
observed API caps results at 1000 even for larger limits. Reject foreign-owner or
duplicate-UUID snapshots without changing baseline. Resolve station/game names through
existing caches, refreshing missing names best-effort without failing feedback detection.

Use one injectable UTC clock for detection and statistics. Sum overlap of each matching
full client ID's sessions with `[now - 30 days, now]`; active sessions end at now,
negative durations contribute zero. Output total hours/minutes, not days. If 1000 rows
end inside the period, prefix both totals with `не менее`. Missing client ID yields
`Статистика клиента недоступна.`; never infer another client from its suffix.

## Persistence and lifecycle

Migration adds subscriptions, seen-session keys and durable delivery parts to bot SQLite.
Defaults are off. First successful scan after each explicit off->on establishes a
silent baseline. Already-on is a no-op. Record seen keys and all pending message parts
atomically. Keep baseline/seen keys, parts, retry times and status across bot restarts.
Downtime while on catches up within the current API window, without reinitialization.

Off cancels pending delivery and invalidates in-flight results. Logout clears all
feedback state. A different account clears state and starts off. Replacing credentials
for the same owner preserves preference, baseline, seen and pending delivery, invalidates
old in-flight scans and resumes an authentication suspension. Token renewal is conditional
on current account, subscription generation and encrypted credential snapshot. A stale
renewal must never overwrite newer credentials or resurrect a logged-out profile.

Serialize settings, sends, logout and account replacement using the shared per-chat
lock. Before accepting a scan or sending a part recheck account and subscription.
Never hold a SQLite transaction over network I/O. Persist each sent part separately;
honor `retry_after`, otherwise back off from 60 seconds to one hour. A failed earlier
part prevents later parts overtaking it. TelegramForbidden suspends polling/delivery
until explicit enable; final Drova authorization/permission errors suspend until valid
same-account token replacement or explicit enable. Transient API errors preserve state
and allow already queued delivery. API token renewal keeps the existing one-retry rule.

Telegram HTML errors use plain-text fallback with link previews disabled. As with existing
digests, a crash between Telegram accepting a part and local commit can duplicate it;
no exactly-once transport promise. One bot instance per database. Gracefully cancel and
await supervisor/chat tasks before closing Telegram/storage. Store only rendered delivery
text and session keys, not raw dumps, full client IDs or IPs. Log safe error codes,
counts and hashed chat IDs. No production dependency on `DROVA_DEV_TOKEN`.

## Acceptance

Follow spec -> synthetic fixtures -> failing tests -> implementation -> passing tests.
Cover score normalization/stars; missing text/score; escaped/long comments; midnight;
30-day overlap, active sessions, suffix collisions and partial coverage; auth/menu and
both desired-state callbacks; silent enable/re-enable; late review on old session;
edit dedup; atomic ingestion/restart/partial retry; 429/block/auth errors; cross-chat
isolation, four-scan concurrency and persisted minute spacing; off/logout/account/token
races; migration of existing populated database; runtime cancellation. Full offline
pytest, ruff and mypy are required. Live checks remain opt-in and read-only. Deployment
is a separate action.

## Channel publication

The personal panel retains its example and desired-state buttons and adds the channel
status and `Канал отзывов`. No new command; command ordering stays unchanged. One channel
per connected merchant profile, for all its stations, independent of personal delivery.
A Telegram channel can belong to only one merchant profile, including disabled bindings.
Native Telegram reactions are configured by channel administrators; the bot does not
subscribe to reaction updates or change reaction settings.

All newly rendered personal/channel notifications use a bold station link to
`https://drova.io/stations/{percent-encoded UUID}`, without link previews. Do not render
any session status. Billing, rating and `Комментарий:` are consecutive lines, without
blank lines around the rating. Personal usage says `Все ваши станции`; channel usage
says `Все наши станции`. Both use the existing fields, statistics and lossless splitting.
The renderer accepts an explicit recipient kind. Plain fallback strips supported HTML
and preserves station link URLs. Existing frozen delivery text is not rewritten.

### Private setup wizard

Only the connected merchant's private chat may manage publication. `Канал отзывов`
opens a channel panel with current title/status/example, `Включить`/`Выключить`,
`Сменить канал`, `Отключить канал`, `Назад`; without a binding show `Подключить канал`.
The connect/change wizard has a native reply-keyboard `Выбрать канал` button requesting
channel selection and bot administrator publication rights, plus `Отмена`. Forwarding a
channel message is a fallback; trust only Telegram's MessageOriginChannel, never text,
usernames, forwarded-user names or hidden origins. Both public/private channels work.

Persist a random request ID/nonce, initiating user, Drova account, candidate channel and
15-minute expiry in SQLite. New wizard replaces the old draft. Validate chat type, owner
or administrator publication rights of the initiating user, and bot administrator
publication rights using Telegram reads. Show candidate title and channel-specific
preview privately with `Включить публикацию`, `Выбрать другой`, `Отмена`. Revalidate on
confirmation and enable atomically. No setup/test posts. Reject expired, replayed,
foreign-user/account and stale-binding confirmations; remove temporary reply keyboards
when the wizard ends. Old binding keeps working until replacement is confirmed.

Successful confirmation returns to the current channel panel in the same edited
message. Personal and channel settings are read again without mutation arguments
when revisited or reached by Back, including after enabling, disabling or
disconnecting a channel. Keep a rejected operation's message visible; Back from
that message reloads settings and never retries the rejected operation.

Desired-state buttons are idempotent. Off retains binding, cancels only its pending
parts and invalidates in-flight work. Disconnect removes binding and channel state.
First enable/re-enable/replacement silently baselines only that recipient. A repeated
confirmation cannot resurrect a disconnected binding. Same-account token replacement
preserves binding and preferences; logout/account change clears binding/draft/delivery.

### Shared polling, independent recipients

Migration `0005_feedback_channels` follows `0004_feedback_notifications`. Preserve
personal settings, seen keys, exact queued text, retry state and polling timestamps;
invalidate cached examples in the previous format (show a labelled demo until a fresh scan);
create no channel bindings. Explicit destination records carry kind, target Telegram ID,
owner profile/account, enabled/initialized/suspended flags and generation. Seen keys and
outbox parts belong to a destination. A shared source owns credential generation,
auth suspension, last scan times and separately rendered example caches.

One existing bounded 1000-session/minute scan serves all enabled, unsuspended recipients
of a profile, including channel-only mode. Each recipient has an independent silent
baseline, deduplication and multipart retry queue. Freeze/render both variants from the
same snapshot and clock. Atomically persist seen keys and messages, guarded by source
credentials and each recipient generation. Enabling/disabling one recipient must not
reset the other. Persist minute spacing even when all recipients are off.

Deliver each recipient separately; a failed/delayed part blocks only its own queue.
Before each channel part recheck current binding/account/generation and user/bot rights.
Network failures retry; lost access suspends the channel and cancels its pending parts.
Handle channel `my_chat_member` updates to suspend on lost bot publication rights, never
automatically resume. Resume requires explicit enable, rights check and a quiet baseline.
A blocked private recipient must not suspend channel delivery, or vice versa. Final Drova
authorization errors suspend the shared source; valid same-account credentials resume
without discarding baselines or queues. No database transaction spans network I/O.
Serialize delivery/settings/credential changes with the existing per-profile lock.
Do not route channel posts into merchant commands. Subscribe to `my_chat_member` but
not channel posts/reactions. Preserve safe logging and graceful task cancellation.

### Channel acceptance

Add synthetic Telegram fixtures for native selection, forward origins, rights, membership
loss and HTML previews. Test private auth and wizard actions, public/private channels,
expiry/replay/foreign actor, failed rights reads and confirmation rechecks, binding
uniqueness, cancellation/replacement/disconnect and stale buttons. Test four delivery
combinations, shared API request/minute/concurrency, independent baselines/seen/retries,
permissions loss and suspension, account/token/logout races and restart/migration of a
populated 0004 database. Verify compact personal/channel HTML, star whitespace, URLs,
long comments and plain fallback. Run full offline pytest, ruff and mypy. Publication
and production deployment remain a separate action.

### Panel parity

The personal settings show their current state, purpose, connected channel summary, and a labelled synthetic example using the same renderer as real notices. The separate channel settings show the safely verified channel title and state (or not connected), posting/reaction guidance and a channel-specific synthetic example; the channel connection preview uses the same labelled sample. A suspended state gives a truthful general recovery hint when the stored pause reason is unavailable. Existing channel permission and stale callback protections remain in force.
