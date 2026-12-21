//! Public release metadata only. Never fetch the advertised game or launcher files.
mod bsg;
mod fields;

use self::fields::{checked_text, checksum, text, version_hash};
use crate::metadata::{Metadata, Observation, Result};
use crate::store::Object;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use url::Url;

const WUWA_BASE: &str = "https://prod-alicdn-gamestarter.kurogame.com/launcher";
const WUWA_KEY: &str = "50004_obOHXFrFanqsaIEOmuKroCcbZkQRBC7c";
const INVALID: &str = "invalid_metadata";

async fn hoyo(client: &mut Metadata, game: &str) -> Result<Observation> {
    let data = client
        .json(
            "https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api/getGameBranches",
            &[("launcher_id", "VYTpXlbWo8")],
        )
        .await?;
    if data["retcode"] != 0 {
        return Err("upstream_error");
    }
    let branches = data["data"]["game_branches"].as_array().ok_or(INVALID)?;
    let mut candidate = None;
    for entry in branches {
        if text(&entry["game"]["id"])? == game && candidate.replace(&entry["main"]).is_some() {
            return Err("branch_missing");
        }
    }
    let branch = candidate.ok_or("branch_missing")?;
    let build = client
        .json(
            "https://sg-public-api.hoyoverse.com/downloader/sophon_chunk/api/getBuild",
            &[
                ("package_id", text(&branch["package_id"])?),
                ("branch", text(&branch["branch"])?),
                ("password", text(&branch["password"])?),
            ],
        )
        .await?;
    if build["retcode"] != 0 {
        return Err("upstream_error");
    }
    Ok(Observation {
        fingerprint: text(&build["data"]["build_id"])?.into(),
        version: text(&build["data"]["tag"])?.into(),
    })
}

