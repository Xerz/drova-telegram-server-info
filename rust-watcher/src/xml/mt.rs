//! Research-only diagnostic; not a registered watcher observation.
use super::fields::{child, hex_digest, numeric_version, required, xml};
use crate::metadata::{Metadata, Result};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const GUID: &str = "MT.RU.PRODUCTION";
const ORIGIN: &str = "https://lstus-ru.lesta.ru";
const SHOWROOM: &str = "https://lstuscs-ru.lesta.ru/api/v21/content/showroom/";
const META: &str = "https://lstus-ru.lesta.ru/api/v1/metadata/";
const CHAIN: &str = "https://lstus-ru.lesta.ru/api/v1/patches_chain/";
const PARTS: &[&str] = &["client", "locale", "sdcontent", "hdcontent"];

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Diagnostic {
    pub version: String,
    pub package_set_sha256: String,
    pub entries: usize,
}

// The publisher showroom is identity evidence, never a source of request URLs.
fn validate_showroom(data: &Value) -> Result<()> {
    let groups = data["data"]["showcase"]
        .as_array()
        .ok_or("invalid_showroom")?;
    let mut found = false;
    for group in groups {
        let instances = group["instances"].as_array().ok_or("invalid_showroom")?;
        for instance in instances {
            if instance["application_id"] != GUID {
                continue;
            }
            if found || group["game_name"] != "Мир танков" {
                return Err("wrong_showroom_identity");
            }
            let url = instance["update_service_url"]
                .as_str()
                .ok_or("wrong_showroom_origin")?;
            if url != ORIGIN && url != format!("{ORIGIN}/") {
                return Err("wrong_showroom_origin");
            }
            found = true;
        }
    }
    if found { Ok(()) } else { Err("retail_missing") }
}

fn expected_parts() -> BTreeSet<&'static str> {
    PARTS.iter().copied().collect()
}

fn parse_meta(body: &[u8]) -> Result<(String, String)> {
    let doc = xml(body)?;
    let root = doc.root_element();
    if root.tag_name() != "protocol".into() || root.attribute("name") != Some("app_metadata") {
        return Err("invalid_metadata");
    }
    let section = child(root, "predefined_section")?
        .xor(child(root, "protocol")?)
        .ok_or("wrong_app_identity")?;
    if required(section, "app_id")? != GUID {
        return Err("wrong_app_identity");
    }
    let generated = child(root, "generated_section")?.ok_or("publication_unconfirmed")?;
    for flag in ["launch_forbidden", "stop_supporting"] {
        if !matches!(required(generated, flag)?, "False" | "false") {
            return Err("publication_unconfirmed");
        }
    }
    let types = child(section, "client_types")?
        .xor(child(root, "client_types")?)
        .ok_or("client_types_missing")?;
    if types.attribute("default") != Some("hd") {
        return Err("client_type_unconfirmed");
    }
    let mut hd = types
        .children()
        .filter(|n| n.tag_name() == "client_type".into() && n.attribute("id") == Some("hd"));
    let hd_type = hd.next().ok_or("client_type_unconfirmed")?;
    if hd.next().is_some() {
        return Err("client_type_unconfirmed");
    }
    let client_parts = child(hd_type, "client_parts")?.ok_or("client_parts_unconfirmed")?;
    let mut declared = BTreeSet::new();
    for part in client_parts.children().filter(|n| n.is_element()) {
        if part.tag_name() != "client_part".into()
            || !declared.insert(part.attribute("id").ok_or("client_parts_unconfirmed")?)
        {
            return Err("client_parts_unconfirmed");
        }
    }
    if declared != expected_parts() {
        return Err("client_parts_unconfirmed");
    }
    let version = required(root, "version")?;
    let chain = required(section, "chain_id")?;
    if !version.bytes().all(|b| b.is_ascii_digit())
        || !chain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("invalid_metadata");
    }
    Ok((version.to_owned(), chain.to_owned()))
}

fn dotted_version(s: &str) -> bool {
    s.contains('.') && numeric_version(s)
}

