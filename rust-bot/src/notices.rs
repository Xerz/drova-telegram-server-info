use crate::app::App;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use drova_telegram_rust::{
    drova::{Session, Station},
    store::{Notice, Profile, QueuedNotice, saved_game_selection},
    view::{self, Catalog, View, button, html},
};
use reqwest::{Client, StatusCode, redirect};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use url::{Host, Url};

pub struct Watcher {
    base: Url,
    token: String,
    http: Client,
}
#[derive(Deserialize)]
struct FeedPage {
    events: Vec<Value>,
    next_cursor: String,
    has_more: bool,
}
#[derive(Deserialize)]
struct GameFeed {
    games: Vec<Value>,
    #[serde(default)]
    objects: Vec<Value>,
    #[serde(default, deserialize_with = "optional_product_map")]
    drova_product_map: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    providers: std::collections::BTreeMap<String, ProviderStatus>,
    catalog_updated_at: Option<String>,
    checked_at: Option<String>,
}
// A bad optional mapping disables bulk selection, not the ordinary watcher feed.
fn optional_product_map<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<std::collections::BTreeMap<String, String>>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

impl GameFeed {
    fn product_map(
        &self,
        now: DateTime<Utc>,
    ) -> Result<&std::collections::BTreeMap<String, String>> {
        let map = self
            .drova_product_map
            .as_ref()
            .context("missing watcher product mapping")?;
        let catalog = self
            .catalog_updated_at
            .as_deref()
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .context("missing watcher catalog timestamp")?;
        if !(0..=7200).contains(&(now - catalog.with_timezone(&Utc)).num_seconds())
            || map.is_empty()
            || map.len() > 16_384
        {
            bail!("watcher mapping unavailable");
        }
        let active = self
            .games
            .iter()
            .filter_map(|g| g["id"].as_str())
            .collect::<std::collections::BTreeSet<_>>();
        if map.iter().any(|(product, game)| {
            drova_telegram_rust::drova::id(product).is_err()
                || !game_id(game)
                || !active.contains(game.as_str())
        }) {
            bail!("invalid watcher product mapping");
        }
        Ok(map)
    }
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct ProviderStatus {
    covered: u64,
    total: u64,
    unmapped: u64,
    checked_at: Option<String>,
    error_code: Option<String>,
}

impl Watcher {
    pub fn from_env() -> Result<Option<Self>> {
        let enabled = match std::env::var("GAME_UPDATES_ENABLED") {
            Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "1" | "on" | "t" | "true" | "y" | "yes" => true,
                "0" | "off" | "f" | "false" | "n" | "no" => false,
                _ => bail!("invalid GAME_UPDATES_ENABLED boolean"),
            },
            Err(std::env::VarError::NotPresent) => false,
            Err(_) => bail!("invalid GAME_UPDATES_ENABLED encoding"),
        };
        if !enabled {
            return Ok(None);
        }
        let token = std::env::var("STEAM_WATCHER_TOKEN")
            .ok()
            .filter(|x| !x.trim().is_empty())
            .context("missing STEAM_WATCHER_TOKEN")?;
        let base = std::env::var("STEAM_WATCHER_URL")
            .unwrap_or_else(|_| "http://steam-watcher:8080".into());
        let base = Url::parse(&base)
            .ok()
            .context("invalid STEAM_WATCHER_URL")?;
        let inside = matches!(
            base.host(),
            Some(Host::Domain("steam-watcher" | "localhost"))
        ) || matches!(base.host(),Some(Host::Ipv4(ip)) if ip.is_loopback())
            || matches!(base.host(),Some(Host::Ipv6(ip)) if ip.is_loopback());
        if (!inside && base.scheme() != "https")
            || !matches!(base.scheme(), "http" | "https")
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.path() != "/"
            || base.query().is_some()
            || base.fragment().is_some()
        {
            bail!("invalid STEAM_WATCHER_URL origin")
        }
        let http = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .redirect(redirect::Policy::none())
            .build()?;
        Ok(Some(Self { base, token, http }))
    }
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<reqwest::Response> {
        self.http
            .get(self.base.join(path)?)
            .query(query)
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("watcher unavailable"))
    }
    async fn game_feed(&self) -> Result<GameFeed> {
        let r = self.get("/v2/games", &[]).await?;
        if !r.status().is_success() {
            bail!("watcher unavailable")
        }
        r.json()
            .await
            .map_err(|_| anyhow::anyhow!("invalid watcher catalog"))
    }
    async fn events_page(&self, cursor: Option<&str>) -> Result<WatcherPage> {
        let mut query = vec![("limit", "500")];
        if let Some(after) = cursor {
            query.push(("cursor", after));
        }
        let r = self.get("/v2/events", &query).await?;
        let status = r.status();
        if status == StatusCode::CONFLICT {
            let v: Value = r.json().await.context("invalid watcher cursor response")?;
            let next = v["next_cursor"]
                .as_str()
                .filter(|s| s.ends_with(":0") && s.len() <= 100)
                .context("invalid watcher reset")?;
            if cursor == Some(next) {
                bail!("watcher reset did not advance");
            }
            return Ok(WatcherPage::Reset(next.into()));
        }
        if !status.is_success() {
            bail!("watcher unavailable")
        }
        let page: FeedPage = r.json().await.context("invalid watcher events")?;
        if page.next_cursor.is_empty()
            || page.next_cursor.len() > 100
            || page.events.len() > 500
            || (page.has_more && cursor == Some(page.next_cursor.as_str()))
        {
            bail!("invalid watcher cursor");
        }
        Ok(WatcherPage::Events(page))
    }
}
enum WatcherPage {
    Reset(String),
    Events(FeedPage),
}
fn enabled(mode: Option<&Notice>) -> bool {
    mode.is_some_and(|s| s.mode != "off" && !s.suspended)
}
fn label(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
fn game_id(x: &str) -> bool {
    !x.is_empty()
        && x.len() <= 40
        && x.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b':' | b'_'))
}

