use crate::{
    drova::{Session, Station},
    view::{Catalog, duration},
};
use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use rust_xlsxwriter::{Color, Format, Formula, Workbook};
use std::collections::BTreeMap;

pub const SESSION_HEADERS: &[&str] = &[
    "station_name",
    "game_name",
    "creator_ip",
    "city",
    "range_km",
    "asn",
    "date",
    "duration",
    "start_time",
    "finish_time",
    "billing_type",
    "status",
    "abort_comment",
    "client_id",
    "uuid",
    "server_id",
    "merchant_id",
    "product_id",
    "created_on",
    "finished_on",
    "score",
    "score_reason",
    "score_text",
    "parent",
    "sched_hints",
];
pub fn session_rows(
    sessions: &[Session],
    stations: &[Station],
    catalog: &Catalog,
    limit: usize,
    now: DateTime<Utc>,
    timezone: chrono_tz::Tz,
) -> Result<Vec<Vec<String>>> {
    if sessions.len() > limit {
        bail!("export row limit exceeded");
    }
    let fmt = |ms: Option<i64>, format: &str| {
        ms.and_then(DateTime::from_timestamp_millis)
            .map(|dt| dt.with_timezone(&timezone).format(format).to_string())
            .unwrap_or_default()
    };
    Ok(sessions
        .iter()
        .map(|s| {
            let secs = duration(s, now.timestamp_millis());
            vec![
                stations
                    .iter()
                    .find(|st| st.uuid == s.server_id)
                    .map(|st| st.name.clone())
                    .unwrap_or_default(),
                s.product_id
                    .as_ref()
                    .and_then(|id| catalog.get(id))
                    .map(String::as_str)
                    .unwrap_or("Неизвестная игра")
                    .into(),
                s.creator_ip.clone().unwrap_or_default(),
                String::new(),
                String::new(),
                String::new(),
                fmt(Some(s.created_on), "%Y-%m-%d"),
                format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60),
                fmt(Some(s.created_on), "%H:%M:%S"),
                fmt(s.finished_on, "%H:%M:%S"),
                s.billing_type.clone().unwrap_or_default(),
                s.status.clone().unwrap_or_default(),
                String::new(),
                s.client_id.clone().unwrap_or_default(),
                s.uuid.clone(),
                s.server_id.clone(),
                s.merchant_id.clone().unwrap_or_default(),
                s.product_id.clone().unwrap_or_default(),
                s.created_on.to_string(),
                s.finished_on.map(|v| v.to_string()).unwrap_or_default(),
                s.score.map(|v| v.to_string()).unwrap_or_default(),
                String::new(),
                s.score_text.clone().unwrap_or_default(),
                String::new(),
                String::new(),
            ]
        })
        .collect())
}
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for char in name.trim().chars() {
        if char.is_ascii_alphanumeric() || matches!(char,'а'..='я'|'А'..='Я'|'_'|'-') {
            out.extend(char.to_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let slug = out.trim_matches('-').chars().take(105).collect::<String>();
    if slug.is_empty() {
        "station".into()
    } else {
        slug
    }
}
pub fn safe_csv(value: &str) -> String {
    let trimmed = value.trim_start();
    if trimmed.starts_with(['=', '+', '-', '@']) || value.starts_with(['\t', '\r', '\n']) {
        format!("'{value}")
    } else {
        value.to_string()
    }
}
pub fn csv(headers: &[&str], rows: &[Vec<String>]) -> Result<Vec<u8>> {
    let mut w = csv::Writer::from_writer(Vec::new());
    w.write_record(headers)?;
    for line in rows {
        w.write_record(line.iter().map(|value| safe_csv(value)))?;
    }
    Ok(w.into_inner()?)
}
pub fn xlsx(headers: &[&str], rows: &[Vec<String>]) -> Result<Vec<u8>> {
    let mut wb = Workbook::new();
    let sheet = wb.add_worksheet();
    sheet.set_name("sessions")?;
    for (col, name) in headers.iter().enumerate() {
        sheet.write_string(0, col.try_into()?, *name)?;
    }
    for (row, line) in rows.iter().enumerate() {
        for (col, value) in line.iter().enumerate() {
            if matches!(col, 18 | 19)
                && let Ok(epoch) = value.parse::<i64>()
            {
                sheet.write_number((row + 1).try_into()?, col.try_into()?, epoch as f64)?;
            } else {
                sheet.write_string((row + 1).try_into()?, col.try_into()?, value)?;
            }
        }
    }
    Ok(wb.save_to_buffer()?)
}
pub fn products(stations: &[Station], cells: &[(String, String, String)]) -> Result<Vec<u8>> {
    let mut wb = Workbook::new();
    let sheet = wb.add_worksheet();
    sheet.set_name("products")?;
    sheet.write_string(0, 0, "Продукт")?;
    for (col, st) in stations.iter().enumerate() {
        sheet.write_string(0, (col + 1).try_into()?, &st.name)?;
    }
    let mut matrix: BTreeMap<&str, BTreeMap<&str, &str>> = BTreeMap::new();
    for (station, game, value) in cells {
        matrix.entry(game).or_default().insert(station, value);
    }
    let mut rows = matrix.into_iter().collect::<Vec<_>>();
    rows.sort_by_key(|(title, _)| title.to_lowercase());
    let highlight = Format::new().set_background_color(Color::Yellow);
    for (row, (game, values)) in rows.into_iter().enumerate() {
        let row = (row + 1).try_into()?;
        sheet.write_string(row, 0, game)?;
        for (col, st) in stations.iter().enumerate() {
            if let Some(value) = values.get(st.uuid.as_str()) {
                if *value == "Active" {
                    sheet.write_string(row, (col + 1).try_into()?, *value)?;
                } else {
                    sheet.write_string_with_format(
                        row,
                        (col + 1).try_into()?,
                        *value,
                        &highlight,
                    )?;
                }
            }
        }
    }
    Ok(wb.save_to_buffer()?)
}
pub fn product_time(
    stations: &[Station],
    sessions: &[Session],
    catalog: &Catalog,
    now: DateTime<Utc>,
) -> Result<Vec<u8>> {
    let mut wb = Workbook::new();
    let sheet = wb.add_worksheet();
    sheet.set_name("product-time")?;
    sheet.write_string(0, 0, "Продукт")?;
    for (col, st) in stations.iter().enumerate() {
        sheet.write_string(0, (col + 1).try_into()?, &st.name)?;
    }
    let total_col = (stations.len() + 1).try_into()?;
    sheet.write_string(0, total_col, "Всего")?;
    let mut matrix: BTreeMap<&str, BTreeMap<&str, i64>> = BTreeMap::new();
    for s in sessions {
        *matrix
            .entry(s.product_id.as_deref().unwrap_or_default())
            .or_default()
            .entry(&s.server_id)
            .or_default() += duration(s, now.timestamp_millis());
    }
    let mut rows = matrix
        .into_iter()
        .map(|(id, values)| {
            (
                catalog
                    .get(id)
                    .map(String::as_str)
                    .unwrap_or("Неизвестная игра"),
                values,
            )
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|(t, _)| t.to_lowercase());
    let hh = Format::new().set_num_format("[h]:mm:ss");
    for (row, (title, values)) in rows.into_iter().enumerate() {
        let rid = (row + 1).try_into()?;
        sheet.write_string(rid, 0, title)?;
        for (col, st) in stations.iter().enumerate() {
            sheet.write_number_with_format(
                rid,
                (col + 1).try_into()?,
                *values.get(st.uuid.as_str()).unwrap_or(&0) as f64 / 86400.0,
                &hh,
            )?;
        }
        let formula = if stations.is_empty() {
            "=0".into()
        } else {
            let column = rust_xlsxwriter::utility::column_number_to_name(total_col - 1);
            format!("=SUM(B{}:{column}{})", rid + 1, rid + 1)
        };
        let seconds = stations
            .iter()
            .map(|st| *values.get(st.uuid.as_str()).unwrap_or(&0))
            .sum::<i64>();
        let cached_total = (seconds as f64 / 86400.0).to_string();
        sheet.write_formula_with_format(
            rid,
            total_col,
            Formula::new(formula).set_result(cached_total),
            &hh,
        )?;
    }
    Ok(wb.save_to_buffer()?)
}
