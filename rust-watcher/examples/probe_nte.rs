//! Opt-in, metadata-only NTE Global Windows probe.
#[allow(dead_code)]
#[path = "../src/epic.rs"]
mod epic;
#[allow(dead_code)]
#[path = "../src/xml/fields.rs"]
mod fields;
#[allow(dead_code)]
#[path = "../src/metadata.rs"]
mod metadata;
#[allow(dead_code)]
#[path = "../src/xml/nte.rs"]
mod nte;

use metadata::{Metadata, Observation, Result};
use nte::{NTE_MIRROR, NTE_PRIMARY, parse_nte};
use reqwest::{Client, header, redirect};
use serde_json::json;
use std::{process::ExitCode, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

async fn read(origin: &'static str) -> Result<Observation> {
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
    parse_nte(&client.get(origin, &[]).await?)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (name, origin) = match args.as_slice() {
        [flag, name] if flag == "--live" && name == "primary" => ("primary", NTE_PRIMARY),
        [flag, name] if flag == "--live" && name == "mirror" => ("mirror", NTE_MIRROR),
        _ => {
            eprintln!("usage: probe_nte --live <primary|mirror>");
            return ExitCode::from(2);
        }
    };
    let paired = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(read(origin), read(origin))
    })
    .await;
    let (result, code) = match paired {
        Ok((Ok(a), Ok(b))) if a == b => (
            json!({"status":"match","origin":name,"resource_version":a.version,
                "fingerprint":a.fingerprint}),
            ExitCode::SUCCESS,
        ),
        Ok((Ok(_), Ok(_))) => (
            json!({"status":"metadata_mismatch","origin":name}),
            ExitCode::FAILURE,
        ),
        Ok((a, b)) => (
            json!({"status":"unavailable","origin":name,
                "first":a.err().unwrap_or("ok"),"second":b.err().unwrap_or("ok")}),
            ExitCode::FAILURE,
        ),
        Err(_) => (json!({"status":"timeout","origin":name}), ExitCode::FAILURE),
    };
    println!("{result}");
    code
}
