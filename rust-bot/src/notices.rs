use crate::app::App;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use drova_telegram_rust::{
    drova::Session,
    store::Notice,
    view::{self, View, button, html},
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
impl Watcher {
    pub fn from_env() -> Result<Option<Self>> {
        let enabled = std::env::var("GAME_UPDATES_ENABLED")
            .is_ok_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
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
    async fn games(&self) -> Result<Vec<Value>> {
        let r = self.get("/v2/games", &[]).await?;
        if !r.status().is_success() {
            bail!("watcher unavailable")
        }
        let value: Value = r
            .json()
            .await
            .map_err(|_| anyhow::anyhow!("invalid watcher catalog"))?;
        Ok(value["games"]
            .as_array()
            .context("missing watcher games")?
            .clone())
    }
    async fn events(&self, sub: &Notice) -> Result<(Vec<Value>, String, bool)> {
        let mut cursor = sub.cursor.clone();
        let mut items = vec![];
        let mut reset = false;
        for _ in 0..20 {
            let mut query = vec![("limit", "500")];
            if let Some(after) = cursor.as_deref() {
                query.push(("cursor", after));
            }
            let r = self.get("/v2/events", &query).await?;
            let status = r.status();
            if status == StatusCode::CONFLICT && !reset {
                let v: Value = r
                    .json()
                    .await
                    .map_err(|_| anyhow::anyhow!("invalid watcher cursor"))?;
                let next = v["next_cursor"]
                    .as_str()
                    .filter(|s| s.ends_with(":0") && s.len() <= 100)
                    .context("invalid watcher reset")?;
                cursor = Some(next.into());
                items.clear();
                reset = true;
                continue;
            }
            if !status.is_success() {
                bail!("watcher unavailable")
            }
            let page: FeedPage = r
                .json()
                .await
                .map_err(|_| anyhow::anyhow!("invalid watcher events"))?;
            if page.next_cursor.is_empty() || page.next_cursor.len() > 100 {
                bail!("invalid watcher cursor")
            }
            if sub.initialized && !reset {
                items.extend(page.events);
            }
            cursor = Some(page.next_cursor);
            if !page.has_more {
                return Ok((items, cursor.unwrap(), reset));
            }
        }
        bail!("watcher feed exceeded page limit")
    }
}
fn enabled(mode: Option<&Notice>) -> bool {
    mode.is_some_and(|s| s.mode != "off")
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
                let text = format!(
                    "Уведомления об отзывах\n\nПример: ⭐⭐⭐⭐☆\nХорошая сессия\n\nЛичка: {}.\nКанал: {}.\nПервые накопленные отзывы не отправляются.",
                    if personal_on {
                        "включено"
                    } else {
                        "выключено"
                    },
                    channel
                        .as_ref()
                        .map(|_| if channel_on {
                            "включено"
                        } else {
                            "выключено"
                        })
                        .unwrap_or("не подключён")
                );
                let mut rows = vec![vec![button(
                    if personal_on {
                        "Выключить в личке"
                    } else {
                        "Включить в личке"
                    },
                    if personal_on { "fm|m=0" } else { "fm|m=1" },
                )]];
                if channel.is_some() {
                    rows.push(vec![
                        button(
                            if channel_on {
                                "Выключить в канале"
                            } else {
                                "Включить в канале"
                            },
                            if channel_on { "fcm|m=0" } else { "fcm|m=1" },
                        ),
                        button("Отключить канал", "fcd"),
                    ]);
                } else {
                    rows.push(vec![button("Как подключить канал", "fc")]);
                }
                Ok(View {
                    text: if cmd == "feedback_channel" && args.is_empty() {
                        format!(
                            "{text}\n\nДобавьте бота администратором и отправьте /feedback_channel с ID канала."
                        )
                    } else {
                        text
                    },
                    rows,
                })
            }
            "game_updates" | "game_mode" | "game_add" | "game_remove" => {
                let Some(watcher) = self.watcher.as_ref() else {
                    return Ok("Уведомления об обновлениях игр выключены в конфигурации.".into());
                };
                let games = watcher.games().await?;
                let mut mode = self
                    .store
                    .notice(chat, "games")?
                    .map(|s| s.mode)
                    .unwrap_or_else(|| "off".into());
                match cmd {
                    "game_mode" if matches!(args, "off" | "all" | "all_supported") => {
                        self.store.set_notice(chat, "games", chat, args)?;
                        mode = args.to_owned();
                    }
                    "game_add" | "game_remove" if game_id(args) => {
                        if !games.iter().any(|g| g["id"] == args) {
                            return Ok("Игра не найдена в каталоге.".into());
                        }
                        let mut selected = mode
                            .strip_prefix("selected:")
                            .unwrap_or("")
                            .split(',')
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect::<std::collections::BTreeSet<_>>();
                        if cmd == "game_remove" {
                            selected.remove(args);
                        } else {
                            selected.insert(args.into());
                        }
                        if selected.len() > 200 {
                            return Ok("Лимит выбранных игр: 200.".into());
                        }
                        mode = if selected.is_empty() {
                            "off".into()
                        } else {
                            format!(
                                "selected:{}",
                                selected.into_iter().collect::<Vec<_>>().join(",")
                            )
                        };
                        self.store.set_notice(chat, "games", chat, &mode)?;
                    }
                    _ => {}
                }
                let term = if cmd == "game_updates" {
                    args.to_lowercase()
                } else {
                    String::new()
                };
                let visible = games
                    .iter()
                    .filter(|g| {
                        g["title"]
                            .as_str()
                            .is_some_and(|s| s.to_lowercase().contains(&term))
                    })
                    .collect::<Vec<_>>();
                let page = page.min(visible.len().saturating_sub(1) / 12);
                let mut rows = vec![vec![
                    button("Все Steam", "um|m=all"),
                    button("Все поддерживаемые", "um|m=all_supported"),
                    button("Выкл.", "um|m=off"),
                ]];
                for g in visible.iter().skip(12 * page).take(12) {
                    if let Some(id) = g["id"].as_str().filter(|id| game_id(id)) {
                        let on = mode
                            .strip_prefix("selected:")
                            .is_some_and(|v| v.split(',').any(|x| x == id));
                        rows.push(vec![button(
                            format!(
                                "{}{}",
                                if on { "✓ " } else { "+ " },
                                g["title"].as_str().unwrap_or(id)
                            ),
                            format!("{}|g={id}", if on { "ur" } else { "ua" }),
                        )]);
                    }
                }
                let mut nav = vec![];
                if page > 0 {
                    nav.push(button("Назад", format!("up|p={}", page - 1)));
                }
                if (page + 1) * 12 < visible.len() {
                    nav.push(button("Вперед", format!("up|p={}", page + 1)));
                }
                if !nav.is_empty() {
                    rows.push(nav);
                }
                Ok(View {
                    text: format!(
                        "Обновления игр\nРежим: {}",
                        match mode.as_str() {
                            "off" => "выключено",
                            "all" => "все Steam",
                            "all_supported" => "все поддерживаемые",
                            _ => "выбранные игры",
                        }
                    ),
                    rows,
                })
            }
            _ => Ok("Настройка недоступна.".into()),
        }
    }

    async fn can_post(&self, owner: i64, channel: i64) -> bool {
        let Some(bot_id) = self.bot_id else {
            return false;
        };
        let Ok(dest) = self
            .telegram
            .call("getChat", &json!({"chat_id":channel}))
            .await
        else {
            return false;
        };
        if dest["type"] != "channel" || dest["id"].as_i64() != Some(channel) {
            return false;
        }
        for user in [owner, bot_id] {
            let Ok(member) = self
                .telegram
                .call("getChatMember", &json!({"chat_id":channel,"user_id":user}))
                .await
            else {
                return false;
            };
            if member["status"] != "creator"
                && !(member["status"] == "administrator" && member["can_post_messages"] == true)
            {
                return false;
            }
        }
        true
    }

    pub async fn poll_notices(&self) -> Result<()> {
        let now = Utc::now().timestamp();
        let subscriptions = self.store.enabled_notices()?;
        let mut feedback = std::collections::BTreeMap::new();
        for sub in &subscriptions {
            if sub.kind == "games" {
                let Some(watch) = &self.watcher else { continue };
                let Ok((rows, next, reset)) = watch.events(sub).await else {
                    continue;
                };
                if reset {
                    self.store.rebase(sub.chat, &sub.kind, &next)?;
                }
                let rows = rows
                    .iter()
                    .filter_map(|row| Self::game_event(row, &sub.mode))
                    .collect::<Vec<_>>();
                let due = (now.div_euclid(3600) + 1) * 3600;
                self.store
                    .ingest(sub.chat, &sub.kind, &rows, Some(&next), due)?;
            } else {
                if let std::collections::btree_map::Entry::Vacant(e) = feedback.entry(sub.chat) {
                    e.insert(self.feedback(sub.chat).await.ok());
                }
                let Some(items) = feedback.get(&sub.chat).and_then(Option::as_ref) else {
                    continue;
                };
                self.store.ingest(sub.chat, &sub.kind, items, None, now)?;
            }
        }
        let queue = self.store.outbox(now)?;
        let mut grouped = std::collections::BTreeMap::new();
        for item in queue {
            if item.kind == "games" && self.watcher.is_some() {
                grouped
                    .entry(item.target)
                    .or_insert_with(Vec::new)
                    .push(item);
                continue;
            }
            if item.kind == "games" {
                continue;
            }
            if item.kind == "channel" && !self.can_post(item.chat, item.target).await {
                self.store
                    .set_notice(item.chat, "channel", item.target, "off")?;
                continue;
            }
            if self
                .telegram
                .show(item.target, None, item.text.clone().into())
                .await
                .is_ok()
            {
                self.store.sent(&item)?;
            }
        }
        for (chat, items) in grouped {
            for chunk in items.chunks(10) {
                let content = format!(
                    "Обновления игр:\n{}",
                    chunk
                        .iter()
                        .map(|i| i.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                );
                if self.telegram.show(chat, None, content.into()).await.is_ok() {
                    for item in chunk {
                        self.store.sent(item)?;
                    }
                }
            }
        }
        Ok(())
    }

    async fn feedback(&self, chat: i64) -> Result<Vec<(String, String)>> {
        let p = self.store.profile(chat)?;
        let token = p.token.as_deref().context("not connected")?;
        let owner = p.owner.as_deref().context("missing owner")?;
        let mut client = self.drova(token);
        let stations = client.stations(owner).await?;
        let list = client.session_page(owner, None, 1000).await?;
        self.save_renewed(chat, token, &client.token)?;
        let window = Utc::now().timestamp_millis() - 30 * 86_400_000;
        Ok(list.iter().filter_map(|s| {
            let text=s.score_text.as_deref().filter(|s|!s.trim().is_empty());
            let score=s.score.filter(|n|(1..=5).contains(n));
            if s.finished_on.is_none() || (text.is_none() && score.is_none()) || s.uuid.is_empty(){return None}
            let station=stations.iter().find(|x|x.uuid==s.server_id)?;
            let seconds=list.iter().filter(|other|Self::same_customer(s,other,window))
                .map(|r|view::duration(r,Utc::now().timestamp_millis())).sum::<i64>();
            let stars=score.map(|n|format!("{}{}","★".repeat(n as usize),"☆".repeat(5-n as usize))).unwrap_or_default();
            let station_name=html(&label(&station.name,120));
            let review=html(&label(text.unwrap_or_default(),600));
            Some((s.uuid.clone(),format!("<b>Отзыв</b> · {station_name}\n{stars}\n{review}\nВсе станции за 30 дней: не менее {} мин",seconds/60)))
        }).collect())
    }
    fn same_customer(a: &Session, b: &Session, window: i64) -> bool {
        a.client_id.is_some() && a.client_id == b.client_id && b.created_on >= window
    }
    fn game_event(row: &Value, mode: &str) -> Option<(String, String)> {
        let id = row["id"].as_str().filter(|s| game_id(s))?;
        let provider = row["provider"].as_str().unwrap_or_default();
        let chosen = mode
            .strip_prefix("selected:")
            .map(|v| v.split(',').collect::<Vec<_>>())
            .unwrap_or_default();
        if !(mode == "all_supported"
            || mode == "all" && provider == "steam"
            || chosen.contains(&id)
            || row["related_games"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|x| x.as_str().is_some_and(|i| chosen.contains(&i)))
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
        Some((format!("{stream}:{seq}"), format!("• {name}: {build}")))
    }
}
