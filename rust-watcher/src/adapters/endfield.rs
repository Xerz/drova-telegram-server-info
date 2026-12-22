//! Endfield Windows game, GRYPHLINK and resource metadata.
use super::fields::{text, version_hash};
use crate::metadata::{Metadata, Observation, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use url::Url;

const INVALID: &str = "invalid_metadata";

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

pub(super) async fn observe(client: &mut Metadata, kind: &str) -> Result<Observation> {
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
    let (version, nonce) = resource_selector(&data)?;
    let game_version = version.split('.').take(2).collect::<Vec<_>>().join(".");
    let resources = client
        .json(
            "https://launcher.gryphline.com/api/game/get_latest_resources",
            &[
                ("appcode", APP),
                ("game_version", &game_version),
                ("version", version),
                ("rand_str", &nonce),
                ("platform", "Windows"),
            ],
        )
        .await?;
    resource_observation(&resources)
}

fn resource_selector(data: &Value) -> Result<(&str, String)> {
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
    Ok((version, nonce.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selector_is_required_unique_and_not_part_of_the_fingerprint() {
        let payload = |path| json!({"version":"1.2.3","pkg":{"file_path":path}});
        let result = |path| {
            resource_selector(&payload(path))?;
            resource_observation(
                &json!({"res_version":"4","resources":[{"name":"data","version":"1"}]}),
            )
        };
        let a = "https://example.invalid/1.2.3_alpha/file";
        let b = "https://example.invalid/1.2.3_beta/file";
        assert_eq!(resource_selector(&payload(a)).unwrap().1, "alpha");
        assert_eq!(resource_selector(&payload(b)).unwrap().1, "beta");
        assert_eq!(result(a).unwrap(), result(b).unwrap());
        for path in [
            "https://example.invalid/file",
            "https://example.invalid/1.2.3_/file",
            "https://example.invalid/1.2.3_alpha/1.2.3_beta/file",
        ] {
            assert_eq!(result(path), Err("resource_path_invalid"));
        }
    }
}
