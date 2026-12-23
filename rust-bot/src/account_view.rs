use drova_telegram_rust::{
    drova::Station,
    view::{Catalog, html, stamp_in},
};
use serde_json::Value;

fn group_digits(text: &str) -> String {
    let (sign, digits) = text.strip_prefix('-').map_or(("", text), |s| ("-", s));
    let mut grouped = String::new();
    for (i, c) in digits.chars().rev().enumerate() {
        if i != 0 && i % 3 == 0 {
            grouped.push(' ');
        }
        grouped.push(c);
    }
    format!("{sign}{}", grouped.chars().rev().collect::<String>())
}

fn integer(value: &Value) -> String {
    value
        .as_i64()
        .map(|n| group_digits(&n.to_string()))
        .unwrap_or_else(|| "—".into())
}

fn money(value: &Value) -> String {
    let Some(n) = value.as_f64() else {
        return "скрыто".into();
    };
    let formatted = format!("{n:.2}");
    let (whole, cents) = formatted.split_once('.').unwrap_or((&formatted, "00"));
    format!("{}.{cents}", group_digits(whole))
}

fn timestamp(value: &Value, tz: chrono_tz::Tz) -> String {
    value
        .as_i64()
        .map(|ms| stamp_in(ms, tz))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "—".into())
}

fn minutes(value: &Value) -> String {
    value
        .as_i64()
        .map(|ms| group_digits(&(ms.max(0) / 60_000).to_string()))
        .unwrap_or_else(|| "—".into())
}

fn compact_duration(value: &Value) -> String {
    let Some(ms) = value.as_i64() else {
        return "—".into();
    };
    let minutes = ms.max(0) / 60_000;
    let hours = minutes / 60;
    let days = hours / 24;
    if days > 0 {
        format!("{days} д {} ч", hours % 24)
    } else if hours > 0 {
        format!("{hours} ч {} мин", minutes % 60)
    } else {
        format!("{minutes} мин")
    }
}

pub(super) fn billing(
    stats: &Value,
    deals: &Value,
    settlements: &Value,
    timezone: chrono_tz::Tz,
) -> String {
    let mut lines = vec!["Аккаунт".into(), String::new(), "Минуты".into()];
    for (key, label) in [
        ("allowed_to_sell_minutes", "Доступно к продаже"),
        ("sold_minutes", "Продано"),
        ("used_minutes", "Использовано"),
    ] {
        lines.push(format!("{label}: {} мин", integer(&stats[key])));
    }
    lines.push(format!("Баланс минут: {}", money(&stats["balance"])));
    lines.extend([String::new(), "Открытые выплаты".into()]);
    match deals.as_array() {
        Some(rows) if !rows.is_empty() => {
            for deal in rows.iter().take(5) {
                lines.push(format!(
                    "{} · сумма {} · к выплате {}",
                    timestamp(&deal["created_on"], timezone),
                    money(&deal["sum"]),
                    money(&deal["payout"])
                ));
            }
        }
        Some(_) => lines.push("Нет открытых выплат.".into()),
        None => lines.push("Не удалось прочитать выплаты.".into()),
    }
    lines.extend([String::new(), "Последние операции с минутами".into()]);
    match settlements.as_array() {
        Some(rows) if !rows.is_empty() => {
            for row in rows.iter().take(5) {
                let order = match row["has_order"].as_bool() {
                    Some(true) => "заказ",
                    Some(false) => "без заказа",
                    None => "тип операции неизвестен",
                };
                lines.push(format!(
                    "{} · {} мин · {order}",
                    timestamp(&row["created_on"], timezone),
                    minutes(&row["playtime_msecs"])
                ));
            }
        }
        Some(_) => lines.push("Операций нет.".into()),
        None => lines.push("Не удалось прочитать операции.".into()),
    }
    lines.join("\n")
}

fn usage_stat(row: &Value) -> String {
    format!(
        "{} сессий · {}",
        integer(&row["sessionCount"]),
        compact_duration(&row["totalMsecs"])
    )
}

