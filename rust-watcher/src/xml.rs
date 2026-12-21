//! Public XML metadata only. Never follow URLs from an application or patch response.
use crate::{
    metadata::{MAX_BYTES, Metadata, Observation, Result},
    store::Object,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use roxmltree::{Document, Node};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};

const NTE_PRIMARY: &str =
    "https://ntecdn2.perfectworld.com/clientRes/publish_PC/Version/Windows/config.xml";
const NTE_MIRROR: &str =
    "https://ntecdn1.perfectworld.com/clientRes/publish_PC/Version/Windows/config.xml";

fn xml(body: &[u8]) -> Result<Document<'_>> {
    if body.len() > MAX_BYTES {
        return Err("response_too_large");
    }
    let text = std::str::from_utf8(body).map_err(|_| "invalid_xml")?;
    let upper = text.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") || text.contains('\0') {
        return Err("unsafe_xml");
    }
    Document::parse(text).map_err(|_| "invalid_xml")
}

fn child<'a, 'i>(root: Node<'a, 'i>, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut matches = root.children().filter(|n| n.tag_name() == name.into());
    let node = matches.next();
    if matches.next().is_some() {
        return Err("ambiguous_xml_field");
    }
    Ok(node)
}

fn optional<'a>(root: Node<'a, '_>, name: &str) -> Result<&'a str> {
    let Some(node) = child(root, name)? else {
        return Ok("");
    };
    let text = node.text().unwrap_or_default().trim();
    if node.children().any(|n| !n.is_text())
        || text.chars().count() > 100
        || text.bytes().any(|b| b < 32)
    {
        return Err("invalid_xml_field");
    }
    Ok(text)
}

fn required<'a>(root: Node<'a, '_>, name: &str) -> Result<&'a str> {
    match optional(root, name)? {
        "" => Err("invalid_xml_field"),
        value => Ok(value),
    }
}

fn parse_metadata(body: &[u8], guid: &str) -> Result<(String, String)> {
    let doc = xml(body)?;
    let root = doc.root_element();
    if root.tag_name() != "protocol".into() || root.attribute("name") != Some("app_metadata") {
        return Err("invalid_metadata");
    }
    let section = child(root, "predefined_section")?
        .xor(child(root, "protocol")?)
        .ok_or("wrong_app_identity")?;
    if required(section, "app_id")? != guid {
        return Err("wrong_app_identity");
    }
    if let Some(generated) = child(root, "generated_section")? {
        for flag in ["launch_forbidden", "stop_supporting"] {
            if !matches!(optional(generated, flag)?, "" | "False" | "false") {
                return Err("publication_unconfirmed");
            }
        }
    }
    Ok((
        required(root, "version")?.to_owned(),
        required(section, "chain_id")?.to_owned(),
    ))
}