// Only the observed 7.10 diagnostic shape is represented here. The multiple
// absent version_from edges are not a provable terminal install chain. Never
// return Observation or label the multiset digest as a production fingerprint.
fn parse_chain(body: &[u8]) -> Result<Diagnostic> {
    let doc = xml(body)?;
    let root = doc.root_element();
    if root.tag_name() != "protocol".into()
        || root.attribute("name") != Some("patches_chain")
        || child(root, "changed_game_info")?.is_some()
    {
        return Err("invalid_patch_response");
    }
    if !matches!(required(root, "meta_need_update")?, "False" | "false") {
        return Err("metadata_refresh_required");
    }
    let version = required(root, "version_name")?;
    if !dotted_version(version) {
        return Err("invalid_display_version");
    }
    let info = child(root, "parts_info")?.ok_or("parts_info_missing")?;
    let mut requested = BTreeSet::new();
    for info_part in info.children().filter(|n| n.is_element()) {
        if info_part.tag_name() != "part".into()
            || required(info_part, "version")? != "0"
            || !requested.insert(required(info_part, "name")?)
        {
            return Err("parts_info_unconfirmed");
        }
    }
    if requested != expected_parts() {
        return Err("parts_info_unconfirmed");
    }
    let mut install = None;
    for chain in root
        .children()
        .filter(|n| n.tag_name() == "patches_chain".into())
    {
        match chain.attribute("type") {
            Some("install") if install.is_none() => install = Some(chain),
            Some("preload") => (),
            _ => return Err("install_chain_unconfirmed"),
        }
    }
    let install = install.ok_or("install_chain_unconfirmed")?;
    let mut tuples = BTreeSet::new();
    let mut part_versions = BTreeSet::new();
    let mut observed = BTreeSet::new();
    let mut client_version_found = false;
    for patch in install.children().filter(|n| n.is_element()) {
        if patch.tag_name() != "patch".into() || child(patch, "version_from")?.is_some() {
            return Err("unsupported_patch_shape");
        }
        let part = required(patch, "part")?;
        let to = required(patch, "version_to")?;
        let torrent = child(patch, "torrent")?.ok_or("invalid_patch")?;
        let hash = required(torrent, "hash")?;
        if !PARTS.contains(&part)
            || !dotted_version(to)
            || !hex_digest(hash, 64)
            || !part_versions.insert((part, to))
            || !tuples.insert((part, to, hash.to_ascii_lowercase()))
        {
            return Err("invalid_patch");
        }
        observed.insert(part);
        client_version_found |= part == "client" && to == version;
    }
    if observed != expected_parts() || !client_version_found {
        return Err("patch_set_incomplete");
    }
    let bytes = serde_json::to_vec(&tuples).map_err(|_| "invalid_patch")?;
    Ok(Diagnostic {
        version: version.to_owned(),
        package_set_sha256: format!("{:x}", Sha256::digest(bytes)),
        entries: tuples.len(),
    })
}

