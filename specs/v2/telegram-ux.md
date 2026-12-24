# Telegram UX Spec

## Message Style

- All user-facing text is Russian.
- Use concise status headers, then data lines.
- Use Telegram HTML only; every dynamic value is escaped.
- If Telegram rejects HTML, send plain text fallback and log `telegram_html_fallback`.
- If an inline refresh is rejected with Telegram `message is not modified`, do not use the
  HTML fallback. Keep the message unchanged and answer the callback once with the toast
  `Ничего не изменилось.`.
- Do not expose raw token, full IP, email, wallet, stack trace or request URL with credentials.

## Command Menu

- BotFather commands start with `/sessions`, `/current`, `/account_menu`, `/usage`, `/help`
  in that exact order. Remaining registered commands keep their existing relative order.

## Onboarding

`/start` when not connected:

```text
Бот Drova для владельца станций.

Чтобы подключиться, отправьте:
/token <proxy_token>

Токен дает доступ к вашему кабинету. Используйте только своего бота или доверенный инстанс.
```

`/start` when connected:

```text
Бот подключен.
Станций: {station_count}
Выбор: {selected_station_or_all}
Лимит сессий: {limit}
```

## Station Picker

- `/station` opens inline list with one station per row.
- Add first row: `Все станции`.
- Add pagination when stations > 8.
- Button text format:
  - online published: `{name}`
  - unpublished: `{name} · скрыта`
  - not listen/busy/handshake: `{name} · {state}`
- Callback data uses stable factory fields: action, station id or page.

## Sessions

- Header: `Последние {limit} сессий · {station_or_all} · стр. {page}`.
- Render at most five sessions per page. Number them continuously across pages.
- Drova sessions API has no offset/cursor; every page callback must make a fresh request.
- If the requested page is out of range after filtering, render the nearest existing page.
- Show a clear empty state on page 1. Group sessions by date in the profile timezone.
- Per session line group:
  - bold numbered game title, station, and short client ID in monospace;
  - optional IP line, only in the authenticated owner's private session view;
  - local start and end times (or `сейчас` while active) and compact elapsed time;
  - billing and status with emoji labels, and feedback when present.
- Enrich IP locally only, using the optional City and ASN databases configured through
  `GEOLITE_CITY_DB` and `GEOLITE_ASN_DB`. Prefer the Russian city, then English.
  When one lookup is unavailable, keep the other; when neither resolves, show only the IP.
  Skip the line if there is no IP. Escape dynamic values. Do not expose full IP in
  `/current`, errors, logs, shared chats, or to another user.
- Buttons: `Обновить`, `← Страница` and `Страница →` when applicable,
  `Скрыть короткие` or `Показать все`, `Все станции` and `Выбрать станцию`.
  Short mode includes only sessions strictly longer than five minutes.
- The station picker preserves the caller's filter. A choice persists the station and
  returns to the refreshed list in the same filter. Back without a choice restores the
  previous page, filter and station without writing a preference.

## Inline navigation

- Put one separate `Назад` button at the bottom of nested screens. Edit the same
  message when returning to the previous screen, including the main menu.
- Scope navigation to the author, chat and message. A stale or foreign callback cannot
  change state or reapply a side effect. Refresh and page changes replace the current
  screen rather than adding history. Back restores a screen, not an action.
- Keep an old screen recoverable if updating it fails. Distinguish page controls from Back.
- Refresh on the current dashboard and session list remains usable on the same message
  after inactivity, cache eviction and bot restart. Restore only the read-only view,
  preserving session filter, selected station and page (clamp against fresh data).
  Never restore or replay a confirmation. Bind recovery to the private chat, current
  merchant and the bot's own message keyboard; reject foreign or superseded controls.
  If recovery is impossible, acknowledge with a short instruction to reopen the menu.
- Slash commands that open menus, details or confirmation screens use the same message-scoped
  navigation as inline entry. A directly opened screen has its logical parent, or the main menu
  if it is already top-level. This applies to account screens, station selection/management,
  game details and updates, feedback settings, and confirmation previews. A text-only result
  or a document is not a new menu. Back does not reissue a slash-command mutation.
- Cancel staged confirmations and input flows when leaving their screen. Keep the account,
  selected station, callback revision and existing operation checks in force after Back and
  after reopening a screen. A reply keyboard or forwarded-message wizard may accept input in a
  separate Telegram message; paint the navigable inline screen on its original message.
- Read-only controls remain retryable after a failed fetch or definitive failed edit. Never
  replay a mutation on an uncertain acknowledgment. Large inline views must stay within one
  editable Telegram message; separate page controls from Back.

## Current Dashboard

- Shows all stations sorted by display name.
- Each station line includes index, publication marker (`🌐` published, `🔒` hidden), station
  state, latest game, latest session city and ASN provider organization when known, start time
  and duration.
