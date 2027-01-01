use crate::{notices::Watcher, telegram::Telegram};
use anyhow::{Context, Result};
use drova_telegram_rust::{
    command,
    drova::{Drova, Station, id, needs_token},
    export,
    store::{Profile, Store},
    view::{self, Catalog, View, button, html},
};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use url::Url;

#[path = "account_view.rs"]
mod account_view;
#[path = "app_navigation.rs"]
mod navigation;

const COMMANDS: &[(&str, &str)] = &[
    ("sessions", "Последние сессии"),
    ("current", "Текущее состояние станций"),
    ("account_menu", "Меню аккаунта"),
    ("usage", "Статистика использования"),
    ("help", "Справка по командам"),
    ("start", "Подключение и состояние бота"),
    ("token", "Подключить Drova proxy token"),
    ("logout", "Удалить токен и настройки"),
    ("station", "Выбрать станцию"),
    ("station_all", "Выбрать все станции"),
    ("station_manage", "Меню управления станцией"),
    ("limit", "Настроить лимит сессий"),
    ("sessions_short", "Сессии дольше 5 минут"),
    ("account", "Баланс минут и выплаты"),
    ("disabled", "Проблемы с продуктами"),
    ("stations", "Станции и эндпоинты"),
    ("games", "Выбрать игру на станции"),
    ("desktop_on", "Включить полный доступ"),
    ("desktop_off", "Выключить полный доступ"),
    ("updates_on", "Включить обновления"),
    ("updates_off", "Выключить обновления"),
    ("server_source", "Исходник описания станции"),
    ("server_description", "Обновить описание станции"),
    ("promocode", "Выпустить prepaid-промокод"),
    ("promocodes", "Неактивированные промокоды"),
    ("export_sessions", "Сессии одним XLSX"),
    ("export_sessions_csv", "Сессии CSV по станциям"),
    ("export_products", "Матрица продуктов XLSX"),
    ("export_product_time", "Время по продуктам XLSX"),
    ("game_updates", "Обновления игр в Steam"),
    ("feedback_notifications", "Уведомления об отзывах"),
];

pub fn commands() -> Vec<Value> {
    COMMANDS
        .iter()
        .map(|(command, description)| json!({"command":command,"description":description}))
        .collect()
}
const EXPIRED: &str = "Подтверждение устарело. Сначала отправьте команду управления заново.";
const STALE: &str = "Состояние уже изменилось. Обновите команду управления.";
const MISSING: &str = "Команда не найдена. Используйте /help.";
pub(crate) const UNAUTHORIZED: &str = "Не удалось подтвердить доступ к Drova. Подключите аккаунт заново командой /token &lt;proxy_token&gt;.";

fn feedback_mode(values: &BTreeMap<&str, &str>) -> Option<&'static str> {
    match (values.get("c"), values.get("m")) {
        (Some(&"on"), None) | (None, Some(&"1")) => Some("on"),
        (Some(&"off"), None) | (None, Some(&"0")) => Some("off"),
        _ => None,
    }
}

pub struct App {
    pub(crate) store: Store,
    pub telegram: Telegram,
    http: Client,
    base: Url,
    username: String,
    pub(crate) bot_id: Option<i64>,
    pub(crate) watcher: Option<Watcher>,
    pub(crate) game_snapshot_budget: Duration,
    pending: HashMap<u64, Pending>,
    channel_drafts: HashMap<i64, ChannelDraft>,
    counter: u64,
    catalog: Catalog,
    nav: HashMap<(i64, i64), navigation::Frame>,
}
enum Operation {
    Flag {
        station: String,
        kind: &'static str,
        expected: bool,
    },
    Description {
        station: String,
        expected: String,
        name: String,
        text: String,
    },
    Promo {
        minutes: u32,
    },
    HideProductEverywhere {
        product: String,
        targets: Vec<String>,
    },
    Product {
        station: String,
        product: String,
        expected: bool,
    },
}
struct Pending {
    scoped: bool,
    chat: i64,
    owner: String,
    created: Instant,
    operation: Operation,
}
struct ChannelDraft {
    navigation_message: Option<i64>,
    started: Instant,
    request_id: i32,
    owner: String,
    base_revision: Option<String>,
    candidate: Option<i64>,
    nonce: String,
}
enum Out {
    Silent,
    Text(View),
    Files(Vec<(String, Vec<u8>)>),
}
impl From<View> for Out {
    fn from(v: View) -> Self {
        Self::Text(v)
    }
}
impl From<&str> for Out {
    fn from(v: &str) -> Self {
        Self::Text(v.into())
    }
}
impl From<String> for Out {
    fn from(v: String) -> Self {
        Self::Text(v.into())
    }
}

impl App {
    pub fn new(
        store: Store,
        telegram: Telegram,
        http: Client,
        base: Url,
        username: String,
        bot_id: Option<i64>,
        watcher: Option<Watcher>,
    ) -> Self {
        Self {
            store,
            telegram,
            http,
            base,
            username,
            bot_id,
            watcher,
            game_snapshot_budget: Duration::from_secs(30),
            pending: HashMap::new(),
            channel_drafts: HashMap::new(),
            counter: chrono::Utc::now().timestamp_micros() as u64,
            catalog: Catalog::new(),
            nav: HashMap::new(),
        }
    }
    pub async fn update(&mut self, update: &Value) -> Result<()> {
        if let Some(change) = update.get("my_chat_member") {
            if let Some(chat) = change["chat"]["id"].as_i64().filter(|id| *id < 0) {
                let member = &change["new_chat_member"];
                let status = member["status"].as_str();
                if change["chat"]["type"] == "channel"
                    && member["user"]["id"]
                        .as_i64()
                        .is_some_and(|id| Some(id) == self.bot_id)
                    && matches!(
                        status,
                        Some("administrator" | "member" | "restricted" | "left" | "kicked")
                    )
                    && !(status == Some("administrator") && member["can_post_messages"] == true)
                {
                    self.store.suspend_channel_target(chat)?;
                }
            }
            return Ok(());
        }
        let (message, callback) = if let Some(c) = update.get("callback_query") {
            (&c["message"], Some(c))
        } else {
            (&update["message"], None)
        };
        if message["chat"]["type"] != "private" {
            return Ok(());
        }
        let Some(chat) = message["chat"]["id"].as_i64() else {
            return Ok(());
        };
        let edit = callback.and_then(|_| message["message_id"].as_i64());
        self.channel_drafts
            .retain(|_, draft| draft.started.elapsed() < Duration::from_secs(600));
        let reply = if let Some(callback) = callback {
            if callback["from"]["id"].as_i64() != Some(chat) {
                return Ok(());
            }
            let data = callback["data"].as_str().unwrap_or_default();
            if data.starts_with(navigation::REFRESH_PREFIX) {
                return self
                    .refresh_navigation_callback(chat, message, callback, data)
                    .await;
            }
            if let Some(cid) = callback["id"].as_str() {
                let mut answer = json!({"callback_query_id":cid});
                if data.starts_with("nv|") && self.expired_navigation(chat, edit) {
                    answer["text"] = navigation::EXPIRED_MENU.into();
                }
                let _ = self.telegram.call("answerCallbackQuery", &answer).await;
            }
            if data.starts_with("nv|") {
                return self.navigation_callback(chat, edit, data).await;
            }
            if edit.is_some_and(|id| self.nav.contains_key(&(chat, id))) {
                return Ok(());
            }
            self.handle_callback(chat, data, false, None).await
        } else {
            if message["from"]["id"].as_i64() != Some(chat) {
                return Ok(());
            }
            let channel_navigation = self
                .channel_drafts
                .get(&chat)
                .and_then(|draft| draft.navigation_message);
            if let Some(reply) = self.channel_input(chat, message).await? {
                if let Some(origin) = channel_navigation {
                    return self.channel_navigation_input(chat, origin, reply).await;
                }
                return self.deliver(chat, None, reply).await;
            }
            let Some(text) = message["text"].as_str() else {
                return Ok(());
            };
            match command(text, &self.username) {
                Some(("token", args)) => {
                    if let Some(mid) = message["message_id"].as_i64() {
                        let _ = self
                            .telegram
                            .call("deleteMessage", &json!({"chat_id":chat,"message_id":mid}))
                            .await;
                    }
                    self.handle(chat, "token", args, 0).await
                }
                Some((cmd, args)) if Self::navigation_entry(cmd, args) => {
                    return self.open_navigation(chat, cmd, args).await;
                }
                Some((cmd, args)) => self.handle(chat, cmd, args, 0).await,
                None if text.starts_with('/')
                    && text.split_whitespace().next().unwrap_or("").contains('@') =>
                {
                    return Ok(());
                }
                None => Ok("Я понимаю только команды. Используйте /help.".into()),
            }
        };
        let output = reply.unwrap_or_else(|err| Self::navigation_error(&err).into());
        self.deliver(chat, edit, output).await
    }

