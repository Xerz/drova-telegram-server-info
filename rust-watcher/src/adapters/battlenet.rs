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

// The public-registry Forever identity is distinct from the original WoW
// code. Keep the legacy allowlist/decoder contract unchanged.
pub(super) async fn observe_forever(client: &mut Metadata) -> Result<Observation> {
    let observation = decode(
        &client
            .get("http://us.patch.battle.net:1119/wowf/versions", &[])
            .await?,
    )?;
    let version = &observation.version;
    if version.len() > 40
        || !(2..=6).contains(&version.split('.').count())
        || !version
            .split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        || !observation
            .fingerprint
            .split_once(':')
            .is_some_and(|(_, hash)| hash.len() == 32)
    {
        return Err(INVALID);
    }
    Ok(observation)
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
    // Synthetic projection of the public versions table. Routing and product
    // configurations can rotate independently of the executable build.
    fn versions_row(
        version: &str,
        build: u32,
        config: &str,
        cdn: &str,
        product: &str,
    ) -> Observation {
        let header = "Region!STRING:0|BuildConfig!HEX:16|CDNConfig!HEX:16|BuildId!DEC:4|VersionsName!STRING:0|ProductConfig!HEX:16";
        let row = format!("{header}\n## seqn = 1\neu|{config}|{cdn}|{build}|{version}|{product}\n");
        decode(row.as_bytes()).unwrap()
    }

    #[test]
    fn routing_and_product_config_changes_are_not_build_changes() {
        let build = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let cdn = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let product = "cccccccccccccccccccccccccccccccc";
        let rotated = "dddddddddddddddddddddddddddddddd";
        let original = versions_row("1.2.3", 42, build, cdn, product);
        let cdn_only = versions_row("1.2.3", 42, build, rotated, product);
        let product_only = versions_row("1.2.3", 42, build, cdn, rotated);
        assert_eq!(original.fingerprint, format!("42:{build}"));
        assert_eq!(original.fingerprint, cdn_only.fingerprint);
        assert_eq!(original.fingerprint, product_only.fingerprint);
        assert_eq!(original.version, cdn_only.version);
        assert_eq!(original.version, product_only.version);
        let changed = versions_row("1.2.4", 43, rotated, cdn, product);
        assert_eq!(changed.fingerprint, format!("43:{rotated}"));
        assert_ne!(original.fingerprint, changed.fingerprint);
    }

    #[test]
    fn display_version_is_not_derived_from_build_id() {
        let hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let observation = versions_row("1.1.3.1279292", 1279293, hash, hash, hash);
        assert_eq!(observation.version, "1.1.3.1279292");
        assert_eq!(observation.fingerprint, format!("1279293:{hash}"));
    }

    #[test]
    fn candidate_codes_and_non_retail_channels_remain_unadmitted() {
        for code in [
            "wow_anniversary",
            "wowf",
            "wow_classic_beta",
            "wow_cn_beta",
            "auks",
            "nina",
            "lazr",
            "fore",
            "forec",
            "forev1",
            "viper",
            "viperdev",
            "viperv1",
            "zeus",
        ] {
            assert!(!supported(code), "{code}");
        }
    }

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
