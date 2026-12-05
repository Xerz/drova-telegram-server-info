mod steam;
mod store;

use anyhow::{Context, Result, bail, ensure};
use axum::extract::{RawQuery, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::get};
use chrono::Utc;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use std::env;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use steam::{BuildError, Steam};
use store::{Object, PageRead, Store, projection};
use subtle::ConstantTimeEq;
use tokio::signal::unix::{SignalKind, signal};
use unicode_casefold::UnicodeCaseFold;
use url::{Host, Url, form_urlencoded};

const STEAM_API_V1_GAMES: &[&str] = &["appid", "title", "buildid", "last_success_at", "error_code"];
const STEAM_API_V1_EVENTS: &[&str] = &[
    "stream_id",
    "seq",
    "appid",
    "title",
    "branch",
    "previous_buildid",
    "buildid",
    "observed_at",
];
const CATALOG_MAX_BYTES: usize = 32_000_000;

struct Settings {
    db: PathBuf,
    bind: (String, u16),
    api_token: String,
    catalog: Url,
    proxy: Option<String>,
    steam_path: PathBuf,
    startup: Duration,
    timeout: Duration,
    poll: Duration,
    catalog_interval: Duration,
}
impl Settings {
    fn from_env() -> Result<Self> {
        let providers = env_or("UPDATE_PROVIDERS", "steam");
        ensure!(
            providers.split(',').map(str::trim).collect::<BTreeSet<_>>()
                == BTreeSet::from(["steam"]),
            "Rust watcher supports only UPDATE_PROVIDERS=steam; keep the Python watcher for other providers"
        );
        let api_token = env_or("STEAM_WATCHER_TOKEN", "");
        ensure!(
            !api_token.trim().is_empty() && api_token.bytes().all(|b| (0x20..0x7f).contains(&b)),
            "STEAM_WATCHER_TOKEN must be a nonempty ASCII bearer token"
        );
        let db_url = env_or(
            "STEAM_DATABASE_URL",
            "sqlite+aiosqlite:////data/steam_watcher.sqlite3",
        );
        let db = db_url
            .strip_prefix("sqlite+aiosqlite:///")
            .or_else(|| db_url.strip_prefix("sqlite:///"))
            .context("unsupported STEAM_DATABASE_URL; use an absolute SQLite path")?;
        ensure!(
            db.starts_with('/') && !db.contains(['?', '#']),
            "unsupported STEAM_DATABASE_URL; use a plain absolute SQLite path"
        );
        let api_port: u16 = env_or("STEAM_API_PORT", "8080")
            .parse()
            .context("invalid STEAM_API_PORT")?;
        ensure!(api_port > 0, "invalid STEAM_API_PORT");
        let raw_url = env_or("DROVA_BASE_URL", "https://services.drova.io");
        let catalog = Url::parse(&raw_url)
            .ok()
            .context("invalid DROVA_BASE_URL")?;
        let local = match catalog.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain("localhost")) => true,
            _ => false,
        };
        ensure!(
            (catalog.scheme() == "https" || (catalog.scheme() == "http" && local))
                && catalog.host().is_some()
                && catalog.username().is_empty()
                && catalog.password().is_none()
                && catalog.path() == "/"
                && catalog.query().is_none()
                && catalog.fragment().is_none(),
            "DROVA_BASE_URL must be an HTTPS origin (loopback HTTP for tests)"
        );
        let catalog = catalog.join("/product-manager/product/listfull2")?;
        let proxy = [env_or("HTTPS_PROXY", ""), env_or("HTTP_PROXY", "")]
            .into_iter()
            .find(|p| !p.trim().is_empty());
        Ok(Self {
            db: db.into(),
            bind: (env_or("STEAM_API_HOST", "0.0.0.0"), api_port),
            api_token,
            catalog,
            proxy,
            steam_path: env_or("STEAMCMD_PATH", "/opt/steamcmd/steamcmd.sh").into(),
            startup: interval("STEAM_STARTUP_TIMEOUT", 180., 0.)?,
            timeout: interval("STEAM_COMMAND_TIMEOUT", 30., 0.)?,
            poll: interval("STEAM_POLL_SECONDS", 300., 1.)?,
            catalog_interval: interval("STEAM_CATALOG_SECONDS", 3600., 1.)?,
        })
    }
}
fn env_or(key: &str, fallback: &str) -> String {
    env::var(key).unwrap_or_else(|_| fallback.into())
}
fn interval(key: &str, default: f64, min: f64) -> Result<Duration> {
    let value = match env::var(key) {
        Ok(v) => v
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0. && *v >= min && *v <= 31_536_000.)
            .with_context(|| format!("invalid {key}"))?,
        Err(env::VarError::NotPresent) => default,
        _ => bail!("invalid {key}"),
    };
    Ok(Duration::from_secs_f64(value))
}

