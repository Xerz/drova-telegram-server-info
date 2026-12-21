//! Manual anonymous metadata comparison. Never called by CI or the watcher.
#![allow(dead_code)]

#[path = "../src/epic.rs"]
mod epic;
#[path = "../src/metadata.rs"]
mod metadata;
// Adapter input only. The probe does not construct or open a watcher database.
mod store {
    #[derive(Default)]
    pub(crate) struct Object {
        pub provider: String,
        pub external_id: String,
        pub kind: String,
        pub channel: String,
    }
}
#[path = "../src/xml.rs"]
mod xml;

use std::{process::ExitCode, sync::Arc, time::Duration};
use store::Object;
use tokio::sync::Semaphore;

const TARGETS: &[(&str, &str, &str, &str)] = &[
    ("wargaming", "WOT.EU.PRODUCTION", "game", "eu"),
    ("wargaming", "WGC.EU.PRODUCTION", "launcher", "eu"),
    ("lesta", "MK.RU.PRODUCTION", "game", "ru"),
];

#[tokio::main]
async fn main() -> ExitCode {
    if !std::env::args_os().skip(1).eq(["--live"]) {
        eprintln!("Usage: cargo run --locked --example probe_wargaming_lesta -- --live");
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
    for &(provider, guid, kind, channel) in TARGETS {
        let obj = Object {
            provider: provider.into(),
            external_id: guid.into(),
            kind: kind.into(),
            channel: channel.into(),
        };
        let mut observations = Vec::new();
        for sample in 1..=2 {
            metadata.clear();
            let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let result =
                tokio::time::timeout(Duration::from_secs(20), xml::observe(&mut metadata, &obj))
                    .await
                    .unwrap_or(Err("sample_timed_out"));
            // The upstream display label is not echoed unless it is a dotted version.
            let result = result.and_then(|obs| {
                let v = obs.version.as_bytes();
                if v.len() <= 100
                    && v.contains(&b'.')
                    && v.split(|&b| b == b'.')
                        .all(|p| !p.is_empty() && p.iter().all(u8::is_ascii_digit))
                {
                    Ok(obs)
                } else {
                    Err("invalid_display_version")
                }
            });
            match result {
                Ok(obs) => {
                    println!(
                        "{at} {guid} {kind}/{channel} sample={sample} version={} fingerprint={}",
                        obs.version, obs.fingerprint
                    );
                    observations.push(obs);
                }
                Err(code) => {
                    eprintln!("{at} {guid} {kind}/{channel} sample={sample} error={code}");
                    succeeded = false;
                }
            }
        }
        if let [first, second] = observations.as_slice()
            && first != second
        {
            eprintln!("{guid} {kind}/{channel} error=observations_disagree");
            succeeded = false;
        }
    }
    if succeeded {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};

    const WGC_META: &str = include_str!("../../specs/v2/fixtures/platforms/wgc-meta.xml");
    const WGC: &str = include_str!("../../specs/v2/fixtures/platforms/wgc-chain.xml");
    const WOT: &str = include_str!("../../specs/v2/fixtures/platforms/wot-chain.xml");

    async fn observe_launcher(body: String) -> metadata::Result<metadata::Observation> {
        let app = Router::new()
            .route(
                "/wguswgc-eu.wargaming.net/api/v1/metadata/",
                get(|| async { WGC_META }),
            )
            .route(
                "/wguswgc-eu.wargaming.net/api/v1/patches_chain/",
                get(|| async { body }),
            );
        let base = metadata::serve_test(app).await;
        xml::observe(
            &mut metadata::Metadata::for_test(&base),
            &Object {
                provider: "wargaming".into(),
                external_id: "WGC.EU.PRODUCTION".into(),
                kind: "launcher".into(),
                channel: "eu".into(),
            },
        )
        .await
    }

    #[tokio::test]
    async fn explicit_preload_never_replaces_install_and_game_is_not_launcher() {
        let baseline = observe_launcher(WGC.into()).await.unwrap();
        let preload_chain = WGC
            .split_once("<patches_chain")
            .unwrap()
            .1
            .split_once("</patches_chain>")
            .unwrap()
            .0
            .replace("type=\"install\"", "type=\"preload\"")
            .replace("26.5.1.3645", "27.1.0.1000")
            .replace("6dd13c2c", "10000000");
        let preload_chain = format!("<patches_chain{preload_chain}</patches_chain>");
        let both = WGC.replace("</protocol>", &format!("{preload_chain}</protocol>"));
        assert_eq!(observe_launcher(both).await, Ok(baseline));
        let only_preload = WGC.replace("type=\"install\"", "type=\"preload\"");
        assert_eq!(
            observe_launcher(only_preload).await,
            Err("install_chain_missing")
        );
        assert_eq!(observe_launcher(WOT.into()).await, Err("invalid_patch"));
    }
}
