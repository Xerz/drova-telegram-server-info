use crate::telegram::Telegram;
use anyhow::{Context, Result};
use drova_telegram_rust::{
    command,
    drova::{Drova, Rejected, Station, id},
    export,
    store::{Profile, Store},
    view::{self, Catalog, View, button, html},
};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use url::Url;

const COMMANDS: &[(&str, &str)] = &[
    ("start", "Подключение и состояние бота"),
    ("help", "Справка по командам"),
    ("token", "Подключить Drova proxy token"),
    ("logout", "Удалить токен и настройки"),
    ("station", "Выбрать станцию"),
    ("station_all", "Выбрать все станции"),
    ("station_manage", "Меню управления станцией"),
    ("limit", "Настроить лимит сессий"),
    ("sessions", "Последние сессии"),
    ("sessions_short", "Сессии дольше 5 минут"),
    ("current", "Текущее состояние станций"),
    ("stations", "Станции и эндпоинты"),
    ("account_menu", "Меню аккаунта"),
    ("account", "Баланс минут и выплаты"),
    ("usage", "Статистика использования"),
    ("promocodes", "Неактивированные промокоды"),
    ("promocode", "Выпустить prepaid-промокод"),
    ("disabled", "Проблемы с продуктами"),
    ("games", "Выбрать игру на станции"),
    ("server_source", "Исходник описания станции"),
    ("server_description", "Обновить описание станции"),
    ("desktop_on", "Включить полный доступ"),
    ("desktop_off", "Выключить полный доступ"),
    ("updates_on", "Включить обновления"),
    ("updates_off", "Выключить обновления"),
    ("export_sessions", "Сессии одним XLSX"),
    ("export_sessions_csv", "Сессии CSV по станциям"),
    ("export_products", "Матрица продуктов XLSX"),
    ("export_product_time", "Время по продуктам XLSX"),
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
const UNAUTHORIZED: &str = "Токен недействителен. Подключите новый через /token.";

pub struct App {
    store: Store,
    pub telegram: Telegram,
    http: Client,
    base: Url,
    username: String,
    pending: HashMap<u64, Pending>,
    counter: u64,
    catalog: Catalog,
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
    Product {
        station: String,
        product: String,
        expected: bool,
    },
}
struct Pending {
    chat: i64,
    owner: String,
    created: Instant,
    operation: Operation,
}
enum Out {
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
    ) -> Self {
        Self {
            store,
            telegram,
            http,
            base,
            username,
            pending: HashMap::new(),
            counter: chrono::Utc::now().timestamp_micros() as u64,
            catalog: Catalog::new(),
        }
    }
    pub async fn update(&mut self, update: &Value) -> Result<()> {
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
        let reply = if let Some(callback) = callback {
            if callback["from"]["id"].as_i64() != Some(chat) {
                return Ok(());
            }
            if let Some(cid) = callback["id"].as_str() {
                let _ = self
                    .telegram
                    .call("answerCallbackQuery", &json!({"callback_query_id":cid}))
                    .await;
            }
            self.handle_callback(chat, callback["data"].as_str().unwrap_or_default())
                .await
        } else {
            if message["from"]["id"].as_i64() != Some(chat) {
                return Ok(());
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
                Some((cmd, args)) => self.handle(chat, cmd, args, 0).await,
                None if text.starts_with('/')
                    && text.split_whitespace().next().unwrap_or("").contains('@') =>
                {
                    return Ok(());
                }
                None => Ok("Я понимаю только команды. Используйте /help.".into()),
            }
        };
        let output = reply.unwrap_or_else(|err| {
            if err
                .downcast_ref::<Rejected>()
                .is_some_and(|e| matches!(e.0, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN))
            {
                UNAUTHORIZED.into()
            } else {
                view::UNAVAILABLE.into()
            }
        });
        match output {
            Out::Text(v) => self.telegram.show(chat, edit, v).await,
            Out::Files(files) => {
                for (name, bytes) in files {
                    self.telegram.document(chat, &name, bytes).await?;
                }
                Ok(())
            }
        }
    }
    async fn handle_callback(&mut self, chat: i64, data: &str) -> Result<Out> {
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
            "sa" => ("station_all", ""),
            "ss" => ("select", station),
            "sp" => ("station", ""),
            "sr" | "sl" | "sg" => ("sessions", ""),
            "sh" | "sq" => ("sessions_short", ""),
            "sk" => ("session_picker", ""),
            "sj" => ("session_select", station),
            "sx" => ("session_select_all", ""),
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
            "rp" => (
                "publish_choice",
                values.get("e").copied().unwrap_or_default(),
            ),
            "rd" => (
                "desktop_choice",
                values.get("e").copied().unwrap_or_default(),
            ),
            "ru" => (
                "updates_choice",
                values.get("e").copied().unwrap_or_default(),
            ),
            "ry" | "rn" => {
                let Some(seq) = values.get("d").and_then(|d| d.parse::<u64>().ok()) else {
                    return Ok(EXPIRED.into());
                };
                return self.confirm(chat, seq, act == "ry").await;
            }
            _ => return Ok(EXPIRED.into()),
        };
        self.handle(chat, cmd, arg, page).await
    }
    fn drova(&self, token: &str) -> Drova<'_> {
        Drova {
            base: &self.base,
            http: &self.http,
            token: token.to_owned(),
        }
    }
    fn save_renewed(&self, chat: i64, old: &str, current: &str) -> Result<()> {
        if old != current {
            self.store.renew(chat, old, current)?;
        }
        Ok(())
    }
    async fn products(client: &mut Drova<'_>) -> Result<Catalog> {
        let products = client
            .read("/product-manager/product/listfull2", &[], false)
            .await?;
        Ok(products
            .as_array()
            .context("invalid Drova catalog")?
            .iter()
            .filter_map(|p| {
                Some((
                    p["uuid"].as_str()?.to_owned(),
                    p["title"].as_str().or(p["name"].as_str())?.to_owned(),
                ))
            })
            .collect())
    }

    async fn handle(&mut self, chat: i64, cmd: &str, args: &str, page: usize) -> Result<Out> {
        match cmd {
            "help" => {
                return Ok(format!(
                    "Команды:\n{}",
                    COMMANDS
                        .iter()
                        .map(|(c, d)| format!("/{c} - {d}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
                .into());
            }
            "logout" | "removeToken" => {
                self.store.logout(chat)?;
                self.pending.retain(|_, p| p.chat != chat);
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
                let mut client = self.drova(args);
                let owner = client.account().await?.uuid;
                let catalog = Self::products(&mut client).await?;
                let stations = client.stations(&owner).await?;
                self.store.connect(chat, &owner, &client.token)?;
                self.catalog = catalog;
                self.pending.retain(|_, p| p.chat != chat);
                return Ok(view::start(&stations, None, self.store.profile(chat)?.limit).into());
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
        let mut client = self.drova(token);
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
        self.save_renewed(chat, token, &client.token)?;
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
                    vec![button("Баланс минут", "ab")],
                    vec![button("Статистика", "au")],
                    vec![button("Промокоды", "ap")],
                ],
            }
            .into());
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
                    | "session_picker"
                    | "session_select_all"
                    | "select"
                    | "session_select"
                    | "station_manage"
                    | "manage"
                    | "current"
                    | "stations"
            )
        {
            return Ok(view::NO_STATION.into());
        }
        let selected = station.map(|s| s.uuid.as_str());
        let open = match cmd {
            "start" => view::start(&stations, selected, profile.limit).into(),
            "station" if args != "all" => view::picker(&stations, page, false, false).into(),
            "station" | "station_all" | "session_select_all" => {
                self.store.select(chat, None)?;
                if cmd == "session_select_all" {
                    let rows = client.session_page(owner, None, profile.limit).await?;
                    view::lines_for_sessions(
                        &rows,
                        &stations,
                        &self.catalog,
                        profile.limit,
                        None,
                        0,
                        false,
                    )
                    .into()
                } else {
                    "Выбраны все станции.".into()
                }
            }
            "session_picker" => view::picker(&stations, page, false, true).into(),
            "select" | "session_select" | "manage" => {
                let Some(st) = stations.iter().find(|s| s.uuid == args) else {
                    return Ok(view::NO_STATION.into());
                };
                self.store.select(chat, Some(&st.uuid))?;
                if cmd == "manage" {
                    Self::management(st).into()
                } else if cmd == "session_select" {
                    let rows = client
                        .session_page(owner, Some(&st.uuid), profile.limit)
                        .await?;
                    view::lines_for_sessions(
                        &rows,
                        &stations,
                        &self.catalog,
                        profile.limit,
                        Some(&st.uuid),
                        0,
                        false,
                    )
                    .into()
                } else {
                    format!("Станция выбрана: {}", html(&st.name)).into()
                }
            }
            "station_manage" => view::picker(&stations, page, true, false).into(),
            "sessions" | "sessions_short" => {
                let catalog = if self.catalog.is_empty() {
                    Self::products(client).await.unwrap_or_default()
                } else {
                    self.catalog.clone()
                };
                let rows = client.session_page(owner, selected, profile.limit).await?;
                view::lines_for_sessions(
                    &rows,
                    &stations,
                    &catalog,
                    profile.limit,
                    selected,
                    page,
                    cmd == "sessions_short" || args == "short",
                )
                .into()
            }
            "current" => {
                let mut lines = Vec::new();
                for (i, s) in stations.iter().enumerate() {
                    let state = s.published.map_or("○", |v| if v { "🟢" } else { "⚪" });
                    let last = match client.session_page(owner, Some(&s.uuid), 1).await {
                        Ok(list) => list
                            .first()
                            .map(|r| {
                                format!(
                                    "<b>{}</b> · {} · {} мин",
                                    html(view::title(r, &self.catalog)),
                                    view::stamp(r.created_on),
                                    view::duration(r, chrono::Utc::now().timestamp_millis()) / 60
                                )
                            })
                            .unwrap_or_else(|| "нет сессий".into()),
                        Err(e)
                            if e.downcast_ref::<Rejected>().is_some_and(|e| {
                                matches!(e.0, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
                            }) =>
                        {
                            return Err(e);
                        }
                        Err(_) => "ошибка загрузки".into(),
                    };
                    lines.push(format!("{}. {state} {} · {last}", i + 1, html(&s.name)));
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
                    let entries = endpoints
                        .as_array()
                        .context("invalid endpoints")?
                        .iter()
                        .filter_map(|v| {
                            let endpoint = v["address"]
                                .as_str()
                                .or(v["host"].as_str())
                                .or(v["ip"].as_str())
                                .or(v["endpoint"].as_str())?;
                            Some(html(endpoint))
                        })
                        .collect::<Vec<_>>();
                    out.push(format!(
                        "{}\n{}\n{}",
                        html(&s.name),
                        html(s.city_name.as_deref().unwrap_or_default()),
                        if entries.is_empty() {
                            "Endpoints не найдены.".into()
                        } else {
                            entries.join("\n")
                        }
                    ));
                }
                if out.is_empty() {
                    "Станции не найдены.".into()
                } else {
                    out.join("\n\n").into()
                }
            }
            "account" | "usage" | "promocodes" => {
                let path = match cmd {
                    "account" => {
                        format!("/accounting/prepaid/prepaid_stats4merchant/{}", id(owner)?)
                    }
                    "usage" => "/accounting/statistics/myserverusageprepared".into(),
                    _ => "/accounting/prepaid/list_unused_promocodes/false".into(),
                };
                let result = client.read(&path, &[], true).await?;
                format!(
                    "{}\n{}",
                    match cmd {
                        "account" => "Баланс минут",
                        "usage" => "Статистика использования",
                        _ => "Неактивированные промокоды",
                    },
                    Self::account_fields(cmd, &result)
                )
                .into()
            }
            "disabled" | "games" | "game" | "game_hide" | "game_show" => {
                let Some(st) = station else {
                    return Ok(view::NO_SCOPE.into());
                };
                let path = format!("/server-manager/serverproduct/list4edit2/{}", st.uuid);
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
                if cmd == "game" {
                    let product = id(args)?;
                    let Some(game) = games.iter().find(|g| Self::product_id(g) == Some(product))
                    else {
                        return Ok("Игра не найдена.".into());
                    };
                    let rows = Self::enabled(game)
                        .filter(|_| product.len() <= 58)
                        .map(|enabled| {
                            vec![vec![button(
                                if enabled {
                                    "Скрыть"
                                } else {
                                    "Показать"
                                },
                                format!("{}|g={product}", if enabled { "gh" } else { "gw" }),
                            )]]
                        })
                        .unwrap_or_default();
                    return Ok(View {
                        text: html(Self::product_name(game)),
                        rows,
                    }
                    .into());
                }
                let visible = games
                    .iter()
                    .filter(|g| cmd != "disabled" || Self::enabled(g) == Some(false))
                    .collect::<Vec<_>>();
                let page = page.min(visible.len().saturating_sub(1) / 10);
                let mut rows = vec![];
                for g in visible.iter().skip(page * 10).take(10) {
                    if let Some(product) =
                        Self::product_id(g).filter(|p| p.len() <= 58 && id(p).is_ok())
                    {
                        rows.push(vec![button(
                            Self::product_name(g),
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
                        "{}: {}",
                        if cmd == "disabled" {
                            "Проблемные продукты"
                        } else {
                            "Выберите игру"
                        },
                        html(&st.name)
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
                    format!(
                        "{}\n<pre>{}</pre>",
                        html(&st.name),
                        html(&current.chars().take(2000).collect::<String>())
                    )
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
                self.exports(client, &stations, owner, kind).await?
            }
            _ => MISSING.into(),
        };
        Ok(open)
    }

    fn product_id(v: &Value) -> Option<&str> {
        v["product_id"]
            .as_str()
            .or(v["uuid"].as_str())
            .or(v["product"]["uuid"].as_str())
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

    fn account_fields(kind: &str, value: &Value) -> String {
        let keys: &[&str] = match kind {
            "account" => &[
                "total_money",
                "amount",
                "balance",
                "available_balance",
                "total_msecs",
                "available_msecs",
                "used_msecs",
                "left_msecs",
            ],
            "usage" => &["total", "sessions", "total_msecs", "total_hours", "summary"],
            _ => &["promocode", "code", "playtime_msecs", "minutes"],
        };
        fn safe(v: &Value) -> Option<String> {
            if let Some(n) = v.as_i64() {
                Some(n.to_string())
            } else if let Some(s) = v.as_str() {
                Some(html(&s.chars().take(140).collect::<String>()))
            } else {
                None
            }
        }
        let data = if let Some(items) = value.as_array().or(value["promocodes"].as_array()) {
            items.iter().take(15).collect::<Vec<_>>()
        } else {
            vec![value]
        };
        let lines = data
            .iter()
            .flat_map(|v| {
                keys.iter()
                    .filter_map(|k| safe(&v[*k]).map(|s| format!("{k}: {s}")))
            })
            .collect::<Vec<_>>();
        if lines.is_empty() {
            "Нет данных для отображения.".into()
        } else {
            lines.join("\n")
        }
    }

    fn management(st: &Station) -> View {
        let onoff = |v: Option<bool>| if v == Some(true) { "0" } else { "1" };
        View {
            text: format!("Управление станцией: {}", html(&st.name)),
            rows: vec![
                vec![button(
                    "Публикация",
                    format!("rp|e={}", onoff(st.published)),
                )],
                vec![button(
                    "Полный доступ",
                    format!("rd|e={}", onoff(st.allow_desktop)),
                )],
                vec![button(
                    "Обновления",
                    format!("ru|e={}", onoff(st.disable_updates)),
                )],
                vec![button("Игры", "mg"), button("Исходник описания", "mx")],
                vec![button("Назад", "mp")],
            ],
        }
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
        let (Some(token), Some(owner)) = (profile.token, profile.owner) else {
            return Ok(EXPIRED.into());
        };
        if owner != p.owner {
            return Ok(EXPIRED.into());
        }
        let mut client = self.drova(&token);
        let stations = client.stations(&owner).await?;
        self.save_renewed(chat, &token, &client.token)?;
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
                let source = client.read(&path, &[("user_id", &owner)], true).await?;
                if source["description"].as_str() != Some(&expected)
                    || source["name"].as_str() != Some(&name)
                {
                    return Ok(STALE.into());
                }
                self.save_renewed(chat, &token, &client.token)?;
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
                let products = client.read(&path, &[("user_id", &owner)], true).await?;
                let state = products
                    .as_array()
                    .and_then(|rows| rows.iter().find(|g| Self::product_id(g) == Some(&product)))
                    .and_then(Self::enabled);
                if state != Some(expected) {
                    return Ok(STALE.into());
                }
                self.save_renewed(chat, &token, &client.token)?;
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
                format!(
                    "Промокод выпущен:\n{}",
                    Self::account_fields("promocodes", &result)
                )
                .into()
            }
        };
        Ok(result)
    }

    async fn exports(
        &self,
        client: &mut Drova<'_>,
        stations: &[Station],
        owner: &str,
        kind: &str,
    ) -> Result<Out> {
        let limit = std::env::var("EXPORT_ROW_LIMIT")
            .ok()
            .and_then(|x| x.parse::<usize>().ok())
            .unwrap_or(50_000)
            .clamp(1, 50_000);
        let mut files = vec![];
        if kind == "products" {
            let mut rows = vec![];
            for st in stations {
                let products = client
                    .read(
                        &format!("/server-manager/serverproduct/list4edit2/{}", st.uuid),
                        &[("user_id", owner)],
                        true,
                    )
                    .await?;
                for g in products.as_array().context("invalid product export")? {
                    if rows.len() >= limit {
                        return Ok("Превышен лимит строк выгрузки.".into());
                    }
                    rows.push(vec![
                        st.name.clone(),
                        Self::product_name(g).into(),
                        Self::enabled(g).map(|b| b.to_string()).unwrap_or_default(),
                    ]);
                }
            }
            files.push((
                "products.xlsx".into(),
                tokio::task::spawn_blocking(move || {
                    export::xlsx(&["Станция", "Игра", "Включена"], &rows)
                })
                .await??,
            ));
        } else {
            let mut all_sessions = vec![];
            for st in stations {
                let list = client
                    .session_page(owner, Some(&st.uuid), u32::try_from(limit + 1)?)
                    .await?;
                if all_sessions.len().saturating_add(list.len()) > limit {
                    return Ok("Превышен лимит строк выгрузки.".into());
                }
                if kind == "csv" {
                    let rows = export::session_rows(&list, stations, &self.catalog, limit)?;
                    files.push((
                        format!("sessions-{}.csv", st.uuid),
                        export::csv(export::SESSION_HEADERS, &rows)?,
                    ));
                }
                all_sessions.extend(list);
            }
            if kind == "time" {
                let mut totals: BTreeMap<(String, String), i64> = BTreeMap::new();
                let now = chrono::Utc::now().timestamp_millis();
                for s in all_sessions {
                    let station_name = stations
                        .iter()
                        .find(|st| st.uuid == s.server_id)
                        .map(|st| st.name.as_str())
                        .unwrap_or_default();
                    *totals
                        .entry((station_name.into(), view::title(&s, &self.catalog).into()))
                        .or_default() += view::duration(&s, now);
                }
                let rows = totals
                    .into_iter()
                    .map(|((st, product), secs)| vec![st, product, secs.to_string()])
                    .collect::<Vec<_>>();
                files.push((
                    "product-time.xlsx".into(),
                    tokio::task::spawn_blocking(move || {
                        export::xlsx(&["Станция", "Игра", "Время (с)"], &rows)
                    })
                    .await??,
                ));
            } else if kind == "sessions" {
                let rows = export::session_rows(&all_sessions, stations, &self.catalog, limit)?;
                files.push((
                    "sessions.xlsx".into(),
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
}
