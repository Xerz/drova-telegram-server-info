//! Anonymous WGC worldwide Windows retail metadata; never follows payload URLs.
#[path = "../xml/fields.rs"]
mod xml_fields;
use crate::metadata::{Metadata, Observation, Result};
use roxmltree::Node;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use xml_fields::{child, hex_digest, numeric_version, optional, required, xml};

const ORIGIN: &str = "https://wgus-eu.wargaming.net";

#[derive(Clone, Copy)]
pub(crate) enum Target {
    Warships,
    Warplanes,
}

impl Target {
    pub(crate) fn guid(self) -> &'static str {
        match self {
            Self::Warships => "WOWS.WW.PRODUCTION",
            Self::Warplanes => "WOWP.WW.PRODUCTION",
        }
    }

    fn client(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Warships => ("high", &["client", "hotfix", "locale", "sdcontent"]),
            Self::Warplanes => ("sd", &["client", "content", "tm", "wwlocale"]),
        }
    }

    pub(crate) async fn observe(self, client: &mut Metadata) -> Result<Observation> {
        tokio::time::timeout(Duration::from_secs(20), self.observe_inner(client))
            .await
            .unwrap_or(Err("metadata_timeout"))
    }

    async fn observe_inner(self, client: &mut Metadata) -> Result<Observation> {
        let guid = self.guid();
        let (variant, parts) = self.client();
        let current_fields: Vec<_> = parts
            .iter()
            .map(|p| format!("{p}_current_version"))
            .collect();
        for attempt in 0..2 {
            let body = client
                .get(
                    &format!("{ORIGIN}/api/v1/metadata/"),
                    &[
                        ("guid", guid),
                        ("chain_id", "f00"),
                        ("protocol_version", "7.10"),
                    ],
                )
                .await?;
            let (version, chain) = self.parse_metadata(&body)?;
            let mut params = vec![
                ("game_id", guid),
                ("protocol_version", "1.11"),
                ("metadata_version", &version),
                ("metadata_protocol_version", "7.10"),
                ("client_type", variant),
                ("lang", "EN"),
                ("chain_id", &chain),
                ("game_installation", "false"),
                ("wgc_publisher_id", "wargaming"),
            ];
            params.extend(current_fields.iter().map(|s| (s.as_str(), "0")));
            let body = client
                .get(&format!("{ORIGIN}/api/v1/patches_chain/"), &params)
                .await?;
            if let Some(obs) = parse_chain(&body, parts)? {
                if !numeric_version(&obs.version) || obs.version.len() > 100 {
                    return Err("invalid_display_version");
                }
                return Ok(obs);
            }
            if attempt == 0 {
                client.clear();
            }
        }
        Err("metadata_refresh_failed")
    }

    fn parse_metadata(self, body: &[u8]) -> Result<(String, String)> {
        let doc = xml(body)?;
        let root = doc.root_element();
        if root.tag_name() != "protocol".into() || root.attribute("name") != Some("app_metadata") {
            return Err("invalid_metadata");
        }
        let section = child(root, "predefined_section")?.ok_or("wrong_app_identity")?;
        if required(section, "app_id")? != self.guid() || child(root, "protocol")?.is_some() {
            return Err("wrong_app_identity");
        }
        let generated = child(root, "generated_section")?.ok_or("publication_unconfirmed")?;
        for flag in ["launch_forbidden", "stop_supporting"] {
            if !matches!(required(generated, flag)?, "False" | "false") {
                return Err("publication_unconfirmed");
            }
        }
        let version = required(root, "version")?;
        let chain = required(section, "chain_id")?;
        if version.len() > 32
            || !version.bytes().all(|b| b.is_ascii_digit())
            || chain.len() > 32
            || !chain
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("invalid_metadata");
        }
        let (variant, expected) = self.client();
        let client_types = unique_descendant(root, "client_types")?;
        if client_types.attribute("default") != Some(variant) {
            return Err("wrong_client_type");
        }
        let mut selected = client_types
            .children()
            .filter(|n| n.tag_name() == "client_type".into() && n.attribute("id") == Some(variant));
        let client_type = selected.next().ok_or("wrong_client_type")?;
        if selected.next().is_some() {
            return Err("wrong_client_type");
        }
        let client_parts = unique_descendant(client_type, "client_parts")?;
        let mut parts = BTreeSet::new();
        for part in client_parts.children().filter(Node::is_element) {
            if part.tag_name() != "client_part".into() {
                return Err("wrong_client_parts");
            }
            if !parts.insert(part.attribute("id").ok_or("wrong_client_parts")?) {
                return Err("wrong_client_parts");
            }
        }
        if parts != expected.iter().copied().collect() {
            return Err("wrong_client_parts");
        }
        Ok((version.to_owned(), chain.to_owned()))
    }
}

