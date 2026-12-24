mod app;
mod notices;
mod telegram;

use anyhow::{Context, Result, bail};
use app::App;
use drova_telegram_rust::release::Release;
use drova_telegram_rust::store::Store;
use reqwest::{Client, redirect};
use serde_json::{Value, json};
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
    if drova_telegram_rust::migration::cli()? {
        return Ok(());
    }
    // Only read .env in this crate's current working directory, never search parent paths.
    if Path::new(".env").exists() {
        dotenvy::from_path(".env").map_err(|_| anyhow::anyhow!("could not read .env"))?;
    }
    let sqlite = env::var("RUST_BOT_DB").unwrap_or_else(|_| "data/drova-rust.sqlite3".into());
    let mut release = Release::start(Path::new(&sqlite))?;
    let telegram_base = endpoint("TELEGRAM_API_BASE", "https://api.telegram.org")?;
    let drova_base = endpoint("DROVA_BASE_URL", "https://services.drova.io")?;
    let token = required("TELEGRAM_BOT_TOKEN")?;
    let key = required("BOT_SECRET_KEY")?;
    let watcher = notices::Watcher::from_env()?;
    let store = if env::var("RUST_BOT_REQUIRE_MIGRATED").as_deref() == Ok("1") {
        Store::open_migrated(Path::new(&sqlite), &key)?
    } else {
        Store::open(Path::new(&sqlite), &key)?
    };
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(40))
        .redirect(redirect::Policy::none());
    if release.enabled() {
        builder = builder.retry(reqwest::retry::never());
    }
    let http = builder.build()?;
    let telegram = Telegram::new(telegram_base, http.clone(), token, release.effects())?;
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    #[cfg(unix)]
    let shutdown = async {
        tokio::select! {
            result = tokio::signal::ctrl_c() => result.map_err(Into::into),
            _ = terminate.recv() => Ok(()),
        }
    };
    #[cfg(not(unix))]
    let shutdown = async { tokio::signal::ctrl_c().await.map_err(Into::into) };
    tokio::pin!(shutdown);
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
    let test_game_budget = if matches!(telegram.base.host(), Some(Host::Ipv4(ip)) if ip.is_loopback())
        && matches!(drova_base.host(), Some(Host::Ipv4(ip)) if ip.is_loopback())
    {
        env::var("RUST_PORT_TEST_GAME_SNAPSHOT_MS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&ms| (100..=30_000).contains(&ms))
    } else {
        None
    };
    let mut app = App::new(
        store,
        telegram,
        http,
        drova_base,
        username,
        me["id"].as_i64(),
        watcher,
    );
    if let Some(ms) = test_game_budget {
        app.game_snapshot_budget = Duration::from_millis(ms);
    }
    let mut notice_timer = tokio::time::interval(Duration::from_secs(test_interval.unwrap_or(60)));
    notice_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    'worker: loop {
        let mut offset = release.offset()?;
        let request = json!({"offset":offset,"timeout":25,
            "allowed_updates":["message","callback_query","my_chat_member"]});
        let batch = tokio::select! {
            biased;
            result=&mut shutdown=>{result?; break},
            _=notice_timer.tick()=>{
                if release.work(None, app.poll_notices(), shutdown.as_mut()).await? {
                    break;
                }
                continue;
            },
            result=app.telegram.call("getUpdates",&request)=>result,
        };
        match batch {
            Ok(Value::Array(batch))
                if batch.iter().all(|item| {
                    item["update_id"]
                        .as_i64()
                        .is_some_and(|id| (0..i64::MAX).contains(&id))
                }) =>
            {
                release.polled();
                if batch.is_empty() {
                    release.idle()?;
                }
                for item in &batch {
                    // Drain the current handler, but do not start another update once stopped.
                    tokio::select! {
                        biased;
                        result = &mut shutdown => {result?; break 'worker},
                        _ = std::future::ready(()) => {}
                    }
                    let Some(id) = item["update_id"].as_i64() else {
                        continue;
                    };
                    if id < offset {
                        continue;
                    }
                    if release
                        .work(Some(id + 1), app.update(item), shutdown.as_mut())
                        .await?
                    {
                        break 'worker;
                    }
                    // Never repeat a potentially mutating command because delivery failed.
                    offset = id.saturating_add(1);
                }
            }
            _ => {
                release.poll_failed()?;
                eprintln!("Telegram polling failed; retrying");
                tokio::select! {
                    result = &mut shutdown => {result?; break},
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
            }
        }
    }
    drop(app);
    release.drained()
}
