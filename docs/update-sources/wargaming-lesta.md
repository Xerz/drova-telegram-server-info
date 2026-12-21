# Wargaming, WGC and Lesta: experimental update sources

The watcher already polls three separate targets using the experimental protocol in
[the admission record](../../specs/v2/update-source-admission.md#wargaminglesta-experimental-admission).
This does not extend coverage, change fingerprints, or change polling.

| Target | Identity (kind / channel) | Fixed origin | Client type / language | Required parts |
| --- | --- | --- | --- | --- |
| World of Tanks EU | `WOT.EU.PRODUCTION` (game / eu) | `https://wgus-woteu.wargaming.net` | `sd / EN` | client, locale, sdcontent |
| Wargaming Game Center EU | `WGC.EU.PRODUCTION` (launcher / eu) | `https://wguswgc-eu.wargaming.net` | `wgc / EN` | win32 |
| Мир кораблей RU | `MK.RU.PRODUCTION` (game / ru) | `https://lstus-ru.lesta.ru` | `high / RU` | client, locale, sdcontent, hotfix |

For each identity, the watcher first checks `/api/v1/metadata/` and then sends its
metadata version, chain ID and zero starting versions to `/api/v1/patches_chain/`
on that same origin. It fingerprints the sorted (part, terminal version, terminal
torrent SHA-256) tuples from exactly one complete install chain. It does not retrieve
torrents or packages. The displayed version is a separate field; its zero-padding
or numeric suffix can differ from part versions. WGC launcher updates are not game
updates, and an unchanged displayed version can still have a different package
fingerprint.

## Observation log

Two anonymous two-step HTTPS reads for each identity on **2026-12-21 (UTC)**,
using a bounded comparison reader implementing the Rust tuple rule, not a live Rust
run. All twelve requests returned HTTP 200. Each patches response contained one
explicit install chain and no explicit preload chain. Only version and fingerprint
results were kept; no response payloads are included.

| Identity | Sample times (UTC) | Displayed version (both) | Terminal parts (both) | Fingerprint (both) |
| --- | --- | --- | --- | --- |
| WoT EU | 17:14:01 / 17:14:09 | `2.4.2.5556` | client and sdcontent `2.4.2.24168`; locale `2.4.2.2682432` | `bec2006a6937b6c5d5f61adadebb28e85bde71bea550e63138fb3508718ed1b7` |
| WGC EU | 17:14:15 / 17:14:21 | `26.07.01.4285` | win32 `26.7.1.4285` | `9846e1a6635a4cbf7761e7b80448573c4a129f3a736af61e4e76cb6bbd371338` |
| Мир кораблей RU | 17:14:31 / 17:14:39 | `26.12.0.0.8873943` | client, hotfix and sdcontent `26.12.0.0.8873943`; locale `26.12.0.0.8874381` | `a5f542a0ea1b2aaa482c933924ab4748ad5d8c93c19f99a1072b86a249469cd8` |

The [official WoT Update 2.4 notice](https://worldoftanks.eu/en/news/updates/update-2-4-preload/)
explicitly distinguishes preload from release. The observations above did not span such a
transition. Neither the absence of an explicit preload chain nor `delay_preload=False`
proves a payload is already publicly playable. Synthetic fixtures establish that the
watcher ignores an explicit preload next to an install chain and rejects a preload-only
response. Capture a real before/after transition before upgrading confidence. A comparison
with an authorized installed WGC client's version/log is still missing, and these results
do not establish coverage for Мир танков or Lesta Game Center.

## Reproduce

Run the offline fixture first, from the repository root:

```sh
cargo test --locked --manifest-path rust-watcher/Cargo.toml --example probe_wargaming_lesta
```

With explicit permission to check the public hosts, run:

```sh
cargo run --locked --manifest-path rust-watcher/Cargo.toml --example probe_wargaming_lesta -- --live
```

The example shares the production transport and XML adapter, does not start the
watcher or open a database, and retries metadata only when the production adapter asks
for a single refresh. Each target is sampled twice with the in-process cache cleared.
Only the hard-coded HTTPS origins above are used; redirects and proxy environment
settings are disabled. Each sample has at most 20 seconds; each HTTP response has a
2 MiB limit on both wire and decoded bytes. Output is UTC start time, target identity,
displayed version and fingerprint, or a fixed error category. The command exits
nonzero on an error or disagreement between same-target samples. It does not infer a
release from agreement. Network traffic is never part of the offline fixture test.
