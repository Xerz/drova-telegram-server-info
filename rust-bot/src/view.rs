use crate::drova::{Session, Station};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub type Catalog = BTreeMap<String, String>;
pub type Button = (String, String);
#[derive(Default)]
pub struct View {
    pub text: String,
    pub rows: Vec<Vec<Button>>,
}
impl From<&str> for View {
    fn from(text: &str) -> Self {
        Self {
            text: text.into(),
            rows: vec![],
        }
    }
}
impl From<String> for View {
    fn from(text: String) -> Self {
        Self { text, rows: vec![] }
    }
}
impl View {
    pub fn keyboard(&self) -> Value {
        json!({"inline_keyboard": self.rows.iter().map(|row|
            row.iter().map(|(text,cb)|json!({"text":caption(text),"callback_data":cb})).collect::<Vec<_>>()
        ).collect::<Vec<_>>()})
    }
}
pub fn button(text: impl Into<String>, cb: impl Into<String>) -> Button {
    (text.into(), cb.into())
}
pub fn html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn caption(s: &str) -> String {
    s.chars().take(55).collect()
}
pub fn start(stations: &[Station], station: Option<&str>, limit: u32) -> View {
    let choice = stations
        .iter()
        .find(|s| Some(s.uuid.as_str()) == station)
        .map(|s| s.name.as_str())
        .unwrap_or("все станции");
    format!(
        "Бот подключен.\nСтанций: {}\nВыбор: {}\nЛимит сессий: {limit}",
        stations.len(),
        html(choice)
    )
    .into()
}
pub const START: &str = "Бот Drova для владельца станций.\n\nЧтобы подключиться, отправьте:\n/token &lt;proxy_token&gt;\n\nТокен дает доступ к вашему кабинету. Используйте только своего бота или доверенный инстанс.";
pub const NOT_CONNECTED: &str =
    "Сначала подключите Drova token командой /token &lt;proxy_token&gt;.";
