//! Offline, copy-only migration from the Python release bundled with this branch.
use crate::store::Store;
use anyhow::{Context, Result, bail, ensure};
use fernet::Fernet;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params, types::ValueRef};
use serde::Deserialize;
use std::{collections::BTreeMap, fs::OpenOptions, path::Path};

pub(crate) const REVISION: &str = "0005_feedback_channels";

#[derive(Deserialize)]
struct GameSettings {
    mode: String,
    #[serde(default)]
    selected: BTreeMap<String, f64>,
    #[serde(default)]
    suspended: bool,
}

pub fn cli() -> Result<bool> {
    let args = std::env::args_os().collect::<Vec<_>>();
    match args.get(1).and_then(|a| a.to_str()) {
        Some("--import-python") if args.len() == 4 => {
            let key = std::env::var("BOT_SECRET_KEY").context("missing BOT_SECRET_KEY")?;
            import_python(Path::new(&args[2]), Path::new(&args[3]), &key)?;
            println!("Python snapshot imported; no Telegram or watcher requests made");
        }
        Some("--check-migrated") if args.len() == 3 => {
            let conn = read_only(Path::new(&args[2]))?;
            integrity(&conn)?;
            let revision: String = conn
                .query_row(
                    "SELECT source_revision FROM migration_info WHERE name='python'",
                    [],
                    |r| r.get(0),
                )
                .context("Rust database is missing a verified Python import")?;
            ensure!(revision == REVISION, "unsupported Python source revision");
            println!("Rust database passed offline check");
        }
        Some(_) => {
            bail!("expected --import-python SOURCE DESTINATION or --check-migrated DATABASE")
        }
        None => return Ok(false),
    }
    Ok(true)
}

fn read_only(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.pragma_update(None, "query_only", "ON")?;
    conn.busy_timeout(std::time::Duration::from_secs(3))?;
    Ok(conn)
}

fn integrity(conn: &Connection) -> Result<()> {
    let status: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    ensure!(status == "ok", "SQLite integrity check failed");
    Ok(())
}

pub fn import_python(source: &Path, destination: &Path, key: &str) -> Result<()> {
    let cipher = Fernet::new(key).context("invalid BOT_SECRET_KEY")?;
    let conn = read_only(source)?;
    let snapshot = conn.unchecked_transaction()?;
    integrity(&snapshot)?;
    let revisions = snapshot
        .prepare("SELECT version_num FROM alembic_version")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(
        revisions == [REVISION],
        "unsupported Python bot schema; use a copy upgraded by the baseline Python release"
    );
    for (sql, label) in [
        (
            "SELECT COUNT(*) FROM export_jobs WHERE status NOT IN ('completed','done','failed','cancelled','success','succeeded')",
            "unsettled exports",
        ),
        (
            "SELECT COUNT(*) FROM pending_updates p WHERE p.job_id IS NULL OR NOT EXISTS (SELECT 1 FROM update_digest_parts j WHERE j.id=p.job_id AND j.chat_id=p.chat_id)",
            "game events not attached to an existing digest",
        ),
        (
            "SELECT COUNT(*) FROM feedback_channel_drafts WHERE expires_at > unixepoch()",
            "active feedback setup drafts",
        ),
    ] {
        let count: i64 = snapshot.query_row(sql, [], |r| r.get(0))?;
        ensure!(
            count == 0,
            "offline import stopped: {count} {label}; the Python snapshot was not modified"
        );
    }
    // Exclusive create: never overwrite the source or a prior release database.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .context("destination must not already exist")?;
    let result = populate(&snapshot, destination, key, &cipher);
    if result.is_err() {
        let _ = std::fs::remove_file(destination);
    }
    result
}