fn numeric_version(value: &str) -> bool {
    value
        .split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

fn hex_digest(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}

// None asks the caller to refresh metadata before evaluating the install chain.
fn parse_chain(body: &[u8], parts: &[&str]) -> Result<Option<Observation>> {
    let doc = xml(body)?;
    let root = doc.root_element();
    if root.tag_name() != "protocol".into()
        || root.attribute("name") != Some("patches_chain")
        || child(root, "changed_game_info")?.is_some()
    {
        return Err("invalid_patch_response");
    }
    match required(root, "meta_need_update")?
        .to_ascii_lowercase()
        .as_str()
    {
        "true" => return Ok(None),
        "false" => (),
        _ => return Err("metadata_refresh_failed"),
    }
    let mut install = None;
    for chain in root
        .children()
        .filter(|n| n.tag_name() == "patches_chain".into())
    {
        match chain.attribute("type") {
            Some("install") if install.is_none() => install = Some(chain),
            Some("preload") => (),
            Some("install") => return Err("install_chain_missing"),
            _ => return Err("unknown_patch_chain"),
        }
    }
    let install = install.ok_or("install_chain_missing")?;
    let mut paths: BTreeMap<_, _> = parts.iter().map(|&part| (part, HashMap::new())).collect();
    for patch in install.children().filter(Node::is_element) {
        if patch.tag_name() != "patch".into() {
            return Err("unknown_patch");
        }
        let part = required(patch, "part")?;
        let path = paths.get_mut(part).ok_or("invalid_patch")?;
        let from = match optional(patch, "version_from")? {
            "" => "0",
            v => v,
        };
        let to = required(patch, "version_to")?;
        let torrent = child(patch, "torrent")?.ok_or("invalid_patch")?;
        let hash = required(torrent, "hash")?;
        if from == to
            || !numeric_version(to)
            || !hex_digest(hash, 64)
            || path.insert(from, (to, hash)).is_some()
        {
            return Err("invalid_patch");
        }
    }

    // Every edge must be reachable exactly once from 0. If there is a cycle,
    // the final node still has a successor after this bounded traversal.
    let mut terminal = Vec::new();
    let mut version = optional(root, "version_name")?;
    for (part, path) in paths {
        let (mut current, mut checksum) = ("0", "");
        for _ in 0..path.len() {
            (current, checksum) = *path.get(current).ok_or("incomplete_patch_chain")?;
        }
        if path.is_empty() || path.contains_key(current) {
            return Err("incomplete_patch_chain");
        }
        if version.is_empty() && part == parts[0] {
            version = current;
        }
        terminal.push((part, current, checksum.to_ascii_lowercase()));
    }
    // Same compact JSON of sorted ASCII tuples as the original watcher.
    let bytes = serde_json::to_vec(&terminal).map_err(|_| "invalid_patch")?;
    Ok(Some(Observation {
        fingerprint: format!("{:x}", Sha256::digest(bytes)),
        version: version.to_owned(),
    }))
}

fn parse_nte(body: &[u8]) -> Result<Observation> {
    let doc = xml(body)?;
    let root = doc.root_element();
    if root.tag_name() != "config".into() || required(root, "Tag")? != "baseTag" {
        return Err("wrong_nte_channel");
    }
    let encoded = child(root, "ResConfig")?
        .and_then(|n| n.text())
        .ok_or("wrong_nte_channel")?;
    let data = STANDARD.decode(encoded).map_err(|_| "wrong_nte_channel")?;
    let config: serde_json::Value =
        serde_json::from_slice(&data).map_err(|_| "wrong_nte_channel")?;
    if config["appId"] != "3000001" {
        return Err("wrong_nte_channel");
    }
    let version = required(root, "ResVersion")?;
    let extra = child(root, "Extra")?.ok_or("invalid_nte_resources")?;
    let checksum = required(extra, "listHash")?.to_ascii_lowercase();
    if !numeric_version(version)
        || !version.contains('.')
        || !version.bytes().any(|b| matches!(b, b'1'..=b'9'))
        || !hex_digest(&checksum, 32)
    {
        return Err("invalid_nte_resources");
    }
    Ok(Observation {
        fingerprint: format!("{version}:{checksum}"),
        version: version.to_owned(),
    })
}

pub async fn observe(client: &mut Metadata, obj: &Object) -> Result<Observation> {
    let guid = obj.external_id.as_str();
    let (base, kind, lang, parts): (&str, &str, &str, &[&str]) = match (
        obj.provider.as_str(),
        guid,
        obj.kind.as_str(),
        obj.channel.as_str(),
    ) {
        ("wargaming", "WOT.EU.PRODUCTION", "game", "eu") => (
            "https://wgus-woteu.wargaming.net",
            "sd",
            "EN",
            &["client", "locale", "sdcontent"],
        ),
        ("wargaming", "WGC.EU.PRODUCTION", "launcher", "eu") => {
            ("https://wguswgc-eu.wargaming.net", "wgc", "EN", &["win32"])
        }
        ("lesta", "MK.RU.PRODUCTION", "game", "ru") => (
            "https://lstus-ru.lesta.ru",
            "high",
            "RU",
            &["client", "locale", "sdcontent", "hotfix"],
        ),
        ("nte", "3000001", "resources", "global") => {
            let body = match client.get(NTE_PRIMARY, &[]).await {
                Err("upstream_unavailable") => client.get(NTE_MIRROR, &[]).await?,
                result => result?,
            };
            return parse_nte(&body);
        }
        _ => return Err("unsupported_app"),
    };
    let fields: Vec<_> = parts
        .iter()
        .map(|p| format!("{p}_current_version"))
        .collect();
    for attempt in 0..2 {
        let body = client
            .get(
                &format!("{base}/api/v1/metadata/"),
                &[
                    ("chain_id", "unknown"),
                    ("protocol_version", "7.5"),
                    ("guid", guid),
                ],
            )
            .await?;
        let (version, chain) = parse_metadata(&body, guid)?;
        let mut params = vec![
            ("game_id", guid),
            ("protocol_version", "1.11"),
            ("metadata_protocol_version", "7.5"),
            ("installation_id", "metadata-research"),
            ("client_type", kind),
            ("lang", lang),
            ("metadata_version", &version),
            ("chain_id", &chain),
        ];
        params.extend(fields.iter().map(|s| (s.as_str(), "0")));
        let body = client
            .get(&format!("{base}/api/v1/patches_chain/"), &params)
            .await?;
        if let Some(observation) = parse_chain(&body, parts)? {
            return Ok(observation);
        }
        if attempt == 0 {
            client.clear();
        }
    }
    Err("metadata_refresh_failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        http::{HeaderMap, StatusCode, Uri},
        routing::get,
    };
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
        time::Duration,
    };

    const WOT_META: &str = include_str!("../../specs/v2/fixtures/platforms/wot-meta.xml");
    const WOT: &str = include_str!("../../specs/v2/fixtures/platforms/wot-chain.xml");
    const WGC_META: &str = include_str!("../../specs/v2/fixtures/platforms/wgc-meta.xml");
    const WGC: &str = include_str!("../../specs/v2/fixtures/platforms/wgc-chain.xml");
    const MK_META: &str = include_str!("../../specs/v2/fixtures/platforms/mk-meta.xml");
    const MK: &str = include_str!("../../specs/v2/fixtures/platforms/mk-chain.xml");
    const NTE: &str = include_str!("../../specs/v2/fixtures/platforms/nte.xml");

    // Fixed Python output values guard against announcing a change on the first Rust poll.
    #[test]
    fn python_fingerprints_and_hash_only_changes() {
        for (body, parts, version, expected) in [
            (
                WOT,
                &["client", "locale", "sdcontent"][..],
                "2.4.1.5488",
                "fbbf4e862524f153943e6313f6c19887e9c366389920e175140727555df937a8",
            ),
            (
                WGC,
                &["win32"],
                "26.05.01.3645",
                "dde6492e0c55f8d47de60651a1904ab0fe62535edda7dada3bd69deecbde11ba",
            ),
            (
                MK,
                &["client", "locale", "sdcontent", "hotfix"],
                "26.10.0.0.8867689",
                "42d77350bcfe411f4b6bfdbf408a73910be5d27e0d3c65749615886b063afbf3",
            ),
        ] {
            let decode = |xml: &str| parse_chain(xml.as_bytes(), parts).unwrap().unwrap();
            let original = decode(body);
            assert_eq!(original.version, version);
            assert_eq!(original.fingerprint, expected);
            let modified = body
                .split_once("<hash>")
                .unwrap()
                .1
                .split_once("</hash>")
                .unwrap()
                .0;
            let changed = decode(&body.replacen(modified, &"a".repeat(64), 1));
            assert_ne!(original.fingerprint, changed.fingerprint);
            assert_eq!(changed.version, version);
            let preload = body.replace(
                "</protocol>",
                r#"<patches_chain type="preload"/><web_seeds>untrusted</web_seeds></protocol>"#,
            );
            assert_eq!(original, decode(&preload));
            assert_eq!(original, decode(body));
        }
    }

    #[test]
    fn only_a_single_complete_install_path_per_part_is_valid() {
        let parse = |s: &str| parse_chain(s.as_bytes(), &["win32"]);
        let extra = |before: &str, after: &str| {
            format!(
                "<patch><part>win32</part><version_from>{before}</version_from><version_to>{after}</version_to><torrent><hash>{}</hash></torrent></patch>",
                "a".repeat(64)
            )
        };
        let add = |more: &str| WGC.replace("</patches_chain>", &format!("{more}</patches_chain>"));
        let next = extra("26.5.1.3645", "30");
        let good = add(&next);
        assert!(parse(&good).unwrap().is_some());
        // Unordered patches must resolve to the same terminal digest.
        let reversed = WGC.replace("<patch>", &format!("{next}<patch>"));
        assert_eq!(parse(&good), parse(&reversed));
        assert_eq!(parse(&good), parse(&good.replace("6dd13c2c", "10000000")));
        assert_ne!(parse(&good), parse(&good.replace("aaaaaaaa", "BBBBBBBB")));
        for invalid in [
            add(&extra("0", "30")),
            add(&extra("99", "100")),
            add(&(next.clone() + &extra("30", "26.5.1.3645"))),
            WGC.replace("install", "preload"),
            WGC.replace("install", "other"),
            WGC.replace(
                "</protocol>",
                r#"<patches_chain type="install"/></protocol>"#,
            ),
            WGC.replace("</protocol>", "<changed_game_info/></protocol>"),
            WGC.replace("win32", "unknown"),
            WGC.replace("<hash>", "<hash>zz"),
            WGC.replace("<version_to>", "<version_to>1</version_to><version_to>"),
        ] {
            assert!(parse(&invalid).is_err());
        }
        assert!(parse_chain(WGC.as_bytes(), &["win32", "client"]).is_err());
        assert!(parse_metadata(WOT_META.as_bytes(), "MK.RU.PRODUCTION").is_err());
        let forbidden = WOT_META.replace("</protocol>", "<generated_section><launch_forbidden>True</launch_forbidden></generated_section></protocol>");
        assert!(parse_metadata(forbidden.as_bytes(), "WOT.EU.PRODUCTION").is_err());
    }

    #[test]
    fn only_global_nte_resources_and_utf8_without_dtd() {
        let original = parse_nte(NTE.as_bytes()).unwrap();
        assert_eq!(original.version, "1.3.10");
        assert_eq!(
            original.fingerprint,
            "1.3.10:f8b872506015a4725391e4c8486a5325"
        );
        let preload = NTE.replace("<UpdateResVersion>0.0", "<Devices/><UpdateResVersion>9.9");
        assert_eq!(original, parse_nte(preload.as_bytes()).unwrap());
        assert_eq!(
            original,
            parse_nte(format!("\u{feff}{NTE}").as_bytes()).unwrap()
        );
        let changed = parse_nte(NTE.replace("f8b87250", "a8b87250").as_bytes()).unwrap();
        assert_ne!(original.fingerprint, changed.fingerprint);
        assert_eq!(changed.version, original.version);
        let config = NTE
            .split_once("<ResConfig>")
            .unwrap()
            .1
            .split_once("</ResConfig>")
            .unwrap()
            .0;
        for xml in [
            NTE.replace(config, "eyJhcHBJZCI6ICIxIn0="),
            NTE.replace(config, "***"),
            NTE.replace("baseTag", "other"),
            NTE.replace("1.3.10", "0.0"),
            NTE.replace("1.3.10", "110"),
            NTE.replace("1.3.10", "1..10"),
            NTE.replace("f8b87250", "bad"),
            format!("<!DOCTYPE config>{NTE}"),
            format!("<!DOCTYPE config [<!ENTITY x 'test'>]>{NTE}"),
            format!("\0{NTE}"),
        ] {
            assert!(parse_nte(xml.as_bytes()).is_err());
        }
        assert_eq!(parse_nte(&[0xff, 0xfe]), Err("invalid_xml"));
        assert_eq!(
            parse_nte(&vec![b'x'; MAX_BYTES + 1]),
            Err("response_too_large")
        );
    }

    async fn probe(
        provider: &str,
        guid: &str,
        kind: &str,
        channel: &str,
        replies: Vec<(StatusCode, &'static str)>,
    ) -> (Result<Observation>, Vec<Uri>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let requests = calls.clone();
        let replies = Arc::new(Mutex::new(VecDeque::from(replies)));
        let route = get(move |uri: Uri, headers: HeaderMap| {
            assert!(!headers.contains_key("authorization"));
            requests.lock().unwrap().push(uri);
            let reply = replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or((StatusCode::NOT_FOUND, ""));
            async move { reply }
        });
        let app = Router::new().fallback_service(route);
        let base = crate::metadata::serve_test(app).await;
        let mut client = Metadata::for_test(&base);
        let obj = Object {
            provider: provider.into(),
            external_id: guid.into(),
            kind: kind.into(),
            channel: channel.into(),
            ..Object::default()
        };
        let result = tokio::time::timeout(Duration::from_secs(5), observe(&mut client, &obj))
            .await
            .unwrap();
        let calls = std::mem::take(&mut *calls.lock().unwrap());
        (result, calls)
    }

    #[tokio::test]
    async fn correct_origin_identity_and_required_parts() {
        for (
            provider,
            guid,
            kind,
            channel,
            host,
            client_type,
            lang,
            meta,
            patches,
            parts,
            version,
            chain,
        ) in [
            (
                "wargaming",
                "WOT.EU.PRODUCTION",
                "game",
                "eu",
                "wgus-woteu.wargaming.net",
                "sd",
                "EN",
                WOT_META,
                WOT,
                "client locale sdcontent",
                "20260310101200",
                "sd3_hd3",
            ),
            (
                "wargaming",
                "WGC.EU.PRODUCTION",
                "launcher",
                "eu",
                "wguswgc-eu.wargaming.net",
                "wgc",
                "EN",
                WGC_META,
                WGC,
                "win32",
                "20180424095120",
                "s1",
            ),
            (
                "lesta",
                "MK.RU.PRODUCTION",
                "game",
                "ru",
                "lstus-ru.lesta.ru",
                "high",
                "RU",
                MK_META,
                MK,
                "client locale sdcontent hotfix",
                "20250109145810",
                "f21",
            ),
        ] {
            let (result, calls) = probe(
                provider,
                guid,
                kind,
                channel,
                vec![(StatusCode::OK, meta), (StatusCode::OK, patches)],
            )
            .await;
            result.unwrap();
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[0].path(), format!("/{host}/api/v1/metadata/"));
            assert_eq!(calls[1].path(), format!("/{host}/api/v1/patches_chain/"));
            let query = |uri: &Uri| {
                url::form_urlencoded::parse(uri.query().unwrap().as_bytes())
                    .into_owned()
                    .collect::<std::collections::BTreeMap<_, _>>()
            };
            let initial = query(&calls[0]);
            assert_eq!(initial["guid"], guid);
            assert_eq!(initial["chain_id"], "unknown");
            assert_eq!(initial["protocol_version"], "7.5");
            let params = query(&calls[1]);
            assert_eq!(params["protocol_version"], "1.11");
            assert_eq!(params["metadata_protocol_version"], "7.5");
            assert_eq!(params["metadata_version"], version);
            assert_eq!(params["chain_id"], chain);
            assert_eq!(params["installation_id"], "metadata-research");
            assert_eq!(params["game_id"], guid);
            assert_eq!(params["client_type"], client_type);
            assert_eq!(params["lang"], lang);
            for part in parts.split_whitespace() {
                assert_eq!(params[&format!("{part}_current_version")], "0");
            }
        }
    }

    #[tokio::test]
    async fn reject_unknown_apps_or_channels_before_any_request() {
        for (provider, guid, kind, channel) in [
            ("wargaming", "WOT.EU.PRODUCTION", "game", "asia"),
            ("wargaming", "WGC.EU.PRODUCTION", "game", "eu"),
            ("wargaming", "MK.RU.PRODUCTION", "game", "ru"),
            ("lesta", "WOT.RU.PRODUCTION", "game", "ru"),
            ("nte", "3000001", "game", "global"),
            ("nte", "3000001", "resources", "cn"),
        ] {
            let (result, calls) = probe(provider, guid, kind, channel, vec![]).await;
            assert_eq!(result, Err("unsupported_app"));
            assert!(calls.is_empty());
        }
    }

    #[tokio::test]
    async fn refresh_once_and_only_use_nte_mirror_for_http_errors() {
        let refresh = r#"<protocol name="patches_chain"><meta_need_update>True</meta_need_update></protocol>"#;
        for last in [WGC, refresh] {
            let replies = [WGC_META, refresh, WGC_META, last]
                .map(|s| (StatusCode::OK, s))
                .to_vec();
            let (result, calls) =
                probe("wargaming", "WGC.EU.PRODUCTION", "launcher", "eu", replies).await;
            assert_eq!(calls.len(), 4);
            assert_eq!(result.is_ok(), last == WGC);
        }
        for (first, success, count) in [
            ((StatusCode::OK, NTE), true, 1),
            ((StatusCode::OK, "<config/>"), false, 1),
            ((StatusCode::BAD_GATEWAY, ""), true, 2),
        ] {
            let (result, calls) = probe(
                "nte",
                "3000001",
                "resources",
                "global",
                vec![first, (StatusCode::OK, NTE)],
            )
            .await;
            assert_eq!(result.is_ok(), success);
            assert_eq!(calls.len(), count);
            let path = "/clientRes/publish_PC/Version/Windows/config.xml";
            assert_eq!(calls[0].path(), format!("/ntecdn2.perfectworld.com{path}"));
            if count == 2 {
                assert_eq!(calls[1].path(), format!("/ntecdn1.perfectworld.com{path}"));
            }
        }
    }
}