pub const NO_STATION: &str = "Станция не найдена. Обновите список станций.";
pub const UNAVAILABLE: &str = "Drova временно недоступен. Попробуйте позже.";
pub const NO_SCOPE: &str = "Сначала выберите одну станцию через /station.";
pub fn picker(stations: &[Station], page: usize, management: bool, for_sessions: bool) -> View {
    let page = page.min(stations.len().saturating_sub(1) / 8);
    let mut rows = vec![];
    if !management {
        rows.push(vec![button(
            "Все станции",
            if for_sessions { "sx" } else { "sa" },
        )]);
    }
    let code = if management {
        "ms"
    } else if for_sessions {
        "sj"
    } else {
        "ss"
    };
    for s in stations.iter().skip(8 * page).take(8) {
        if s.uuid.len() <= 58 {
            rows.push(vec![button(
                station_display_name(s),
                format!("{code}|s={}", s.uuid),
            )]);
        }
    }
    let action = if management {
        "mp"
    } else if for_sessions {
        "sk"
    } else {
        "sp"
    };
    let mut nav = vec![];
    if page > 0 {
        nav.push(button("Назад", format!("{action}|p={}", page - 1)));
    }
    if (page + 1) * 8 < stations.len() {
        nav.push(button("Вперед", format!("{action}|p={}", page + 1)));
    }
    if !nav.is_empty() {
        rows.push(nav);
    }
    View {
        text: if management {
            format!(
                "Управление станциями · стр. {}/{}\nВыберите станцию:",
                page + 1,
                stations.len().div_ceil(8).max(1)
            )
        } else if for_sessions {
            format!(
                "Выберите станцию для сессий · стр. {}/{}",
                page + 1,
                stations.len().div_ceil(8).max(1)
            )
        } else {
            "Выберите станцию:".to_owned()
        },
        rows,
    }
}
pub fn stamp(ms: i64) -> String {
    stamp_in(ms, timezone())
}
pub fn stamp_in(ms: i64, timezone: chrono_tz::Tz) -> String {
    DateTime::from_timestamp_millis(ms)
        .map(|dt| {
            dt.with_timezone(&timezone)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
pub fn duration(s: &Session, now: i64) -> i64 {
    s.finished_on
        .unwrap_or(now)
        .saturating_sub(s.created_on)
        .max(0)
        / 1000
}
pub fn title<'a>(s: &'a Session, catalog: &'a Catalog) -> &'a str {
    s.product_id
        .as_ref()
        .and_then(|id| catalog.get(id))
        .map(String::as_str)
        .or(s.product_id.as_deref())
        .unwrap_or("Игра неизвестна")
}
pub fn station_display_name(station: &Station) -> String {
    let published = station.published == Some(true);
    let mut label = station.name.clone();
    if !published {
        label.push_str(" · скрыта");
    }
    if !station.status.is_empty()
        && !matches!(station.status.as_str(), "LISTEN" | "HANDSHAKE" | "BUSY")
    {
        label.push_str(" · ");
        label.push_str(&station.status);
    }
    if station
        .groups_list
        .iter()
        .any(|g| g.to_ascii_lowercase().contains("trial"))
    {
        label.push_str(" · Trial");
    }
    label
}

pub fn current_row_renderer(
    catalog: &Catalog,
    timezone: chrono_tz::Tz,
    now: i64,
) -> impl Fn(usize, &Station, Option<&Session>, bool) -> String + '_ {
    let geo = crate::geoip::GeoIp::configured();
    move |index, station, session, failed| {
        let marker = if station.published == Some(true) {
            "🌐"
        } else {
            "🔒"
        };
        let (icons, last, active) = if let Some(session) = session {
            current_session_label(session, catalog, timezone, now, &geo)
        } else {
            (
                String::new(),
                if failed {
                    "ошибка загрузки"
                } else {
                    "нет сессий"
                }
                .into(),
                false,
            )
        };
        let mut line = format!(
            "{index}. {marker}{icons} {} · {last}",
            html(&station_display_name(station))
        )
        .replace(['\r', '\n'], " ");
        // Telegram forbids code entities nested inside these styles. All row content
        // is escaped plain text, so the complete row can carry independent styles.
        if active {
            line = format!("<b>{line}</b>");
        }
        if station.status.eq_ignore_ascii_case("OFFLINE") {
            line = format!("<s>{line}</s>");
        }
        if station.published != Some(true) {
            line = format!("<i>{line}</i>");
        }
        line
    }
}

fn current_session_label(
    session: &Session,
    catalog: &Catalog,
    timezone: chrono_tz::Tz,
    now: i64,
    geo: &crate::geoip::GeoIp,
) -> (String, String, bool) {
    let title = session.product_id.as_ref().and_then(|id| catalog.get(id));
    let mut label = html(title.map_or("Неизвестная игра", String::as_str));
    let mut icons = String::new();
    let billing = session.billing_type.as_deref().unwrap_or("").to_lowercase();
    let status = session_status(session);
    if !billing.is_empty() {
        let icon = billing_icon(&billing);
        icons.push_str(&format!(" {icon}"));
        label.push_str(&format!(" · {}", html(&billing)));
    }
    if !status.is_empty() {
        let icon = status_icon(&status);
        icons.push_str(&format!(" {icon}"));
        label.push_str(&format!(" · {}", html(&status)));
    }
    let span = session_duration_label(session, now);
    label.push_str(&format!(
        " · {} · {span}",
        local_time(session.created_on, timezone, "%H:%M")
    ));
    if let Some(addr) = session
        .creator_ip
        .as_deref()
        .and_then(|raw| raw.parse().ok())
    {
        let (city, asn) = geo.names(addr);
        for name in [city, asn].into_iter().flatten() {
            label.push_str(" · ");
            label.push_str(&html(name));
        }
    }
    if let Some(client) = session.client_id.as_deref().map(str::trim)
        && let Some(first) = client.chars().next()
    {
        // Always hide at least one character, even for an unusually short ID.
        let suffix = mask(&client[first.len_utf8()..]);
        label.push_str(&format!(" · {}", card_field(&suffix, 43)));
    }
    (icons, label, status == "active")
}

pub fn station_endpoints(station: &Station, entries: &[Value]) -> String {
    use std::net::IpAddr;
    let geo = crate::geoip::GeoIp::configured();
    let mut external = Vec::new();
    let mut internal = Vec::new();
    for row in entries {
        let address = ["ip", "address", "host", "endpoint"]
            .into_iter()
            .find_map(|k| row[k].as_str());
        let ip = address.and_then(|v| v.parse::<IpAddr>().ok());
        let is_internal = row["externally_routable"]
            .as_bool()
            .map(|r| !r)
            .unwrap_or_else(|| matches!(ip, Some(IpAddr::V4(v4)) if v4.is_private()));
        let port = row["base_port"]
            .as_u64()
            .filter(|v| *v <= 65535)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "—".into());
        let mut line = match ip {
            Some(IpAddr::V6(v6)) => format!("[{v6}]:{port}"),
            Some(IpAddr::V4(v4)) => format!("{v4}:{port}"),
            None => format!("IP неизвестен:{port}"),
        };
        if let Some(ip) = ip {
            let (city, provider) = geo.names(ip);
            let mut labels = [city, provider]
                .into_iter()
                .flatten()
                .map(html)
                .collect::<Vec<_>>();
            if let (Some(lat), Some(lon), Some((peer_lat, peer_lon))) =
                (station.latitude, station.longitude, geo.coordinates(ip))
                && (-90.0..=90.0).contains(&lat)
                && (-180.0..=180.0).contains(&lon)
            {
                let d_lat = (peer_lat - lat).to_radians();
                let d_lon = (peer_lon - lon).to_radians();
                let a = (d_lat / 2.0).sin().powi(2)
                    + lat.to_radians().cos()
                        * peer_lat.to_radians().cos()
                        * (d_lon / 2.0).sin().powi(2);
                let km = 2.0 * 6371.0 * a.clamp(0.0, 1.0).sqrt().asin();
                labels.push(format!("{km:.0} км"));
            }
            if !labels.is_empty() {
                line.push_str(&format!(" · {}", labels.join(", ")));
            }
        }
        if is_internal {
            internal.push(line);
        } else {
            external.push(line);
        }
    }
    let mut lines = vec![html(&station_display_name(station))];
    if let Some(city) = station.city_name.as_ref().filter(|v| !v.is_empty()) {
        lines.push(html(city));
    }
    if external.is_empty() && internal.is_empty() {
        lines.push("Endpoints не найдены.".into());
    }
    if !external.is_empty() {
        lines.push("Внешние:".into());
        lines.extend(external);
    }
    if !internal.is_empty() {
        lines.push("Внутренние:".into());
        lines.extend(internal);
    }
    lines.join("\n")
}

fn session_status(session: &Session) -> String {
    let status = session.status.as_deref().unwrap_or("").to_lowercase();
    if status.is_empty() && session.finished_on.is_none() {
        "active".into()
    } else {
        status
    }
}

fn billing_icon(billing: &str) -> &'static str {
    match billing {
        "trial" => "🧪",
        "prepaid" => "💳",
        "subscription" => "🔁",
        _ => "💰",
    }
}