    async fn deliver(&self, chat: i64, edit: Option<i64>, output: Out) -> Result<()> {
        match output {
            Out::Silent => Ok(()),
            Out::Text(v) => self.telegram.show(chat, edit, v).await,
            Out::Files(files) => {
                for (name, bytes) in files {
                    self.telegram.document(chat, &name, bytes).await?;
                }
                Ok(())
            }
        }
    }
    async fn handle_callback(
        &mut self,
        chat: i64,
        data: &str,
        scoped: bool,
        game_search: Option<&str>,
    ) -> Result<Out> {
        if data.is_empty() || data.len() > 64 {
            return Ok(EXPIRED.into());
        }
        let mut iter = data.split('|');
        let act = iter.next().unwrap();
        let mut values = BTreeMap::new();
        for arg in iter {
            let Some((key, value)) = arg.split_once('=') else {
                return Ok(EXPIRED.into());
            };
            if values.insert(key, value).is_some() {
                return Ok(EXPIRED.into());
            }
        }
        let page = values
            .get("p")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or_default();
        let station = values.get("s").copied().unwrap_or_default();
        let (cmd, arg) = match act {
            "fm" => {
                let Some(mode) = feedback_mode(&values) else {
                    return Ok(EXPIRED.into());
                };
                ("feedback_personal_mode", mode)
            }
            "fc" | "fcr" => ("feedback_channel", ""),
            "fcb" if values.is_empty() => return self.begin_channel(chat).await,
            "fcc" => {
                if !scoped
                    && self
                        .channel_drafts
                        .get(&chat)
                        .is_some_and(|d| d.navigation_message.is_some())
                {
                    return Ok(STALE.into());
                }
                return self.confirm_channel(chat, values.get("d").copied()).await;
            }
            "fcx" => {
                if !scoped
                    && self
                        .channel_drafts
                        .get(&chat)
                        .is_some_and(|d| d.navigation_message.is_some())
                {
                    return Ok(STALE.into());
                }
                let Some(nonce) = values.get("d").copied() else {
                    return Ok(STALE.into());
                };
                if !self
                    .valid_channel_draft(chat)?
                    .is_some_and(|draft| draft.nonce == nonce)
                {
                    return Ok(STALE.into());
                }
                return self.cancel_channel(chat).await;
            }
            "fcm" | "fcd" => {
                let revision = values.get("d").copied().filter(|s| !s.is_empty());
                let current = self.store.notice(chat, "channel")?;
                if revision.is_none()
                    || current.as_ref().and_then(|c| c.revision.as_deref()) != revision
                {
                    return Ok(STALE.into());
                }
                if act == "fcd" {
                    ("feedback_disconnect", "")
                } else {
                    let Some(mode) = feedback_mode(&values) else {
                        return Ok(EXPIRED.into());
                    };
                    ("feedback_channel_mode", mode)
                }
            }
            "un" | "up" => ("game_updates", ""),
            "ub" => ("game_bulk", ""),
            "um" => match (values.get("c"), values.get("m")) {
                (Some(&mode), None) | (None, Some(&mode))
                    if matches!(mode, "off" | "all" | "all_supported" | "selected") =>
                {
                    ("game_mode", mode)
                }
                _ => return Ok(EXPIRED.into()),
            },
            "ua" | "ur" => {
                let Some(game) = values.get("g").copied().filter(|s| !s.is_empty()) else {
                    return Ok(EXPIRED.into());
                };
                if game.bytes().all(|c| c.is_ascii_digit()) {
                    let id = format!("steam:{game}");
                    return self
                        .handle(
                            chat,
                            if act == "ua" {
                                "game_add"
                            } else {
                                "game_remove"
                            },
                            &id,
                            page,
                        )
                        .await;
                }
                (
                    if act == "ua" {
                        "game_add"
                    } else {
                        "game_remove"
                    },
                    game,
                )
            }
            "sa" => ("station_all", ""),
            "ss" => ("select", station),
            "sp" => ("station", ""),
            "cr" | "co" => ("current", ""),
            "mp" => ("station_manage", ""),
            "ms" | "mn" => ("manage", station),
            "ab" => ("account", ""),
            "au" => ("usage", ""),
            "ap" => ("promocodes", ""),
            "am" => ("account_menu", ""),
            "mg" => ("games", ""),
            "mx" => ("server_source", ""),
            "gp" => ("games", ""),
            "gs" => ("game", values.get("g").copied().unwrap_or_default()),
            "gh" => ("game_hide", values.get("g").copied().unwrap_or_default()),
            "gw" => ("game_show", values.get("g").copied().unwrap_or_default()),
            "gt" | "ga" => (
                "game_hide_all",
                values.get("g").copied().unwrap_or_default(),
            ),
            "rp" | "rd" | "ru" => {
                if id(station).is_err()
                    || self.store.profile(chat)?.station.as_deref() != Some(station)
                {
                    return Ok(STALE.into());
                }
                let cmd = match act {
                    "rp" => "publish_choice",
                    "rd" => "desktop_choice",
                    _ => "updates_choice",
                };
                (cmd, values.get("e").copied().unwrap_or_default())
            }
            "ry" | "rn" => {
                let Some(seq) = values.get("d").and_then(|d| d.parse::<u64>().ok()) else {
                    return Ok(EXPIRED.into());
                };
                if !scoped && self.pending.get(&seq).is_some_and(|p| p.scoped) {
                    return Ok(EXPIRED.into());
                }
                return self.confirm(chat, seq, act == "ry").await;
            }
            _ => return Ok(EXPIRED.into()),
        };
        if let Some(search) = game_search
            && matches!(
                cmd,
                "game_updates" | "game_mode" | "game_add" | "game_remove" | "game_bulk"
            )
        {
            return Ok(self
                .game_notice_command(chat, cmd, arg, search, page)
                .await?
                .into());
        }
        self.handle(chat, cmd, arg, page).await
    }
    fn valid_channel_draft(&self, chat: i64) -> Result<Option<&ChannelDraft>> {
        let Some(draft) = self.channel_drafts.get(&chat) else {
            return Ok(None);
        };
        let profile = self.store.profile(chat)?;
        let revision = self
            .store
            .notice(chat, "channel")?
            .and_then(|notice| notice.revision);
        Ok((draft.started.elapsed() < Duration::from_secs(600)
            && draft.base_revision == revision
            && profile.token.is_some()
            && profile.owner.as_deref() == Some(draft.owner.as_str()))
        .then_some(draft))
    }