impl App {
    pub async fn notice_command(
        &self,
        chat: i64,
        cmd: &str,
        args: &str,
        page: usize,
    ) -> Result<View> {
        let p = self.store.profile(chat)?;
        if p.token.is_none() {
            return Ok(view::NOT_CONNECTED.into());
        }
        match cmd {
            "feedback_notifications"
            | "feedback_channel"
            | "feedback_personal_mode"
            | "feedback_channel_mode"
            | "feedback_disconnect" => {
                let mut personal = self.store.notice(chat, "personal")?;
                let mut channel = self.store.notice(chat, "channel")?;
                match cmd {
                    "feedback_personal_mode" => {
                        let mode = if args == "on" { "all" } else { "off" };
                        self.store.set_notice(chat, "personal", chat, mode)?;
                        personal = self.store.notice(chat, "personal")?;
                    }
                    "feedback_disconnect" => {
                        self.store.drop_notice(chat, "channel")?;
                        channel = None;
                    }
                    "feedback_channel" if !args.is_empty() => {
                        let Ok(target) = args.parse::<i64>() else {
                            return Ok("Укажите числовой ID канала: /feedback_channel -100…".into());
                        };
                        if target >= 0 || !self.can_post(chat, target).await {
                            return Ok("Подключить канал не удалось. Вы и бот должны иметь право публикации в канале.".into());
                        }
                        if !self.store.channel_available(chat, target)? {
                            return Ok(
                                "Этот канал уже подключён к другому профилю мерчанта.".into()
                            );
                        }
                        self.store.set_notice(chat, "channel", target, "off")?;
                        channel = self.store.notice(chat, "channel")?;
                    }
                    "feedback_channel_mode" => {
                        let Some(dest) = channel.as_ref() else {
                            return Ok("Сначала подключите канал: /feedback_channel -100…".into());
                        };
                        if args == "on" && !self.can_post(chat, dest.target).await {
                            return Ok("Публикация недоступна: проверьте права в канале.".into());
                        }
                        self.store.set_notice(
                            chat,
                            "channel",
                            dest.target,
                            if args == "on" { "all" } else { "off" },
                        )?;
                        channel = self.store.notice(chat, "channel")?;
                    }
                    _ => {}
                }
                let personal_on = enabled(personal.as_ref());
                let channel_on = enabled(channel.as_ref());
                let title = if let Some(dest) = channel.as_ref() {
                    self.checked_channel(chat, dest.target)
                        .await
                        .map(|name| html(&label(&name, 255)))
                        .unwrap_or_else(|| "Подключённый канал (название недоступно)".into())
                } else {
                    "не подключён".into()
                };
                let state = |notice: Option<&Notice>| {
                    if notice.is_some_and(|n| n.mode != "off" && n.suspended) {
                        "приостановлены"
                    } else if enabled(notice) {
                        "включены"
                    } else {
                        "выключены"
                    }
                };
                let recovery = |notice: Option<&Notice>| {
                    if notice.is_some_and(|n| n.mode != "off" && n.suspended) {
                        "\nПроверьте токен и права доставки, затем нажмите «Включить»."
                    } else {
                        ""
                    }
                };
                let channel_screen = matches!(
                    cmd,
                    "feedback_channel" | "feedback_channel_mode" | "feedback_disconnect"
                );
                if channel_screen {
                    let mut rows = Vec::new();
                    let status = if let Some(revision) =
                        channel.as_ref().and_then(|dest| dest.revision.as_deref())
                    {
                        rows.push(vec![
                            button(
                                if channel_on {
                                    "Выключить в канале"
                                } else {
                                    "Включить в канале"
                                },
                                format!(
                                    "fcm|d={revision}|c={}",
                                    if channel_on { "off" } else { "on" }
                                ),
                            ),
                            button("Отключить канал", format!("fcd|d={revision}")),
                        ]);
                        rows.push(vec![button("Сменить канал", "fcb")]);
                        format!(
                            "{title}\nСейчас: {}{}",
                            state(channel.as_ref()),
                            recovery(channel.as_ref())
                        )
                    } else {
                        rows.push(vec![button("Подключить канал", "fcb")]);
                        "Канал не подключён.".into()
                    };
                    Ok(View {
                        text: format!(
                            "<b>Канал отзывов</b>\n{status}\n\nВсе новые отзывы о наших станциях публикуются автоматически.\nРеакции можно включить в настройках канала.\n\n{}\n\nПервые накопленные отзывы не отправляются.",
                            feedback_example(true)
                        ),
                        rows,
                    })
                } else {
                    let channel_state = channel
                        .as_ref()
                        .map(|n| format!(" · {}", state(Some(n))))
                        .unwrap_or_default();
                    Ok(View {
                        text: format!(
                            "<b>Уведомления об отзывах</b>\nСейчас: {}\n\nНовые оценки и комментарии после сессий на всех ваших станциях.{}\n\nКанал: {title}{channel_state}\n\n{}\n\nПервые накопленные отзывы не отправляются.",
                            state(personal.as_ref()),
                            recovery(personal.as_ref()),
                            feedback_example(false)
                        ),
                        rows: vec![
                            vec![button(
                                if personal_on {
                                    "Выключить в личке"
                                } else {
                                    "Включить в личке"
                                },
                                if personal_on { "fm|c=off" } else { "fm|c=on" },
                            )],
                            vec![button("Канал отзывов", "fc")],
                        ],
                    })
                }
            }
            "game_updates" | "game_mode" | "game_add" | "game_remove" | "game_bulk" => {
                self.game_notice_command(
                    chat,
                    cmd,
                    args,
                    if cmd == "game_updates" { args } else { "" },
                    page,
                )
                .await
            }
            _ => Ok("Настройка недоступна.".into()),
        }
    }

    pub(super) async fn game_notice_command(
        &self,
        chat: i64,
        cmd: &str,
        args: &str,
        search: &str,
        page: usize,
    ) -> Result<View> {
        let profile = self.store.profile(chat)?;
        if profile.token.is_none() {
            return Ok(view::NOT_CONNECTED.into());
        }
        let Some(watcher) = self.watcher.as_ref() else {
            return Ok("Сервис уведомлений об обновлениях игр выключен оператором.".into());
        };
        let timezone = profile
            .timezone
            .as_deref()
            .and_then(|tz| tz.parse().ok())
            .unwrap_or_else(view::timezone);
        let mut subscription = self.store.notice(chat, "games")?;
        let selected = match saved_game_selection(subscription.as_ref()) {
            Ok(choices) => choices,
            Err(_) => {
                return Ok(View {
                    text: "Не удалось прочитать список выбранных игр. Изменения не внесены.".into(),
                    rows: vec![vec![button("Обновить", format!("up|p={page}"))]],
                });
            }
        };
        let turning_off = cmd == "game_mode" && args == "off";
        if turning_off {
            let now = Utc::now().timestamp_millis() as f64 / 1000.0;
            self.store.set_game_mode(chat, "off", now)?;
            subscription = self.store.notice(chat, "games")?;
        }
        let feed = watcher.game_feed().await.ok();
        let mut message = None;
        let mut page = page;
        // Turning off alerts is local. Other mode changes and edits still
        // require the catalogue for this response.
        if let Some(feed) = &feed {
            let now = Utc::now().timestamp_millis() as f64 / 1000.0;
            match cmd {
                "game_mode" if matches!(args, "all" | "all_supported" | "selected") => {
                    self.store.set_game_mode(chat, args, now)?;
                }
                "game_add" | "game_remove" if game_id(args) => {
                    if !feed.games.iter().any(|g| g["id"] == args)
                        && !(cmd == "game_remove" && selected.contains(args))
                    {
                        return Ok("Игра не найдена в каталоге.".into());
                    }
                    let mut cancel = Vec::new();
                    if cmd == "game_remove"
                        && selected.contains(args)
                        && subscription
                            .as_ref()
                            .is_some_and(|s| s.mode.starts_with("selected:"))
                    {
                        let policy = subscription.as_ref().and_then(|s| s.game_policy.as_deref())
                            .map(serde_json::from_str::<Value>).transpose()?;
                        for (key, body) in self.store.pending_game_events(chat)? {
                            let Some(event) = GameDetails::from_queued(&body, &key) else {
                                continue;
                            };
                            let cancel_event = if event.kind == "game" {
                                event.id == args
                            } else {
                                feed.objects
                                    .iter()
                                    .find(|g| g["id"] == event.id)
                                    .and_then(|g| g["related_games"].as_array())
                                    .is_some_and(|related| {
                                        related.iter().any(|g| g.as_str() == Some(args))
                                            && related
                                                .iter()
                                                .all(|g| g.as_str().is_some_and(game_id))
                                            && !related
                                                .iter()
                                                .filter_map(Value::as_str)
                                                .any(|id| {
                                                    id != args && selected.contains(id)
                                                        && policy.as_ref().is_none_or(|p| {
                                                            p["selected"][id].as_f64().is_some_and(|since| {
                                                                event.observed as f64 / 1000.0 > since
                                                            })
                                                        })
                                                })
                                    })
                            };
                            if cancel_event {
                                cancel.push(key);
                            }
                        }
                    }
                    let ids = [args.to_owned()].into_iter().collect();
                    self.store
                        .edit_game_selection(chat, &ids, cmd == "game_add", now, &cancel)?;
                }
                "game_bulk" => match self.merchant_game_selection(chat, feed).await {
                    Ok(ids) => {
                        let now = Utc::now().timestamp_millis() as f64 / 1000.0;
                        let changed = self.store.edit_game_selection(chat, &ids, true, now, &[])?;
                        if changed > 0 {
                            page = 0;
                        }
                        message = Some(format!("Добавлено игр: {changed}. Режим не изменён."));
                    }
                    Err(error) if drova_telegram_rust::drova::needs_token(&error) => {
                        return Ok(crate::app::UNAUTHORIZED.into());
                    }
                    Err(_) => {
                        message = Some(
                            "Не удалось получить полный список игр на станциях. Выбор не изменён. Повторите попытку."
                                .into(),
                        )
                    }
                },
                _ => {}
            }
            subscription = self.store.notice(chat, "games")?;
        }
        Ok(game_panel(
            feed.as_ref(),
            subscription.as_ref(),
            search,
            page,
            Utc::now(),
            timezone,
            message.as_deref(),
        ))
    }