fn status_icon(status: &str) -> &'static str {
    match status {
        "active" => "🟢",
        "finished" => "✅",
        "aborted" => "⛔",
        _ => "ℹ️",
    }
}

fn session_duration_label(session: &Session, now: i64) -> String {
    let elapsed = duration(session, now);
    let minutes = elapsed / 60 % 60;
    let hours = elapsed / 3600 % 24;
    let days = elapsed / 86400;
    match elapsed {
        0..=59 => format!("{elapsed} сек"),
        60..=3599 => format!("{minutes} мин"),
        3600..=86399 => format!("{hours} ч {minutes} мин"),
        _ => format!("{days} д {hours} ч {minutes} мин"),
    }
}

pub fn station_latest_session(
    session: Option<&Session>,
    failed: bool,
    catalog: &Catalog,
    timezone: chrono_tz::Tz,
    now: i64,
) -> String {
    if failed {
        return "ошибка загрузки последней сессии".into();
    }
    let Some(session) = session else {
        return "нет сессий".into();
    };
    let title = session.product_id.as_ref().and_then(|id| catalog.get(id));
    let billing = session.billing_type.as_deref().unwrap_or("").to_lowercase();
    let status = session_status(session);
    let mut meta = Vec::new();
    if !billing.is_empty() {
        meta.push(format!("{} {}", billing_icon(&billing), html(&billing)));
    }
    if !status.is_empty() {
        meta.push(format!("{} {}", status_icon(&status), html(&status)));
    }
    let mut line = format!(
        "<b>{}</b>",
        card_field(title.map_or("Неизвестная игра", String::as_str), 300)
    );
    if !meta.is_empty() {
        line.push_str(&format!(" · {}", meta.join(" ")));
    }
    line.push_str(&format!(
        " · {} · {}",
        local_time(session.created_on, timezone, "%H:%M"),
        session_duration_label(session, now)
    ));
    if let Some(addr) = session
        .creator_ip
        .as_deref()
        .and_then(|raw| raw.parse().ok())
        && let (Some(city), _) = crate::geoip::GeoIp::configured().names(addr)
    {
        line.push_str(&format!(" · {}", card_field(city, 160)));
    }
    line
}