pub(super) async fn read(client: &mut Metadata) -> Result<Diagnostic> {
    let showroom = client
        .json(
            SHOWROOM,
            &[
                ("lang", "RU"),
                ("gameid", "LGC.RU.PRODUCTION"),
                ("format", "json"),
                ("gc_publisher_id", "lesta"),
                ("country_code", "RU"),
            ],
        )
        .await?;
    validate_showroom(&showroom)?;
    let body = client
        .get(
            META,
            &[
                ("guid", GUID),
                ("chain_id", "f00"),
                ("protocol_version", "7.10"),
            ],
        )
        .await?;
    let (version, chain) = parse_meta(&body)?;
    let body = client
        .get(
            CHAIN,
            &[
                ("game_id", GUID),
                ("protocol_version", "1.11"),
                ("metadata_protocol_version", "7.10"),
                ("client_type", "hd"),
                ("lang", "RU"),
                ("metadata_version", &version),
                ("chain_id", &chain),
                ("game_installation", "false"),
                ("gc_publisher", "lesta"),
                ("client_current_version", "0"),
                ("locale_current_version", "0"),
                ("sdcontent_current_version", "0"),
                ("hdcontent_current_version", "0"),
            ],
        )
        .await?;
    parse_chain(&body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        http::{HeaderMap, Method, Uri},
    };
    use serde_json::Value;
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };
    const SHOWROOM: &str = include_str!("../../../specs/v2/fixtures/platforms/mt-showroom.json");
    const META: &str = include_str!("../../../specs/v2/fixtures/platforms/mt-meta.xml");
    const CHAIN: &str = include_str!("../../../specs/v2/fixtures/platforms/mt-chain.xml");

    // Validate the request boundary with a synthetic loopback server. A
    // mismatched showroom must not reach either metadata or chain endpoint.
    async fn sample(showroom: String, meta: String, chain: String) -> (Result<Diagnostic>, usize) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let app = Router::new().fallback(move |method: Method, uri: Uri, headers: HeaderMap| {
            let seen = seen.clone();
            let showroom = showroom.clone();
            let meta = meta.clone();
            let chain = chain.clone();
            async move {
                assert_eq!(method, Method::GET);
                assert!(headers.get("authorization").is_none());
                assert!(headers.get("cookie").is_none());
                let pairs: BTreeMap<_, _> =
                    url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
                        .into_owned()
                        .collect();
                seen.lock().unwrap().push(uri.path().to_owned());
                match uri.path() {
                    "/lstuscs-ru.lesta.ru/api/v21/content/showroom/" => {
                        assert_eq!(
                            pairs,
                            BTreeMap::from([
                                ("lang".into(), "RU".into()),
                                ("gameid".into(), "LGC.RU.PRODUCTION".into()),
                                ("format".into(), "json".into()),
                                ("gc_publisher_id".into(), "lesta".into()),
                                ("country_code".into(), "RU".into())
                            ])
                        );
                        showroom
                    }
                    "/lstus-ru.lesta.ru/api/v1/metadata/" => {
                        assert_eq!(
                            pairs,
                            BTreeMap::from([
                                ("guid".into(), "MT.RU.PRODUCTION".into()),
                                ("chain_id".into(), "f00".into()),
                                ("protocol_version".into(), "7.10".into())
                            ])
                        );
                        meta
                    }
                    "/lstus-ru.lesta.ru/api/v1/patches_chain/" => {
                        assert_eq!(
                            pairs,
                            BTreeMap::from([
                                ("game_id".into(), "MT.RU.PRODUCTION".into()),
                                ("protocol_version".into(), "1.11".into()),
                                ("metadata_protocol_version".into(), "7.10".into()),
                                ("client_type".into(), "hd".into()),
                                ("lang".into(), "RU".into()),
                                ("metadata_version".into(), "123456".into()),
                                ("chain_id".into(), "sd3_hd3".into()),
                                ("game_installation".into(), "false".into()),
                                ("gc_publisher".into(), "lesta".into()),
                                ("client_current_version".into(), "0".into()),
                                ("locale_current_version".into(), "0".into()),
                                ("sdcontent_current_version".into(), "0".into()),
                                ("hdcontent_current_version".into(), "0".into())
                            ])
                        );
                        chain
                    }
                    _ => panic!("unexpected local request"),
                }
            }
        });
        let base = crate::metadata::serve_test(app).await;
        let result = read(&mut Metadata::for_test(&base)).await;
        let count = calls.lock().unwrap().len();
        (result, count)
    }

    #[tokio::test]
    async fn exact_retail_710_query_reports_diagnostic_not_terminal_observation() {
        let (first, calls) = sample(SHOWROOM.into(), META.into(), CHAIN.into()).await;
        let first = first.unwrap();
        assert_eq!(calls, 3);
        assert_eq!(first.version, "2.0.0.2");
        assert_eq!(first.entries, 5);
        assert_eq!(
            first.package_set_sha256,
            "94e6bb55c4521412b0b70d56340ae9b5e6990f0a1dc15399dd866db864f582d6"
        );
        let value = serde_json::to_value(&first).unwrap();
        assert!(value.get("fingerprint").is_none());
        let mutated = CHAIN.replace(&"c".repeat(64), &"f".repeat(64));
        let changed = sample(SHOWROOM.into(), META.into(), mutated)
            .await
            .0
            .unwrap();
        assert_ne!(first.package_set_sha256, changed.package_set_sha256);
        assert_eq!(first.version, changed.version);
    }

    #[tokio::test]
    async fn public_test_missing_retail_foreign_host_or_duplicate_never_fetch_metadata() {
        let mut pt_only: Value = serde_json::from_str(SHOWROOM).unwrap();
        pt_only["data"]["showcase"][0]["instances"]
            .as_array_mut()
            .unwrap()
            .pop();
        let mut duplicate: Value = serde_json::from_str(SHOWROOM).unwrap();
        let retail = duplicate["data"]["showcase"][0]["instances"][1].clone();
        duplicate["data"]["showcase"][0]["instances"]
            .as_array_mut()
            .unwrap()
            .push(retail);
        for bad in [
            pt_only.to_string(),
            duplicate.to_string(),
            SHOWROOM.replace("https://lstus-ru.lesta.ru/", "https://example.invalid/"),
            SHOWROOM.replace(
                "https://lstus-ru.lesta.ru/",
                "https://lstus-ru.lesta.ru/?other=yes",
            ),
        ] {
            let (result, count) = sample(bad, META.into(), CHAIN.into()).await;
            assert!(result.is_err());
            assert_eq!(count, 1);
        }
    }

    #[tokio::test]
    async fn metadata_wrong_identity_unverified_parts_or_flags_never_fetch_chain() {
        for bad in [
            META.replace("MT.RU.PRODUCTION", "MT.PT.PRODUCTION"),
            META.replace("default=\"hd\"", "default=\"sd\""),
            META.replace(
                "<client_part id=\"hdcontent\"/>",
                "<client_part id=\"other\"/>",
            ),
            META.replace("<launch_forbidden>False", "<launch_forbidden>True"),
        ] {
            let (result, count) = sample(SHOWROOM.into(), bad, CHAIN.into()).await;
            assert!(result.is_err());
            assert_eq!(count, 2);
        }
    }

    #[tokio::test]
    async fn conflicting_duplicate_part_version_rejected() {
        let conflicting = CHAIN.replacen(
            "<part>client</part><version_to>2.0.0.1",
            "<part>client</part><version_to>2.0.0.2",
            1,
        );
        let (result, count) = sample(SHOWROOM.into(), META.into(), conflicting).await;
        assert_eq!(count, 3);
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn reorder_and_preload_do_not_change_diagnostic_set() {
        let baseline = sample(SHOWROOM.into(), META.into(), CHAIN.into())
            .await
            .0
            .unwrap();
        let (before, tail) = CHAIN
            .split_once("<patches_chain type=\"install\">")
            .unwrap();
        let (patches, after) = tail.split_once("</patches_chain>").unwrap();
        let reversed = patches.lines().rev().collect::<Vec<_>>().join("\n");
        let probe = format!(
            "{before}<patches_chain type=\"preload\">{}</patches_chain><patches_chain type=\"install\">{reversed}</patches_chain>{after}",
            patches.replace(&"c".repeat(64), &"f".repeat(64))
        );
        assert_eq!(
            sample(SHOWROOM.into(), META.into(), probe).await.0.unwrap(),
            baseline
        );
    }

    #[tokio::test]
    async fn incomplete_unknown_or_noninstall_set_rejected() {
        for bad in [
            CHAIN.replace("type=\"install\"", "type=\"preload\""),
            CHAIN.replace("<part>hdcontent</part>", "<part>other</part>"),
            CHAIN.replace(
                "<name>hdcontent</name><version>0",
                "<name>hdcontent</name><version>1",
            ),
            CHAIN.replace("2.0.0.2", "2.0.bad"),
            CHAIN.replace(
                "<version_to>2.0.0.2</version_to>",
                "<version_from>2.0.0.1</version_from><version_to>2.0.0.2</version_to>",
            ),
        ] {
            let (result, count) = sample(SHOWROOM.into(), META.into(), bad).await;
            assert!(result.is_err());
            assert_eq!(count, 3);
        }
    }
}