    async fn begin_channel(&mut self, chat: i64) -> Result<Out> {
        let profile = self.store.profile(chat)?;
        let Some(owner) = profile
            .owner
            .filter(|_| profile.token.is_some() && chat > 0)
        else {
            return Ok(view::NOT_CONNECTED.into());
        };
        let revision = self
            .store
            .notice(chat, "channel")?
            .and_then(|notice| notice.revision);
        self.counter = self.counter.wrapping_add(1);
        let request_id = (self.counter & i32::MAX as u64) as i32;
        let rights = json!({
            "is_anonymous": false, "can_manage_chat": true, "can_delete_messages": false,
            "can_manage_video_chats": false, "can_restrict_members": false,
            "can_promote_members": false, "can_change_info": false, "can_invite_users": false,
            "can_post_messages": true, "can_post_stories": false,
            "can_edit_stories": false, "can_delete_stories": false
        });
        self.telegram.call("sendMessage", &json!({
            "chat_id":chat, "parse_mode":"HTML",
            "text":"<b>Подключение канала отзывов</b>\n\nНажмите «Выбрать канал» или перешлите сообщение из канала. Боту потребуется право публикации. После выбора покажу предпросмотр; пока в канал ничего не отправляется.",
            "reply_markup": {"keyboard":[
                [{"text":"Выбрать канал","request_chat":{"request_id":request_id,"chat_is_channel":true,
                    "user_administrator_rights":rights,"bot_administrator_rights":rights,"request_title":true}}],
                [{"text":"Отмена"}]],"resize_keyboard":true,"one_time_keyboard":true}
        })).await?;
        self.channel_drafts.insert(
            chat,
            ChannelDraft {
                navigation_message: None,
                started: Instant::now(),
                request_id,
                owner,
                base_revision: revision,
                candidate: None,
                nonce: String::new(),
            },
        );
        Ok(Out::Silent)
    }

    async fn clear_channel_picker(&self, chat: i64) -> Result<()> {
        self.telegram
            .call(
                "sendMessage",
                &json!({
                    "chat_id": chat, "text": "Выбор канала завершён.",
                    "reply_markup": {"remove_keyboard":true}
                }),
            )
            .await?;
        Ok(())
    }

    async fn cancel_channel(&mut self, chat: i64) -> Result<Out> {
        self.channel_drafts.remove(&chat);
        let _ = self.clear_channel_picker(chat).await;
        Ok(self
            .notice_command(chat, "feedback_notifications", "", 0)
            .await?
            .into())
    }

    async fn channel_input(&mut self, chat: i64, message: &Value) -> Result<Option<Out>> {
        let shared = message.get("chat_shared");
        let forwarded = message
            .get("forward_origin")
            .filter(|origin| origin["type"] == "channel");
        if shared.is_none() && forwarded.is_none() {
            if !self.channel_drafts.contains_key(&chat) {
                return Ok(None);
            }
            if message["text"] == "Отмена" || message["text"] == "/cancel" {
                return Ok(Some(self.cancel_channel(chat).await?));
            }
            return Ok(None);
        }
        let Some(draft) = self.valid_channel_draft(chat)? else {
            return Ok(Some(STALE.into()));
        };
        let target = if let Some(shared) = shared {
            if shared["request_id"].as_i64() != Some(i64::from(draft.request_id)) {
                return Ok(Some(STALE.into()));
            }
            shared["chat_id"].as_i64()
        } else {
            forwarded.and_then(|origin| origin["chat"]["id"].as_i64())
        };
        let Some(target) = target.filter(|id| *id < 0) else {
            return Ok(Some(STALE.into()));
        };
        let Some(title) = self.checked_channel(chat, target).await else {
            return Ok(Some(
                "Не удалось проверить канал. Вы и бот должны иметь право публикации.".into(),
            ));
        };
        if !self.store.channel_available(chat, target)? {
            return Ok(Some(
                "Этот канал уже подключён к другому профилю мерчанта.".into(),
            ));
        }
        let draft = self
            .channel_drafts
            .get_mut(&chat)
            .context("missing channel draft")?;
        draft.candidate = Some(target);
        draft.nonce = fernet::Fernet::generate_key()[..16].to_owned();
        let nonce = draft.nonce.clone();
        let _ = self.clear_channel_picker(chat).await;
        let title = html(&title.chars().take(255).collect::<String>());
        Ok(Some(View {
            text: format!("<b>Подключение канала отзывов</b>\n{title}\n\n{}\n\nПосле включения будут публиковаться только новые отзывы.", crate::notices::feedback_example(true)),
            rows:vec![
                vec![button("Включить публикацию", format!("fcc|d={nonce}"))],
                vec![button("Выбрать другой", "fcb")],
                vec![button("Отмена", format!("fcx|d={nonce}"))],
            ],
        }.into()))
    }

    async fn confirm_channel(&mut self, chat: i64, nonce: Option<&str>) -> Result<Out> {
        let Some(target) = self
            .valid_channel_draft(chat)?
            .filter(|draft| nonce == Some(draft.nonce.as_str()) && !draft.nonce.is_empty())
            .and_then(|draft| draft.candidate)
        else {
            return Ok(STALE.into());
        };
        if self.checked_channel(chat, target).await.is_none() {
            return Ok(
                "Не удалось проверить канал. Вы и бот должны иметь право публикации.".into(),
            );
        }
        if !self
            .valid_channel_draft(chat)?
            .is_some_and(|draft| Some(draft.nonce.as_str()) == nonce)
        {
            return Ok(STALE.into());
        }
        if !self.store.channel_available(chat, target)? {
            return Ok("Этот канал уже подключён к другому профилю мерчанта.".into());
        }
        self.store.set_notice(chat, "channel", target, "all")?;
        self.channel_drafts.remove(&chat);
        Ok(self
            .notice_command(chat, "feedback_notifications", "", 0)
            .await?
            .into())
    }

