mod adapters;
mod epic;
#[cfg(test)]
mod lifecycle_tests;
mod metadata;
#[cfg(test)]
mod platform_tests;
pub(crate) mod public_registry;
#[cfg(test)]
mod public_source_tests;
mod registry;
mod release;
mod steam;
mod store;
mod xml;

use anyhow::{Context, Result, bail, ensure};
use axum::extract::{RawQuery, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::get};
use chrono::Utc;
use metadata::Metadata;
use release::{Reason, Release};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::env;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use steam::{BuildError, Steam};
use store::{Object, PageRead, Store, projection};
use subtle::ConstantTimeEq;
use tokio::signal::unix::{SignalKind, signal};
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
    providers: BTreeSet<String>,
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
    fn database() -> Result<PathBuf> {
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
        Ok(db.into())
    }

    fn from_env() -> Result<Self> {
        let providers = registry::parse_providers(&env_or("UPDATE_PROVIDERS", "steam"))?;
        let api_token = env_or("STEAM_WATCHER_TOKEN", "");
        ensure!(
            !api_token.trim().is_empty() && api_token.bytes().all(|b| (0x20..0x7f).contains(&b)),
            "STEAM_WATCHER_TOKEN must be a nonempty ASCII bearer token"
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
            db: Self::database()?,
            providers,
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
            let result = f(&mut store);
            if result.is_err() {
                store.storage_failed();
            }
            result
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

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Product {
    product_id: String,
    title: String,
    in_shop_url: Option<String>,
    required_account: Option<String>,
}
async fn read_catalog_page(
    http: &Client,
    url: &Url,
    remaining_bytes: usize,
) -> Result<(Vec<Product>, usize)> {
    let mut last_status = None;
    for attempt in 0..2 {
        match http
            .get(url.clone())
            .timeout(Duration::from_secs(10))
            .send()
            .await
        {
            Ok(mut response) if response.status().is_success() => {
                let mut raw = Vec::new();
                while let Some(chunk) = response.chunk().await? {
                    ensure!(
                        raw.len() + chunk.len() <= remaining_bytes,
                        "catalog too large"
                    );
                    raw.extend_from_slice(&chunk);
                }
                let products: Vec<Product> = serde_json::from_slice(&raw)?;
                ensure!(
                    products
                        .iter()
                        .all(|p| !p.product_id.trim().is_empty() && !p.title.trim().is_empty()),
                    "invalid catalog product"
                );
                return Ok((products, raw.len()));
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

async fn read_catalog(
    http: &Client,
    url: &Url,
    enabled: &BTreeSet<String>,
) -> Result<registry::Catalog> {
    const PAGE: usize = 500;
    const MAX_PRODUCTS: usize = 16_384;
    // Fetch all pages before changing the store. A one-row overlap detects
    // shifting boundaries and servers ignoring offset; it is not snapshot isolation.
    tokio::time::timeout(Duration::from_secs(60), async {
        let mut products: Vec<Product> = Vec::new();
        let mut remaining = CATALOG_MAX_BYTES;
        loop {
            let offset = products.len().saturating_sub(1).to_string();
            let mut page_url = url.clone();
            page_url
                .query_pairs_mut()
                .append_pair("limit", "500")
                .append_pair("offset", &offset);
            let (page, bytes) = read_catalog_page(http, &page_url, remaining).await?;
            remaining -= bytes;
            ensure!(page.len() <= PAGE, "oversized catalog page");
            let short = page.len() < PAGE;
            if products.is_empty() && short {
                ensure!(!page.is_empty(), "empty catalog");
                return Ok(registry::catalog(page, enabled));
            }
            ensure!(
                page.windows(2)
                    .all(|pair| pair[0].product_id < pair[1].product_id),
                "invalid catalog order"
            );
            let overlap = usize::from(!products.is_empty());
            if overlap != 0 {
                ensure!(products.last() == page.first(), "shifted catalog page");
            }
            ensure!(
                products.len() + page.len().saturating_sub(overlap) <= MAX_PRODUCTS,
                "catalog product limit exceeded"
            );
            products.extend(page.into_iter().skip(overlap));
            if short {
                return Ok(registry::catalog(products, enabled));
            }
        }
    })
    .await
    .context("catalog deadline exceeded")?
}
async fn refresh_catalog(api: &Api, http: &Client, url: &Url, enabled: &BTreeSet<String>) -> bool {
    match read_catalog(http, url, enabled).await {
        Ok(objects) => {
            if api
                .db(move |s| s.replace_catalog(objects, Utc::now()))
                .await
                .is_ok()
            {
                return true;
            }
        }
        Err(_) => {
            let _ = api
                .db(|s| {
                    s.catalog_failed();
                    Ok(())
                })
                .await;
        }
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

async fn observe_metadata(
    client: &mut Metadata,
    object: &Object,
) -> metadata::Result<metadata::Observation> {
    if object.coverage != "full" || !registry::supports(object) {
        return Err("unsupported_app");
    }
    match object.provider.as_str() {
        "public" if !public_registry::polling_enabled(object) => Err("unsupported_app"),
        "epic" => client.epic().await,
        "wargaming" | "lesta" | "nte" => xml::observe(client, object).await,
        _ => adapters::observe(client, object).await,
    }
}

async fn metadata_cycle(api: &Api, provider: &str, client: &mut Metadata) -> Result<bool> {
    let name = provider.to_owned();
    let mut objects = api.db(move |s| s.provider_objects(&name)).await?;
    ensure!(
        objects.iter().all(|obj| obj.provider == provider),
        "inconsistent provider"
    );
    // During rollback, the retained catalog can contain a newer activation.
    // Leave its baseline and error state intact until the catalog refreshes.
    let had_objects = !objects.is_empty();
    if provider == "public" {
        objects.retain(public_registry::polling_enabled);
    } else {
        objects.retain_mut(public_registry::retain_current_games);
    }
    if objects.is_empty() && (had_objects || provider == "public") {
        return Ok(true);
    }
    client.clear();
    let mut error = None;
    let mut any_success = false;
    for object in objects {
        let result = observe_metadata(client, &object).await;
        // Unrelated public platforms share a worker. Bound the cache lifetime
        // to one target and keep healthy sources on the regular schedule.
        if provider == "public" {
            client.clear();
        }
        match result {
            Ok(obs) => {
                any_success = true;
                api.db(move |s| s.observe(&object.id, &obs.fingerprint, &obs.version, Utc::now()))
                    .await?
            }
            Err(reason) => {
                let code = if provider == "epic" {
                    reason
                } else {
                    "metadata_unavailable"
                };
                error = Some(code);
                api.db(move |s| s.mark_errors(&[object], code)).await?;
            }
        }
    }
    let name = provider.to_owned();
    api.db(move |s| s.mark_checked(&name, Utc::now(), error))
        .await?;
    Ok(error.is_none() || (provider == "public" && any_success))
}

async fn metadata_worker(api: Api, name: String, mut client: Metadata, period: Duration) {
    let mut failures = 0u32;
    loop {
        let start = Instant::now();
        match metadata_cycle(&api, &name, &mut client).await {
            Ok(true) => failures = 0,
            Ok(false) => failures = failures.saturating_add(1),
            Err(_) => {
                eprintln!("watcher provider storage failure");
                failures = failures.saturating_add(1);
            }
        }
        tokio::time::sleep(next_delay(period, failures, start)).await;
    }
}

fn provider_cycle(store: &Mutex<Store>, steam: &mut Steam, stop: &AtomicBool) -> Result<bool> {
    let objects: Vec<_> = store
        .lock()
        .map_err(|_| anyhow::anyhow!("watcher storage lock poisoned"))?
        .provider_objects("steam")?;
    if !objects.is_empty() && !steam.refresh(stop) {
        if !stop.load(Ordering::Relaxed) {
            let mut store = store
                .lock()
                .map_err(|_| anyhow::anyhow!("watcher storage lock poisoned"))?;
            store.mark_errors(&objects, "steamcmd_refresh")?;
            store.mark_checked("steam", Utc::now(), Some("steamcmd_refresh"))?;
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
            Ok(build) => store.observe(&object.id, &build, &build, Utc::now())?,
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
        .mark_checked(
            "steam",
            Utc::now(),
            errors.then_some("metadata_unavailable"),
        )?;
    Ok(!errors)
}

async fn receive_shutdown(
    mut term: tokio::signal::unix::Signal,
    mut interrupt: tokio::signal::unix::Signal,
) {
    tokio::select! { _=term.recv()=>{}, _=interrupt.recv()=>{} }
}

async fn run(settings: Settings, release: &Release, failure: &mut Reason) -> Result<()> {
    let term = signal(SignalKind::terminate())?;
    let interrupt = signal(SignalKind::interrupt())?;
    // Bind before a migration, so failed port configuration does not modify the store.
    let listener =
        tokio::net::TcpListener::bind((settings.bind.0.as_str(), settings.bind.1)).await?;
    let mut http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .user_agent("DrovaUpdateWatcher/2")
        .redirect(reqwest::redirect::Policy::none());
    if let Some(proxy) = settings.proxy {
        http = http.proxy(
            reqwest::Proxy::all(proxy)
                .ok()
                .context("invalid watcher proxy")?,
        );
    }
    let http = http.build()?;
    *failure = Reason::StorageError;
    let mut store = if env_or("RUST_WATCHER_REQUIRE_PREPARED", "0") == "1" {
        Store::open_prepared(&settings.db, &settings.providers)?
    } else {
        Store::open(&settings.db, &settings.providers)?
    };
    if release.enabled() {
        store
            .track_release(settings.poll)
            .context("watcher storage check failed")?;
    }
    *failure = Reason::Interrupted;
    let api = Api {
        store: Arc::new(Mutex::new(store)),
        bearer: format!("Bearer {}", settings.api_token).into(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let (api_stop, api_stopped) = tokio::sync::oneshot::channel::<()>();
    let (initial_done, mut initial_wait) = tokio::sync::watch::channel(());
    let mut server = tokio::spawn(
        axum::serve(listener, router(api.clone()))
            .with_graceful_shutdown(async {
                let _ = api_stopped.await;
            })
            .into_future(),
    );
    // Each provider has its own sequential poll loop. Only the HTTP permits are shared.
    let limiter = Arc::new(tokio::sync::Semaphore::new(4));
    let mut workers = tokio::task::JoinSet::new();
    for name in settings.providers.iter().filter(|n| n.as_str() != "steam") {
        let (id, secret) = if name == "epic" {
            (
                env_or("EPIC_CLIENT_ID", ""),
                env_or("EPIC_CLIENT_SECRET", ""),
            )
        } else {
            Default::default()
        };
        let client = Metadata::new(http.clone(), limiter.clone(), id, secret);
        let mut ready = initial_wait.clone();
        let name = name.clone();
        let api = api.clone();
        workers.spawn(async move {
            if ready.changed().await.is_ok() {
                metadata_worker(api, name, client, settings.poll).await;
            }
        });
    }
    let steam_enabled = settings.providers.contains("steam");
    let catalog_api = api.clone();
    workers.spawn(async move {
        // Even a failed initial refresh permits polling the previously stored catalog.
        let mut ready = Some(initial_done);
        let mut failures = 0u32;
        loop {
            let start = Instant::now();
            let success =
                refresh_catalog(&catalog_api, &http, &settings.catalog, &settings.providers).await;
            if let Some(done) = ready.take() {
                let _ = done.send(());
            }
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
    let steam_store = api.store.clone();
    let mut provider = tokio::spawn(async move {
        if !steam_enabled || initial_wait.changed().await.is_err() {
            return Ok(());
        }
        tokio::task::spawn_blocking(move || {
            let mut steam = Steam::new(settings.steam_path, settings.timeout, settings.startup);
            let mut failures = 0u32;
            while !worker_stop.load(Ordering::Relaxed) {
                let start = Instant::now();
                match provider_cycle(&steam_store, &mut steam, &worker_stop) {
                    Ok(true) => failures = 0,
                    Ok(false) => failures = failures.saturating_add(1),
                    Err(_) => {
                        if let Ok(mut store) = steam_store.lock() {
                            store.storage_failed();
                        }
                        eprintln!("watcher provider storage failure");
                        failures = failures.saturating_add(1);
                    }
                }
                steam::wait(next_delay(settings.poll, failures, start), &worker_stop);
            }
        })
        .await
    });
    let shutdown = receive_shutdown(term, interrupt);
    tokio::pin!(shutdown);
    let mut pulse = tokio::time::interval(Duration::from_secs(2));
    pulse.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut server_done = false;
    let mut steam_done = false;
    let mut clean = loop {
        tokio::select! {
            _ = &mut shutdown => break true,
            _ = &mut server => {
                server_done = true;
                break false;
            }
            _ = &mut provider, if steam_enabled => {
                steam_done = true;
                break false;
            }
            _ = workers.join_next() => break false,
            _ = pulse.tick(), if release.enabled() => {
                let reason = api.db(|s| s.readiness()).await.unwrap_or(Reason::StorageError);
                if release.publish(reason).is_err() {
                    break false;
                }
            }
        }
    };
    signal_stop.store(true, Ordering::Relaxed);
    let _ = api_stop.send(());
    clean &= release.publish(Reason::Stopping).is_ok();
    workers.abort_all();
    while let Some(join) = workers.join_next().await {
        clean &= matches!(join, Err(error) if error.is_cancelled());
    }
    if !steam_done {
        clean &= matches!(provider.await, Ok(Ok(())));
    }
    if !server_done {
        let result = tokio::time::timeout(Duration::from_secs(5), &mut server).await;
        if result.is_err() {
            server.abort();
            let _ = server.await;
        }
        clean &= matches!(result, Ok(Ok(Ok(()))));
    }
    ensure!(clean, "watcher shutdown interrupted");
    if release.enabled() {
        // Aborting a provider cannot cancel a spawn_blocking SQLite transaction.
        // Each such job owns a store reference until its work actually ends.
        tokio::time::timeout(Duration::from_secs(6), async {
            while Arc::strong_count(&api.store) != 1 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .context("watcher storage drain timed out")?;
        *failure = Reason::StorageError;
        let store = Arc::try_unwrap(api.store)
            .map_err(|_| anyhow::anyhow!("watcher storage still in use"))?
            .into_inner()
            .map_err(|_| anyhow::anyhow!("watcher storage lock poisoned"))?;
        store
            .verify_storage()
            .context("watcher final storage check failed")?;
    }
    Ok(())
}

async fn service() -> Result<()> {
    let release = Release::from_env()?;
    let mut failure = Reason::Interrupted;
    let result = async { run(Settings::from_env()?, &release, &mut failure).await }.await;
    release.publish(if result.is_ok() {
        Reason::Drained
    } else {
        failure
    })?;
    result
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
            [] => service().await,
            [command] if command == "--check-health" => self_check(&Settings::from_env()?).await,
            [command, path] if command == "--check-db" => {
                Store::check_copy(Path::new(path))
                    .with_context(|| "watcher database copy is not ready")?;
                println!("watcher copy OK: revision 0002_platforms, quick_check passed");
                Ok(())
            }
            [command] if command == "--prepare-db" => {
                let settings = Settings::from_env()?;
                let store = Store::open(&settings.db, &settings.providers)
                    .context("watcher storage is not compatible")?;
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