fn populate(src: &Connection, path: &Path, key: &str, cipher: &Fernet) -> Result<()> {
    let store = Store::open(path, key)?;
    let dst = store.connection.unchecked_transaction()?;
    let mut statement = src.prepare(
        "SELECT telegram_chat_id,drova_user_id,encrypted_proxy_token,selected_station_id,session_limit,timezone FROM chat_profiles ORDER BY telegram_chat_id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let chat: i64 = row.get(0)?;
        let owner: Option<String> = row.get(1)?;
        let encrypted = match row.get_ref(2)? {
            ValueRef::Null => None,
            ValueRef::Blob(b) | ValueRef::Text(b) => {
                let value = std::str::from_utf8(b).context("invalid encrypted token encoding")?;
                let clear = cipher.decrypt(value).map_err(|_| {
                    anyhow::anyhow!("could not decrypt a snapshot token with BOT_SECRET_KEY")
                })?;
                ensure!(
                    std::str::from_utf8(&clear).is_ok(),
                    "snapshot token is not UTF-8"
                );
                Some(value.to_owned())
            }
            _ => bail!("unexpected encrypted token storage class"),
        };
        let station: Option<String> = row.get(3)?;
        let limit: u32 = row.get(4)?;
        let tz: String = row.get(5)?;
        ensure!(
            tz.parse::<chrono_tz::Tz>().is_ok(),
            "invalid snapshot profile timezone"
        );
        dst.execute(
            "INSERT INTO profiles(chat_id,owner,encrypted_token,station,session_limit,timezone) VALUES(?,?,?,?,?,?)",
            params![chat,owner,encrypted,station,limit,tz],
        )?;
    }

    let mut statement = src.prepare(
        "SELECT d.id,d.chat_id,d.kind,d.target_chat_id,d.enabled,d.initialized,d.generation,
                (d.suspended IS NOT NULL OR s.suspended IS NOT NULL)
           FROM feedback_destinations d JOIN feedback_subscriptions s ON s.chat_id=d.chat_id AND s.account_id=d.account_id
           JOIN chat_profiles p ON p.telegram_chat_id=d.chat_id AND p.drova_user_id=d.account_id
          ORDER BY d.id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let chat: i64 = row.get(1)?;
        let kind: String = row.get(2)?;
        ensure!(
            matches!(kind.as_str(), "personal" | "channel"),
            "unexpected feedback destination"
        );
        let target: i64 = row.get(3)?;
        let mode = if row.get::<_, bool>(4)? { "on" } else { "off" };
        let initialized: bool = row.get(5)?;
        let revision = format!("{id}-{}", row.get::<_, i64>(6)?);
        let suspended: bool = row.get(7)?;
        dst.execute(
            "INSERT INTO notice_subscriptions(chat_id,kind,target,mode,initialized,revision,suspended) VALUES(?,?,?,?,?,?,?)",
            params![chat,kind,target,mode,initialized,revision,suspended],
        )?;

        let mut seen = src.prepare(
            "SELECT f.session_id FROM feedback_seen f JOIN feedback_destinations d
              ON d.id=f.destination_id AND d.account_id=f.account_id AND d.chat_id=f.chat_id WHERE d.id=?",
        )?;
        let mut seen = seen.query([id])?;
        while let Some(item) = seen.next()? {
            dst.execute(
                "INSERT INTO notice_events(chat_id,kind,event_key,due) VALUES(?,?,?,0)",
                params![chat, kind, item.get::<_, String>(0)?],
            )?;
        }
        let mut parts = src.prepare(
            "SELECT f.id,f.text,f.attempts,f.next_attempt_at FROM feedback_parts f JOIN feedback_destinations d
              ON d.id=f.destination_id AND d.account_id=f.account_id AND d.chat_id=f.chat_id
             WHERE d.id=? AND f.status='pending' ORDER BY f.id",
        )?;
        let mut parts = parts.query([id])?;
        while let Some(item) = parts.next()? {
            dst.execute(
                "INSERT INTO notice_events(chat_id,kind,event_key,body,due,exact,attempts) VALUES(?,?,?,?,?,1,?)",
                params![chat,kind,format!("legacy-part:{}", item.get::<_,i64>(0)?),item.get::<_,String>(1)?,
                    due(item.get(3)?)?,item.get::<_,u32>(2)?],
            )?;
        }
    }

    let cursor = src
        .query_row("SELECT cursor FROM update_feed WHERE id=1", [], |r| {
            r.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten();
    let mut statement = src.prepare(
        "SELECT u.chat_id,u.payload FROM update_subscriptions u
          JOIN chat_profiles p ON p.telegram_chat_id=u.chat_id
         WHERE p.encrypted_proxy_token IS NOT NULL AND p.drova_user_id IS NOT NULL ORDER BY u.chat_id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let chat: i64 = row.get(0)?;
        let policy: String = row.get(1)?;
        let data: GameSettings = serde_json::from_str(&policy)
            .map_err(|_| anyhow::anyhow!("invalid game subscription payload"))?;
        let mode = match data.mode.as_str() {
            "off" | "all" | "all_supported" => data.mode,
            "selected" => {
                ensure!(
                    data.selected.keys().all(|id| id.contains(':')
                        && id.bytes().all(|c| c.is_ascii_lowercase()
                            || c.is_ascii_digit()
                            || b":_-".contains(&c))),
                    "invalid selected game identifier"
                );
                format!(
                    "selected:{}",
                    data.selected.keys().cloned().collect::<Vec<_>>().join(",")
                )
            }
            _ => bail!("unknown game subscription mode"),
        };
        dst.execute(
            "INSERT INTO notice_subscriptions(chat_id,kind,target,mode,cursor,initialized,suspended,game_policy) VALUES(?,'games',?,?,?,?,?,?)",
            params![chat,chat,mode,cursor,cursor.is_some(),data.suspended,policy],
        )?;
        let mut parts = src.prepare(
            "SELECT id,text,attempts,next_attempt_at FROM update_digest_parts
             WHERE chat_id=? AND status='pending' ORDER BY created_at,part_number,id",
        )?;
        let mut parts = parts.query([chat])?;
        while let Some(item) = parts.next()? {
            dst.execute(
                "INSERT INTO notice_events(chat_id,kind,event_key,body,due,exact,attempts) VALUES(?,'games',?,?,?,1,?)",
                params![chat,format!("legacy-digest:{}", item.get::<_,String>(0)?),item.get::<_,String>(1)?,
                    due(item.get(3)?)?,item.get::<_,u32>(2)?],
            )?;
        }
    }

    // Reject dangling active delivery records rather than silently discarding them.
    for (kind, table) in [
        ("legacy-part:%", "feedback_parts"),
        ("legacy-digest:%", "update_digest_parts"),
    ] {
        let expected: i64 = src.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE status='pending'"),
            [],
            |r| r.get(0),
        )?;
        let found: i64 = dst.query_row(
            "SELECT COUNT(*) FROM notice_events WHERE event_key LIKE ?",
            [kind],
            |r| r.get(0),
        )?;
        ensure!(
            expected == found,
            "unmapped pending delivery records; snapshot left intact"
        );
    }
    let source_profiles: i64 =
        src.query_row("SELECT COUNT(*) FROM chat_profiles", [], |r| r.get(0))?;
    let target_profiles: i64 = dst.query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0))?;
    ensure!(source_profiles == target_profiles, "profile count mismatch");
    integrity(&dst)?;
    dst.execute(
        "INSERT INTO migration_info(name,source_revision) VALUES('python',?)",
        [REVISION],
    )?;
    dst.commit()?;
    Ok(())
}

fn due(value: f64) -> Result<i64> {
    ensure!(
        (0. ..=253402300799.).contains(&value),
        "invalid retry timestamp"
    );
    Ok(value.ceil() as i64)
}
