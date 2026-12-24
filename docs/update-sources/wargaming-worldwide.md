# Wargaming worldwide Windows retail · staged public games

Refs #25. This first registration prepares two **disabled** public game targets.
It does not poll either target, change coverage, link them to the older EU WGC
launcher, or assert an installed client version.

| Drova product | Exact UUID and required account | Native identity | Client type / language |
| --- | --- | --- | --- |
| World of Warships (EU) | `21d8c648-8d39-4b3f-8989-69d58fbe7e00`, Wargaming | `WOWS.WW.PRODUCTION` | high / EN |
| World of Warplanes (EU) | `3fb25994-8485-480e-bbd3-6a1ca718e1f3`, Wargaming | `WOWP.WW.PRODUCTION` | sd / EN |

The two public Drova catalogue samples on 2026-12-24, 03:54:08–10 and
03:54:11–15 UTC, agree on the UUID/account/title rows (generic
wargaming.com link, no explicit external ID). The Lesta Мир кораблей UUID
ending in `e7dff` is separate. Neither Steam nor Lesta is inferred from title.

The publisher's EU Game Center showroom returned both worldwide production
identities at 07:13:43–46 and 07:13:46–50 UTC (HTTP 200 both), each with
fixed HTTPS update origin `wgus-eu.wargaming.net`. It also exposed a separate
WoWS public-test identity `WOWS.PT.PRODUCTION` on another host. Neither game
has a separate EU production object in that showroom. The publisher describes
[the unified WoWS client](https://worldofwarships.eu/en/news/game-guides/single-game-client/)
including EU, and the [WGC guide](https://worldoftanks.eu/en/content/guide/account-and-game-settings/wgc/)
distinguishes per-game version from launcher. The WGC EU showroom has only the
worldwide Warplanes retail object. The [official Warplanes EU update](https://worldofwarplanes.eu/game/version/current/)
describes 2.1.43 and both SD and HD editions, while the
[official WoWS EU update](https://worldofwarships.eu/en/news/game-updates/update-1511/)
corroborates 15.11. This is UUID/account plus publisher evidence, not a title
heuristic in the bot, and not a claim that the games' Steam editions are the same build.

## Metadata protocol and observations

The [public gc-download protocol implementation](https://github.com/OpenKorabli/gc-download)
(`src/types.rs`, `src/api.rs`) provided the showroom/metadata request shapes.
The independently documented publisher hostname was verified against the two
showroom reads; the runtime uses only this hard-coded HTTPS origin. It never
follows the advertised URLs or downloads files. No third-party code is invoked.

Showroom identity evidence:
`GET https://wguscs-wgceu.wargaming.net/api/v20/content/showroom/?lang=EN&gameid=WGC.EU.PRODUCTION&format=json&wgc_publisher_id=wargaming&country_code=US`.
The runtime does not need to fetch the showroom.

1. `GET https://wgus-eu.wargaming.net/api/v1/metadata/?guid=GUID&chain_id=f00&protocol_version=7.10`.
   Confirm exact retail app identity, numeric metadata version, bounded chain
   ID and unblocked publication. Require the exact default client type and
   known component set; Warplanes HD is not mixed into its SD observation.
2. Same fixed origin, `GET /api/v1/patches_chain/` with game_id, protocol_version
   1.11, metadata_version, metadata_protocol_version 7.10, client_type, lang EN,
   chain_id, game_installation false, wgc_publisher_id wargaming and zero starting
   version for each component. Accept one complete install path per expected
   component, ignore explicit preload, reject multiple/incomplete install chains.
   A metadata refresh request allows one bounded refresh. The new isolated decoder uses the existing safe XML field helpers, and computes SHA256 of compact JSON sorted (part, terminal version,
   terminal torrent SHA256 lowercase) tuples with the existing fingerprint contract, without modifying the legacy dispatcher or adapter.
   An absent/empty display version falls back to the terminal client version.

Two independent bounded anonymous reads per endpoint/identity, 2026-12-24 UTC,
HTTP 200 throughout. No raw payloads or package URLs retained.

| Identity | Metadata two reads (UTC), identical fields | Chain two reads (UTC) | Install observation (both) |
| --- | --- | --- | --- |
| WOWS | 07:14:08–11 / 11–13, version `20251121135024`, chain `f21`, high: client/hotfix/locale/sdcontent | 07:14:31–33 / 33–36 | Blank version_name; four complete edges to `15.11.0.0.13699633`, fingerprint `776da0b463ac57d70a0252e8d296abf6d323226a81a0a0528ddf0ed217c09840` |
| WOWP | 07:14:13–16 / 16–18, version `20250306133015`, chain `sd1_hd1`, sd: client/content/tm/wwlocale | 07:14:36–38 / 38–40 | Display `2.1.43.0`, client `2.1.43.522396` → `2.1.43.522397`, content/wwlocale `2.1.43.522327`, tm `2.0.12.445304`, fingerprint `cfb36f127e3554cd5898a8552b2a21fcb7e16be51272f729de5e7901b0a84364` |

Both metadata flags launch_forbidden and stop_supporting were False. Both
chain responses contained exactly one install chain, no preload block,
meta_need_update=False and delay_preload=False. This positive evidence differs
from the repeated roots observed on Lesta Мир танков. Metadata revision
timestamps are not displayed game versions. The observations used a bounded
Python comparison reader matching the Rust tuple rule; Rust loopback proves
the request and parser contract. A real before/after release transition and a
comparison against installed clients remain unobserved, and absence of preload
does not by itself establish public playability. To verify the new Rust transport separately, the opt-in probe ran at 07:19:57 UTC,
but both samples for each target returned the sanitized error
`upstream_unavailable` in this environment. Thus the positive source observations
are Python reads only; Rust real transport/response compatibility remains
unconfirmed, whereas the Rust loopback contract passed. No further repeat
samples are needed merely to reproduce the known snapshot.

## Reproduce

From repository root, offline:

```sh
cargo test --locked --manifest-path rust-watcher/Cargo.toml public_source_tests
cargo test --locked --manifest-path rust-watcher/Cargo.toml --all-targets
```

The before/after fixtures are intentionally synthetic: WoWS same display version
with changed hash and WoWP changed install path/version. They test initial
baseline, transition, rollback, recovery, and replay after reopening; loopback
also rejects wrong identity/default client type, malformed/duplicate/incomplete
chains and preload-only data.

Optional with explicit permission for anonymous publisher metadata:

```sh
cargo run --locked --manifest-path rust-watcher/Cargo.toml --example probe_wargaming_ww -- --live
```

The probe exits before networking without that flag. It calls the same target
decoder, reads each object twice with a fresh cache, uses HTTPS only, no redirect,
no proxy, no credentials, a bounded 20-second observation and decoded/wire 2 MiB
limits. It prints only fixed identity, UTC time, version and fingerprint or
sanitized error code. It does not open a DB. The two disabled entries require
a separate enable-only PR after this exact first-stage release is installed;
no coverage increase at this stage.