pub fn station_game_detail(station: &Station, product: &str, data: &Value, name: &str) -> String {
    let flag = |key: &str, yes: &str, no: &str| match data[key].as_bool() {
        Some(true) => yes.to_owned(),
        Some(false) => no.to_owned(),
        None => "неизвестно".to_owned(),
    };
    let mut lines = vec![
        format!("Игра на станции {}", card_field(&station.name, 250)),
        format!("<b>{}</b>", card_field(name, 250)),
        format!("Технический ID: <code>{}</code>", html(product)),
        format!(
            "Статус: {} · {} · {}",
            flag("enabled", "включена", "отключена"),
            flag("published", "опубликована", "не опубликована"),
            flag("available", "доступна", "недоступна")
        ),
        String::new(),
        "Параметры запуска по умолчанию".into(),
    ];
    let launch = |keys: [&str; 4]| {
        ["Путь", "Рабочая папка", "Аргументы", "Доступные пути"]
            .into_iter()
            .zip(keys)
            .filter_map(|(label, key)| {
                data[key]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .map(|v| format!("{label}: <code>{}</code>", card_field(v, 350)))
            })
            .collect::<Vec<_>>()
    };
    lines.extend(launch([
        "defaultGamePath",
        "defaultWorkPath",
        "defaultArgs",
        "defaultAllowedPaths",
    ]));
    lines.push(String::new());
    let overrides = launch(["gamePath", "workPath", "args", "allowedPaths"]);
    if overrides.is_empty() {
        lines.push("Переопределения: нет".into());
    } else {
        lines.push("Переопределения".into());
        lines.extend(overrides);
    }
    lines.join("\n")
}

pub fn server_source(station: &Station, name: &str, description: &str) -> String {
    let mut escaped = String::new();
    let mut units = 0;
    let mut truncated = false;
    for c in description.chars() {
        let entity = html(c.encode_utf8(&mut [0; 4]));
        let n = entity.encode_utf16().count();
        if units + n > 3000 {
            truncated = true;
            break;
        }
        escaped.push_str(&entity);
        units += n;
    }
    let mut text = format!(
        "Исходник описания станции {}\nНазвание: <code>{}</code>\n\nОписание:\n<pre><code class=\"language-html\">{escaped}</code></pre>",
        card_field(&station.name, 250),
        card_field(name, 250)
    );
    if truncated {
        text.push_str("\nОписание обрезано до безопасной длины сообщения.");
    }
    text
}

fn long_session(s: &Session, now: i64) -> bool {
    s.finished_on.unwrap_or(now).saturating_sub(s.created_on) > 300_000
}

pub fn session_page(items: &[Session], page: usize, short: bool, now: i64) -> usize {
    let count = items
        .iter()
        .filter(|s| !short || long_session(s, now))
        .count();
    page.min(count.saturating_sub(1) / 5)
}

pub fn lines_for_sessions(
    items: &[Session],
    stations: &[Station],
    catalog: &Catalog,
    limit: u32,
    selected: Option<&str>,
    page: usize,
    short: bool,
    timezone: chrono_tz::Tz,
) -> View {
    render_sessions(
        items,
        stations,
        catalog,
        limit,
        selected,
        page,
        short,
        timezone,
        Utc::now().timestamp_millis(),
        crate::geoip::GeoIp::configured(),
    )
}

/// Bound individual fields while retaining complete HTML entities and UTF-16
/// characters, so a five-card page can be edited in one Telegram message.
fn card_field(value: &str, budget: usize) -> String {
    let mut result = String::new();
    let mut remaining = budget.saturating_sub(1);
    for c in value.chars() {
        let c = if c.is_control() { ' ' } else { c };
        let escaped = html(c.encode_utf8(&mut [0; 4]));
        let len = escaped.encode_utf16().count();
        if len > remaining {
            result.push('…');
            break;
        }
        remaining -= len;
        result.push_str(&escaped);
    }
    result
}

fn compact_duration(seconds: i64) -> String {
    match (seconds / 3600, seconds % 3600 / 60, seconds % 60) {
        (0, 0, s) => format!("{s} с"),
        (0, m, 0) => format!("{m} мин"),
        (0, m, s) => format!("{m} мин {s} с"),
        (h, 0, _) => format!("{h} ч"),
        (h, m, _) => format!("{h} ч {m} мин"),
    }
}