#[derive(Clone)]
struct Api {
    store: Arc<Mutex<Store>>,
    bearer: Arc<str>,
}
impl Api {
    async fn db<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = store
                .lock()
                .map_err(|_| anyhow::anyhow!("watcher storage lock poisoned"))?;
            f(&mut store)
        })
        .await?
    }
}

async fn auth(State(api): State<Api>, request: Request, next: Next) -> Response {
    let actual = request
        .headers()
        .get(header::AUTHORIZATION)
        .map(|h| h.as_bytes())
        .unwrap_or_default();
    if bool::from(actual.ct_eq(api.bearer.as_bytes())) {
        next.run(request).await
    } else {
        response(StatusCode::UNAUTHORIZED, json!({"error":"unauthorized"}))
    }
}
fn response(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}
fn ok(body: Value) -> Response {
    response(StatusCode::OK, body)
}
fn storage_error() -> Response {
    eprintln!("watcher API storage unavailable");
    response(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error":"storage_unavailable"}),
    )
}

async fn games_v1(State(api): State<Api>) -> Response {
    match api.db(|s| s.games()).await {
        Ok(feed) => ok(json!({
            "games":feed.games.iter().filter(|o| o.provider=="steam").map(|o| projection(json!(o), STEAM_API_V1_GAMES)).collect::<Vec<_>>(),
            "catalog_updated_at":feed.catalog_updated_at,
            "checked_at":feed.providers.get("steam").and_then(|s| s.checked_at.as_deref()),
        })),
        Err(_) => storage_error(),
    }
}
async fn games_v2(State(api): State<Api>) -> Response {
    match api.db(|s| s.games()).await {
        Ok(feed) => ok(json!(feed)),
        Err(_) => storage_error(),
    }
}
async fn events_v1(State(api): State<Api>, RawQuery(query): RawQuery) -> Response {
    events(api, query, true).await
}
async fn events_v2(State(api): State<Api>, RawQuery(query): RawQuery) -> Response {
    events(api, query, false).await
}
async fn events(api: Api, query: Option<String>, v1: bool) -> Response {
    let mut cursor = None;
    let mut limit = None;
    if let Some(q) = query {
        for (key, value) in form_urlencoded::parse(q.as_bytes()) {
            match key.as_ref() {
                "cursor" if cursor.is_none() => cursor = Some(value.into_owned()),
                "limit" if limit.is_none() => limit = Some(value.into_owned()),
                _ => {}
            }
        }
    }
    let limit = limit
        .as_deref()
        .map(|limit| limit.trim().parse::<usize>().unwrap_or(0))
        .unwrap_or(500);
    match api.db(move |s| s.events(cursor.as_deref(), limit)).await {
        Ok(PageRead::Data(page)) if !v1 => ok(json!(page)),
        Ok(PageRead::Data(page)) => ok(json!({
            "events":page.events.iter().filter(|e| e.object.provider=="steam").map(|e| projection(json!(e), STEAM_API_V1_EVENTS)).collect::<Vec<_>>(),
            "next_cursor":page.next_cursor,"has_more":page.has_more,
        })),
        Ok(PageRead::Conflict(cursor)) => response(
            StatusCode::CONFLICT,
            json!({"error":"stream_reset","next_cursor":cursor}),
        ),
        Ok(PageRead::Invalid) => response(
            StatusCode::BAD_REQUEST,
            json!({"error":"invalid_cursor_or_limit"}),
        ),
        Err(_) => storage_error(),
    }
}
async fn health(State(api): State<Api>) -> Response {
    match api.db(|s| s.games()).await {
        Ok(feed) => ok(json!({
            "status":"ok", "providers":feed.providers, "games":feed.games.len(),
            "covered":feed.games.iter().filter(|g| g.buildid.is_some() && g.error_code.is_none()).count(),
            "catalog_updated_at":feed.catalog_updated_at, "checked_at":feed.checked_at,
        })),
        Err(_) => storage_error(),
    }
}

