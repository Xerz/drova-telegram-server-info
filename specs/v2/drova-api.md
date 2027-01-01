# Drova API Spec

## Client Contract

The V2 `DrovaClient` exposes typed async methods:

```python
async def get_account() -> Account
async def renew_token(proxy_token: str) -> str
async def get_products_full() -> list[CatalogProduct]
async def get_servers(user_id: str) -> list[Station]
async def get_sessions(
    merchant_id: str | None = None,
    server_id: str | None = None,
    limit: int | None = None,
) -> SessionPage
async def get_server_products(user_id: str, server_id: str) -> list[StationProduct]
async def get_server_endpoints(server_id: str, limit: int | None = None) -> list[Endpoint]
async def set_server_published(server_id: str, published: bool) -> None
async def issue_promocode(minutes: int) -> list[Promocode]
async def get_unused_promocodes() -> list[Promocode]
async def get_prepaid_stats(merchant_id: str) -> PrepaidStats
async def get_prepaid_settlements(merchant_id: str) -> list[PrepaidSettlement]
async def get_opened_prepaid_deals() -> list[OpenedPrepaidDeal]
async def get_server_usage_statistics() -> ServerUsageStatistics
async def get_server_product_edit(server_id: str, product_id: str) -> ServerProductEdit
async def set_server_product_enabled(server_id: str, product_id: str, enabled: bool) -> None
async def set_server_allow_desktop(server_id: str, allow_desktop: bool) -> None
async def set_server_disable_updates(server_id: str, disable_updates: bool) -> None
async def get_server_source(server_id: str, merchant_id: str) -> ServerSource
async def update_server_source(server_id: str, *, name: str, description: str) -> None
```

Server statistics is normalized into total/per-station/per-game usage stats for today,
week and month. Redacted income values are ignored.

## Endpoint Mapping

| Method | Path | Auth | Notes |
| --- | --- | --- | --- |
| `GET` | `/accounting/myaccount` | Yes | Validates token and returns account. |
| `POST` | `/token-verifier/renewProxyToken` | No | Body `{"proxy_token": token}`. Check the JSON result even on HTTP 200. |
| `GET` | `/product-manager/product/listfull2` | No | Public product catalog; Rust reads `limit=500&offset=N` until a short page. |
| `GET` | `/server-manager/servers` | Yes | Query `user_id`. |
| `GET` | `/session-manager/sessions` | Yes | Query `merchant_id`, `server_id`, `limit` as needed. |
| `GET` | `/server-manager/serverproduct/list4edit2/{server_id}` | Yes | Query `user_id`. |
| `GET` | `/server-manager/serverendpoint/list/{server_id}` | Yes | Query `server_id`, optional `limit`. |
| `POST` | `/server-manager/servers/{server_id}/set_published/{true\|false}` | Yes | No body required by observed API. |
| `GET` | `/accounting/prepaid/issue_promocodes/1/{playtime_msecs}` | Yes | Issues one prepaid promocode. Treat as write and do not retry automatically. |
| `GET` | `/accounting/prepaid/list_unused_promocodes/false` | Yes | Lists not-yet-activated promocodes. |
| `GET` | `/accounting/prepaid/prepaid_stats4merchant/{merchant_id}` | Yes | Provisional raw JSON until fixtures define DTO. |
| `GET` | `/accounting/prepaid/list4merchant/{merchant_id}` | Yes | Provisional raw JSON until fixtures define DTO. |
| `GET` | `/accounting/tinkoff/prepaid/getOpenedDeals` | Yes | Provisional raw JSON until fixtures define DTO. |
| `GET` | `/accounting/statistics/myserverusageprepared` | Yes | Backend-prepared usage statistics. |
| `GET` | `/server-manager/serverproduct/list4edit2/{server_id}/{product_id}` | Yes | Reads one station product edit/launch-params payload. |
| `POST` | `/server-manager/serverproduct/set_enabled/{server_id}/{product_id}/{true\|false}` | Yes | Body `{}`; write, no automatic retry. |
| `POST` | `/server-manager/servers/{server_id}/set_allow_desktop/{true\|false}` | Yes | Body `{}`; write, no automatic retry. |
| `POST` | `/server-manager/servers/{server_id}/set_disable_updates/{true\|false}` | Yes | Body `{}`; write, no automatic retry. |
| `GET` | `/server-manager/servers/{server_id}` | Yes | Query `user_id`; source payload provisional raw JSON. |
| `PUT` | `/server-manager/servers/{server_id}` | Yes | Body `{description, name}`; write, no automatic retry. |

## Token Renewal