- Current dashboard must not display raw client IP addresses.
- When the latest session has a client ID, show only an escaped, monospace suffix
  of up to six characters with a leading ellipsis. Never show the entire ID, even
  when it has six or fewer characters. Omit the field for a missing ID.
- Empty station sessions render `нет сессий`.
- API failure for one station renders `ошибка загрузки`, not a full command failure.
- Buttons:
  - `Обновить`
  - `Управление станциями`

## Account

- `/account` shows account billing data from prepaid/accounting endpoints.
- Include prepaid minute stats: available-to-sell minutes, sold minutes, used minutes, and
  minute balance when Drova returns it.
- Include up to five opened payment deals with created date, gross amount and payout amount.
- Include up to five latest prepaid minute settlements with date, minutes and source
  (`заказ` / `без заказа`).
- Redacted or unavailable monetary values render as `скрыто`.
- Balance and unused promo-code reads use the authenticated accounting endpoints
  without depending on station listing, including when station listing is unavailable.
  Usage statistics and station operations still require the appropriate station data.

## Usage Statistics

- `/usage` shows backend-prepared usage statistics.
- The summary includes today, week and month total sessions and total usage duration.
- Month details include top stations and top games sorted by usage duration.
- Product ids and station ids are shown only when a cached title/name is unavailable.
- Redacted income values are not shown.

## Promocodes

- `/promocode <minutes>` issues one prepaid promocode for a positive integer number of minutes.
- `/promocodes` lists prepaid promocodes that are not activated yet.
- Promocode values are always rendered as `<code>...</code>` for tap-to-copy.
- Promocode output includes playtime minutes and chat-local expiry date/time when available.
- The unused list includes every returned valid code, with safe text pagination.
  Missing/invalid issuance response does not imply no write; report unconfirmed
  issuance and point to /promocodes before retrying. Never replay a write.
- Invalid minutes render a user-safe validation error and do not call Drova.

## Station diagnostics

- `/stations` and `/stationsInfo` show the station title and visibility/state badges,
  city, grouped external/internal endpoints including port, optional GeoIP city/provider
  and approximate distance when both coordinates are valid. Explicit routability
  takes priority over RFC1918 fallback. Invalid IP is labelled unknown. Do not fetch
  GeoIP when not configured.

## Game Management

- Game management uses `/games` as the primary human-facing command.
- `/games` requires one selected station and lists station games sorted by title.
- The list is paginated, with no more than 10 games per page, because stations may
  have hundreds of games.
- Each listed game button shows enabled/problem marker and title. The list message
  does not print product ids.
- Selecting a game opens launch parameters for the selected station and shows
  default and override values.
- The selected-game panel has buttons to hide/show the game on the selected station,
  hide the game on all stations, and return to the paginated list.
- Hide/show on the selected station updates the same selected-game panel in place:
  the status line and primary button change, and the short success text is shown as
  a Telegram toast instead of replacing the panel with a separate result message.
- Hide on all stations is dangerous enough to require an explicit confirmation panel;
  only the confirmation action performs writes and may replace the panel with a
  summary message.
- Game callbacks may carry one product id only; station id comes from the chat's
  selected station, and callbacks never carry tokens.
- `/game <product_id>`, `/game_hide <product_id>`, `/game_show <product_id>`,
  and `/game_hide_all <product_id>` are accepted only as technical compatibility
  aliases, not as primary UX.
- If all-stations mode is selected, station-scoped game flows ask the user to choose
  one station first.

## Server Controls

- `/station_manage` is the primary station-management UX.
- It opens a paginated station picker, without an all-stations option, because station
  operations target one station. The picker shows page number/total and station badges
  for hidden, non-online and Trial stations.
- Selecting a station persists it as the chat's selected station and opens a station
  panel headed by the station name. The panel does not duplicate publication,
  desktop or updates status as text lines; those states are represented directly by
  emoji buttons.
- `/current` is a compact numbered list. Show public/hidden markers, visibility and
  non-online state badges (plus Trial when applicable). Group publication, billing
  and session-status emoji at the left before the station name. After the game title,
  keep billing and status as separate text fields, then local HH:MM and elapsed time,
  optional city/network organization and only the masked client ID suffix. The whole
  numbered row is bold for an active session, struck through for an explicitly OFFLINE
  station, and italic for a hidden station; combine these independently. The suffix
  uses ordinary escaped text so it can share the row styling. Preserve row styling
  across text pages when complete rows fit the message budget.
  Never display the raw IP or full client ID in this view. Resolve the product title
  from the same catalog as `/sessions`, including for saved profiles after restart.
- If the station-management picker was opened from `/current`, picker and station
  panel include a `Back to current status` button.
- Station picker and game picker both paginate; callbacks may carry a station id or
  product id, but never both in one payload.
- Publication is shown as a state button (`published`/`hidden` with the same emoji
  convention as desktop and updates), but still requires inline confirmation and
  stale-state protection.