pub(super) fn usage(data: &Value, stations: &[Station], catalog: &Catalog) -> String {
    let mut lines = vec!["Статистика использования".into(), String::new()];
    for (key, label) in [
        ("todayStat", "Сегодня"),
        ("weekStat", "Неделя"),
        ("monthStat", "Месяц"),
    ] {
        lines.push(format!("{label}: {}", usage_stat(&data[key]["totalStat"])));
    }
    for (kind, title) in [
        ("perServerStats", "Топ станций за месяц"),
        ("perGameStats", "Топ игр за месяц"),
    ] {
        lines.extend([String::new(), title.into()]);
        let Some(items) = data["monthStat"][kind].as_object() else {
            lines.push("Нет данных.".into());
            continue;
        };
        let mut ranked = items
            .iter()
            .map(|(id, row)| {
                (
                    id,
                    if kind == "perServerStats" {
                        &row["totalStat"]
                    } else {
                        row
                    },
                )
            })
            .filter(|(_, row)| row["totalMsecs"].is_i64() && row["sessionCount"].is_i64())
            .collect::<Vec<_>>();
        ranked.sort_by(|(a_id, a), (b_id, b)| {
            (b["totalMsecs"].as_i64(), b["sessionCount"].as_i64(), b_id).cmp(&(
                a["totalMsecs"].as_i64(),
                a["sessionCount"].as_i64(),
                a_id,
            ))
        });
        if ranked.is_empty() {
            lines.push("Нет данных.".into());
            continue;
        }
        for (i, (id, row)) in ranked.into_iter().take(5).enumerate() {
            let name = if kind == "perServerStats" {
                stations
                    .iter()
                    .find(|s| s.uuid == *id)
                    .map(|s| html(&s.name))
                    .unwrap_or_else(|| format!("станция <code>{}</code>", html(id)))
            } else {
                catalog
                    .get(id)
                    .map(|name| html(name))
                    .unwrap_or_else(|| format!("product <code>{}</code>", html(id)))
            };
            lines.push(format!("{}. {name} · {}", i + 1, usage_stat(row)));
        }
    }
    lines.join("\n")
}

fn promo_lines(data: &Value, owner: &str, timezone: chrono_tz::Tz) -> Option<Vec<String>> {
    let rows = if let Some(rows) = data.as_array().or(data["promocodes"].as_array()) {
        rows.iter().collect::<Vec<_>>()
    } else if data.is_object() && (data.get("promocode").is_some() || data.get("code").is_some()) {
        vec![data]
    } else {
        return None;
    };
    rows.into_iter()
        .map(|row| {
            if row["merchant_id"].as_str().is_some_and(|id| id != owner) {
                return None;
            }
            let code = row["promocode"].as_str().or(row["code"].as_str())?;
            if code.trim().is_empty() || code.chars().any(char::is_control) || code.len() > 512 {
                return None;
            }
            let playtime = if row["playtime_msecs"].is_i64() {
                minutes(&row["playtime_msecs"])
            } else {
                integer(&row["minutes"])
            };
            let expiry = timestamp(&row["expired_on"], timezone);
            Some(format!(
                "<code>{}</code> · {playtime} мин · до {expiry}",
                html(code)
            ))
        })
        .collect()
}

pub(super) fn unused_promocodes(data: &Value, owner: &str, timezone: chrono_tz::Tz) -> String {
    match promo_lines(data, owner, timezone) {
        Some(lines) if lines.is_empty() => "Неактивированных промокодов нет.".into(),
        Some(lines) => format!("Неактивированные промокоды:\n{}", lines.join("\n")),
        None => "Не удалось прочитать список промокодов. Обновите список позже.".into(),
    }
}

pub(super) fn issued_promocodes(
    data: &Value,
    owner: &str,
    requested_minutes: u32,
    timezone: chrono_tz::Tz,
) -> String {
    match promo_lines(data, owner, timezone) {
        Some(lines) if !lines.is_empty() => format!(
            "{} на {requested_minutes} мин:\n{}",
            if lines.len() == 1 {
                "Выпущен промокод"
            } else {
                "Выпущены промокоды"
            },
            lines.join("\n")
        ),
        _ => "Выпуск промокода не подтверждён. Проверьте /promocodes перед повтором.".into(),
    }
}