Feedback polling requests account sessions with explicit `limit=1000`. `score` is
optional; only actual integer values 1..5 are retained. Invalid scores must not reject
otherwise valid session pages. See `feedback-notifications.md` for coverage limits.

- A 401 on an authenticated read permits one renewal. For an existing profile,
  bind the renewal to this chat, owner and exact encrypted credential. Persist
  the new token before retrying the original GET exactly once, including when
  the retry times out or returns a server error. A stale renewal must not retry
  with or overwrite another credential.
- A new token supplied via `/token` is provisional until the account is verified.
  A rejected or ambiguous candidate must leave the existing profile intact.
- Drova can reject renewal with HTTP 200 and `verificationStatus: "failed"`.
  This is a definitive rejection. Remove the stored secret for that credential,
  even if a conflicting `proxyToken` is present. Never retry the read in this
  case. Do not match on or forward the provider's free-form `message`.
  Success carries `verificationStatus: "success"` and a nonempty string
  `proxyToken`. Continue accepting a usable token without a status for
  compatibility. A present but unrecognized status or success without a
  usable token is ambiguous. Ignore unrelated metadata.
- A definitive renewal rejection or a second 401 disables this credential.
  A lost, malformed or ambiguous renewal response must also prevent automatic
  reuse, including after a restart. Keep the prior credential encrypted in that
  case. Ordinary read failures and rate limiting do not revoke access.
- Limit that failure to the affected profile. Ask the owner to reconnect via
  `/token` in the private chat, never in the feedback channel. Do not retry
  an uncertain renewal POST. Uncertain Telegram deliveries and Drova business
  writes still block automatic restart and release.
- Never log old or new tokens.

## HTTP Policy

- Default timeout: 10 seconds connect/read total budget unless implementation chooses separate `httpx.Timeout` fields.
- Retry only idempotent read requests on network timeout, max 2 attempts with small jitter.
- Do not automatically retry publish, promocode issue, station-product enabled toggles,
  desktop/update toggles, or server-source writes.
- Validate JSON shape through Pydantic models; unknown fields are allowed and preserved only when useful for logging/tests.

## Live Contract Fixtures

Canonical live sanitized fixtures live under `fixtures/api/`.

- `account.json`
- `servers.json`
- `sessions_all_limit_5.json`
- `server_*_sessions_limit_5.json`
- `server_*_products.json`
- `server_*_endpoints_limit_5.json`
- `products_full.json`
- `promocodes_issue_60.json`
- `promocodes_unused.json`
- `account_prepaid_stats.json`
- `account_prepaid_settlements.json`
- `account_tinkoff_opened_deals.json`
- `server_usage_statistics.json`
- `test_station_source.json`
- `test_station_product_edit.json`
- `test_station_publish_*.json`
- `schema-summary.json`
- `sampling-report.json`

## Live Contract Checks

- Read-only checks may run against all stations from `.env.specing` and may list unused promocodes.
- Write checks may run only when `TEST_STATION_UUID` is set.
- Station-product enabled write checks use `TEST_PRODUCT_UUID` when set; otherwise they
  choose a product returned by `TEST_STATION_UUID`.
- Write check sequence:
  1. Read servers and find test station.
  2. Store original `published`.
  3. Toggle to `not original`.
  4. Read servers and verify new state.
  5. Roll back to original in `finally`.
  6. Read servers and verify original state.

Any write check implementation must fail closed if the target station is not present.

## Steam Catalog Mapping

Preserve optional `inShopUrl` and `requiredAccount` in CatalogProductResponse and its domain DTO.
The watcher uses the existing unauthenticated public catalog endpoint. See `steam-updates.md`.

### Public catalogue pagination (Rust)

The parameter-free response is limited to 1,000 products in observed responses.
Both Rust consumers must request explicit `limit=500` and `offset=0`, then,
while the page is full, the next offset is the number of accumulated products
minus one. The repeated boundary product must match (all fields used by that
consumer); append only new rows. In a multi-page read IDs must be strictly
ascending and unique. Reject unexpected oversized pages, absent or changed
boundary records, malformed rows, repeated pages, a failed later request or
more than 16,384 products. Bound the total read to 60 seconds. A short page
(including only the repeated boundary product for an exact page boundary)
terminates a complete read. No snapshot token is known: overlap checks detect
many concurrent shifts, but cannot guarantee a transactional snapshot.

Publish only the complete accumulated catalog. On a failed refresh the
watcher retains active objects and their baselines, withholds the current
product map as before, and retries on its normal schedule. Bot callers receive
an error rather than a partial catalog; existing fallbacks and cached-title
behavior remain unchanged. Single-page compatibility remains unchanged
(including the bot's empty-result handling). No authenticated data is needed.