- Desktop/update buttons are inline writes with stale-state protection; success returns
  the refreshed station panel and a short callback toast.
- The station panel shows latest session status using `get_sessions(server_id, limit=1)`,
  without a separate `Latest session:` label: bold product title, billing and session
  state, chat-local start time, duration and optional city. Distinguish no session
  from a failed history lookup. Do not display customer IP or full client ID.
  Read publication, desktop and updates as explicit state buttons; unknown state
  must not be presented as confirmed on/off.
- `Games` and `Description` are shown as emoji buttons in one row. The `Games` button
  opens the selected station's game picker, alphabetically sorted with page count,
  enabled/published/available badges and empty-state text. Detail uses the exact
  station-product edit endpoint and displays technical ID, three state flags, default
  launch parameters and overrides (or their explicit absence). Game list and game detail messages include
  a button back to the station management panel.
- The `Description` button shows the current escaped HTML description source and puts
  the chat into a 30-minute in-memory waiting state. The next non-command message is
  treated as HTML description draft, previewed with `Apply` and `Cancel` buttons, and
  applied only if the stored source revision is still current.
- Source and description previews display escaped HTML source in
  `<pre><code class="language-html">...</code></pre>` blocks.
- `/desktop_*`, `/updates_*`, `/server_source`, `/server_description ...` and
  `/server_description_apply ...` remain direct compatibility commands.

## Account Menu

- `/account_menu` opens account buttons for balance/payments, usage statistics and unused
  promocodes.
- Account-menu results keep the same account buttons under the result message, without a
  separate back button.
- `/account`, `/usage` and `/promocodes` remain direct compatibility commands.
- Account billing shows whole-merchant available/sold/used minutes, balance,
  opened payouts with gross and payout amounts, and latest minute operations with
  order status. Use grouped numbers, two-decimal money and chat-local timestamps.
- Usage shows today/week/month session count and compact duration; rank monthly
  station totals from each server's nested totalStat and game totals independently.
  Show ranks, session count, known names or escaped technical ID, and no-data states;
  an old selected station must not block merchant-wide screens.

## Legacy Server Controls

- Server desktop/update controls use command confirmation, not inline callbacks.
- Commands require one selected station:
  - `/desktop_on`
  - `/desktop_off`
  - `/updates_on`
  - `/updates_off`
- The first command reads current server source state and responds with a confirmation command
  that includes only expected `on`/`off` state, never station UUID or source description.
- Confirm commands reread current server source state. If the state differs from expected,
  the write is cancelled as stale.
- Confirmation output must not include raw server description.
- `/server_source` explicitly shows the selected station name and description source.
- Server source output uses Telegram HTML escaping and may truncate long descriptions.
- `/server_description <text>` previews a new description and returns an apply command with
  a short non-reversible source revision hash.
- `/server_description_apply <revision> <text>` rereads server source, rejects stale revision,
  then updates description while preserving the current server name.

## Publish Confirmation

Flow:

1. User taps station number in publish panel.
2. Bot edits or sends confirmation:
   `Изменить публикацию станции "{station_name}" на "{new_state}"?`
3. Buttons: `Подтвердить`, `Отмена`.
4. Confirm calls `set_published`, rereads stations, renders dashboard.

Callback must include expected old state. If actual state changed before confirm, bot cancels and asks user to refresh.

## Disabled Products

- Group by station.
- Empty state: `Проблемных продуктов нет.`
- For each product render title and flags:
  - `отключен`
  - `не опубликован`
  - `недоступен`

## Stations And Endpoints

- `/stations` replaces legacy `/stationsInfo`.
- Group by station with city and state.
- Split endpoints:
  - `Внешние`
  - `Внутренние`
- Render `ip:base_port`, city/provider if available.

## Export UX

- Export commands immediately answer `Готовлю файл...`.
- On success send document with deterministic filename.
- On expected large/export failure send user-safe failure and correlation id.
- Exports should be cancellable later, but V2 initial implementation may only show progress and final result.

## Unknown Input

`/feedback_notifications` opens the opt-in feedback panel with a same-account example,
five-position star ratings and desired-state buttons. Full UX: `feedback-notifications.md`.

- Unknown command: `Команда не найдена. Используйте /help.`
- Non-command text: `Я понимаю только команды. Используйте /help.`

## Steam Update Subscriptions

Add `/game_updates [search]`, account-menu entry and mode/game/page callbacks.
Russian panel and digest behavior follows `steam-updates.md`; station updates commands retain
their current meaning. Append the BotFather command without changing existing command order.

## Multi-platform game updates

See `platform-updates.md` for the API v2 extension, linked launcher subscriptions,
provider registry and backwards-compatible migration/delivery requirements.

Channel feedback setup lives under `/feedback_notifications` → `Канал отзывов`, only in the connected private chat. Native channel selection and forwarded-channel fallback, previews and callbacks: `feedback-notifications.md`.