    async fn merchant_game_selection(
        &self,
        chat: i64,
        feed: &GameFeed,
    ) -> Result<std::collections::BTreeSet<String>> {
        use drova_telegram_rust::drova::{id, product_id};
        use std::collections::BTreeSet;
        use tokio::time::Instant;
        // The watcher maps catalog product UUIDs from the actual registered source
        // identities. Do not infer identity by title or query a private station via
        // the watcher. Missing/stale map is a failed snapshot, not an empty union.
        let map = feed.product_map(Utc::now())?;
        let profile = self.store.profile(chat)?;
        let token = profile.token.as_deref().context("not connected")?;
        let owner = profile.owner.as_deref().context("missing merchant")?;
        let mut client = self.drova(token).bind(&self.store, chat, &profile)?;
        let deadline = Instant::now() + self.game_snapshot_budget;
        let result = async {
            id(owner)?;
            let account = client
                .read_until("/accounting/myaccount", &[], deadline)
                .await?;
            if account["uuid"].as_str() != Some(owner) {
                bail!("merchant identity changed");
            }
            let raw = client
                .read_until("/server-manager/servers", &[("user_id", owner)], deadline)
                .await?;
            let stations = raw.as_array().context("invalid merchant stations")?;
            if stations.len() > 256 {
                bail!("too many stations");
            }
            let mut seen = BTreeSet::new();
            let mut games = BTreeSet::new();
            for station in stations {
                if Instant::now() >= deadline {
                    bail!("snapshot timed out");
                }
                if station["user_id"].as_str() != Some(owner) {
                    bail!("station merchant mismatch");
                }
                if station["deleted"] == true {
                    continue;
                }
                let station = station["uuid"]
                    .as_str()
                    .context("invalid station identity")?;
                id(station)?;
                if !seen.insert(station) {
                    bail!("duplicate station identity");
                }
                let path = format!("/server-manager/serverproduct/list4edit2/{station}");
                let raw = client
                    .read_until(&path, &[("user_id", owner)], deadline)
                    .await?;
                let rows = raw.as_array().context("invalid station products")?;
                if rows.len() > 16_384 {
                    bail!("too many products");
                }
                let mut seen_products = BTreeSet::new();
                for row in rows {
                    let product = product_id(row).context("invalid product identity")?;
                    id(product)?;
                    if !seen_products.insert(product) {
                        bail!("duplicate product identity");
                    }
                    let enabled = match (row.get("enabled"), row.get("is_enabled")) {
                        (Some(a), Some(b)) if a == b => a.as_bool(),
                        (Some(a), None) => a.as_bool(),
                        (None, Some(b)) => b.as_bool(),
                        _ => None,
                    }
                    .context("invalid product enabled flag")?;
                    if enabled && let Some(game) = map.get(product) {
                        games.insert(game.clone());
                    }
                }
            }
            if Instant::now() >= deadline {
                bail!("snapshot timed out");
            }
            Ok(games)
        }
        .await;
        result
    }

    async fn can_post(&self, owner: i64, channel: i64) -> bool {
        self.checked_channel(owner, channel).await.is_some()
    }

    pub(crate) async fn checked_channel(&self, owner: i64, channel: i64) -> Option<String> {
        let bot_id = self.bot_id?;
        let dest = self
            .telegram
            .call("getChat", &json!({"chat_id":channel}))
            .await
            .ok()?;
        if dest["type"] != "channel" || dest["id"].as_i64() != Some(channel) {
            return None;
        }
        for user in [owner, bot_id] {
            let member = self
                .telegram
                .call("getChatMember", &json!({"chat_id":channel,"user_id":user}))
                .await
                .ok()?;
            if member["status"] != "creator"
                && !(member["status"] == "administrator" && member["can_post_messages"] == true)
            {
                return None;
            }
        }
        Some(dest["title"].as_str().unwrap_or("Канал").to_owned())
    }

    pub async fn poll_notices(&self) -> Result<()> {
        let now = Utc::now().timestamp();
        let subscriptions = self.store.enabled_notices()?;
        let mut feedback = std::collections::BTreeMap::new();
        let mut paused = std::collections::BTreeSet::new();
        for sub in &subscriptions {
            if self.telegram.effects.stop_notices() {
                return Ok(());
            }
            if sub.kind == "games" {
                let Some(watch) = &self.watcher else { continue };
                let mut cursor = sub.cursor.clone();
                let mut reset = false;
                for _ in 0..20 {
                    if self.telegram.effects.stop_notices() {
                        return Ok(());
                    }
                    let page = match watch.events_page(cursor.as_deref()).await {
                        Ok(page) => page,
                        Err(err) => {
                            eprintln!("watcher event ingestion paused: {err}");
                            break;
                        }
                    };
                    match page {
                        WatcherPage::Reset(next) => {
                            if reset {
                                eprintln!("watcher sent consecutive cursor resets");
                                break;
                            }
                            self.store.rebase(sub.chat, &sub.kind, &next)?;
                            cursor = Some(next);
                            reset = true;
                        }
                        WatcherPage::Events(page) => {
                            let rows = page
                                .events
                                .iter()
                                .filter_map(|row| Self::game_event(row, sub))
                                .collect::<Vec<_>>();
                            let due = (now.div_euclid(3600) + 1) * 3600;
                            self.store.ingest_page(
                                sub.chat,
                                &sub.kind,
                                &rows,
                                Some(&page.next_cursor),
                                due,
                                !page.has_more,
                            )?;
                            cursor = Some(page.next_cursor);
                            if !page.has_more {
                                break;
                            }
                        }
                    }
                }
            } else {
                if let std::collections::btree_map::Entry::Vacant(e) = feedback.entry(sub.chat) {
                    let Ok(profile) = self.store.profile(sub.chat) else {
                        paused.insert(sub.chat);
                        e.insert(None);
                        continue;
                    };
                    let snapshot = self.feedback(sub.chat, &profile).await.ok();
                    let current = self.store.profile(sub.chat).ok();
                    if !current
                        .as_ref()
                        .is_some_and(|p| p.owner == profile.owner && p.token.is_some())
                    {
                        paused.insert(sub.chat);
                        if profile.token.is_some()
                            && current
                                .is_some_and(|p| p.owner == profile.owner && p.token.is_none())
                        {
                            // Only on the transition, never to the channel.
                            let _ = self
                                .telegram
                                .send_html(sub.chat, crate::app::UNAUTHORIZED)
                                .await;
                            self.telegram.effects.check()?;
                        }
                        e.insert(None);
                        continue;
                    }
                    e.insert(snapshot);
                }
                let Some(items) = feedback.get(&sub.chat).and_then(Option::as_ref) else {
                    continue;
                };
                let messages = items.messages(now, sub.kind == "channel");
                self.store
                    .ingest_feedback(sub.chat, &sub.kind, &messages, now)?;
            }
        }
        let queue = self.store.outbox_except_paused(now, &paused)?;
        let mut grouped = std::collections::BTreeMap::new();
        let mut blocked = std::collections::BTreeSet::new();
        for item in queue {
            if self.telegram.effects.stop_notices() {
                return Ok(());
            }
            if item.kind == "games" && self.watcher.is_none() {
                continue;
            }
            if blocked.contains(&(item.chat, item.kind.clone())) {
                continue;
            }
            if item.kind == "games" && !item.exact {
                grouped
                    .entry(item.target)
                    .or_insert_with(Vec::new)
                    .push(item);
                continue;
            }
            if item.kind == "channel" && !self.can_post(item.chat, item.target).await {
                // Both permission loss and transient lookup failures can produce false here.
                // Keep state and retry instead of deleting the subscription or pending parts.
                self.store.retry(&item, now)?;
                blocked.insert((item.chat, item.kind.clone()));
                continue;
            }
            if self.telegram.effects.stop_notices() {
                return Ok(());
            }
            let sent = if item.exact {
                self.telegram.send_html(item.target, &item.text).await
            } else {
                self.telegram
                    .show(item.target, None, item.text.clone().into())
                    .await
            };
            if sent.is_ok() {
                self.store
                    .sent(&item)
                    .inspect_err(|_| self.telegram.effects.ambiguous())?;
            } else {
                self.telegram.effects.check()?;
                self.store.retry(&item, now)?;
                blocked.insert((item.chat, item.kind.clone()));
            }
        }
        for (chat, items) in grouped {
            if blocked.contains(&(chat, "games".to_owned())) {
                continue;
            }
            let timezone = self
                .store
                .profile(items[0].chat)
                .ok()
                .and_then(|p| p.timezone)
                .as_deref()
                .and_then(|tz| tz.parse().ok())
                .unwrap_or_else(view::timezone);
            for (content, chunk) in game_digest(&items, timezone) {
                if self.telegram.effects.stop_notices() {
                    return Ok(());
                }
                let sent = if content.encode_utf16().count() > 3900 {
                    self.telegram.show(chat, None, content.into()).await
                } else {
                    self.telegram.send_html(chat, &content).await
                };
                if sent.is_ok() {
                    for item in chunk {
                        self.store
                            .sent(item)
                            .inspect_err(|_| self.telegram.effects.ambiguous())?;
                    }
                } else {
                    self.telegram.effects.check()?;
                    for item in chunk {
                        self.store.retry(item, now)?;
                    }
                    break;
                }
            }
        }
        Ok(())
    }

