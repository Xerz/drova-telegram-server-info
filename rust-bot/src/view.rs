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
            rows.push(vec![button(s.name.clone(), format!("{code}|s={}", s.uuid))]);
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
        text: "Выберите станцию:".to_owned(),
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
    let now = Utc::now().timestamp_millis();
    let filtered: Vec<_> = items
        .iter()
        .filter(|s| !short || duration(s, now) > 300)
        .collect();
    let page = page.min(filtered.len().saturating_sub(1) / 5);
    let selected = stations
        .iter()
        .find(|x| Some(x.uuid.as_str()) == selected)
        .map(|x| x.name.as_str())
        .unwrap_or("все станции");
    let mut text = format!(
        "Последние {limit} сессий · {} · стр. {}",
        html(selected),
        page + 1
    );
    if filtered.is_empty() {
        text.push_str("\n\nСессии не найдены.");
    }
    for (i, s) in filtered.into_iter().enumerate().skip(page * 5).take(5) {
        let name = stations
            .iter()
            .find(|x| x.uuid == s.server_id)
            .map(|x| x.name.as_str())
            .unwrap_or("станция неизвестна");
        let masked = s.client_id.as_deref().map(|x| mask(x)).unwrap_or_default();
        text.push_str(&format!(
            "\n\n<b>{}. {}</b>\n{}\n<code>{}</code>\n{} · {} мин",
            i + 1,
            html(title(s, catalog)),
            html(name),
            html(&masked),
            stamp_in(s.created_on, timezone),
            duration(s, now) / 60
        ));
        if let Some(feedback) = s.score_text.as_deref().filter(|x| !x.is_empty()) {
            text.push_str(&format!(
                "\nОтзыв: {}",
                html(&feedback.chars().take(180).collect::<String>())
            ));
        }
    }
    let nav = if short { "sq" } else { "sg" };
    let mode = if short { "sh" } else { "sr" };
    let toggle = if short {
        button("Все сессии", "sl")
    } else {
        button("Дольше 5 минут", "sh")
    };
    let mut controls = vec![
        vec![button("Обновить", mode), toggle],
        vec![button("Выбрать станцию", "sk")],
    ];
    let mut pages = vec![];
    if page > 0 {
        pages.push(button("Назад", format!("{nav}|p={}", page - 1)));
    }
    let total = items
        .iter()
        .filter(|s| !short || duration(s, now) > 300)
        .count();
    if (page + 1) * 5 < total {
        pages.push(button("Вперед", format!("{nav}|p={}", page + 1)));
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
