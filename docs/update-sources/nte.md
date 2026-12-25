# Neverness to Everness: Global Windows resources

Drova product `3d02d4c9-0dfb-44fd-aeb2-2a00d288bf11` (account `NTE`)
selects `nte:global`, linked to the monitored `nte:resources` object: Global
Windows resources only. A matching source needs `Tag=baseTag` and decoded `ResConfig.appId=3000001`.
Identity is the existing `ResVersion:listHash` pair (lowercase hexadecimal hash).
`AppVersion` and `UpdateResVersion` do not establish an installed client version,
a public rollout, or changes to the watched resources. Do not follow references
in metadata, fetch client files, or query authenticated endpoints.

## Observation during preload

On 2026-12-21, both configured origins returned HTTP 200 on two independent
reads each (primary 17:10:48 / 17:10:51 UTC; mirror 17:10:59 /
17:11:05 UTC). All four bounded metadata reads agreed:
`AppVersion=0.0`, `ResVersion=1.3.10`, `UpdateResVersion=0.0`, and
`listHash=f8b872506015a4725391e4c8486a5325`, for app ID `3000001`.
The [publisher's Windows 1.6 preload announcement](https://nte.perfectworld.com/es/article/news/gamebroad/20261221/265725.shtml)
placed the expected end of maintenance at Dec 23 03:00 UTC. That announcement
does not establish which resource identity either origin serves after maintenance.
No game-build tracking or coverage upgrade is justified by this observation.

## Observation after the 1.6 publication

The publisher's [Global maintenance-completion statement](https://x.com/NTE_GL/status/2135536608674025978)
was posted on 2026-12-23 at 00:42 UTC (the time of the statement, not an
independently measured availability instant). The statement was corroborated
through a [public repost index](https://www.gamermir.com/neverness-to-everness/posts);
the native X page was not readable in the research view.
The [official update instructions](https://nte.perfectworld.com/en/article/news/gamenews/20261221/265734.html)
distinguish the standalone PC launcher from Steam and Epic, and the
[publisher's PC preload notice](https://nte.perfectworld.com/en/article/news/gamebroad/20261221/265724.html)
describes the launcher Resource Tiers introduced in 1.6. Publication is a
time anchor, not evidence of a particular native Windows build or fingerprint.

After this confirmation, four independent bounded anonymous HTTPS metadata
reads on 2026-12-23 (combined observation interval 13:55:45–13:55:49 UTC)
all returned HTTP 200:

| Fixed origin, same `/clientRes/publish_PC/Version/Windows/config.xml` path | Attempts | Resource identity (both attempts) |
| --- | --- | --- |
| Primary `ntecdn2.perfectworld.com` | 1, 2 | `1.3.10:f8b872506015a4725391e4c8486a5325` |
| Mirror `ntecdn1.perfectworld.com` | 1, 2 | `1.3.10:f8b872506015a4725391e4c8486a5325` |

Every response matched `baseTag` and decoded `ResConfig.appId=3000001`.
The measurement used a Python comparison reader implementing the pinned Rust
parser's identity checks, not a live execution of the Rust probe. The reads
used the fixed origins, a 20-second outer bound and 2 MiB limit, with no auth,
redirects, response-driven URLs, resource list or package downloads. No raw
response was retained.

Both pairs agree internally and across origins; the watched resource identity
is unchanged from the Dec 21 preload baseline. There is no observed resource
transition, mirror disagreement or rollback in these samples. This does **not**
indicate that 1.6 failed to ship, that other resource tiers were unchanged, or that
the standalone Windows client build was identified. The coverage remains
`resources_only`; no change to fallback behavior or registry is justified.
If a future paired read disagrees across origins, distinguish that disagreement
from a confirmed client transition or rollback rather than inferring a release
from origin switching.

Separate distribution evidence (recorded 2026-12-23): the Steam Windows public
build for app `4508340` changed `27390181` → `27607889` on Dec 22 at 22:19
UTC ([SteamPlayerBase](https://steamplayerbase.com/4508340)), during the
maintenance window. The [App Store listing](https://apps.apple.com/ca/app/nte-neverness-to-everness/id6754593077?platform=mac)
for version 1.6.1 announced live game version 1.6. Neither is the native
Drova object (`3000001`); neither establishes a standalone Windows fingerprint.
No new release transition or client coverage is admitted. Further work needs a
documented, exact public stable Windows client/tier source, not a repeat of
these known resource samples solely for the 1.6 release.

## Reproduce

From the repository root, offline regression:

```sh
cargo test --locked --manifest-path rust-watcher/Cargo.toml nte_preload_metadata
```

With explicit permission to read the public metadata, independently select each
of the two fixed origins:

```sh
cargo run --locked --manifest-path rust-watcher/Cargo.toml --example probe_nte -- --live primary
cargo run --locked --manifest-path rust-watcher/Cargo.toml --example probe_nte -- --live mirror
```

Each invocation makes two independent metadata GETs to the selected origin, with
no redirects, no auth, no response-driven requests, a 20-second budget, and the
watcher's 2 MiB response/decoded limit. It prints only the selected source label
and validated resource identity or a safe error classification. No watcher
database, notifications, or application downloads are involved. A match only
means the selected origin's two reads agree; compare the two origins separately.
