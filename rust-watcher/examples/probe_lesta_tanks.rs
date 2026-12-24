//! Opt-in anonymous metadata diagnosis, not a production observer.
#![allow(dead_code)]
#[path = "../src/epic.rs"]
mod epic;
#[path = "../src/xml/fields.rs"]
mod fields;
#[path = "../src/metadata.rs"]
mod metadata;
#[path = "../src/xml/mt.rs"]
mod mt;

use metadata::{Metadata, Result};
use reqwest::{Client, header, redirect};
use serde_json::json;
use std::{process::ExitCode, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

async fn sample() -> Result<mt::Diagnostic> {
    let mut headers = header::HeaderMap::new();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache, no-store"),
    );
    let http = Client::builder()
        .https_only(true)
        .no_proxy()
        .referer(false)
        .redirect(redirect::Policy::none())
        .default_headers(headers)
        .build()
        .map_err(|_| "client_unavailable")?;
    let mut client = Metadata::new(
        http,
        Arc::new(Semaphore::new(1)),
        String::new(),
        String::new(),
    );
    mt::read(&mut client).await
}

#[tokio::main]
async fn main() -> ExitCode {
    if !std::env::args_os().skip(1).eq(["--live"]) {
        eprintln!("Usage: cargo run --locked --example probe_lesta_tanks -- --live");
        return ExitCode::from(2);
    }
    let started = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let paired = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(sample(), sample())
    })
    .await;
    let (result, code) = match paired {
        Ok((Ok(a), Ok(b))) if a == b => (
            json!({"status":"held_diagnostic_only","app":"MT.RU.PRODUCTION","channel":"ru","client_type":"hd","started_utc":started,"admission":false,"diagnostic":a}),
            ExitCode::SUCCESS,
        ),
        Ok((Ok(_), Ok(_))) => (
            json!({"status":"diagnostics_disagree","admission":false}),
            ExitCode::FAILURE,
        ),
        Ok((a, b)) => (
            json!({"status":"unavailable","admission":false,"first":a.err().unwrap_or("ok"),"second":b.err().unwrap_or("ok")}),
            ExitCode::FAILURE,
        ),
        Err(_) => (
            json!({"status":"timeout","admission":false}),
            ExitCode::FAILURE,
        ),
    };
    println!("{result}");
    code
}
