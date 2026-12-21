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
