use super::fields::{checked_text, checksum};
use crate::metadata::{Metadata, Observation, Result};

const INVALID: &str = "invalid_metadata";

pub(super) fn supported(code: &str) -> bool {
    matches!(
        code,
        "wow" | "d3" | "osi" | "fenris" | "s2" | "pro" | "hsb" | "bna"
    )
}

pub(super) async fn observe(client: &mut Metadata, code: &str) -> Result<Observation> {
    if !supported(code) {
        return Err("unsupported_app");
    }
    let url = format!("http://us.patch.battle.net:1119/{code}/versions");
    decode(&client.get(&url, &[]).await?)
}

fn decode(raw: &[u8]) -> Result<Observation> {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_region_and_build_config() {
        let header = "Region!STRING:0|BuildId!DEC:4|BuildConfig!HEX:16|VersionsName!STRING:0";
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let sample = |region, build, hash| format!("{header}\n{region}|{build}|{hash}|1.2.3\n");
        assert!(decode(sample("us", 42, a).as_bytes()).is_err());
        let published = decode(sample("eu", 42, a).as_bytes()).unwrap();
        let repack = decode(sample("eu", 42, b).as_bytes()).unwrap();
        let rollback = decode(sample("eu", 41, a).as_bytes()).unwrap();
        assert_eq!(published.fingerprint, format!("42:{a}"));
        assert_ne!(published.fingerprint, repack.fingerprint);
        assert_ne!(published.fingerprint, rollback.fingerprint);
        assert!(!supported("wow_beta"));
    }
}