// The public staging path cannot change the legacy XML dispatcher. Keep the
// existing terminal tuple contract, and independently validate the new retail
// response. Preload blocks never contribute to the install fingerprint.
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
    let mut chains = root
        .children()
        .filter(|n| n.tag_name() == "patches_chain".into());
    let mut install = None;
    for chain in &mut chains {
        match chain.attribute("type") {
            Some("install") if install.is_none() => install = Some(chain),
            Some("preload") => (),
            _ => return Err("ambiguous_patch_chain"),
        }
    }
    let install = install.ok_or("install_chain_missing")?;
    let mut by_part: BTreeMap<_, BTreeMap<&str, (&str, String)>> =
        parts.iter().map(|&part| (part, BTreeMap::new())).collect();
    for patch in install.children().filter(Node::is_element) {
        if patch.tag_name() != "patch".into() {
            return Err("invalid_patch");
        }
        let edges = by_part
            .get_mut(required(patch, "part")?)
            .ok_or("invalid_patch")?;
        let source = match optional(patch, "version_from")? {
            "" => "0",
            from => from,
        };
        let destination = required(patch, "version_to")?;
        let hash = required(child(patch, "torrent")?.ok_or("invalid_patch")?, "hash")?;
        if source == destination
            || !numeric_version(source)
            || !numeric_version(destination)
            || !hex_digest(hash, 64)
        {
            return Err("invalid_patch");
        }
        if edges
            .insert(source, (destination, hash.to_ascii_lowercase()))
            .is_some()
        {
            return Err("invalid_patch");
        }
    }
    let mut terminals = Vec::new();
    let mut version = optional(root, "version_name")?;
    for (part, mut edges) in by_part {
        let mut current = "0";
        let mut digest = None;
        let mut visited = BTreeSet::from([current]);
        // Removing the edge on each step ensures a disconnected or surplus
        // alternative path cannot silently become the terminal version.
        while let Some((destination, hash)) = edges.remove(current) {
            if !visited.insert(destination) {
                return Err("incomplete_patch_chain");
            }
            current = destination;
            digest = Some(hash);
        }
        if !edges.is_empty() {
            return Err("incomplete_patch_chain");
        }
        if part == parts[0] && version.is_empty() {
            version = current;
        }
        terminals.push((part, current, digest.ok_or("incomplete_patch_chain")?));
    }
    if !numeric_version(version) {
        return Err("invalid_display_version");
    }
    let canonical = serde_json::to_vec(&terminals).map_err(|_| "invalid_patch")?;
    Ok(Some(Observation {
        fingerprint: format!("{:x}", Sha256::digest(canonical)),
        version: version.to_owned(),
    }))
}

