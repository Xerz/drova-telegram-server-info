//! Opt-in public launcher metadata probe. Never constructs a watcher store.
#[path = "../src/adapters/bsg.rs"]
mod bsg;
#[allow(dead_code)]
#[path = "../src/epic.rs"]
mod epic;
#[path = "../src/adapters/fields.rs"]
mod fields;
#[allow(dead_code)]
#[path = "../src/metadata.rs"]
mod metadata;

use metadata::{Metadata, Observation, Result};
use reqwest::{Client, header, redirect};
use serde_json::json;
use std::{process::ExitCode, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

async fn read() -> Result<Observation> {
    let mut headers = header::HeaderMap::new();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache, no-store"),
    );
    let http = Client::builder()
        .default_headers(headers)
        .no_proxy()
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
    bsg::observe(&mut client).await
}

fn safe_fields(o: &Observation) -> Result<(&str, &str)> {
    let version = o.version.as_str();
    if version.len() > 40
        || version.split('.').count() != 4
        || !version
            .split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("unexpected_version_shape");
    }
    let hash = o
        .fingerprint
        .strip_prefix(version)
        .and_then(|tail| tail.strip_prefix(':'))
        .filter(|hash| {
            (16..=64).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .ok_or("invalid_checksum")?;
    Ok((version, hash))
}

#[tokio::main]
async fn main() -> ExitCode {
    if !std::env::args_os().skip(1).eq(["--live"]) {
        eprintln!("usage: cargo run --locked --example probe_bsg -- --live");
        return ExitCode::from(2);
    }
    let paired = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(read(), read())
    })
    .await;
    let (a, b) = match paired {
        Ok(pair) => pair,
        Err(_) => {
            println!("{}", json!({"status":"timeout"}));
            return ExitCode::FAILURE;
        }
    };
    let a = a.as_ref().map_err(|err| *err).and_then(safe_fields);
    let b = b.as_ref().map_err(|err| *err).and_then(safe_fields);
    match (a, b) {
        (Ok(a), Ok(b)) if a == b => {
            println!("{}", json!({"status":"match","version":a.0,"hash":a.1}));
            ExitCode::SUCCESS
        }
        (Ok(_), Ok(_)) => {
            println!("{}", json!({"status":"metadata_mismatch"}));
            ExitCode::FAILURE
        }
        (a, b) => {
            println!(
                "{}",
                json!({"status":"unavailable","first":a.err().unwrap_or("ok"),"second":b.err().unwrap_or("ok")})
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricts_live_output_to_a_launcher_version_and_hash() {
        let bytes = include_bytes!("../../specs/v2/fixtures/platforms/bsg-launcher.json");
        let o = bsg::decode(bytes).unwrap();
        assert_eq!(
            safe_fields(&o),
            Ok(("15.9.9.1234", "aabbccddeeff00112233445566778899"))
        );
        let bytes = br#"{"err":0,"data":{"Version":"https://ignore.invalid/secret","hash":"AABBCCDDEEFF00112233445566778899"}}"#;
        assert_eq!(
            safe_fields(&bsg::decode(bytes).unwrap()),
            Err("unexpected_version_shape")
        );
    }
}