    pub(crate) fn drova(&self, token: &str) -> Drova<'_> {
        Drova::new(&self.base, &self.http, token, self.telegram.effects.clone())
    }
    pub(crate) async fn products(client: &mut Drova<'_>) -> Result<Catalog> {
        const PAGE: usize = 500;
        const MAX_PRODUCTS: usize = 16_384;
        fn entry(p: &Value) -> Option<(String, String)> {
            Some((
                drova_telegram_rust::drova::product_id(p)?.to_owned(),
                p["title"].as_str().or(p["name"].as_str())?.to_owned(),
            ))
        }

        // Public offset pagination. No credentials; the overlap catches a shifted
        // or repeated page instead of returning a silently incomplete title map.
        tokio::time::timeout(Duration::from_secs(60), async {
            let mut rows: Vec<(String, String)> = Vec::new();
            loop {
                let offset = rows.len().saturating_sub(1).to_string();
                let products = client
                    .read(
                        "/product-manager/product/listfull2",
                        &[("limit", "500"), ("offset", &offset)],
                        false,
                    )
                    .await?;
                let page = products.as_array().context("invalid Drova catalog")?;
                anyhow::ensure!(page.len() <= PAGE, "oversized Drova catalog page");
                let short = page.len() < PAGE;
                if rows.is_empty() && short {
                    // Preserve existing handling of legacy small/empty responses.
                    return Ok(page.iter().filter_map(entry).collect());
                }
                let entries: Vec<_> = page
                    .iter()
                    .map(|p| entry(p).context("invalid Drova catalog entry"))
                    .collect::<Result<_>>()?;
                anyhow::ensure!(
                    entries
                        .iter()
                        .all(|(id, title)| !id.trim().is_empty() && !title.trim().is_empty())
                        && entries.windows(2).all(|pair| pair[0].0 < pair[1].0),
                    "invalid Drova catalog order"
                );
                let overlap = usize::from(!rows.is_empty());
                if overlap != 0 {
                    anyhow::ensure!(rows.last() == entries.first(), "shifted Drova catalog page");
                }
                anyhow::ensure!(
                    rows.len() + entries.len().saturating_sub(overlap) <= MAX_PRODUCTS,
                    "Drova catalog product limit exceeded"
                );
                rows.extend(entries.into_iter().skip(overlap));
                if short {
                    return Ok(rows.into_iter().collect());
                }
            }
        })
        .await
        .context("Drova catalog deadline exceeded")?
    }

    async fn handle(&mut self, chat: i64, cmd: &str, args: &str, page: usize) -> Result<Out> {
        if matches!(
            cmd,
            "feedback_notifications"
                | "feedback_channel"
                | "feedback_personal_mode"
                | "feedback_channel_mode"
                | "feedback_disconnect"
                | "game_updates"
                | "game_mode"
                | "game_add"
                | "game_remove"
                | "game_bulk"
        ) {
            return Ok(self.notice_command(chat, cmd, args, page).await?.into());
        }
        match cmd {
            "help" => {
                return Ok(format!(
                    "Команды:\n{}",
                    COMMANDS
                        .iter()
                        .map(|(c, d)| {
                            let suffix = match *c {
                                "token" => " &lt;token&gt;",
                                "limit" => " &lt;N&gt;",
                                "game_updates" => " [название]",
                                "promocode" => " &lt;minutes&gt;",
                                "server_description" => " &lt;text&gt;",
                                _ => "",
                            };
                            let desc = match *c {
                                "game_updates" => "Настройка сводок обновлений игр и лаунчеров",
                                "limit" => "Лимит сессий 1..100",
                                _ => d,
                            };
                            format!("/{c}{suffix} - {desc}")
                        })
                        .chain(std::iter::once("Совместимость: /station all, /sessions short, /export ..., /dump..., /game...".into()))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
                .into());
            }
            "logout" | "removeToken" => {
                self.store.logout(chat)?;
                self.pending.retain(|_, p| p.chat != chat);
                self.channel_drafts.remove(&chat);
                self.nav.retain(|&(owner_chat, _), _| owner_chat != chat);
                return Ok("Токен и настройки чата удалены.".into());
            }
            "limit" => {
                let Ok(limit) = args.parse::<u32>() else {
                    return Ok("Лимит должен быть числом от 1 до 100.".into());
                };
                if !(1..=100).contains(&limit) || limit.to_string() != args {
                    return Ok("Лимит должен быть числом от 1 до 100.".into());
                }
                self.store.limit(chat, limit)?;
                return Ok(format!("Лимит сессий: {limit}").into());
            }
            "token" => {
                if args.is_empty() {
                    return Ok(UNAUTHORIZED.into());
                }
                let previous = self.store.profile(chat)?;
                let mut client = self.drova(args);
                if previous.token.as_deref() == Some(args) {
                    // Re-entering the current token must also guard a lost renewal.
                    client = client.bind(&self.store, chat, &previous)?;
                }
                let owner = client.account().await?.uuid;
                let catalog = Self::products(&mut client).await?;
                let stations = client.stations(&owner).await?;
                self.store.connect(chat, &owner, &client.token)?;
                self.catalog = catalog;
                self.pending.retain(|_, p| p.chat != chat);
                self.channel_drafts.remove(&chat);
                self.nav.retain(|&(owner_chat, _), _| owner_chat != chat);
                let connected = self.store.profile(chat)?;
                return Ok(
                    view::start(&stations, connected.station.as_deref(), connected.limit).into(),
                );
            }
            _ => {}
        }
        let profile = self.store.profile(chat)?;
        let (Some(token), Some(owner)) = (profile.token.as_deref(), profile.owner.as_deref())
        else {
            return Ok(if cmd == "start" {
                view::START
            } else if COMMANDS.iter().any(|(c, _)| *c == cmd) {
                view::NOT_CONNECTED
            } else {
                MISSING
            }
            .into());
        };
        let mut client = self.drova(token).bind(&self.store, chat, &profile)?;
        let mut pending = None;
        let output = self
            .connected(
                chat,
                cmd,
                args,
                page,
                &profile,
                owner,
                &mut client,
                &mut pending,
            )
            .await;
        drop(client);
        if let Some((op, label)) = pending {
            return Ok(self.preview(chat, owner.to_string(), op, label).into());
        }
        output
    }
    async fn connected(
        &self,
        chat: i64,
        cmd: &str,
        args: &str,
        page: usize,
        profile: &Profile,
        owner: &str,
        client: &mut Drova<'_>,
        pending: &mut Option<(Operation, String)>,
    ) -> Result<Out> {
        if cmd == "account_menu" {
            return Ok(View {
                text: "Меню аккаунта".into(),
                rows: vec![
                    vec![button("Баланс и выплаты", "ab")],
                    vec![button("Статистика использования", "au")],
                    vec![button("Неактивированные промокоды", "ap")],
                ],
            }
            .into());
        }
        let timezone = profile
            .timezone
            .as_deref()
            .and_then(|tz| tz.parse().ok())
            .unwrap_or_else(view::timezone);
        // Merchant-only accounting reads do not depend on the station API.
        // Keep them in the bound authenticated client, which persists a verified
        // renewal before retrying and revokes rejected credentials.
        match cmd {
            "account" => {
                let owner = id(owner)?;
                let stats = client
                    .read(
                        &format!("/accounting/prepaid/prepaid_stats4merchant/{owner}"),
                        &[],
                        true,
                    )
                    .await?;
                let deals = client
                    .read("/accounting/tinkoff/prepaid/getOpenedDeals", &[], true)
                    .await?;
                let settlements = client
                    .read(
                        &format!("/accounting/prepaid/list4merchant/{owner}"),
                        &[],
                        true,
                    )
                    .await?;
                return Ok(account_view::billing(&stats, &deals, &settlements, timezone).into());
            }
            "promocodes" => {
                let data = client
                    .read(
                        "/accounting/prepaid/list_unused_promocodes/false",
                        &[],
                        true,
                    )
                    .await?;
                return Ok(account_view::unused_promocodes(&data, owner, timezone).into());
            }
            _ => {}
        }
        let stations = client.stations(owner).await?;
        let station = profile
            .station
            .as_deref()
            .and_then(|id| stations.iter().find(|s| s.uuid == id));
        if profile.station.is_some()
            && station.is_none()
            && !matches!(
                cmd,
                "start"
                    | "station"
                    | "station_all"
                    | "select"
                    | "station_manage"
                    | "manage"
                    | "disabled"
                    | "current"
                    | "stations"
                    | "usage"
                    | "promocode"
            )
        {
            return Ok(view::NO_STATION.into());
        }
        let selected = station.map(|s| s.uuid.as_str());
        let open = match cmd {
            "start" => view::start(&stations, selected, profile.limit).into(),
            "station" if args != "all" => view::picker(&stations, page, false, false).into(),
            "station" | "station_all" => {
                self.store.select(chat, None)?;
                "Выбраны все станции.".into()
            }
            "select" | "manage" => {
                let Some(st) = stations.iter().find(|s| s.uuid == args) else {
                    return Ok(view::NO_STATION.into());
                };
                self.store.select(chat, Some(&st.uuid))?;
                if cmd == "manage" {
                    self.management(st, client, owner, timezone).await?.into()
                } else {
                    format!("Станция выбрана: {}", html(&st.name)).into()
                }
            }
            "station_manage" => view::picker(&stations, page, true, false).into(),
            "current" => {
                let mut lines = Vec::new();
                // Like /sessions, a persisted profile may be used before /token
                // has populated the new process's in-memory product catalog.
                let fetched;
                let catalog = if self.catalog.is_empty() && !stations.is_empty() {
                    fetched = Self::products(client).await.unwrap_or_default();
                    &fetched
                } else {
                    &self.catalog
                };
                let render_row = view::current_row_renderer(
                    catalog,
                    timezone,
                    chrono::Utc::now().timestamp_millis(),
                );
                for (i, s) in stations.iter().enumerate() {
                    let line = match client.session_page(owner, Some(&s.uuid), 1).await {
                        Ok(list) => render_row(i + 1, s, list.first(), false),
                        Err(e) if needs_token(&e) => {
                            return Err(e);
                        }
                        Err(_) => render_row(i + 1, s, None, true),
                    };
                    lines.push(line);
                }
                View {
                    text: if lines.is_empty() {
                        "Станции не найдены.".into()
                    } else {
                        lines.join("\n")
                    },
                    rows: vec![
                        vec![button("Обновить", "cr")],
                        vec![button("Управление станциями", "mp|r=1")],
                    ],
                }
                .into()
            }
            "stations" | "stationsInfo" => {
                let mut out = Vec::new();
                for s in &stations {
                    let endpoints = client
                        .read(
                            &format!("/server-manager/serverendpoint/list/{}", s.uuid),
                            &[("server_id", &s.uuid), ("limit", "5")],
                            true,
                        )
                        .await?;
                    let entries = endpoints.as_array().context("invalid endpoints")?;
                    out.push(view::station_endpoints(s, entries));
                }
                if out.is_empty() {
                    "Станции не найдены.".into()
                } else {
                    out.join("\n\n").into()
                }
            }
            "usage" => {
                let data = client
                    .read("/accounting/statistics/myserverusageprepared", &[], true)
                    .await?;
                let fetched;
                let catalog = if self.catalog.is_empty() {
                    fetched = Self::products(client).await.unwrap_or_default();
                    &fetched
                } else {
                    &self.catalog
                };
                account_view::usage(&data, &stations, catalog).into()
            }
            "disabled" => {
                let mut lines = Vec::new();
                for st in &stations {
                    let values = client
                        .read(
                            &format!("/server-manager/serverproduct/list4edit2/{}", st.uuid),
                            &[("user_id", owner)],
                            true,
                        )
                        .await?;
                    let mut problems = values
                        .as_array()
                        .context("missing station products")?
                        .iter()
                        .filter_map(|row| {
                            let flags = Self::product_flags(row);
                            (!flags.is_empty()).then(|| (Self::product_name(row), flags))
                        })
                        .collect::<Vec<_>>();
                    problems.sort_by_key(|(name, _)| name.to_lowercase());
                    if !problems.is_empty() {
                        lines.push(format!(
                            "
{}",
                            html(&st.name)
                        ));
                        for (name, flags) in problems {
                            lines.push(format!("{}: {}", html(name), flags.join(", ")));
                        }
                    }
                }
                if lines.is_empty() {
                    "Проблемных продуктов нет.".into()
                } else {
                    lines
                        .join(
                            "
",
                        )
                        .trim()
                        .to_owned()
                        .into()
                }
            }
            "game_hide_all" => {
                let product = id(args)?;
                let targets =
                    Self::active_product_stations(client, owner, &stations, product).await?;
                if targets.is_empty() {
                    return Ok("Игра не включена ни на одной станции.".into());
                }
                let name = self
                    .catalog
                    .get(product)
                    .map(String::as_str)
                    .unwrap_or(product);
                let listed = stations
                    .iter()
                    .filter(|s| targets.contains(&s.uuid))
                    .map(|s| html(&s.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let text = format!(
                    "Скрыть {} на всех указанных станциях?\n{listed}",
                    html(name)
                );
                *pending = Some((
                    Operation::HideProductEverywhere {
                        product: product.into(),
                        targets,
                    },
                    text,
                ));
                "".into()
            }
            "games" | "game" | "game_hide" | "game_show" => {
                let Some(st) = station else {
                    return Ok(view::NO_SCOPE.into());
                };
                let path = format!("/server-manager/serverproduct/list4edit2/{}", st.uuid);
                if cmd == "game" {
                    let product = id(args)?;
                    let game = client.read(&format!("{path}/{product}"), &[], true).await?;
                    if Self::product_id(&game) != Some(product) {
                        return Ok("Игра не найдена.".into());
                    }
                    let mut rows = Vec::new();
                    if let Some(enabled) = Self::enabled(&game).filter(|_| product.len() <= 58) {
                        rows.push(vec![button(
                            if enabled {
                                "Скрыть на станции"
                            } else {
                                "Открыть на станции"
                            },
                            format!("{}|g={product}", if enabled { "gh" } else { "gw" }),
                        )]);
                    }
                    if product.len() <= 58 {
                        rows.push(vec![button(
                            "Скрыть на всех станциях",
                            format!("gt|g={product}"),
                        )]);
                    }
                    return Ok(View {
                        text: view::station_game_detail(
                            st,
                            product,
                            &game,
                            Self::product_name(&game),
                        ),
                        rows,
                    }
                    .into());
                }
                let items = client.read(&path, &[("user_id", owner)], true).await?;
                let games = items.as_array().context("invalid station products")?;
                if cmd == "game_hide" || cmd == "game_show" {
                    let product = id(args)?;
                    let actual = games.iter().find(|g| Self::product_id(g) == Some(product));
                    let Some(expected) = actual.and_then(Self::enabled) else {
                        return Ok("Игра не найдена или её состояние неизвестно.".into());
                    };
                    let desired = cmd == "game_show";
                    if expected == desired {
                        return Ok(STALE.into());
                    }
                    *pending = Some((
                        Operation::Product {
                            station: st.uuid.clone(),
                            product: product.into(),
                            expected,
                        },
                        format!(
                            "{} игру {} на станции {}?",
                            if desired {
                                "Показать"
                            } else {
                                "Скрыть"
                            },
                            html(product),
                            html(&st.name)
                        ),
                    ));
                    return Ok("".into());
                }
                let mut visible = games.iter().collect::<Vec<_>>();
                visible.sort_by_key(|game| Self::product_name(game).to_lowercase());
                let page = page.min(visible.len().saturating_sub(1) / 10);
                let mut rows = vec![];
                for g in visible.iter().skip(page * 10).take(10) {
                    if let Some(product) =
                        Self::product_id(g).filter(|p| p.len() <= 58 && id(p).is_ok())
                    {
                        rows.push(vec![button(
                            {
                                let flags = Self::product_flags(g);
                                let known = Self::enabled(g).is_some()
                                    && g["published"].as_bool().is_some()
                                    && g["available"].as_bool().is_some();
                                let marker = if !flags.is_empty() {
                                    "🚫"
                                } else if known {
                                    "✅"
                                } else {
                                    "ℹ️"
                                };
                                let suffix = if flags.is_empty() {
                                    String::new()
                                } else {
                                    format!(" · {}", flags.join(", "))
                                };
                                format!("{marker} {}{suffix}", Self::product_name(g))
                            },
                            format!("gs|g={product}"),
                        )]);
                    }
                }
                let mut nav = vec![];
                if page > 0 {
                    nav.push(button("Назад", format!("gp|p={}", page - 1)));
                }
                if (page + 1) * 10 < visible.len() {
                    nav.push(button("Вперед", format!("gp|p={}", page + 1)));
                }
                if !nav.is_empty() {
                    rows.push(nav);
                }
                View {
                    text: format!(
                        "Игры станции {} · стр. {}/{}\nВыберите игру:{}",
                        html(&st.name),
                        page + 1,
                        visible.len().div_ceil(10).max(1),
                        if visible.is_empty() {
                            "\nИгры не найдены."
                        } else {
                            ""
                        }
                    ),
                    rows,
                }
                .into()
            }
            "server_source" | "server_description" => {
                let Some(st) = station else {
                    return Ok(view::NO_SCOPE.into());
                };
                let result = client
                    .read(
                        &format!("/server-manager/servers/{}", st.uuid),
                        &[("user_id", owner)],
                        true,
                    )
                    .await?;
                let current = result["description"].as_str().unwrap_or_default();
                if cmd == "server_source" {
                    view::server_source(st, result["name"].as_str().unwrap_or(&st.name), current)
                        .into()
                } else {
                    if args.is_empty() || args.chars().count() > 1500 {
                        return Ok("Укажите новое описание (до 1500 символов): /server_description &lt;text&gt;.".into());
                    }
                    *pending = Some((
                        Operation::Description {
                            station: st.uuid.clone(),
                            expected: current.into(),
                            name: result["name"].as_str().unwrap_or(&st.name).into(),
                            text: args.into(),
                        },
                        format!(
                            "Новое описание для {}:\n<pre>{}</pre>",
                            html(&st.name),
                            html(args)
                        ),
                    ));
                    "".into()
                }
            }
            "promocode" => {
                let Ok(minutes) = args.parse::<u32>() else {
                    return Ok("Укажите количество минут целым числом больше 0.".into());
                };
                if minutes == 0 || minutes.checked_mul(60_000).is_none() {
                    return Ok("Укажите количество минут целым числом больше 0.".into());
                }
                *pending = Some((
                    Operation::Promo { minutes },
                    format!("Выпустить prepaid-промокод на {minutes} мин.?"),
                ));
                "".into()
            }
            "publish_choice" | "desktop_choice" | "updates_choice" | "desktop_on"
            | "desktop_off" | "updates_on" | "updates_off" => {
                let Some(st) = station else {
                    return Ok(view::NO_SCOPE.into());
                };
                let (kind, actual, desired) = match cmd {
                    "publish_choice" => (
                        "published",
                        st.published,
                        if args == "1" {
                            true
                        } else if args == "0" {
                            false
                        } else {
                            return Ok(EXPIRED.into());
                        },
                    ),
                    "desktop_choice" => (
                        "allow_desktop",
                        st.allow_desktop,
                        if args == "1" {
                            true
                        } else if args == "0" {
                            false
                        } else {
                            return Ok(EXPIRED.into());
                        },
                    ),
                    "updates_choice" => (
                        "disable_updates",
                        st.disable_updates,
                        if args == "1" {
                            true
                        } else if args == "0" {
                            false
                        } else {
                            return Ok(EXPIRED.into());
                        },
                    ),
                    "desktop_on" | "desktop_off" => {
                        ("allow_desktop", st.allow_desktop, cmd == "desktop_on")
                    }
                    _ => ("disable_updates", st.disable_updates, cmd == "updates_off"),
                };
                let Some(expected) = actual else {
                    return Ok("Текущее состояние неизвестно. Изменение не выполнено.".into());
                };
                if expected == desired {
                    return Ok(STALE.into());
                }
                let name = match kind {
                    "published" => "публикация",
                    "allow_desktop" => "полный доступ",
                    _ => "отключить обновления",
                };
                *pending = Some((
                    Operation::Flag {
                        station: st.uuid.clone(),
                        kind,
                        expected,
                    },
                    format!(
                        "Подтвердите изменение для {}: {name} → {}.",
                        html(&st.name),
                        if desired { "да" } else { "нет" }
                    ),
                ));
                "".into()
            }
            "export_sessions"
            | "export_sessions_csv"
            | "export_product_time"
            | "export_products"
            | "export"
            | "dumpall"
            | "dumpOnefile"
            | "dumpStationsProducts"
            | "dumpStationsProductsWithTime"
            | "dumpStationsProductsMonth" => {
                let kind = match cmd {
                    "export_sessions_csv" | "dumpall" => "csv",
                    "export_products" | "dumpStationsProducts" => "products",
                    "export_product_time"
                    | "dumpStationsProductsWithTime"
                    | "dumpStationsProductsMonth" => "time",
                    "export" => match args {
                        "sessions_csv" => "csv",
                        "products" => "products",
                        "product_time" => "time",
                        _ => "sessions",
                    },
                    _ => "sessions",
                };
                self.exports(client, &stations, owner, selected, kind, timezone)
                    .await?
            }
            _ => MISSING.into(),
        };
        Ok(open)
    }

    fn product_id(v: &Value) -> Option<&str> {
        drova_telegram_rust::drova::product_id(v)
    }
    fn product_name(v: &Value) -> &str {
        v["name"]
            .as_str()
            .or(v["title"].as_str())
            .or(v["product"]["title"].as_str())
            .or(Self::product_id(v))
            .unwrap_or("Игра неизвестна")
    }
    fn enabled(v: &Value) -> Option<bool> {
        v["enabled"].as_bool().or(v["is_enabled"].as_bool())
    }

    async fn management(
        &self,
        st: &Station,
        client: &mut Drova<'_>,
        owner: &str,
        timezone: chrono_tz::Tz,
    ) -> Result<View> {
        let source = client
            .read(
                &format!("/server-manager/servers/{}", st.uuid),
                &[("user_id", owner)],
                true,
            )
            .await?;
        let (latest, failed) = match client.session_page(owner, Some(&st.uuid), 1).await {
            Ok(list) => (
                list.into_iter().find(|r| {
                    r.server_id == st.uuid && r.merchant_id.as_deref().is_none_or(|id| id == owner)
                }),
                false,
            ),
            Err(e) if needs_token(&e) => {
                return Err(e);
            }
            Err(_) => (None, true),
        };
        let fetched;
        let catalog = if self.catalog.is_empty() && latest.is_some() {
            fetched = Self::products(client).await.unwrap_or_default();
            &fetched
        } else {
            &self.catalog
        };
        let desktop = source["allow_desktop"].as_bool().or(st.allow_desktop);
        let updates_disabled = source["disable_updates"].as_bool().or(st.disable_updates);
        let state_button =
            |state: Option<bool>, true_label: &str, false_label: &str, action: &str| {
                state.map(|v| {
                    button(
                        if v { true_label } else { false_label },
                        format!("{action}|s={}|e={}", st.uuid, if v { "0" } else { "1" }),
                    )
                })
            };
        let mut text = format!(
            "<b>{}</b>\n{}",
            html(&st.name),
            view::station_latest_session(
                latest.as_ref(),
                failed,
                catalog,
                timezone,
                chrono::Utc::now().timestamp_millis()
            )
        );
        let mut rows = Vec::new();
        if let Some(b) = state_button(st.published, "✅ Опубликована", "🚫 Скрыта", "rp")
        {
            rows.push(vec![b]);
        } else {
            text.push_str("\nПубликация: неизвестно");
        }
        let mut controls = Vec::new();
        if let Some(b) = state_button(desktop, "✅ Полный доступ", "🚫 Полный доступ", "rd")
        {
            controls.push(b);
        } else {
            text.push_str("\nПолный доступ: неизвестно");
        }
        // disable_updates is inverse of visible updates-on state and callback toggles the underlying flag.
        if let Some(b) = state_button(updates_disabled, "🚫 Обновления", "✅ Обновления", "ru")
        {
            controls.push(b);
        } else {
            text.push_str("\nОбновления: неизвестно");
        }
        if !controls.is_empty() {
            rows.push(controls);
        }
        rows.push(vec![button("🎮 Игры", "mg"), button("📝 Описание", "mx")]);
        rows.push(vec![button("Назад", "mp")]);
        Ok(View { text, rows })
    }
    fn preview(&mut self, chat: i64, owner: String, operation: Operation, text: String) -> View {
        let max = Duration::from_secs(300);
        self.pending
            .retain(|_, p| p.chat != chat && p.created.elapsed() < max);
        if self.pending.len() >= 1000 {
            return "Слишком много ожидающих подтверждений. Попробуйте позже.".into();
        }
        self.counter += 1;
        let seq = self.counter;
        self.pending.insert(
            seq,
            Pending {
                scoped: false,
                chat,
                owner,
                created: Instant::now(),
                operation,
            },
        );
        View {
            text,
            rows: vec![vec![
                button("Подтвердить", format!("ry|d={seq}")),
                button("Отмена", format!("rn|d={seq}")),
            ]],
        }
    }
    async fn confirm(&mut self, chat: i64, seq: u64, accept: bool) -> Result<Out> {
        let Some(p) = self.pending.get(&seq) else {
            return Ok(EXPIRED.into());
        };
        if p.chat != chat || p.created.elapsed() > Duration::from_secs(300) {
            return Ok(EXPIRED.into());
        }
        let p = self.pending.remove(&seq).unwrap();
        if !accept {
            return Ok("Отменено.".into());
        }
        let profile = self.store.profile(chat)?;
        let (Some(token), Some(owner)) = (profile.token.as_deref(), profile.owner.as_deref())
        else {
            return Ok(EXPIRED.into());
        };
        if owner != p.owner {
            return Ok(EXPIRED.into());
        }
        let mut client = self.drova(token).bind(&self.store, chat, &profile)?;
        let stations = client.stations(owner).await?;
        let selected = profile
            .station
            .as_deref()
            .and_then(|s| stations.iter().find(|st| st.uuid == s));
        let result = match p.operation {
            Operation::Flag {
                station,
                kind,
                expected,
            } => {
                let Some(st) = selected.filter(|st| st.uuid == station) else {
                    return Ok(STALE.into());
                };
                let latest = match kind {
                    "published" => st.published,
                    "allow_desktop" => st.allow_desktop,
                    _ => st.disable_updates,
                };
                if latest != Some(expected) {
                    return Ok(STALE.into());
                }
                let path = format!("/server-manager/servers/{station}/set_{kind}/{}", !expected);
                let body = json!({});
                let body = if kind == "published" {
                    None
                } else {
                    Some(&body)
                };
                client
                    .write_once(reqwest::Method::POST, &path, body)
                    .await?;
                "Состояние станции обновлено.".into()
            }
            Operation::Description {
                station,
                expected,
                name,
                text,
            } => {
                let Some(_) = selected.filter(|st| st.uuid == station) else {
                    return Ok(STALE.into());
                };
                let path = format!("/server-manager/servers/{station}");
                let source = client.read(&path, &[("user_id", owner)], true).await?;
                if source["description"].as_str() != Some(&expected)
                    || source["name"].as_str() != Some(&name)
                {
                    return Ok(STALE.into());
                }
                client
                    .write_once(
                        reqwest::Method::PUT,
                        &path,
                        Some(&json!({"description":text,"name":name})),
                    )
                    .await?;
                "Описание станции обновлено.".into()
            }
            Operation::Product {
                station,
                product,
                expected,
            } => {
                let Some(_) = selected.filter(|st| st.uuid == station) else {
                    return Ok(STALE.into());
                };
                let path = format!("/server-manager/serverproduct/list4edit2/{station}");
                let products = client.read(&path, &[("user_id", owner)], true).await?;
                let state = products
                    .as_array()
                    .and_then(|rows| rows.iter().find(|g| Self::product_id(g) == Some(&product)))
                    .and_then(Self::enabled);
                if state != Some(expected) {
                    return Ok(STALE.into());
                }
                client
                    .write_once(
                        reqwest::Method::POST,
                        &format!(
                            "/server-manager/serverproduct/set_enabled/{station}/{product}/{}",
                            !expected
                        ),
                        Some(&json!({})),
                    )
                    .await?;
                "Настройка игры изменена.".into()
            }
            Operation::HideProductEverywhere { product, targets } => {
                if Self::active_product_stations(&mut client, owner, &stations, &product).await?
                    != targets
                {
                    return Ok(STALE.into());
                }
                let mut changed = 0usize;
                for station in &targets {
                    if client.write_once(reqwest::Method::POST,&format!("/server-manager/serverproduct/set_enabled/{station}/{product}/false"),Some(&json!({}))).await.is_err(){
                        return Ok(format!("Скрыто на {changed} из {} станций. Следующий запрос не подтверждён. Проверьте текущее состояние перед повтором.",targets.len()).into())
                    }
                    changed += 1;
                }
                format!("Игра скрыта на {changed} станциях.").into()
            }
            Operation::Promo { minutes } => {
                let result = client
                    .write_once(
                        reqwest::Method::GET,
                        &format!(
                            "/accounting/prepaid/issue_promocodes/1/{}",
                            minutes * 60_000
                        ),
                        None,
                    )
                    .await?;
                let timezone = profile
                    .timezone
                    .as_deref()
                    .and_then(|tz| tz.parse().ok())
                    .unwrap_or_else(view::timezone);
                account_view::issued_promocodes(&result, &owner, minutes, timezone).into()
            }
        };
        Ok(result)
    }

    async fn exports(
        &self,
        client: &mut Drova<'_>,
        stations: &[Station],
        owner: &str,
        selected: Option<&str>,
        kind: &str,
        timezone: chrono_tz::Tz,
    ) -> Result<Out> {
        let limit = std::env::var("EXPORT_ROW_LIMIT")
            .ok()
            .and_then(|x| x.parse::<usize>().ok())
            .unwrap_or(50_000)
            .clamp(1, 50_000);
        let mut files = vec![];
        let now = chrono::Utc::now();
        let timestamp = now.format("%Y%m%d-%H%M%S");
        let catalog = if self.catalog.is_empty() {
            Self::products(client).await.unwrap_or_default()
        } else {
            self.catalog.clone()
        };
        if kind == "products" {
            let mut cells = Vec::new();
            for st in stations {
                let products = client
                    .read(
                        &format!("/server-manager/serverproduct/list4edit2/{}", st.uuid),
                        &[("user_id", owner)],
                        true,
                    )
                    .await?;
                for g in products.as_array().context("invalid product export")? {
                    if cells.len() >= limit {
                        return Ok("Превышен лимит строк выгрузки.".into());
                    }
                    let flags = Self::product_flags(g);
                    cells.push((
                        st.uuid.clone(),
                        Self::product_name(g).to_string(),
                        if flags.is_empty() {
                            "Active".into()
                        } else {
                            flags.join(", ")
                        },
                    ));
                }
            }
            let stations = stations.to_vec();
            files.push((
                format!("drova-products-{timestamp}.xlsx"),
                tokio::task::spawn_blocking(move || export::products(&stations, &cells)).await??,
            ));
        } else {
            let scope = if kind == "time" { None } else { selected };
            let sessions = client.session_page_unlimited(owner, scope).await?;
            if sessions.len() > limit {
                return Ok("Превышен лимит строк выгрузки.".into());
            }
            if kind == "time" {
                let stations = stations.to_vec();
                files.push((
                    format!("drova-product-time-{timestamp}.xlsx"),
                    tokio::task::spawn_blocking(move || {
                        export::product_time(&stations, &sessions, &catalog, now)
                    })
                    .await??,
                ));
            } else if kind == "csv" {
                for st in stations
                    .iter()
                    .filter(|s| scope.is_none() || scope == Some(&s.uuid))
                {
                    let list = sessions
                        .iter()
                        .filter(|s| s.server_id == st.uuid)
                        .cloned()
                        .collect::<Vec<_>>();
                    let rows =
                        export::session_rows(&list, stations, &catalog, limit, now, timezone)?;
                    let label = export::slug(&st.name);
                    files.push((
                        format!("drova-sessions-{label}-{timestamp}.csv"),
                        export::csv(export::SESSION_HEADERS, &rows)?,
                    ));
                }
            } else {
                let rows =
                    export::session_rows(&sessions, stations, &catalog, limit, now, timezone)?;
                files.push((
                    format!("drova-sessions-{timestamp}.xlsx"),
                    tokio::task::spawn_blocking(move || {
                        export::xlsx(export::SESSION_HEADERS, &rows)
                    })
                    .await??,
                ));
            }
        }
        Ok(if files.is_empty() {
            "Нет данных для выгрузки.".into()
        } else {
            Out::Files(files)
        })
    }

    async fn active_product_stations(
        client: &mut Drova<'_>,
        owner: &str,
        stations: &[Station],
        product: &str,
    ) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        for station in stations {
            let path = format!("/server-manager/serverproduct/list4edit2/{}", station.uuid);
            let current = client.read(&path, &[("user_id", owner)], true).await?;
            if current
                .as_array()
                .context("missing station products")?
                .iter()
                .find(|g| Self::product_id(g) == Some(product))
                .and_then(Self::enabled)
                == Some(true)
            {
                ids.push(station.uuid.clone());
            }
        }
        ids.sort();
        Ok(ids)
    }

    fn product_flags(value: &Value) -> Vec<&'static str> {
        [
            ("enabled", "отключен"),
            ("published", "не опубликован"),
            ("available", "недоступен"),
        ]
        .into_iter()
        .filter_map(|(key, label)| (value[key].as_bool() == Some(false)).then_some(label))
        .collect()
    }
}

