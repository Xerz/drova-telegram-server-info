//! HoYoPlay public branch tags, not Sophon build fingerprints. No database or package download.
#[allow(dead_code)]
#[path = "../src/epic.rs"]
mod epic;
#[allow(dead_code)]
#[path = "../src/adapters/fields.rs"]
mod fields;
#[path = "../src/adapters/hoyo.rs"]
mod hoyo;
#[allow(dead_code)]
#[path = "../src/metadata.rs"]
mod metadata;

use chrono::{SecondsFormat, Utc};
use metadata::{Metadata, Result};
use reqwest::{Client, header, redirect};
use serde_json::{Value, json};
use std::{process::ExitCode, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

const GAMES: &str = "https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api/getGames";
const PACKAGES: &str = "https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api/getGamePackages";
const PETIT: &str = "viiywh5G2H";
const TARGETS: &[(&str, &str, &str)] = &[
    ("genshin", "gopR6Cufr3", "hk4e_global"),
    ("hsr", "4ziysqXOQ8", "hkrpg_global"),
    ("zzz", "U5hbdsT9W7", "nap_global"),
    ("hi3-global", "5TIVvvcwtM", "bh3_global"),
    ("petit-planet", PETIT, "hyg_global"),
];

fn petit_identity(data: &Value) -> Result<()> {
    if data["retcode"] != 0 {
        return Err("upstream_error");
    }
    let games = data["data"]["games"].as_array().ok_or("invalid_metadata")?;
    let mut hits = games
        .iter()
        .filter(|v| v["id"] == PETIT || v["biz"] == "hyg_global");
    let row = hits.next().ok_or("identity_missing")?;
    if hits.next().is_some()
        || row["id"] != PETIT
        || row["biz"] != "hyg_global"
        || row["display"]["name"] != "Petit Planet"
    {
        return Err("identity_mismatch");
    }
    Ok(())
}

fn petit_packages(data: &Value) -> Result<&'static str> {
    if data["retcode"] != 0 {
        return Err("upstream_error");
    }
    let items = data["data"]["game_packages"]
        .as_array()
        .ok_or("invalid_metadata")?;
    let mut hits = items.iter().filter(|v| v["game"]["id"] == PETIT);
    match (hits.next(), hits.next()) {
        (None, _) => Ok("absent"),
        (Some(_), None) => Ok("present_unverified"),
        _ => Err("package_ambiguous"),
    }
}

async fn sample(target: (&str, &str, &str)) -> (String, Result<Value>) {
    let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-cache, no-store"),
        );
        let http = Client::builder()
            .default_headers(headers)
            .referer(false)
            .redirect(redirect::Policy::none())
            .build()
            .map_err(|_| "client_unavailable")?;
        let mut client = Metadata::new(
            http,
            Arc::new(Semaphore::new(1)),
            String::new(),
            String::new(),
        );
        let data = hoyo::branches(&mut client).await?;
        if hoyo::unique_entry(&data, target.1)?["game"]["biz"] != target.2 {
            return Err("identity_mismatch");
        }
        let tags = hoyo::branch_tags(&data, target.1)?;
        let mut output = json!({"main":tags.main,"pre_download":tags.preload});
        if target.1 == PETIT {
            let params = &[("launcher_id", hoyo::LAUNCHER), ("language", "en-us")];
            petit_identity(&client.json(GAMES, params).await?)?;
            let presence = petit_packages(&client.json(PACKAGES, params).await?)?;
            output["identity"] = json!("verified");
            output["public_packages"] = json!(presence);
        }
        Ok(output)
    })
    .await
    .unwrap_or(Err("timeout"));
    (timestamp, result)
}

fn project(t: &str, result: &Result<Value>) -> Value {
    match result {
        Ok(v) => json!({"utc":t,"branch_tags":v}),
        Err(e) => json!({"utc":t,"error":e}),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let target = match args.as_slice() {
        [flag, name] if flag == "--live" => TARGETS.iter().find(|t| name == t.0),
        _ => None,
    };
    let Some(&target) = target else {
        eprintln!(
            "usage: cargo run --locked --example probe_hoyo -- --live genshin|hsr|zzz|hi3-global|petit-planet"
        );
        return ExitCode::from(2);
    };
    let (a, b) = tokio::join!(sample(target), sample(target));
    let state = match (&a.1, &b.1) {
        (Ok(a), Ok(b)) if a == b => "branch_metadata_match",
        (Ok(_), Ok(_)) => "metadata_mismatch",
        _ => "unavailable",
    };
    println!(
        "{}",
        json!({"object":target.0,"status":state,"build_fingerprint":"unmeasured","reads":[project(&a.0,&a.1),project(&b.0,&b.1)]})
    );
    if state == "branch_metadata_match" {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_identity_and_no_package_fingerprint_claim() {
        let row = json!({"id":PETIT,"biz":"hyg_global","display":{"name":"Petit Planet"}});
        assert_eq!(
            petit_identity(&json!({"retcode":0,"data":{"games":[row]}})),
            Ok(())
        );
        assert!(petit_identity(&json!({"retcode":0,"data":{"games":[row,row]}})).is_err());
        assert!(petit_identity(&json!({"retcode":0,"data":{"games":[{"id":"other","biz":"hyg_global","display":{"name":"Petit Planet"}}]}})).is_err());
        assert_eq!(
            petit_packages(&json!({"retcode":0,"data":{"game_packages":[]}})),
            Ok("absent")
        );
        let package = json!({"game":{"id":PETIT},"main":{"major":{"version":"1.0.0","game_pkgs":[{"url":"https://example.invalid/synthetic"}]}}});
        assert_eq!(
            petit_packages(&json!({"retcode":0,"data":{"game_packages":[package]}})),
            Ok("present_unverified")
        );
        assert!(
            petit_packages(&json!({"retcode":0,"data":{"game_packages":[package,package]}}))
                .is_err()
        );
    }
}