fn local_time(ms: i64, tz: chrono_tz::Tz, pattern: &str) -> String {
    DateTime::from_timestamp_millis(ms)
        .map(|t| t.with_timezone(&tz).format(pattern).to_string())
        .unwrap_or_else(|| "—".into())
}

#[allow(clippy::too_many_arguments)]
fn render_sessions(
    items: &[Session],
    stations: &[Station],
    catalog: &Catalog,
    limit: u32,
    selected: Option<&str>,
    page: usize,
    short: bool,
    timezone: chrono_tz::Tz,
    now: i64,
    geo: &crate::geoip::GeoIp,
) -> View {
    let mut filtered: Vec<_> = items
        .iter()
        .filter(|s| !short || long_session(s, now))
        .collect();
    filtered.sort_by(|a, b| b.created_on.cmp(&a.created_on));
    let total = filtered.len();
    let page = page.min(total.saturating_sub(1) / 5);
    let station = |id: &str| {
        stations
            .iter()
            .find(|s| s.uuid == id)
            .map(|s| s.name.as_str())
    };
    let selected = match selected {
        Some(id) => station(id).unwrap_or("станция неизвестна"),
        None => "все станции",
    };
    let mut text = format!(
        "Последние {limit} сессий · {} · стр. {}",
        card_field(selected, 80),
        page + 1
    );
    if filtered.is_empty() {
        text.push_str("\n\nСессии не найдены.");
    }
    let mut date = String::new();
    for (i, s) in filtered.into_iter().enumerate().skip(page * 5).take(5) {
        let next_date = local_time(s.created_on, timezone, "%Y-%m-%d");
        if next_date != date {
            text.push_str(&format!("\n\n{next_date}"));
            date = next_date;
        } else {
            text.push('\n');
        }
        let masked = s
            .client_id
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(mask)
            .unwrap_or_else(|| "—".into());
        text.push_str(&format!(
            "\n<b>{}. {}</b>\n{}\n<code>{}</code>",
            i + 1,
            card_field(title(s, catalog), 90),
            card_field(station(&s.server_id).unwrap_or("станция неизвестна"), 66),
            card_field(&masked, 42)
        ));
        if let Some((raw, addr)) = s
            .creator_ip
            .as_deref()
            .and_then(|raw| raw.parse().ok().map(|addr| (raw, addr)))
        {
            text.push_str(&format!("\nIP: <code>{}</code>", html(raw)));
            let (city, asn) = geo.names(addr);
            for name in [city, asn].into_iter().flatten() {
                text.push_str(" · ");
                text.push_str(&card_field(name, 60));
            }
        }
        let billing = s.billing_type.as_deref().unwrap_or("").to_ascii_lowercase();
        let status = s.status.as_deref().unwrap_or("").to_ascii_lowercase();
        if !billing.is_empty() {
            let icon = match billing.as_str() {
                "trial" => "🧪",
                "prepaid" => "💳",
                "subscription" => "🔁",
                _ => "💰",
            };
            text.push_str(&format!("\n{icon} {}", card_field(&billing, 22)));
        }
        if !status.is_empty() {
            let icon = match status.as_str() {
                "active" => "🟢",
                "finished" => "✅",
                "aborted" => "⛔",
                _ => "ℹ️",
            };
            text.push_str(if billing.is_empty() { "\n" } else { " · " });
            text.push_str(&format!("{icon} {}", card_field(&status, 22)));
        }
        let finish = s
            .finished_on
            .map(|end| local_time(end, timezone, "%H:%M"))
            .unwrap_or_else(|| "🟢 сейчас".into());
        text.push_str(&format!(
            "\n{}–{} ({})",
            local_time(s.created_on, timezone, "%H:%M"),
            finish,
            compact_duration(duration(s, now))
        ));
        if let Some(feedback) = s.score_text.as_deref().filter(|v| !v.is_empty()) {
            text.push_str(&format!("\nОтзыв: {}", card_field(feedback, 170)));
        } else if let Some(score) = s.score {
            text.push_str(&format!("\nОтзыв: {score}/5"));
        }
    }
    let nav = if short { "sq" } else { "sg" };
    let mode = if short { "sh" } else { "sr" };
    let toggle = if short {
        button("Показать все", "sl")
    } else {
        button("Скрыть короткие", "sh")
    };
    let mut controls = vec![
        vec![button("Обновить", mode), toggle],
        vec![button("Все станции", "sx"), button("Выбрать станцию", "sk")],
    ];
    let mut pages = vec![];
    if page > 0 {
        pages.push(button("← Страница", format!("{nav}|p={}", page - 1)));
    }
    if (page + 1) * 5 < total {
        pages.push(button("Страница →", format!("{nav}|p={}", page + 1)));
    }
    if !pages.is_empty() {
        controls.push(pages);
    }
    View {
        text,
        rows: controls,
    }
}
pub fn mask(s: &str) -> String {
    let tail = s
        .chars()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();
    format!("…{tail}")
}