    async fn feedback(&self, chat: i64, p: &Profile) -> Result<FeedbackSnapshot> {
        let token = p.token.as_deref().context("not connected")?;
        let owner = p.owner.as_deref().context("missing owner")?;
        let mut client = self.drova(token).bind(&self.store, chat, p)?;
        let sessions = client.session_page(owner, None, 1000).await?;
        let mut ids = std::collections::BTreeSet::new();
        if sessions.iter().any(|session| {
            session.merchant_id.as_deref() != Some(owner)
                || session.uuid.is_empty()
                || !ids.insert(session.uuid.as_str())
        }) {
            bail!("invalid feedback snapshot");
        }
        let has_reviews = sessions.iter().any(is_review);
        let stations = if has_reviews {
            client.stations(owner).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        let products = if has_reviews {
            Self::products(&mut client).await.unwrap_or_default()
        } else {
            Catalog::new()
        };
        let timezone = p
            .timezone
            .as_deref()
            .and_then(|tz| tz.parse().ok())
            .unwrap_or_else(view::timezone);
        Ok(FeedbackSnapshot {
            sessions,
            stations,
            products,
            timezone,
        })
    }
    fn game_event(row: &Value, sub: &Notice) -> Option<(String, String)> {
        let id = row["id"].as_str().filter(|s| game_id(s))?;
        let mode = sub.mode.as_str();
        let kind = row["kind"].as_str().unwrap_or("game");
        let related = row["related_games"].as_array();
        let provider = row["provider"].as_str().unwrap_or_default();
        let chosen = mode
            .strip_prefix("selected:")
            .map(|v| v.split(',').collect::<Vec<_>>())
            .unwrap_or_default();
        let eligible_ids = if kind == "game" {
            vec![id]
        } else {
            related
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect()
        };
        let policy = sub
            .game_policy
            .as_deref()
            .map(serde_json::from_str::<Value>)
            .transpose()
            .ok()?;
        let observed = if policy.is_some() {
            let time = chrono::DateTime::parse_from_rfc3339(row["observed_at"].as_str()?).ok()?;
            time.timestamp_millis() as f64 / 1000.0
        } else {
            0.0
        };
        if sub.suspended
            || policy.as_ref().is_some_and(|p| {
                p["suspended"] == true || observed <= p["enabled_since"].as_f64().unwrap_or(0.0)
            })
        {
            return None;
        }
        if !(mode == "all_supported" && !eligible_ids.is_empty()
            || mode == "all" && provider == "steam"
            || eligible_ids.iter().any(|i| {
                chosen.contains(i)
                    && policy.as_ref().is_none_or(|p| {
                        p["selected"][i]
                            .as_f64()
                            .is_some_and(|since| observed > since)
                    })
            }))
        {
            return None;
        }
        let stream = row["stream_id"].as_str().filter(|x| x.len() <= 40)?;
        let seq = row["seq"].as_u64()?;
        let name = html(&label(row["title"].as_str().unwrap_or(id), 95));
        let build = html(&label(
            row["version"]
                .as_str()
                .or(row["buildid"].as_str())
                .unwrap_or_default(),
            65,
        ));
        let body = GameDetails::from_event(row, id, provider, kind, seq).map_or_else(
            || format!("• {name}: {build}"),
            |event| event.rollback_html(),
        );
        Some((format!("{stream}:{seq}"), body))
    }
}

fn panel_provider_name(provider: &str) -> &str {
    match provider {
        "steam" => "Steam",
        "hoyo" => "HoYoverse",
        "wuwa" => "WuWa",
        "endfield" => "Endfield",
        "battlenet" => "Battle.net",
        "bsg" => "BSG",
        "epic" => "Epic Games",
        "wargaming" => "Wargaming",
        "lesta" => "Lesta",
        "nte" => "NTE",
        "public" => "Публичный источник",
        other => other,
    }
}

fn game_panel(
    feed: Option<&GameFeed>,
    subscription: Option<&Notice>,
    search: &str,
    requested_page: usize,
    now: DateTime<Utc>,
    timezone: chrono_tz::Tz,
    message: Option<&str>,
) -> View {
    const MODES: [(&str, &str); 4] = [
        ("off", "Выключено"),
        ("selected", "Выбранные игры"),
        ("all", "Все Steam-игры"),
        ("all_supported", "Все поддерживаемые игры"),
    ];
    let raw_mode = subscription.map(|s| s.mode.as_str()).unwrap_or("off");
    let mode = if raw_mode.starts_with("selected:") {
        "selected"
    } else {
        raw_mode
    };
    let selected = saved_game_selection(subscription).unwrap_or_default();
    let mode_label = MODES
        .iter()
        .find(|(key, _)| *key == mode)
        .map(|(_, label)| *label)
        .unwrap_or("Выключено");
    let mut lines = vec![
        "<b>Обновления игр и лаунчеров</b>".to_owned(),
        format!("Режим: {mode_label}"),
        "Часовая сводка · игры и связанные лаунчеры".into(),
        format!("Выбрано игр: {}", selected.len()),
    ];
    if subscription.is_some_and(|s| s.suspended) {
        lines.push("Рассылка приостановлена.".into());
    }
    if mode == "off" {
        lines.push("Отметьте игры и включите «Выбранные игры» или подпишитесь на все.".into());
    }
    if let Some(message) = message {
        lines.push(message.to_owned());
    }
    let stale = |timestamp: Option<&str>| {
        timestamp
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .is_none_or(|t| (now - t.with_timezone(&Utc)).num_seconds() > 900)
    };
    if let Some(feed) = feed {
        let steam = feed
            .games
            .iter()
            .filter(|g| g["provider"].as_str().unwrap_or("steam") == "steam");
        let total = steam.clone().count();
        let covered = steam
            .filter(|g| g["buildid"].as_str().is_some() && g["error_code"].is_null())
            .count();
        lines.push(format!("Данные Steam: {covered} из {total} игр"));
        for (name, status) in &feed.providers {
            lines.push(format!(
                "{}: {}/{} · без соответствия: {}{}{}",
                html(&label(panel_provider_name(name), 50)),
                status.covered,
                status.total,
                status.unmapped,
                if stale(status.checked_at.as_deref()) {
                    " · данные устарели"
                } else {
                    ""
                },
                if status.error_code.is_some() {
                    " · есть ошибки"
                } else {
                    ""
                },
            ));
        }
        for (name, timestamp) in [
            ("Каталог", feed.catalog_updated_at.as_deref()),
            ("Последний обход", feed.checked_at.as_deref()),
        ] {
            if let Some(time) = timestamp.and_then(|t| DateTime::parse_from_rfc3339(t).ok()) {
                lines.push(format!(
                    "{name}: {}",
                    time.with_timezone(&timezone).format("%Y-%m-%d %H:%M")
                ));
            }
        }
    }
    if feed.is_none_or(|f| stale(f.checked_at.as_deref())) {
        lines.push("Данные обновлений пока недоступны или устарели.".into());
    }
    if feed.is_some_and(|feed| feed.product_map(now).is_err()) {
        lines.push("Список игр станций пока недоступен. Выбрать игры вручную можно ниже.".into());
    }
    let search = label(search, 100);
    let query = search.to_lowercase();
    let stale_games = feed
        .map(|feed| {
            selected
                .iter()
                .filter(|id| {
                    !feed
                        .games
                        .iter()
                        .any(|g| g["id"].as_str() == Some(id.as_str()))
                })
                .map(|id| {
                    json!({"id": id, "title": id, "provider": id.split(':').next().unwrap_or(""),
                "stale_selection": true})
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut games = feed
        .into_iter()
        .flat_map(|f| &f.games)
        .chain(&stale_games)
        .filter_map(|g| {
            let id = g["id"].as_str().filter(|s| game_id(s))?;
            let title = g["title"].as_str()?;
            let key = title.to_lowercase();
            key.contains(&query).then_some((key, id, title, g))
        })
        .collect::<Vec<_>>();
    games.sort_by(|a, b| {
        (!selected.contains(a.1), &a.0, a.1).cmp(&(!selected.contains(b.1), &b.0, b.1))
    });
    let pages = games.len().div_ceil(10).max(1);
    let page = requested_page.min(pages - 1);
    if !search.is_empty() {
        lines.push(format!("Поиск: {}", html(&search)));
    }
    lines.push("Поиск: /game_updates название".into());
    if feed.is_some() {
        lines.push(format!("Страница {}/{}", page + 1, pages));
        if games.is_empty() {
            lines.push("Игры не найдены.".into());
        }
    }
    let mut rows = vec![];
    for (key, name) in MODES {
        if key == "off" || feed.is_some() {
            rows.push(vec![button(
                format!("{}{name}", if key == mode { "✓ " } else { "" }),
                format!("um|c={key}|p={page}"),
            )]);
        }
    }
    if feed.is_some_and(|feed| feed.product_map(now).is_ok()) {
        rows.push(vec![button(
            "Добавить игры моих станций в выбранные",
            format!("ub|p={page}"),
        )]);
    }
    for (_, id, title, game) in games.iter().skip(10 * page).take(10) {
        let on = selected.contains(*id);
        let provider = game["provider"].as_str().unwrap_or("steam");
        let mut suffix = format!(" · {}", label(panel_provider_name(provider), 18));
        if matches!(provider, "wargaming" | "lesta" | "nte") {
            suffix.push_str(" · экспериментально");
        }
        match game["coverage"].as_str() {
            _ if game["stale_selection"] == true => suffix.push_str(" · нет в каталоге"),
            Some("resources_only") => {
                suffix.push_str(" · только ресурсы");
                lines.push(format!(
                    "{}: Отслеживаются только ресурсы",
                    html(&label(title, 100))
                ));
            }
            Some("launcher_only") => {
                suffix.push_str(" · только BSG Launcher");
                lines.push(format!(
                    "{}: Отслеживается только BSG Launcher",
                    html(&label(title, 100))
                ));
            }
            _ if game["buildid"].as_str().is_none() || !game["error_code"].is_null() => {
                suffix.push_str(" · нет данных");
            }
            _ => {}
        }
        // View::keyboard bounds captions to 55 characters. Reserve space for
        // coverage/provider information rather than truncating those suffixes.
        let title = label(title, 53usize.saturating_sub(suffix.chars().count()));
        rows.push(vec![button(
            format!("{}{title}{suffix}", if on { "✓ " } else { "＋ " }),
            format!("{}|g={id}|p={page}", if on { "ur" } else { "ua" }),
        )]);
    }
    let mut nav = vec![];
    if page > 0 {
        nav.push(button("Назад", format!("up|p={}", page - 1)));
    }
    if page + 1 < pages {
        nav.push(button("Вперед", format!("up|p={}", page + 1)));
    }
    if !nav.is_empty() {
        rows.push(nav);
    }
    let refresh = if feed.is_some() { page } else { requested_page };
    rows.push(vec![button("Обновить", format!("up|p={refresh}"))]);
    View {
        text: lines.join("\n"),
        rows,
    }
}

struct GameDetails {
    id: String,
    title: String,
    provider: String,
    kind: String,
    version: String,
    url: Option<String>,
    observed: i64,
    seq: u64,
}
impl GameDetails {
    fn from_event(row: &Value, id: &str, provider: &str, kind: &str, seq: u64) -> Option<Self> {
        let observed = DateTime::parse_from_rfc3339(row["observed_at"].as_str()?)
            .ok()?
            .timestamp_millis();
        let raw_title = row["title"].as_str().unwrap_or(id);
        let mut title = label(raw_title, 160);
        if raw_title.chars().count() > 160 {
            title.push('…');
        }
        if !game_id(provider) || !matches!(kind, "game" | "launcher" | "resources") {
            return None;
        }
        let url = row["news_url"].as_str().and_then(Self::valid_url);
        Some(Self {
            id: id.into(),
            title,
            provider: label(provider, 40),
            kind: label(kind, 16),
            version: label(
                row["version"]
                    .as_str()
                    .or(row["buildid"].as_str())
                    .unwrap_or_default(),
                100,
            ),
            url,
            observed,
            seq,
        })
    }

    fn valid_url(raw: &str) -> Option<String> {
        if raw.len() > 512 {
            return None;
        }
        let url = Url::parse(raw).ok()?;
        (url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none())
        .then(|| url.to_string())
    }

    fn linked_title(&self) -> String {
        let title = html(&self.title);
        let link = self
            .url
            .as_deref()
            .map(|url| html(url).replace('"', "&quot;"))
            .filter(|url| url.encode_utf16().count() <= 700);
        link.map_or_else(
            || title.clone(),
            |url| format!("<a href=\"{url}\">{title}</a>"),
        )
    }

    // Keep an ordinary, readable Telegram HTML body on disk: the previous bot can still
    // deliver it after rollback. Only public watcher fields are stored, and the schema,
    // event key, scheduling and retries are unchanged.
    fn rollback_html(&self) -> String {
        let observed = DateTime::<Utc>::from_timestamp_millis(self.observed)
            .expect("validated watcher timestamp");
        format!(
            "• <b>{}</b> · <code>{}</code>\n<i>Обнаружено (UTC): {} · {} · {} · {}</i>",
            self.linked_title(),
            html(&self.version),
            observed.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            self.id,
            self.provider,
            self.kind,
        )
    }

    fn from_queued(body: &str, key: &str) -> Option<Self> {
        fn unescape(s: &str) -> String {
            s.replace("&quot;", "\"")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&")
        }
        if body.len() > 8192 {
            return None;
        }
        let (_, seq) = key.rsplit_once(':')?;
        let seq = seq.parse().ok()?;
        let (line, meta) = body
            .strip_prefix("• <b>")?
            .split_once("\n<i>Обнаружено (UTC): ")?;
        let (title, version) = line.strip_suffix("</code>")?.split_once("</b> · <code>")?;
        let (title, url) = if let Some(anchor) = title.strip_prefix("<a href=\"") {
            let (href, text) = anchor.strip_suffix("</a>")?.split_once("\">")?;
            (text, Some(Self::valid_url(&unescape(href))?))
        } else {
            (title, None)
        };
        let mut fields = meta.strip_suffix("</i>")?.split(" · ");
        let observed = DateTime::parse_from_rfc3339(fields.next()?)
            .ok()?
            .timestamp_millis();
        let id = fields.next().filter(|s| game_id(s))?.to_owned();
        let provider = fields.next().filter(|s| game_id(s))?.to_owned();
        let kind = fields
            .next()
            .filter(|s| matches!(*s, "game" | "launcher" | "resources"))?
            .to_owned();
        if fields.next().is_some() {
            return None;
        }
        let event = Self {
            id,
            title: unescape(title),
            provider,
            kind,
            version: unescape(version),
            url,
            observed,
            seq,
        };
        (event.title.chars().count() <= 161
            && event.version.chars().count() <= 100
            && event.rollback_html() == body)
            .then_some(event)
    }

    fn line(&self, time: chrono::DateTime<chrono_tz::Tz>, count: usize) -> String {
        let linked = self.linked_title();
        let mut line = format!("• {linked} — {}", time.format("%H:%M"));
        if self.provider != "steam" {
            let provider = match self.provider.as_str() {
                "hoyo" => "HoYoverse",
                "wuwa" => "WuWa",
                "endfield" => "Endfield",
                "battlenet" => "Battle.net",
                "bsg" => "BSG",
                "epic" => "Epic Games",
                "wargaming" => "Wargaming",
                "lesta" => "Lesta",
                "nte" => "NTE",
                "public" => "Публичный источник",
                other => other,
            };
            let kind = match self.kind.as_str() {
                "resources" => "Ресурсы",
                "launcher" => "Лаунчер",
                "game" if matches!(self.provider.as_str(), "wargaming" | "lesta") => "Дистрибутив",
                _ => "Игра",
            };
            let version = if self.version.is_empty() {
                "версия недоступна"
            } else {
                &self.version
            };
            line.push_str(&format!(
                " · {} · {kind} · {}",
                html(provider),
                html(version)
            ));
        }
        if matches!(self.provider.as_str(), "wargaming" | "lesta" | "nte") {
            line.push_str(" · экспериментально");
        }
        if count > 1 {
            line.push_str(&format!(" · обновлений: {count}"));
        }
        line
    }
}

fn game_digest(items: &[QueuedNotice], tz: chrono_tz::Tz) -> Vec<(String, Vec<&QueuedNotice>)> {
    use std::collections::BTreeMap;
    let mut groups = BTreeMap::<String, Vec<(GameDetails, &QueuedNotice)>>::new();
    let mut legacy = Vec::new();
    let mut span = None::<(i64, i64)>;
    let mut steam_only = true;
    for item in items {
        let event = GameDetails::from_queued(&item.text, &item.key);
        if let Some(event) = event {
            let at = event.observed;
            span = Some(span.map_or((at, at), |(lo, hi)| (at.min(lo), at.max(hi))));
            steam_only &= event.provider == "steam";
            groups
                .entry(event.id.clone())
                .or_default()
                .push((event, item));
        } else {
            legacy.push(item);
        }
    }
    let mut parts = Vec::new();
    let mut old_message = "Обновления игр:".to_owned();
    let mut old_items = Vec::new();
    for item in legacy {
        if !old_items.is_empty()
            && (old_items.len() == 10
                || old_message.encode_utf16().count() + item.text.encode_utf16().count() + 1 > 3900)
        {
            parts.push((
                std::mem::replace(&mut old_message, "Обновления игр:".to_owned()),
                std::mem::take(&mut old_items),
            ));
        }
        old_message.push('\n');
        old_message.push_str(&item.text);
        old_items.push(item);
    }
    if !old_items.is_empty() {
        parts.push((old_message, old_items));
    }
    let Some((start, end)) = span else {
        return parts;
    };
    let local = |ms| {
        DateTime::<Utc>::from_timestamp_millis(ms)
            .unwrap()
            .with_timezone(&tz)
    };
    let (start, end) = (local(start), local(end));
    let end_format = if start.date_naive() == end.date_naive() {
        "%H:%M"
    } else {
        "%Y-%m-%d %H:%M"
    };
    let heading = if steam_only {
        "Обновления игр в Steam"
    } else {
        "Обновления игр и лаунчеров"
    };
    let header = format!(
        "<b>{heading}</b>\nОбнаружены: {}–{}\n\n",
        start.format("%Y-%m-%d %H:%M"),
        end.format(end_format)
    );
    let mut rows: Vec<_> = groups
        .into_values()
        .map(|updates| {
            let latest = &updates
                .iter()
                .max_by_key(|(e, _)| (e.observed, e.seq))
                .unwrap()
                .0;
            (
                latest.title.to_lowercase(),
                latest.id.clone(),
                latest.line(local(latest.observed), updates.len()),
                updates.iter().map(|(_, item)| *item).collect::<Vec<_>>(),
            )
        })
        .collect();
    rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let mut message = header.clone();
    let mut included = Vec::new();
    for (_, _, line, pending) in rows {
        if !included.is_empty()
            && message.encode_utf16().count() + line.encode_utf16().count() + 1 > 3900
        {
            parts.push((message.trim_end().to_owned(), std::mem::take(&mut included)));
            message = header.clone();
        }
        message.push_str(&line);
        message.push('\n');
        included.extend(pending);
    }
    if !included.is_empty() {
        parts.push((message.trim_end().to_owned(), included));
    }
    parts
}

struct FeedbackSnapshot {
    sessions: Vec<Session>,
    stations: Vec<Station>,
    products: Catalog,
    timezone: chrono_tz::Tz,
}

pub(crate) fn feedback_example(channel: bool) -> String {
    let finish = 1767297600000i64;
    let session = Session {
        uuid: "demo".into(),
        server_id: "demo".into(),
        merchant_id: Some("demo".into()),
        product_id: Some("demo".into()),
        client_id: Some("demo-123456".into()),
        creator_ip: None,
        created_on: finish - 3600000,
        finished_on: Some(finish),
        billing_type: Some("subscription".into()),
        status: Some("finished".into()),
        score_text: Some("Спасибо за игру!".into()),
        score: Some(3),
    };
    let snapshot = FeedbackSnapshot {
        sessions: vec![session.clone()],
        stations: vec![Station {
            uuid: "demo".into(),
            name: "Станция 1".into(),
            status: "BUSY".into(),
            published: Some(true),
            allow_desktop: None,
            disable_updates: None,
            city_name: None,
            latitude: None,
            longitude: None,
            groups_list: vec![],
        }],
        products: Catalog::from([("demo".into(), "Игра".into())]),
        timezone: chrono_tz::Asia::Yekaterinburg,
    };
    format!(
        "<b>Демонстрационный пример · вымышленные данные</b>\n\n{}",
        snapshot.render(&session, finish, channel).join("\n")
    )
}

fn is_review(session: &Session) -> bool {
    session.finished_on.is_some()
        && (session.score.is_some()
            || session
                .score_text
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty()))
}

impl FeedbackSnapshot {
    fn messages(&self, now: i64, channel: bool) -> Vec<(String, Vec<String>)> {
        let mut reviews = self
            .sessions
            .iter()
            .filter(|s| is_review(s))
            .collect::<Vec<_>>();
        reviews.sort_by_key(|s| s.created_on);
        reviews
            .into_iter()
            .map(|session| {
                (
                    session.uuid.clone(),
                    self.render(session, now.saturating_mul(1000), channel),
                )
            })
            .collect()
    }

    fn render(&self, session: &Session, now: i64, channel: bool) -> Vec<String> {
        let station = self
            .stations
            .iter()
            .find(|x| x.uuid == session.server_id)
            .map(|x| x.name.as_str())
            .unwrap_or("Станция неизвестна");
        let game = session
            .product_id
            .as_ref()
            .and_then(|id| self.products.get(id))
            .map(String::as_str)
            .unwrap_or("Неизвестная игра");
        let station = html(&label(station, 160));
        let game = html(&label(game, 160));
        let url_id = url::form_urlencoded::byte_serialize(session.server_id.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        let finish = session.finished_on.unwrap_or(now);
        let when = |millis| {
            DateTime::<Utc>::from_timestamp_millis(millis)
                .map(|time| {
                    time.with_timezone(&self.timezone)
                        .format("%d.%m %H:%M")
                        .to_string()
                })
                .unwrap_or_else(|| "—".into())
        };
        let client_id = session.client_id.as_deref().filter(|id| !id.is_empty());
        let client = client_id
            .map(|id| {
                let tail = id.chars().rev().take(6).collect::<Vec<_>>();
                format!("…{}", tail.iter().rev().collect::<String>())
            })
            .unwrap_or_else(|| "неизвестен".into());
        let billing = match session.billing_type.as_deref() {
            Some("subscription") => "подписка",
            Some("prepaid") => "предоплата",
            Some("trial") => "пробная",
            _ => "тип оплаты неизвестен",
        };
        let stars = session
            .score
            .filter(|n| (1..=5).contains(n))
            .map(|n| format!("{}{}", "⭐".repeat(n as usize), "☆".repeat(5 - n as usize)))
            .unwrap_or_else(|| "Оценка не указана".into());
        let prefix = format!(
            "<b>Новый отзыв</b>\n\n<b><a href=\"https://drova.io/stations/{url_id}\">{station}</a></b>\n{game} · клиент <code>{}</code>\n{} → {}\n{} · {billing}\n{stars}\nКомментарий:\n",
            html(&client),
            when(session.created_on),
            when(finish),
            hours(finish.saturating_sub(session.created_on).max(0) / 1000)
        );
        let suffix = if let Some(client) = client_id {
            let start = now.saturating_sub(30 * 86_400_000);
            let (total, station) = self
                .sessions
                .iter()
                .filter(|item| item.client_id.as_deref() == Some(client))
                .fold((0_i64, 0_i64), |(total, station), item| {
                    let overlap = item
                        .finished_on
                        .unwrap_or(now)
                        .min(now)
                        .saturating_sub(item.created_on.max(start))
                        .max(0);
                    (
                        total.saturating_add(overlap),
                        station.saturating_add(if item.server_id == session.server_id {
                            overlap
                        } else {
                            0
                        }),
                    )
                });
            let incomplete = self.sessions.len() >= 1000
                && self
                    .sessions
                    .iter()
                    .map(|s| s.created_on)
                    .min()
                    .is_some_and(|earliest| earliest > start);
            let qualifier = if incomplete { "не менее " } else { "" };
            let pronoun = if channel { "наши" } else { "ваши" };
            format!(
                "\n\n<b>Этот клиент за последние 30 дней</b>\nВсе {pronoun} станции: {qualifier}{}\nЭта станция: {qualifier}{}",
                hours(total / 1000),
                hours(station / 1000)
            )
        } else {
            "\n\nСтатистика клиента недоступна.".into()
        };
        let comment = session
            .score_text
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Комментарий не оставлен");
        split_review(&prefix, comment, &suffix)
    }
}

fn hours(seconds: i64) -> String {
    format!("{} ч {:02} мин", seconds / 3600, seconds / 60 % 60)
}

fn split_review(prefix: &str, comment: &str, suffix: &str) -> Vec<String> {
    const CONTINUED: &str = "<b>Отзыв · продолжение</b>\n";
    const LIMIT: usize = 3500;
    let mut budget =
        LIMIT.saturating_sub(prefix.encode_utf16().count() + suffix.encode_utf16().count());
    let mut parts = Vec::new();
    let mut body = String::new();
    let mut len = 0;
    for ch in comment.chars() {
        let escaped = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            _ => "",
        };
        let units = if escaped.is_empty() {
            ch.len_utf16()
        } else {
            escaped.len()
        };
        if len + units > budget {
            parts.push(if parts.is_empty() {
                format!("{prefix}{body}{suffix}")
            } else {
                format!("{CONTINUED}{body}")
            });
            body.clear();
            len = 0;
            budget = LIMIT - CONTINUED.encode_utf16().count();
        }
        if escaped.is_empty() {
            body.push(ch);
        } else {
            body.push_str(escaped);
        }
        len += units;
    }
    parts.push(if parts.is_empty() {
        format!("{prefix}{body}{suffix}")
    } else {
        format!("{CONTINUED}{body}")
    });
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game_notice(mode: &str) -> Notice {
        Notice {
            chat: 5,
            kind: "games".into(),
            target: 5,
            mode: mode.into(),
            cursor: None,
            initialized: true,
            revision: None,
            suspended: false,
            game_policy: None,
        }
    }

    fn public_events() -> [Value; 2] {
        let stream = "00000000-0000-0000-0000-000000000001";
        [
            json!({
                "stream_id": stream, "seq": 1, "observed_at": "1970-01-01T00:00:20Z",
                "provider": "public", "id": "public:alpha", "kind": "game",
                "title": "Alpha", "version": "2", "linked_objects": ["public:hub"]
            }),
            json!({
                "stream_id": stream, "seq": 2, "observed_at": "1970-01-01T00:00:20Z",
                "provider": "public", "id": "public:hub", "kind": "launcher",
                "title": "Hub & Co", "version": "3", "related_games": ["public:alpha", "public:beta"]
            }),
        ]
    }

    #[test]
    fn newly_added_games_do_not_accept_earlier_observations() -> Result<()> {
        use drova_telegram_rust::store::Store;
        let dir = tempfile::tempdir()?;
        let db = Store::open(
            &dir.path().join("store.sqlite3"),
            &fernet::Fernet::generate_key(),
        )?;
        db.connect(5, "owner", "fixture")?;
        db.set_game_mode(5, "selected", 10.0)?;
        db.edit_game_selection(
            5,
            &["public:alpha".into()].into_iter().collect(),
            true,
            12.0,
            &[],
        )?;
        db.edit_game_selection(
            5,
            &["public:beta".into()].into_iter().collect(),
            true,
            30.0,
            &[],
        )?;
        let mut game = json!({"stream_id":"fixture","seq":1,"id":"public:beta",
            "kind":"game","provider":"public","title":"Fixture","version":"2",
            "observed_at":"1970-01-01T00:00:20Z"});
        let mut launcher = json!({"stream_id":"fixture","seq":2,"id":"public:hub",
            "kind":"launcher","provider":"public","title":"Fixture","version":"2",
            "related_games":["public:alpha","public:beta"],"observed_at":"1970-01-01T00:00:20Z"});
        let sub = db.notice(5, "games")?.unwrap();
        assert!(App::game_event(&game, &sub).is_none());
        assert!(App::game_event(&launcher, &sub).is_some());
        db.edit_game_selection(
            5,
            &["public:alpha".into()].into_iter().collect(),
            false,
            31.0,
            &[],
        )?;
        let sub = db.notice(5, "games")?.unwrap();
        assert!(App::game_event(&launcher, &sub).is_none());
        game["observed_at"] = json!("1970-01-01T00:00:31Z");
        launcher["observed_at"] = game["observed_at"].clone();
        assert!(App::game_event(&game, &sub).is_some());
        assert!(App::game_event(&launcher, &sub).is_some());
        Ok(())
    }

    #[test]
    fn stored_game_body_round_trips_escaped_text_and_rejects_malformed_metadata() {
        let title = "Fixture </b> &lt; & \" Ω";
        let version = "3 </code> &quot;";
        let details = GameDetails::from_event(
            &json!({"title":title,"version":version,"observed_at":"2026-01-02T00:00:00Z",
                    "news_url":"https://example.invalid/?x=1&y=2"}),
            "hoyo:example",
            "hoyo",
            "game",
            7,
        )
        .unwrap();
        let body = details.rollback_html();
        assert!(body.contains("&lt;/b&gt; &amp;lt; &amp; \" Ω"));
        assert!(body.contains("x=1&amp;y=2"));
        let decoded = GameDetails::from_queued(&body, "fixture:7").unwrap();
        assert_eq!(
            (
                decoded.title.as_str(),
                decoded.version.as_str(),
                decoded.seq
            ),
            (title, version, 7)
        );
        assert_eq!(decoded.rollback_html(), body);
        assert!(
            GameDetails::from_queued(&body.replace("hoyo:example", "bad object"), "fixture:7")
                .is_none()
        );
        assert!(
            GameDetails::from_queued(&body.replace("https:", "javascript:"), "fixture:7").is_none()
        );
        assert!(GameDetails::from_queued("• Old: 42", "fixture:7").is_none());
    }

    #[test]
    fn game_digest_preserves_legacy_rows_and_groups_updates_after_restart() -> Result<()> {
        use drova_telegram_rust::store::Store;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notices.sqlite3");
        let key = fernet::Fernet::generate_key();
        let db = Store::open(&path, &key)?;
        db.connect(5, "owner", "fixture")?;
        db.set_notice(5, "games", 5, "all_supported")?;
        db.ingest(5, "games", &[], None, 1)?;
        db.ingest(
            5,
            "games",
            &[("old:1".into(), "• Legacy: 1".into())],
            None,
            1,
        )?;
        drop(db);
        let db = Store::open(&path, &key)?;
        let sub = db.notice(5, "games")?.unwrap();
        let mk = |seq: u64, time: &str, version: &str| {
            json!({
                "stream_id":"test", "seq":seq, "observed_at":time, "id":"hoyo:test",
                "provider":"hoyo", "kind":"game", "title":"Test & Co", "version":version,
                "news_url":"https://example.invalid/news?a=1&b=2"
            })
        };
        let rows: Vec<_> = [
            mk(2, "2026-12-15T18:59:00Z", "1.0"),
            mk(3, "2026-12-15T19:01:00Z", "2.0"),
        ]
        .iter()
        .filter_map(|row| App::game_event(row, &sub))
        .collect();
        assert_eq!(rows.len(), 2);
        db.ingest_page(5, "games", &rows, None, 1, true)?;
        drop(db);
        // The previous reader can consume the new row as ordinary Telegram HTML.
        let old = rusqlite::Connection::open(&path)?;
        let rollback: String = old.query_row(
            "SELECT body FROM notice_events WHERE event_key='test:3'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            rollback,
            "• <b><a href=\"https://example.invalid/news?a=1&amp;b=2\">Test &amp; Co</a></b> · <code>2.0</code>\n<i>Обнаружено (UTC): 2026-12-15T19:01:00.000Z · hoyo:test · hoyo · game</i>"
        );
        let old_schema: i64 = old.query_row(
            "SELECT count(*) FROM pragma_table_info('notice_events')",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(old_schema, 7);

        drop(old);
        let db = Store::open(&path, &key)?;
        let pending = db.outbox(1)?;
        let parts = game_digest(&pending, chrono_tz::Asia::Yekaterinburg);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].0, "Обновления игр:\n• Legacy: 1");
        assert_eq!(parts[1].1.len(), 2);
        assert_eq!(
            parts[1].0,
            "<b>Обновления игр и лаунчеров</b>\nОбнаружены: 2026-12-15 23:59–2026-12-16 00:01\n\n• <a href=\"https://example.invalid/news?a=1&amp;b=2\">Test &amp; Co</a> — 00:01 · HoYoverse · Игра · 2.0 · обновлений: 2"
        );
        for (_, group) in parts {
            for item in group {
                db.sent(item)?;
            }
        }
        assert!(db.outbox(1)?.is_empty());
        Ok(())
    }

    #[test]
    fn game_digest_paginates_before_the_utf16_limit() -> Result<()> {
        use drova_telegram_rust::store::Store;
        let dir = tempfile::tempdir()?;
        let db = Store::open(
            &dir.path().join("notices.sqlite3"),
            &fernet::Fernet::generate_key(),
        )?;
        db.connect(5, "owner", "fixture")?;
        db.set_notice(5, "games", 5, "all_supported")?;
        db.ingest(5, "games", &[], None, 1)?;
        let sub = db.notice(5, "games")?.unwrap();
        let rows: Vec<_> = (1..=25).filter_map(|seq| App::game_event(&json!({
            "stream_id":"test", "seq":seq, "observed_at":"2026-12-15T00:00:00Z",
            "id":format!("nte:object{seq}"), "related_games":["nte:example"],
            "provider":"nte", "kind":if seq == 1 { "launcher" } else { "resources" },
            "title":format!("{seq}: {}", "😀&".repeat(90)), "version":"1.0", "news_url":"javascript:bad"
        }), &sub)).collect();
        db.ingest_page(5, "games", &rows, None, 1, true)?;
        let pending = db.outbox(1)?;
        let parts = game_digest(&pending, chrono_tz::UTC);
        assert!(parts.len() > 1);
        assert_eq!(parts.iter().map(|(_, rows)| rows.len()).sum::<usize>(), 25);
        assert!(
            parts
                .iter()
                .all(|(text, _)| text.encode_utf16().count() <= 3900
                    && text.starts_with("<b>Обновления игр и лаунчеров</b>")
                    && !text.contains("javascript:"))
        );
        assert!(
            parts
                .iter()
                .any(|(text, _)| text.contains("NTE · Лаунчер · 1.0 · экспериментально"))
        );
        assert!(
            parts
                .iter()
                .any(|(text, _)| text.contains("NTE · Ресурсы · 1.0 · экспериментально"))
        );
        Ok(())
    }

    #[test]
    fn public_registry_events_respect_modes_and_launcher_links() {
        let [game, mut launcher] = public_events();
        for (mode, direct, linked) in [
            ("off", false, false),
            ("all", false, false),
            ("all_supported", true, true),
            ("selected:public:alpha", true, true),
            ("selected:public:beta", false, true),
            ("selected:public:other", false, false),
            ("selected:steam:42", false, false),
        ] {
            let mut sub = game_notice(mode);
            assert_eq!(App::game_event(&game, &sub).is_some(), direct, "{mode}");
            assert_eq!(App::game_event(&launcher, &sub).is_some(), linked, "{mode}");
            sub.suspended = true;
            assert!(App::game_event(&game, &sub).is_none());
            assert!(App::game_event(&launcher, &sub).is_none());
        }
        launcher["related_games"] = json!([]);
        assert!(App::game_event(&launcher, &game_notice("all_supported")).is_none());
    }

    #[test]
    fn public_registry_launcher_requires_an_active_selection_at_observation() {
        let [game, launcher] = public_events();
        let mut sub = game_notice("selected:public:alpha,public:beta");
        let mut policy = json!({
            "enabled_since": 10, "selected": {"public:alpha": 20, "public:beta": 21}
        });
        sub.game_policy = Some(policy.to_string());
        assert!(App::game_event(&game, &sub).is_none());
        assert!(App::game_event(&launcher, &sub).is_none());
        policy["selected"]["public:beta"] = json!(19);
        sub.game_policy = Some(policy.to_string());
        assert!(App::game_event(&game, &sub).is_none());
        assert!(App::game_event(&launcher, &sub).is_some());
        policy["enabled_since"] = json!(20);
        sub.game_policy = Some(policy.to_string());
        assert!(App::game_event(&launcher, &sub).is_none());
    }

    #[test]
    fn public_registry_shared_launcher_is_queued_once_across_restart() -> Result<()> {
        use drova_telegram_rust::store::Store;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notices.sqlite3");
        let key = fernet::Fernet::generate_key();
        let db = Store::open(&path, &key)?;
        db.connect(5, "owner", "fixture")?;
        db.set_notice(5, "games", 5, "selected:public:alpha,public:beta")?;
        let sub = db.notice(5, "games")?.unwrap();
        let rows = public_events()
            .iter()
            .filter_map(|row| App::game_event(row, &sub))
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        let cursor = "00000000-0000-0000-0000-000000000001:2";
        db.ingest_page(5, "games", &rows[..1], Some(&rows[0].0), 10, true)?;
        assert!(db.outbox(10)?.is_empty());
        db.ingest_page(5, "games", &rows, Some(cursor), 20, true)?;
        drop(db);

        let db = Store::open(&path, &key)?;
        assert_eq!(
            db.notice(5, "games")?.unwrap().cursor.as_deref(),
            Some(cursor)
        );
        db.ingest_page(5, "games", &rows, Some(cursor), 20, true)?;
        let pending = db.outbox(20)?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].key, cursor);
        assert!(pending[0].text.contains("Hub &amp; Co"));
        db.sent(&pending[0])?;
        db.ingest_page(5, "games", &rows, Some(cursor), 20, true)?;
        assert!(db.outbox(20)?.is_empty());
        Ok(())
    }

    #[test]
    fn feedback_counts_only_overlap_separately_and_preserves_every_comment_character() {
        let now = DateTime::parse_from_rfc3339("2026-12-04T20:30:00Z")
            .unwrap()
            .timestamp_millis();
        let lower = now - 30 * 86_400_000;
        let comment = "<&Ω😀".repeat(900);
        let session = |uuid: &str, station: &str, start: i64, end: i64, account: &str| {
            serde_json::from_value::<Session>(json!({
                "uuid": uuid, "server_id": station, "created_on":start, "finished_on":end,
                "client_id": account
            }))
            .unwrap()
        };
        let mut review = session("review", "s1", now - 3_600_000, now, "client");
        review.score_text = Some(comment.clone());
        let refs = vec![
            session(
                "overlap",
                "s1",
                lower - 3_600_000,
                lower + 600_000,
                "client",
            ),
            session(
                "elsewhere",
                "s2",
                now - 1_200_000,
                now + 3_600_000,
                "client",
            ),
            session("unrelated", "s2", now - 3_600_000, now, "other"),
            review.clone(),
        ];
        let notice = FeedbackSnapshot {
            sessions: refs,
            stations: vec![],
            products: Catalog::new(),
            timezone: chrono_tz::Asia::Yekaterinburg,
        };
        let rendered = notice.render(&review, now, false);
        assert!(rendered.len() > 2);
        let first = &rendered[0];
        assert!(first.contains("Все ваши станции: 1 ч 30 мин\nЭта станция: 1 ч 10 мин"));
        assert!(first.contains("05.12 00:30 → 05.12 01:30"));
        let mut reassembled = String::new();
        reassembled.push_str(
            first
                .split_once("Комментарий:\n")
                .unwrap()
                .1
                .split_once("\n\n<b>Этот клиент")
                .unwrap()
                .0,
        );
        for part in &rendered[1..] {
            reassembled.push_str(part.split_once('\n').unwrap().1);
        }
        assert_eq!(
            reassembled,
            comment.replace('<', "&lt;").replace("&lt;&", "&lt;&amp;")
        );
        assert!(
            rendered
                .iter()
                .all(|text| text.encode_utf16().count() <= 3500)
        );
    }
}