#[cfg(test)]
mod catalog_pagination_tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    #[tokio::test]
    async fn catalog_pages_include_tail_and_reject_failed_or_shifted_page() -> Result<()> {
        for mode in ["good", "failure", "shift", "exact"] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            listener.set_nonblocking(true)?;
            let addr = listener.local_addr()?;
            let stop = Arc::new(AtomicBool::new(false));
            let done = stop.clone();
            let server = std::thread::spawn(move || {
                let total = if mode == "exact" { 500 } else { 1100 };
                while !done.load(Ordering::Relaxed) {
                    let mut stream = match listener.accept() {
                        Ok((stream, _)) => stream,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(e) => panic!("{e}"),
                    };
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut request = Vec::new();
                    let mut buf = [0; 1024];
                    while !request.ends_with(b"\r\n\r\n") {
                        let n = stream.read(&mut buf).unwrap();
                        if n == 0 {
                            break;
                        }
                        request.extend_from_slice(&buf[..n]);
                    }
                    let request = String::from_utf8(request).unwrap();
                    assert!(!request.to_ascii_lowercase().contains("x-auth-token:"));
                    let target = request.split_whitespace().nth(1).unwrap();
                    let uri = Url::parse(&format!("http://localhost{target}")).unwrap();
                    assert_eq!(uri.path(), "/product-manager/product/listfull2");
                    let query: BTreeMap<_, _> = uri.query_pairs().into_owned().collect();
                    let limit = query
                        .get("limit")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(1000);
                    let offset = query
                        .get("offset")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    let (status, body) = if mode == "failure" && offset > 0 {
                        ("503 Service Unavailable", "[]".to_owned())
                    } else {
                        let start = if mode == "shift" && offset > 0 {
                            offset + 1
                        } else {
                            offset
                        };
                        let rows: Vec<_> = (start..total)
                            .take(limit)
                            .map(|n| {
                                json!({
                                    "productId": format!("00000000-0000-4000-8000-{n:012x}"),
                                    "title": format!("Synthetic {n}")
                                })
                            })
                            .collect();
                        ("200 OK", serde_json::to_string(&rows).unwrap())
                    };
                    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
            });
            let base = Url::parse(&format!("http://{addr}"))?;
            let http = Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()?;
            let mut client = Drova::new(&base, &http, "fixture-only", Default::default());
            let result = App::products(&mut client).await;
            stop.store(true, Ordering::Relaxed);
            server.join().unwrap();
            match mode {
                "good" => {
                    let catalog = result?;
                    assert_eq!(catalog.len(), 1100);
                    assert_eq!(
                        catalog["00000000-0000-4000-8000-00000000044b"],
                        "Synthetic 1099"
                    );
                }
                "exact" => assert_eq!(result?.len(), 500),
                _ => assert!(result.is_err(), "{mode} must not yield partial catalog"),
            }
        }
        Ok(())
    }
}
