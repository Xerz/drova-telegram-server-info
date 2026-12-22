//! Two independent reads of one admitted Endfield Global Windows metadata target.
#[path = "../src/adapters/endfield.rs"]
mod endfield;
#[allow(dead_code)]
#[path = "../src/epic.rs"]
mod epic;
#[allow(dead_code)]
#[path = "../src/adapters/fields.rs"]
mod fields;
#[allow(dead_code)]
#[path = "../src/metadata.rs"]
mod metadata;

use chrono::{SecondsFormat, Utc};
use metadata::{Metadata, Observation, Result};
use reqwest::{Client, header, redirect};
use serde_json::{Value, json};
use std::{process::ExitCode, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

async fn sample(target: &str) -> (String, Result<Observation>) {
    let time = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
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
        let observation = endfield::observe(&mut client, target).await?;
        if !numeric_version(&observation.version) {
            return Err("unexpected_version_shape");
        }
        Ok(observation)
    })
    .await
    .unwrap_or(Err("timeout"));
    (time, result)
}

fn numeric_version(s: &str) -> bool {
    s.len() <= 40
        && (2..=6).contains(&s.split('.').count())
        && s.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn project(t: &str, result: &Result<Observation>) -> Value {
    match result {
        Ok(o) => json!({"utc":t,"version":o.version,"fingerprint":o.fingerprint}),
        Err(e) => json!({"utc":t,"error":e}),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (name, target) = match args.as_slice() {
        [flag, kind] if flag == "--live" && kind == "resources" => {
            println!(
                "{}",
                json!({"object":"resources","status":"unmeasured","reason":"public_selector_not_verified"})
            );
            return ExitCode::FAILURE;
        }
        [flag, kind] if flag == "--live" && kind == "game" => ("game", "game"),
        [flag, kind] if flag == "--live" && kind == "launcher" => ("launcher", "launcher"),
        _ => {
            eprintln!(
                "usage: cargo run --locked --example probe_endfield -- --live game|launcher|resources"
            );
            return ExitCode::from(2);
        }
    };
    let (a, b) = tokio::join!(sample(target), sample(target));
    let state = match (&a.1, &b.1) {
        (Ok(a), Ok(b)) if a == b => "match",
        (Ok(_), Ok(_)) => "metadata_mismatch",
        _ => "unavailable",
    };
    println!(
        "{}",
        json!({"object":name,"status":state,"reads":[project(&a.0,&a.1),project(&b.0,&b.1)]})
    );
    if state == "match" {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostic_output_never_exposes_arbitrary_version_text() {
        assert!(numeric_version("3.7.1"));
        assert!(!numeric_version("https://ignore.invalid/token"));
        assert!(!numeric_version("3..1"));
    }
}
