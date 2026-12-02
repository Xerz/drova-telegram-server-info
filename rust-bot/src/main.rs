mod app;
mod notices;
mod telegram;

use anyhow::{Context, Result, bail};
use app::App;
use drova_telegram_rust::store::Store;
use reqwest::{Client, redirect};
use serde_json::json;
use std::{env, path::Path, time::Duration};
use telegram::Telegram;
use url::{Host, Url};

fn required(name: &str) -> Result<String> {
    env::var(name)
        .ok()
        .filter(|x| !x.trim().is_empty())
        .with_context(|| format!("missing {name}"))
}
fn endpoint(name: &str, default: &str) -> Result<Url> {
    let value = env::var(name).unwrap_or_else(|_| default.into());
    let url = Url::parse(&value)
        .ok()
        .with_context(|| format!("invalid {name}"))?;
    let localhost = matches!(url.host(),Some(Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(),Some(Host::Ipv6(ip)) if ip.is_loopback())
        || matches!(url.host(), Some(Host::Domain("localhost")));
    if !(url.scheme() == "https" || url.scheme() == "http" && localhost)
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        bail!("{name}: use an HTTPS origin (HTTP allowed only on loopback)");
    }
    Ok(url)
}

#[tokio::main]
async fn main() -> Result<()> {
    // Only read .env in this crate's current working directory, never search parent paths.
    if Path::new(".env").exists() {
        dotenvy::from_path(".env").map_err(|_| anyhow::anyhow!("could not read .env"))?;
    }
    let telegram_base = endpoint("TELEGRAM_API_BASE", "https://api.telegram.org")?;
    let drova_base = endpoint("DROVA_BASE_URL", "https://services.drova.io")?;
    let token = required("TELEGRAM_BOT_TOKEN")?;
    let key = required("BOT_SECRET_KEY")?;
    let sqlite = env::var("RUST_BOT_DB").unwrap_or_else(|_| "data/drova-rust.sqlite3".into());
    let store = Store::open(Path::new(&sqlite), &key)?;
    let http = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(40))
        .redirect(redirect::Policy::none())
        .build()?;
    let telegram = Telegram::new(telegram_base, http.clone(), token)?;
    let me = telegram.call("getMe", &json!({})).await?;
    let username = me["username"]
        .as_str()
        .context("missing Telegram bot username")?
        .to_owned();
    telegram
        .call("setMyCommands", &json!({"commands":app::commands()}))
        .await?;
    let test_interval = if matches!(telegram.base.host(), Some(Host::Ipv4(ip)) if ip.is_loopback())
    {
        env::var("RUST_PORT_TEST_NOTICE_SECONDS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&s| (1..=60).contains(&s))
    } else {
        None
    };
    let watcher = notices::Watcher::from_env()?;
    let mut app = App::new(
        store,
        telegram,
        http,
        drova_base,
        username,
        me["id"].as_i64(),
        watcher,
    );
    let mut notice_timer = tokio::time::interval(Duration::from_secs(test_interval.unwrap_or(60)));
    notice_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut offset = 0;
    loop {
        let request = json!({"offset":offset,"timeout":25,
            "allowed_updates":["message","callback_query"]});
        let batch = tokio::select! {
            _=tokio::signal::ctrl_c()=>return Ok(()),
            _=notice_timer.tick()=>{if app.poll_notices().await.is_err(){eprintln!("notice worker failed")}; continue;},
            result=app.telegram.call("getUpdates",&request)=>result,
        };
        match batch {
            Ok(batch) if batch.is_array() => {
                for item in batch.as_array().unwrap() {
                    let Some(id) = item["update_id"].as_i64() else {
                        continue;
                    };
                    if id < offset {
                        continue;
                    }
                    if app.update(item).await.is_err() {
                        eprintln!("Telegram update processing failed");
                    }
                    // Never repeat a potentially mutating command because delivery failed.
                    offset = id.saturating_add(1);
                }
            }
            _ => {
                eprintln!("Telegram polling failed; retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}
