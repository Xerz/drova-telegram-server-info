use crate::{
    drova::{Session, Station},
    view::{Catalog, duration, mask, stamp, title},
};
use anyhow::{Result, bail};
use chrono::Utc;
use rust_xlsxwriter::Workbook;

pub const SESSION_HEADERS: &[&str] = &[
    "ID",
    "Станция",
    "Игра",
    "Клиент",
    "Начало (UTC)",
    "Конец (UTC)",
    "Длительность (с)",
    "Биллинг",
    "Статус",
    "Отзыв",
];
pub fn session_rows<'a>(
    sessions: &'a [Session],
    stations: &[Station],
    catalog: &Catalog,
    limit: usize,
) -> Result<Vec<Vec<String>>> {
    if sessions.len() > limit {
        bail!("export row limit exceeded");
    }
    let now = Utc::now().timestamp_millis();
    Ok(sessions
        .iter()
        .map(|s| {
            vec![
                s.uuid.clone(),
                stations
                    .iter()
                    .find(|st| st.uuid == s.server_id)
                    .map(|st| st.name.clone())
                    .unwrap_or_default(),
                title(s, catalog).to_owned(),
                s.client_id.as_deref().map(mask).unwrap_or_default(),
                stamp(s.created_on),
                s.finished_on.map(stamp).unwrap_or_default(),
                duration(s, now).to_string(),
                s.billing_type.clone().unwrap_or_default(),
                s.status.clone().unwrap_or_default(),
                s.score_text.clone().unwrap_or_default(),
            ]
        })
        .collect())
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
    for (col, name) in headers.iter().enumerate() {
        sheet.write_string(0, col.try_into()?, *name)?;
    }
    for (row, line) in rows.iter().enumerate() {
        for (col, value) in line.iter().enumerate() {
            sheet.write_string((row + 1).try_into()?, col.try_into()?, value)?;
        }
    }
    Ok(wb.save_to_buffer()?)
}