fn resource_observation(data: &Value) -> Result<Observation> {
    let version = text(&data["res_version"])?;
    let mut resources = data["resources"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .map(|r| Ok((text(&r["name"])?, text(&r["version"])?)))
        .collect::<Result<Vec<_>>>()?;
    resources.sort_unstable();
    // Match Python json.dumps([version, sorted(pairs)]) byte for byte, including
    // default spaces and UTF-16 escapes. Differences here would cause a false update.
    let quote = |s: &str| {
        let mut out = String::from("\"");
        for unit in s.encode_utf16() {
            match unit {
                34 => out.push_str("\\\""),
                92 => out.push_str("\\\\"),
                32..=126 => out.push(unit as u8 as char),
                _ => write!(out, "\\u{unit:04x}").unwrap(),
            }
        }
        out.push('"');
        out
    };
    let pairs = resources
        .into_iter()
        .map(|(name, v)| format!("[{}, {}]", quote(name), quote(v)))
        .collect::<Vec<_>>()
        .join(", ");
    let serialized = format!("[{}, [{pairs}]]", quote(version));
    Ok(Observation {
        fingerprint: format!("{:x}", Sha256::digest(serialized)),
        version: version.into(),
    })
}

async fn endfield(client: &mut Metadata, kind: &str) -> Result<Observation> {
    const APP: &str = "YDUTE5gscDZ229CW";
    const LAUNCHER: &str = "TiaytKBUIEdoEwRT";
    if kind == "launcher" {
        let data = client
            .json(
                "https://launcher.gryphline.com/api/launcher/get_latest",
                &[
                    ("appcode", LAUNCHER),
                    ("channel", "6"),
                    ("sub_channel", "6"),
                    ("target_app", "Official"),
                ],
            )
            .await?;
        return version_hash(&data["version"], &data["md5"]);
    }
    let data = client
        .json(
            "https://launcher.gryphline.com/api/game/get_latest",
            &[
                ("appcode", APP),
                ("launcher_appcode", LAUNCHER),
                ("channel", "6"),
                ("sub_channel", "6"),
                ("launcher_sub_channel", "6"),
                ("disk_type", "0"),
                ("patch_encrypt", "false"),
            ],
        )
        .await?;
    if kind == "game" {
        return version_hash(&data["version"], &data["pkg"]["game_files_md5"]);
    }
    let version = text(&data["version"])?;
    let file =
        Url::parse(data["pkg"]["file_path"].as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
    let prefix = format!("{version}_");
    let mut segments = file
        .path()
        .split('/')
        .filter_map(|s| s.strip_prefix(&prefix));
    let nonce = segments
        .next()
        .filter(|s| !s.is_empty())
        .ok_or("resource_path_invalid")?;
    if segments.next().is_some() {
        return Err("resource_path_invalid");
    }
    let game_version = version.split('.').take(2).collect::<Vec<_>>().join(".");
    let resources = client
        .json(
            "https://launcher.gryphline.com/api/game/get_latest_resources",
            &[
                ("appcode", APP),
                ("game_version", &game_version),
                ("version", version),
                ("rand_str", nonce),
                ("platform", "Windows"),
            ],
        )
        .await?;
    resource_observation(&resources)
}

fn battle_versions(raw: &[u8]) -> Result<Observation> {
    let mut lines = std::str::from_utf8(raw)
        .map_err(|_| INVALID)?
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    let keys: Vec<_> = lines
        .next()
        .ok_or(INVALID)?
        .split('|')
        .map(|key| key.split_once('!').map_or(key, |(name, _)| name))
        .collect();
    let column = |name| {
        let mut positions = keys.iter().enumerate().filter(|(_, key)| **key == name);
        let (index, _) = positions.next().ok_or(INVALID)?;
        if positions.next().is_some() {
            return Err(INVALID);
        }
        Ok(index)
    };
    let region = column("Region")?;
    let build_id = column("BuildId")?;
    let config = column("BuildConfig")?;
    let version = column("VersionsName")?;
    let mut result = None;
    for line in lines {
        let row: Vec<_> = line.split('|').collect();
        if row.len() != keys.len() {
            return Err(INVALID);
        }
        if row[region] != "eu" {
            continue;
        }
        let build = row[build_id];
        if result.is_some()
            || build.is_empty()
            || build.len() > 100
            || !build.bytes().all(|b| b.is_ascii_digit())
        {
            return Err("region_missing");
        }
        result = Some(Observation {
            fingerprint: format!("{build}:{}", checksum(row[config])?),
            version: checked_text(row[version])?.into(),
        });
    }
    result.ok_or("region_missing")
}

pub async fn observe(client: &mut Metadata, obj: &Object) -> Result<Observation> {
    // A public decoder can be shared with a probe before its target is admitted.
    // Only poll exact, directly covered entries from the bundled catalog.
    if obj.coverage != "full" || !crate::registry::supports(obj) {
        return Err("unsupported_app");
    }
    let kind = obj.kind.as_str();
    let external = obj.external_id.as_str();
    match (obj.provider.as_str(), kind, external) {
        ("hoyo", "game", id) => hoyo(client, id).await,
        ("wuwa", "game", "game") => {
            let url = format!("{WUWA_BASE}/game/G153/{WUWA_KEY}/index.json");
            let data = client.json(&url, &[]).await?;
            let config = &data["default"]["config"];
            version_hash(&config["version"], &config["indexFileMd5"])
        }
        ("wuwa", "launcher", "launcher") => {
            let url = format!("{WUWA_BASE}/launcher/{WUWA_KEY}/G153/index.json");
            let data = client.json(&url, &[]).await?;
            let resource = &data["default"]["resource"];
            version_hash(&resource["version"], &resource["md5"])
        }
        ("endfield", "launcher", "Official")
        | ("endfield", "game", "game")
        | ("endfield", "resources", "resources") => endfield(client, kind).await,
        ("battlenet", "game", "wow" | "d3" | "osi" | "fenris" | "s2" | "pro" | "hsb")
        | ("battlenet", "launcher", "bna")
            if obj.channel == "eu" =>
        {
            let url = format!("http://us.patch.battle.net:1119/{external}/versions");
            battle_versions(&client.get(&url, &[]).await?)
        }
        ("bsg", "launcher", "launcher") => bsg::observe(client).await,
        _ => Err("unsupported_app"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{MAX_BYTES, serve_test};
    use axum::{
        Router,
        http::{HeaderMap, Uri},
        routing::get,
    };
    use flate2::{Compression, write::ZlibEncoder};
    use serde_json::{Value, json};
    use std::{
        collections::VecDeque,
        io::Write,
        sync::{Arc, Mutex},
    };

    const BRANCHES: &str =
        "/sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api/getGameBranches?launcher_id=VYTpXlbWo8";
    const SOPHON: &str = "/sg-public-api.hoyoverse.com/downloader/sophon_chunk/api/getBuild?package_id=public-package&branch=main&password=public-delivery-parameter";
    const WUWA: &str = "/prod-alicdn-gamestarter.kurogame.com/launcher/game/G153/50004_obOHXFrFanqsaIEOmuKroCcbZkQRBC7c/index.json";
    const WUWA_LAUNCHER: &str = "/prod-alicdn-gamestarter.kurogame.com/launcher/launcher/50004_obOHXFrFanqsaIEOmuKroCcbZkQRBC7c/G153/index.json";
    const ENDFIELD: &str = "/launcher.gryphline.com/api/game/get_latest?appcode=YDUTE5gscDZ229CW&launcher_appcode=TiaytKBUIEdoEwRT&channel=6&sub_channel=6&launcher_sub_channel=6&disk_type=0&patch_encrypt=false";
    const GRYPHLINK: &str = "/launcher.gryphline.com/api/launcher/get_latest?appcode=TiaytKBUIEdoEwRT&channel=6&sub_channel=6&target_app=Official";
    const RESOURCES: &str = "/launcher.gryphline.com/api/game/get_latest_resources?appcode=YDUTE5gscDZ229CW&game_version=1.5&version=1.5.3&rand_str=random-token&platform=Windows";
    const BSG: &str = "/launcher.escapefromtarkov.ru/launcher/GetLauncherDistrib?launcherVersion=15.0.0.4607&provider=bsg";
    const WOW: &str = "/us.patch.battle.net/wow/versions";

    fn fixture(name: &str) -> Value {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../specs/v2/fixtures/platforms/metadata.json"
        ))
        .unwrap();
        fixtures[name].clone()
    }

    fn body(name: &str) -> Vec<u8> {
        serde_json::to_vec(&fixture(name)).unwrap()
    }

    fn target(id: &str) -> Object {
        let provider = id.split_once(':').unwrap().0;
        crate::registry::catalog(
            crate::registry::test_products(),
            &[provider.to_owned()].into(),
        )
        .objects
        .into_iter()
        .find(|obj| obj.id == id)
        .unwrap()
    }

    fn compress(data: &[u8]) -> Vec<u8> {
        let mut writer = ZlibEncoder::new(Vec::new(), Compression::fast());
        writer.write_all(data).unwrap();
        writer.finish().unwrap()
    }

    async fn probe(obj: &Object, replies: Vec<(&'static str, Vec<u8>)>) -> Result<Observation> {
        let requests = Arc::new(Mutex::new(VecDeque::from(replies)));
        let queue = requests.clone();
        let routes = Router::new().fallback(get(move |uri: Uri, headers: HeaderMap| {
            let queue = queue.clone();
            async move {
                let mut queue = queue.lock().unwrap();
                assert!(!headers.contains_key("authorization"));
                let (expected, body) = queue.pop_front().unwrap();
                assert_eq!(uri.path_and_query().unwrap().as_str(), expected);
                body
            }
        }));
        let mut client = Metadata::for_test(&serve_test(routes).await);
        let result = observe(&mut client, obj).await;
        assert!(requests.lock().unwrap().is_empty());
        result
    }

    #[tokio::test]
    async fn hoyo_uses_only_unique_main_branch_and_sophon_build_id() {
        let game = target("hoyo:genshin");
        let o = probe(
            &game,
            vec![
                (BRANCHES, body("hoyo_branches")),
                (SOPHON, body("hoyo_build")),
            ],
        )
        .await
        .unwrap();
        assert_eq!(o.version, "7.0.0");
        assert_eq!(o.fingerprint, "build-A");
        let mut branches = fixture("hoyo_branches");
        let original = branches["data"]["game_branches"][0].clone();
        for extra in [original.clone(), Value::Null] {
            branches["data"]["game_branches"] = json!([original, extra]);
            assert!(matches!(
                probe(
                    &game,
                    vec![(BRANCHES, serde_json::to_vec(&branches).unwrap())]
                )
                .await,
                Err("branch_missing" | "invalid_metadata")
            ));
        }
        assert!(
            probe(
                &game,
                vec![
                    (BRANCHES, body("hoyo_branches")),
                    (SOPHON, br#"{"retcode":1}"#.to_vec())
                ]
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn published_versions_distinguish_repack_and_rollback() {
        // Fixtures deliberately include preload, gray rollout and download URLs.
        for (obj, path, source, pointer, version, digit) in [
            (
                target("wuwa:global"),
                WUWA,
                "wuwa_game",
                "/default/config/indexFileMd5",
                "3.6.1",
                "a",
            ),
            (
                target("wuwa:launcher"),
                WUWA_LAUNCHER,
                "wuwa_launcher",
                "/default/resource/md5",
                "2.6.5.0",
                "b",
            ),
            (
                target("endfield:global"),
                ENDFIELD,
                "endfield_game",
                "/pkg/game_files_md5",
                "1.5.3",
                "c",
            ),
            (
                target("endfield:launcher"),
                GRYPHLINK,
                "endfield_launcher",
                "/md5",
                "1.6.0",
                "d",
            ),
            (
                target("bsg:launcher"),
                BSG,
                "bsg",
                "/data/hash",
                "15.0.0.4607",
                "e",
            ),
        ] {
            let mut data = fixture(source);
            for marker in [digit, "F", digit] {
                *data.pointer_mut(pointer).unwrap() = json!(marker.repeat(32));
                let o = probe(&obj, vec![(path, serde_json::to_vec(&data).unwrap())])
                    .await
                    .unwrap();
                assert_eq!(o.version, version);
                assert_eq!(
                    o.fingerprint,
                    format!("{version}:{}", marker.to_lowercase().repeat(32))
                );
            }
            *data.pointer_mut(pointer).unwrap() = json!("invalid");
            assert!(
                probe(&obj, vec![(path, serde_json::to_vec(&data).unwrap())])
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn endfield_resources_match_python_json_dumps_and_ignore_order() {
        let obj = target("endfield:resources");
        let resources = json!({
            "res_version":"玩家🚀",
            "resources":[{"name":"Z","version":"тест, 1"},{"name":"AA","version":"\u{7f}\"β\\"}]
        });
        // Python hashlib.sha256(json.dumps([res_version, sorted(pairs)]).encode()).
        for (mut data, digest) in [
            (
                fixture("endfield_resources"),
                "463c1b77f6e093888a6ed36336efcb471523e4c40ca57cdcb9ae7846df6912eb",
            ),
            (
                resources,
                "1c4607c30c6f0e040f4679072485a45178888c8a60d7a22c429c90c12be8e4b0",
            ),
        ] {
            for _ in 0..2 {
                let o = probe(
                    &obj,
                    vec![
                        (ENDFIELD, body("endfield_game")),
                        (RESOURCES, serde_json::to_vec(&data).unwrap()),
                    ],
                )
                .await
                .unwrap();
                assert_eq!(o.version, data["res_version"]);
                assert_eq!(o.fingerprint, digest);
                data["resources"].as_array_mut().unwrap().reverse();
            }
        }
        let mut bad = fixture("endfield_game");
        bad["pkg"]["file_path"] = json!("https://example.invalid/1.5.3_x/1.5.3_y/");
        assert!(
            probe(&obj, vec![(ENDFIELD, serde_json::to_vec(&bad).unwrap())])
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn battlenet_requires_one_production_eu_build() {
        let text = fixture("battlenet").as_str().unwrap().to_owned();
        let wow = target("battlenet:wow-eu");
        for (obj, path) in [
            (&wow, WOW),
            (
                &target("battlenet:launcher-eu"),
                "/us.patch.battle.net/bna/versions",
            ),
        ] {
            let o = probe(obj, vec![(path, text.as_bytes().to_vec())])
                .await
                .unwrap();
            assert_eq!(o.version, "1.0");
            assert_eq!(o.fingerprint, format!("42:{}", "b".repeat(32)));
        }
        for bad in [
            text.replace("eu|", "kr|"),
            text.replace("beta|", "eu|"),
            text.replace("|42|", "|abc|"),
            text.replace("|42|", "|"),
            text.replace("VersionsName!", "VersionsName!String:0|VersionsName!")
                .replace("|2.0", "|2.0|2.0")
                .replace("|1.0", "|1.0|9.9")
                .replace("|3.0", "|3.0|3.0"),
        ] {
            assert!(probe(&wow, vec![(WOW, bad.into_bytes())]).await.is_err());
        }
    }

    #[tokio::test]
    async fn unsupported_targets_never_trigger_requests() {
        let launcher = target("bsg:launcher");
        for object in [
            target("bsg:eft"),
            target("bsg:arena"),
            Object {
                channel: "beta".into(),
                ..launcher.clone()
            },
            Object {
                platform: "linux".into(),
                ..launcher.clone()
            },
            Object {
                kind: "game".into(),
                ..launcher.clone()
            },
            Object {
                id: "bsg:eft".into(),
                ..launcher.clone()
            },
            Object {
                coverage: "launcher_only".into(),
                ..launcher
            },
            Object {
                external_id: "unknown".into(),
                ..target("hoyo:genshin")
            },
            Object {
                external_id: "wow_beta".into(),
                ..target("battlenet:wow-eu")
            },
            Object {
                external_id: "Beta".into(),
                ..target("endfield:launcher")
            },
            Object {
                external_id: "gray".into(),
                ..target("wuwa:global")
            },
        ] {
            assert_eq!(probe(&object, vec![]).await, Err("unsupported_app"));
        }
    }

    #[tokio::test]
    async fn registered_launcher_returns_the_probe_identity() {
        let bytes = include_bytes!("../../specs/v2/fixtures/platforms/bsg-launcher.json");
        let observation = probe(&target("bsg:launcher"), vec![(BSG, bytes.to_vec())])
            .await
            .unwrap();
        assert_eq!(observation.version, "15.9.9.1234");
        assert_eq!(
            observation.fingerprint,
            "15.9.9.1234:aabbccddeeff00112233445566778899"
        );
    }

    #[tokio::test]
    async fn bsg_supports_zlib_but_rejects_truncation_and_decoded_oversize() {
        let obj = target("bsg:launcher");
        let mut compressed = compress(&body("bsg"));
        let o = probe(&obj, vec![(BSG, compressed.clone())]).await.unwrap();
        assert_eq!(o.fingerprint, format!("15.0.0.4607:{}", "e".repeat(32)));
        compressed.pop();
        let mut padded = body("bsg");
        padded.resize(MAX_BYTES + 1, b' ');
        for bad in [compressed, compress(&padded), b"{".to_vec()] {
            assert!(probe(&obj, vec![(BSG, bad)]).await.is_err());
        }
    }
}