pub fn timezone() -> chrono_tz::Tz {
    std::env::var("TZ")
        .ok()
        .and_then(|tz| tz.parse().ok())
        .unwrap_or(chrono_tz::Asia::Yekaterinburg)
}

#[cfg(test)]
mod session_card_tests {
    use super::*;

    #[test]
    fn cards_use_local_dates_escaped_fields_and_strict_short_filter() {
        let start = DateTime::parse_from_rfc3339("2026-01-02T18:58:00Z")
            .unwrap()
            .timestamp_millis();
        let card = |created, finished, ip| {
            serde_json::from_value::<Session>(json!({
                "uuid":"one","server_id":"station","created_on":created,"finished_on":finished,
                "product_id":"<game>","creator_ip":ip,"client_id":"unsafe<&123",
                "billing_type":"prepaid","status":"finished","score_text":"<review>"
            }))
            .unwrap()
        };
        let cards = [
            card(start + 300_000, None, Some("192.0.2.1")),
            card(start, Some(start + 300_001), Some("2001:db8::1")),
            card(start, Some(start + 300_000), None),
        ];
        let temp = tempfile::tempdir().unwrap();
        let (city, asn) = crate::geoip::tests::fixture(&temp.path().join("geo"));
        let geo = crate::geoip::GeoIp::new(Some(&city), Some(&asn));
        let text = render_sessions(
            &cards,
            &[],
            &Catalog::new(),
            20,
            None,
            0,
            true,
            "Asia/Yekaterinburg".parse().unwrap(),
            start + 601_000,
            &geo,
        )
        .text;
        for expected in [
            "2026-01-03",
            "2026-01-02",
            "<b>1. &lt;game&gt;</b>",
            "<b>2. &lt;game&gt;</b>",
            "<code>192.0.2.1</code>",
            "<code>2001:db8::1</code>",
            "Тестоград · Пример &lt;Сеть&gt;",
            "сейчас",
            "💳 prepaid",
            "✅ finished",
            "&lt;review&gt;",
        ] {
            assert!(text.contains(expected), "missing {expected} in {text}");
        }
        assert!(!text.contains("<b>3."));
        let absent = render_sessions(
            &[cards[2].clone()],
            &[],
            &Catalog::new(),
            20,
            None,
            0,
            false,
            chrono_tz::UTC,
            start,
            &geo,
        );
        assert!(!absent.text.contains("IP:"));
    }

    #[test]
    fn disappeared_page_clamps_and_large_cards_fit_single_edit() {
        let mut item: Session = serde_json::from_value(json!({
            "uuid":"one","server_id":"station","created_on":60000,"finished_on":120000,
            "creator_ip":"2001:db8:ffff:ffff:ffff:ffff:ffff:ffff"
        }))
        .unwrap();
        let costly = "<&😀".repeat(900);
        item.product_id = Some(costly.clone());
        item.score_text = Some(costly.clone());
        item.billing_type = Some(costly.clone());
        item.status = Some(costly.clone());
        let stations = [Station {
            uuid: "station".into(),
            name: costly,
            status: String::new(),
            published: None,
            allow_desktop: None,
            disable_updates: None,
            city_name: None,
            latitude: None,
            longitude: None,
            groups_list: Vec::new(),
        }];
        let items = vec![item; 6];
        let render = |page, short| {
            render_sessions(
                &items,
                &stations,
                &Catalog::new(),
                20,
                Some("station"),
                page,
                short,
                chrono_tz::UTC,
                120000,
                &crate::geoip::GeoIp::default(),
            )
        };
        let first = render(0, false).text;
        assert!(first.contains("<b>5.") && !first.contains("<b>6."));
        assert!(first.encode_utf16().count() < 3900);
        let last = render(10, false).text;
        assert!(last.contains("стр. 2") && last.contains("<b>6.") && !last.contains("<b>5."));
        assert!(render(4, true).text.contains("Сессии не найдены."));
    }
}
