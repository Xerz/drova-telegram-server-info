//! Fixed NTE Global Windows resource origins and shared metadata parser.
use super::fields::{child, hex_digest, numeric_version, required, xml};
use crate::metadata::{Metadata, Observation, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};

pub(super) const NTE_PRIMARY: &str =
    "https://ntecdn2.perfectworld.com/clientRes/publish_PC/Version/Windows/config.xml";
pub(super) const NTE_MIRROR: &str =
    "https://ntecdn1.perfectworld.com/clientRes/publish_PC/Version/Windows/config.xml";

pub(super) async fn observe(client: &mut Metadata) -> Result<Observation> {
    let body = match client.get(NTE_PRIMARY, &[]).await {
        Err("upstream_unavailable") => client.get(NTE_MIRROR, &[]).await?,
        result => result?,
    };
    parse_nte(&body)
}

pub(super) fn parse_nte(body: &[u8]) -> Result<Observation> {
    let doc = xml(body)?;
    let root = doc.root_element();
    if root.tag_name() != "config".into() || required(root, "Tag")? != "baseTag" {
        return Err("wrong_nte_channel");
    }
    let encoded = child(root, "ResConfig")?
        .filter(|node| node.children().all(|part| part.is_text()))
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