fn unique_descendant<'a, 'i>(root: Node<'a, 'i>, name: &str) -> Result<Node<'a, 'i>> {
    let mut nodes = root.descendants().filter(|n| n.tag_name() == name.into());
    let found = nodes.next().ok_or("invalid_metadata")?;
    if nodes.next().is_some() {
        return Err("ambiguous_xml_field");
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::serve_test;
    use axum::{
        Router,
        http::{HeaderMap, Uri},
        routing::get,
    };
    use serde_json::Value;
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    fn sample(target: Target, name: &str) -> Value {
        let raw = match target {
            Target::Warships => {
                include_str!("../../../specs/v2/fixtures/platforms/public-wargaming-wows.json")
            }
            Target::Warplanes => {
                include_str!("../../../specs/v2/fixtures/platforms/public-wargaming-wowp.json")
            }
        };
        serde_json::from_str::<Value>(raw).unwrap()[name].clone()
    }

    fn replies(sample: &Value) -> Vec<(String, String)> {
        sample["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["path"].as_str().unwrap().into(),
                    r["body"].as_str().unwrap().into(),
                )
            })
            .collect()
    }

    async fn replay(target: Target, replies: Vec<(String, String)>) -> Result<Observation> {
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        let pending = queue.clone();
        let base = serve_test(
            Router::new().fallback(get(move |uri: Uri, headers: HeaderMap| {
                let mut queue = pending.lock().unwrap();
                assert!(!headers.contains_key("authorization"));
                assert!(!headers.contains_key("cookie"));
                let (path, body) = queue.pop_front().expect("unexpected request");
                assert_eq!(uri.path_and_query().unwrap().as_str(), path);
                async move { body }
            })),
        )
        .await;
        let result = target.observe(&mut Metadata::for_test(&base)).await;
        assert!(queue.lock().unwrap().is_empty());
        result
    }

    #[tokio::test]
    async fn exact_retail_chain_and_recovery() {
        for target in [Target::Warships, Target::Warplanes] {
            let before = sample(target, "before");
            let after = sample(target, "after");
            for sample in [&before, &after] {
                let obs = replay(target, replies(sample)).await.unwrap();
                assert_eq!(obs.version, sample["version"].as_str().unwrap());
                assert_eq!(obs.fingerprint, sample["fingerprint"].as_str().unwrap());
            }
            assert_ne!(before["fingerprint"], after["fingerprint"]);
            let mut bad = replies(&before);
            bad[1].1 = "invalid xml".into();
            assert!(replay(target, bad).await.is_err());
            assert!(replay(target, replies(&after)).await.is_ok());
        }
    }

    #[tokio::test]
    async fn metadata_rejects_wrong_identity_flags_and_client_type_without_chain() {
        let sample = sample(Target::Warplanes, "before");
        let meta = replies(&sample)[0].clone();
        for body in [
            meta.1.replace("WOWP.WW.PRODUCTION", "WOWS.PT.PRODUCTION"),
            meta.1.replace("default=\"sd\"", "default=\"hd\""),
            meta.1
                .replace("<client_part id=\"tm\"/>", "<client_part id=\"client\"/>"),
            meta.1
                .replace("<stop_supporting>False", "<stop_supporting>True"),
            meta.1
                .replace("<launch_forbidden>False</launch_forbidden>", ""),
            meta.1.replace(
                "<chain_id>sd1_hd1</chain_id>",
                "<chain_id>bad/path</chain_id>",
            ),
        ] {
            assert!(
                replay(Target::Warplanes, vec![(meta.0.clone(), body)])
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn metadata_refresh_is_bounded_and_uses_fresh_chain() {
        let before = sample(Target::Warplanes, "before");
        let after = sample(Target::Warplanes, "after");
        let mut refresh = replies(&before);
        refresh[1].1 =
            "<protocol name=\"patches_chain\"><meta_need_update>True</meta_need_update></protocol>"
                .into();
        let mut then_success = refresh.clone();
        then_success.extend(replies(&after));
        assert_eq!(
            replay(Target::Warplanes, then_success)
                .await
                .unwrap()
                .fingerprint,
            after["fingerprint"].as_str().unwrap()
        );
        let mut twice = refresh.clone();
        twice.extend(refresh);
        assert_eq!(
            replay(Target::Warplanes, twice).await,
            Err("metadata_refresh_failed")
        );
    }

    #[tokio::test]
    async fn preload_or_duplicate_or_incomplete_chain_not_a_retail_version() {
        let sample = sample(Target::Warships, "before");
        let original = replies(&sample);
        let chain = &original[1].1;
        let (prefix, rest) = chain
            .split_once("<patches_chain type=\"install\">")
            .unwrap();
        let (inside, suffix) = rest.split_once("</patches_chain>").unwrap();
        let first = inside.split_once("</patch>").unwrap().0.to_owned() + "</patch>";
        for body in [
            chain.replace("type=\"install\"", "type=\"preload\""),
            format!(
                "{prefix}<patches_chain type=\"install\">{inside}{first}</patches_chain>{suffix}"
            ),
            format!(
                "{prefix}<patches_chain type=\"install\">{}</patches_chain>{suffix}",
                inside.replacen(&first, "", 1)
            ),
            chain.replace(
                "<version_name></version_name>",
                "<version_name>not a release label</version_name>",
            ),
        ] {
            let mut request = original.clone();
            request[1].1 = body;
            assert!(replay(Target::Warships, request).await.is_err());
        }
        let mut mixed = original.clone();
        mixed[1].1 = format!(
            "{prefix}<patches_chain type=\"preload\">{first}</patches_chain><patches_chain type=\"install\">{inside}</patches_chain>{suffix}"
        );
        assert_eq!(
            replay(Target::Warships, mixed).await.unwrap().fingerprint,
            sample["fingerprint"].as_str().unwrap()
        );
    }
}
