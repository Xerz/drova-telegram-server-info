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

## Мир танков RU: отдельная диагностика 7.10 (2026-12-24 UTC)

Refs #25. This is a separate target, not a change to the three objects above.

The two anonymous public catalogue reads (03:54:08–10 and 03:54:11–15)
returned HTTP 200 and the same exact Drova UUID
`d5f88d94-87d5-11e7-bb31-000000002432`, account `Lesta`,
title World of Tanks, specific publisher shop path
`https://lesta.ru/ru/games/mt`. Neither response had an explicit launcher
code field. Wargaming EU World of Warships
`21d8c648-8d39-4b3f-8989-69d58fbe7e00` and World of Warplanes
`3fb25994-8485-480e-bbd3-6a1ca718e1f3` remain separate, not admitted;
both have generic Wargaming shop host, no explicit code. In particular,
do not confuse the EU World of Warships UUID with the registered Lesta
MK UUID ending `e7dff`.

The [publisher's install guide](https://lesta.ru/support/ru/products/mt/article/15283/)
distinguishes SD and HD clients and the installed version on the Мир танков
tab. The [old installation landing path](https://lstus-ru.lesta.ru/ru/lesta/WOT.RU.PRODUCTION/)
does not identify the current update GUID. The [public tooling](https://github.com/OpenKorabli/lgc-download/blob/master/src/lgc_download/api.py)
and [branch identity table](https://github.com/unicum-gg/wot.src) suggest the
following identity (not a launcher build). A fixed publisher showroom request
verified it directly:

```text
GET https://lstuscs-ru.lesta.ru/api/v21/content/showroom/
  lang=RU&gameid=LGC.RU.PRODUCTION&format=json&gc_publisher_id=lesta&country_code=RU
```

At 03:54:08–10 and 03:54:11–15 both HTTP 200: one `MT.RU.PRODUCTION`
retail instance and one `MT.PT.PRODUCTION` public test for the same title;
both advertised the exact HTTPS update origin `https://lstus-ru.lesta.ru`.
The URL is compared with the fixed allowlisted origin, not followed from
the response. The query's `LGC.RU.PRODUCTION` is the showroom context,
not a verified LGC self-update version. Separate evidence is needed for LGC.

On the fixed update host, the existing `/api/v1/metadata/` request with
`chain_id=unknown&protocol_version=7.5&guid=MT.RU.PRODUCTION`
returned HTTP 404 twice (03:54:29–34 and 03:54:35–37).
The independently documented 7.10 request
`chain_id=f00&protocol_version=7.10&guid=MT.RU.PRODUCTION`
returned HTTP 200 twice (03:54:47–49 and 03:54:50–53):
exact app ID, `metadata_version=20261202054017`, chain `sd3_hd3`,
default `hd` with locale/client/sdcontent/hdcontent, alternative `sd`
without hdcontent. Both launch_forbidden and stop_supporting were false.
This protocol variant is isolated to the diagnostic. No old object was
switched from 7.5.

The separate `/api/v1/patches_chain/` metadata-only query used
`game_id=MT.RU.PRODUCTION`, protocol 1.11, metadata protocol 7.10,
`client_type=hd`, `lang=RU`, the verified metadata version and chain ID,
`game_installation=false`, `gc_publisher=lesta`, and the four zero
part starting versions. The existing terminal-chain rule rejected both
initial samples (03:55:22–25 and 03:55:26–29). Bounded shape diagnosis
confirmed why: the install section contains multiple patches for the same
part, all without a `version_from` element, so they cannot be traversed
as unique edges from zero. Do not select the maximum version or infer
dependencies from their order.

| Part | Displayed `version_to` values (both samples) |
| --- | --- |
| locale | 1.37.0.4000 |
| client | 1.47.0.8750, .8808, .8819, .8829, .8868, .8889, .8919 |
| sdcontent | 1.47.0.8750, .8808, .8868 |
| hdcontent | 1.47.0.8750, .8808, .8868 |

Two shape reads (03:55:45–49 and 03:55:50–53) returned HTTP 200,
one install section, no preload section, `meta_need_update=False`,
`version_name=1.47.0.8919`, 14 patch entries, all valid 64-hex torrent
hashes. The structural repeats 03:56:34–35 and 03:56:36–38 confirmed
that no entry has `version_from`. Finally two diagnostic reads
03:56:56–59 and 03:57:00–02 both HTTP 200 showed the four `parts_info`
versions all zero (requested versions, not terminal versions) and a
matching SHA-256 of compact JSON of sorted (part, version_to, lowercased
torrent hash) tuples:
`458029959b3cd03a21a7e6759c02ac0b33878e2e7f83c1ea877fec4d81d46718`.

This is a **diagnostic package-set checksum, not a watcher fingerprint**.
It does not prove which packages form a complete stable installed build
or that all belong to a single ordered chain. The official
[release notes](https://tanki.su/ru/content/archive_release_notes/1_47_release/)
and [public-test notice](https://tanki.su/ru/news/updates/obshchie-testy-obnovleniya-1-47/)
both name the 1.47 family, so that name alone cannot identify the release
channel or the exact build. Need independent confirmation of the correct
install-chain semantics and before/after release before admission.
Coverage remains 18/213 non-Steam matched, 195 uncovered; nothing added
to registry. No raw payload, manifest URL, patch, torrent, or installer
was retained or downloaded. All live evidence above is from bounded
Python HTTPS projections, not execution of the Rust probe.

### Reproduce the isolated research probe

```sh
cargo test --locked --manifest-path rust-watcher/Cargo.toml --example probe_lesta_tanks
# Only with explicit permission for anonymous metadata reads:
cargo run --locked --manifest-path rust-watcher/Cargo.toml --example probe_lesta_tanks -- --live
```

The example imports the shared bounded transport and XML field helpers, but
not a production observer. No network without the flag. Fresh independent
HTTPS clients in a paired 20-second budget, no redirects/authentication,
2 MiB limit, fixed origins. Exact showroom retail and host, metadata
identity, default type, declared parts and request-zero parts must agree.
Reject malformed, preload-only, inconsistent or missing entries, wrong
app/host, unknown parts, conflicting duplicate part/version, and unexpected
chain shape. The sorted set diagnostic ignores a separate preload and
entry order. Output reports `held_diagnostic_only` and `admission=false`
even for matching results; the checksum is not an `Observation` and no
working DB/store or notification calls are possible. Exit 0 means matching
diagnostic reads only. The six synthetic loopback tests exercise the
actual request sequence, fixed hosts, fail-closed paths and separate
diagnostic checksum. Live Rust execution was intentionally omitted for
this round after the bounded external comparisons.

## Lesta Game Center RU: launcher self-update (2026-12-25 UTC)

Refs #25. This is a separate launcher research target, not an update to
the Мир танков/MK game parsers or WGC EU. Status: **held: self-update source
unidentified**. No new coverage (last paired catalogue census: 18/213
non-Steam matches, 195 uncovered).

The [official launcher page](https://lesta.ru/lgc) and
[installation guide](https://lesta.ru/support/ru/products/lgc/article/23738/)
identify Lesta Game Center as the app for Мир танков, Мир кораблей and
Tanks Blitz; the download is an installer, not a self-update marker.
The [account-transfer FAQ](https://tanki.su/ru/content/docs/account-transfer-faq/)
distinguishes RU Lesta Game Center from Wargaming Game Center used in EU.
The two distributions cannot be assumed to share build IDs, channels or
self-update hosts. The registry has Lesta MK game
`21d8c648-8d39-4b3f-8989-69d58fbe7dff` and no LGC launcher; the separate
unadmitted MT game UUID above is not a launcher identity either.

The [LGC tooling](https://github.com/OpenKorabli/lgc-download/blob/master/src/lgc_download/api.py)
and [GC backend description](https://github.com/OpenKorabli/gc-download/blob/main/src/types.rs)
use `LGC.RU.PRODUCTION` as a showroom request context. Their game metadata
workflow selects game identities and update services from showroom
instances ([API implementation](https://github.com/OpenKorabli/gc-download/blob/main/src/api.rs)).
The retained paired showroom samples above had no LGC launcher instance.
This does not identify a fixed self-update origin, Windows component,
protocol, client type or stable launcher build. Do not query guessed
self-update paths on the MT/MK game host or substitute the WGC EU endpoint.

Two concrete negative controls for future tests:

- The [official MK fix archive](https://lesta.ru/support/ru/products/mk/article/33375/)
  under update **25.9** (not the current page title 26.12) records a fix for
  incorrect game-client selection by LGC after preload. The publisher's
  [network guide](https://lesta.ru/support/ru/products/lgc/article/15745/)
  distinguishes preliminary and released game updates. Neither is evidence
  of a particular launcher self-update. Game retail/preload/test movement
  alone must not trigger an LGC event.
- The [unofficial localization releases](https://github.com/LocalizedKorabli/LestaGameCenterL10n/releases)
  historical snapshot lists tags `LGC-25.01.00.0729-2503201811`,
  `LGC-25.01.00.0729-2505112319` and `LGC-25.01.00.0729-2505120839`:
  separate localization revisions with the same reported LGC version,
  including language additions. Pack revisions are not native launcher
  fingerprints or publisher release times; this is not a current
  launcher build observation.

No qualifying fixed anonymous source was found in the documentation and
public code. No new endpoint request, redirect, payload capture or binary,
installer, archive or manifest download was attempted. This is a source
identification gap, not evidence of access denial or authentication being
required for every possible source.

Resume only on documented fixed metadata host/path and exact stable
Windows launcher identity, or sanitized evidence from an authorized
isolated official Windows client cold start or update check: public
request method, host/path and non-sensitive identity fields, displayed
launcher version and channel. No credentials, device IDs, signed URLs
or private logs. Then obtain two independent bounded anonymous metadata
reads and confirm the same Rust parser/fingerprint contract before
registration. If an admitted launcher marker changes, emit one launcher
event rather than marking every related game as directly observed.
No registry/runtime changes, no activation; issue #25 remains open.