fn router(api: Api) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/games", get(games_v1))
        .route("/v2/games", get(games_v2))
        .route("/v1/events", get(events_v1))
        .route("/v2/events", get(events_v2))
        .layer(middleware::from_fn_with_state(api.clone(), auth))
        .with_state(api)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Product {
    product_id: String,
    title: String,
    in_shop_url: Option<String>,
    required_account: Option<String>,
}
fn steam_catalog(mut products: Vec<Product>) -> Vec<Object> {
    products.sort_by_cached_key(|p| {
        (
            p.title.as_str().case_fold().collect::<String>(),
            p.product_id.clone(),
        )
    });
    let mut games = Vec::new();
    let mut ids = HashSet::new();
    for product in products {
        if product.required_account.as_deref() != Some("Steam") || product.title.trim().is_empty() {
            continue;
        }
        let Some(url) = product
            .in_shop_url
            .as_deref()
            .and_then(|s| Url::parse(s).ok())
        else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str() != Some("store.steampowered.com")
            || !url.username().is_empty()
            || url.password().is_some()
            || !matches!(url.port(), None | Some(80 | 443))
        {
            continue;
        }
        let Some(id) = url
            .path()
            .strip_prefix("/app/")
            .and_then(|s| s.split('/').next())
        else {
            continue;
        };
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(appid) = id.trim_start_matches('0').parse::<u32>() else {
            continue;
        };
        if ids.insert(appid) {
            games.push(Object::from_steam(
                appid,
                product.title.chars().take(1000).collect(),
            ));
        }
    }
    games
}
async fn read_catalog(http: &Client, url: &Url) -> Result<Vec<Object>> {
    let mut last_status = None;
    for attempt in 0..2 {
        match http.get(url.clone()).send().await {
            Ok(mut response) if response.status().is_success() => {
                let mut raw = Vec::new();
                while let Some(chunk) = response.chunk().await? {
                    ensure!(
                        raw.len() + chunk.len() <= CATALOG_MAX_BYTES,
                        "catalog too large"
                    );
                    raw.extend_from_slice(&chunk);
                }
                let products: Vec<Product> = serde_json::from_slice(&raw)?;
                ensure!(!products.is_empty(), "empty catalog");
                return Ok(steam_catalog(products));
            }
            Ok(response)
                if matches!(
                    response.status().as_u16(),
                    408 | 429 | 500 | 502 | 503 | 504
                ) =>
            {
                last_status = Some(response.status());
            }
            Ok(_) => bail!("catalog returned unsuccessful status"),
            Err(e) if e.is_connect() || e.is_timeout() => {}
            Err(_) => bail!("catalog unavailable"),
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    bail!("catalog unavailable ({last_status:?})")
}
async fn refresh_catalog(api: &Api, http: &Client, url: &Url) -> bool {
    if let Ok(objects) = read_catalog(http, url).await
        && api
            .db(move |s| s.replace_catalog(objects, Utc::now()))
            .await
            .is_ok()
    {
        return true;
    }
    eprintln!("update_catalog_unavailable");
    false
}
fn next_delay(period: Duration, failures: u32, start: Instant) -> Duration {
    (period * (1 << failures.saturating_sub(1).min(8)))
        .min(period.max(Duration::from_secs(1800)))
        .saturating_sub(start.elapsed())
        .max(Duration::from_secs(1))
}

fn provider_cycle(store: &Mutex<Store>, steam: &mut Steam, stop: &AtomicBool) -> Result<bool> {
    let objects: Vec<_> = store
        .lock()
        .map_err(|_| anyhow::anyhow!("watcher storage lock poisoned"))?
        .steam_objects()?
        .into_iter()
        .filter(|o| o.coverage == "full")
        .collect();
    if !objects.is_empty() && !steam.refresh(stop) {
        if !stop.load(Ordering::Relaxed) {
            let mut store = store
                .lock()
                .map_err(|_| anyhow::anyhow!("watcher storage lock poisoned"))?;
            store.mark_errors(&objects, "steamcmd_refresh")?;
            store.mark_checked(Utc::now(), Some("steamcmd_refresh"))?;
        }
        return Ok(false);
    }
    let mut errors = false;
    for (index, object) in objects.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let appid = object
            .appid
            .filter(|v| *v > 0)
            .context("invalid stored Steam AppID")?;
        let observed = steam.build(appid, stop);
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let mut store = store
            .lock()
            .map_err(|_| anyhow::anyhow!("watcher storage lock poisoned"))?;
        match observed {
            Ok(build) => store.observe(&object.id, &build, Utc::now())?,
            Err(BuildError::Metadata) => {
                errors = true;
                store.mark_errors(std::slice::from_ref(object), "metadata_unavailable")?;
            }
            Err(BuildError::Transport) => {
                errors = true;
                store.mark_errors(&objects[index..], "steamcmd_transport")?;
                break;
            }
        }
    }
    store
        .lock()
        .map_err(|_| anyhow::anyhow!("watcher storage lock poisoned"))?
        .mark_checked(Utc::now(), errors.then_some("metadata_unavailable"))?;
    Ok(!errors)
}

async fn receive_shutdown(
    mut term: tokio::signal::unix::Signal,
    mut interrupt: tokio::signal::unix::Signal,
) {
    tokio::select! { _=term.recv()=>{}, _=interrupt.recv()=>{} }
}

async fn run(settings: Settings) -> Result<()> {
    let term = signal(SignalKind::terminate())?;
    let interrupt = signal(SignalKind::interrupt())?;
    // Bind before a migration, so failed port configuration does not modify the store.
    let listener =
        tokio::net::TcpListener::bind((settings.bind.0.as_str(), settings.bind.1)).await?;
    let mut http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(proxy) = settings.proxy {
        http = http.proxy(
            reqwest::Proxy::all(proxy)
                .ok()
                .context("invalid watcher proxy")?,
        );
    }
    let http = http.build()?;
    let store = if env_or("RUST_WATCHER_REQUIRE_PREPARED", "0") == "1" {
        Store::open_prepared(&settings.db)?
    } else {
        Store::open(&settings.db)?
    };
    let api = Api {
        store: Arc::new(Mutex::new(store)),
        bearer: format!("Bearer {}", settings.api_token).into(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let (api_stop, api_stopped) = tokio::sync::oneshot::channel::<()>();
    let (initial_done, initial_wait) = tokio::sync::oneshot::channel::<()>();
    let mut server = tokio::spawn(
        axum::serve(listener, router(api.clone()))
            .with_graceful_shutdown(async {
                let _ = api_stopped.await;
            })
            .into_future(),
    );
    let catalog_api = api.clone();
    let catalog = tokio::spawn(async move {
        // Match the Python boot path: finish an initial attempt before provider polling.
        let _ = refresh_catalog(&catalog_api, &http, &settings.catalog).await;
        let _ = initial_done.send(());
        let mut failures = 0u32;
        loop {
            let start = Instant::now();
            let success = refresh_catalog(&catalog_api, &http, &settings.catalog).await;
            failures = if success {
                0
            } else {
                failures.saturating_add(1)
            };
            tokio::time::sleep(next_delay(settings.catalog_interval, failures, start)).await;
        }
    });
    let signal_stop = stop.clone();
    let worker_stop = stop.clone();
    let provider = tokio::spawn(async move {
        if initial_wait.await.is_err() {
            return Ok(());
        }
        tokio::task::spawn_blocking(move || {
            let mut steam = Steam::new(settings.steam_path, settings.timeout, settings.startup);
            let mut failures = 0u32;
            while !worker_stop.load(Ordering::Relaxed) {
                let start = Instant::now();
                match provider_cycle(&api.store, &mut steam, &worker_stop) {
                    Ok(true) => failures = 0,
                    Ok(false) => failures = failures.saturating_add(1),
                    Err(_) => {
                        eprintln!("watcher provider storage failure");
                        failures = failures.saturating_add(1);
                    }
                }
                steam::wait(next_delay(settings.poll, failures, start), &worker_stop);
            }
        })
        .await
    });
    let failure = tokio::select! {
        _=receive_shutdown(term, interrupt)=>None,
        result=&mut server=>Some(result),
    };
    signal_stop.store(true, Ordering::Relaxed);
    catalog.abort();
    let _ = catalog.await;
    let _ = api_stop.send(());
    provider.await??;
    match failure {
        Some(result) => result??,
        None => {
            if let Ok(result) = tokio::time::timeout(Duration::from_secs(5), &mut server).await {
                result??;
            } else {
                server.abort();
            }
        }
    }
    Ok(())
}

async fn self_check(settings: &Settings) -> Result<()> {
    let host = match settings.bind.0.as_str() {
        "0.0.0.0" => "127.0.0.1",
        "::" => "[::1]",
        value => value,
    };
    ensure!(
        matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1"),
        "health check needs a loopback host"
    );
    let host = if host == "::1" { "[::1]" } else { host };
    let response = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .build()?
        .get(format!("http://{host}:{}/health", settings.bind.1))
        .bearer_auth(&settings.api_token)
        .send()
        .await
        .ok()
        .context("local watcher health check failed")?;
    ensure!(
        response.status().is_success(),
        "local watcher health check failed"
    );
    Ok(())
}

#[tokio::main]
async fn main() {
    let result = async {
        match env::args().skip(1).collect::<Vec<_>>().as_slice() {
            [] => run(Settings::from_env()?).await,
            [command] if command == "--check-health" => self_check(&Settings::from_env()?).await,
            [command, path] if command == "--check-db" => {
                Store::check_copy(Path::new(path))
                    .with_context(|| "watcher database copy is not ready")?;
                println!("watcher copy OK: revision 0002_platforms, quick_check passed");
                Ok(())
            }
            [command] if command == "--prepare-db" => {
                let settings = Settings::from_env()?;
                let store =
                    Store::open(&settings.db).context("watcher storage is not compatible")?;
                let _ = store
                    .games()
                    .context("watcher storage feed validation failed")?;
                let _ = store
                    .events(None, 1)
                    .context("watcher journal validation failed")?;
                println!("watcher database prepared; no network or SteamCMD used");
                Ok(())
            }
            _ => bail!("usage: steam-watcher-rust [--check-health|--prepare-db|--check-db PATH]"),
        }
    }
    .await;
    if let Err(error) = result {
        // Do not expose nested HTTP endpoint, proxy, or database errors with configuration values.
        eprintln!("steam-watcher: {error}");
        std::process::exit(1);
    }
}
