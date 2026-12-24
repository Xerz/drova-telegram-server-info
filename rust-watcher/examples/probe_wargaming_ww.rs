//! Manual anonymous WGC worldwide Windows retail probe. Never called by CI.
#![allow(dead_code)]

#[path = "../src/epic.rs"]
mod epic;
#[path = "../src/metadata.rs"]
mod metadata;
#[path = "../src/adapters/wargaming_ww.rs"]
mod wargaming_ww;

use std::{process::ExitCode, sync::Arc};
use tokio::sync::Semaphore;
use wargaming_ww::Target;

#[tokio::main]
async fn main() -> ExitCode {
    if !std::env::args_os().skip(1).eq(["--live"]) {
        eprintln!("Usage: cargo run --locked --example probe_wargaming_ww -- --live");
        return ExitCode::from(2);
    }
    let Ok(http) = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        eprintln!("http_client_unavailable");
        return ExitCode::FAILURE;
    };
    let mut metadata = metadata::Metadata::new(
        http,
        Arc::new(Semaphore::new(1)),
        String::new(),
        String::new(),
    );
    let mut succeeded = true;
    for target in [Target::Warships, Target::Warplanes] {
        let mut observations = Vec::new();
        for sample in 1..=2 {
            metadata.clear();
            let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            match target.observe(&mut metadata).await {
                Ok(obs) => {
                    println!(
                        "{at} {} game/ww sample={sample} version={} fingerprint={}",
                        target.guid(),
                        obs.version,
                        obs.fingerprint
                    );
                    observations.push(obs);
                }
                Err(code) => {
                    eprintln!(
                        "{at} {} game/ww sample={sample} error={code}",
                        target.guid()
                    );
                    succeeded = false;
                }
            }
        }
        if let [first, second] = observations.as_slice()
            && first != second
        {
            eprintln!("{} game/ww error=observations_disagree", target.guid());
            succeeded = false;
        }
    }
    if succeeded {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
