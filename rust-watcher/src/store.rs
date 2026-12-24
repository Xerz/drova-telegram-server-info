use crate::registry::{self, Catalog};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::time::Duration;
use unicode_casefold::UnicodeCaseFold;
use uuid::Uuid;

const LEGACY_DDL: &str = "
    CREATE TABLE watcher_meta(id INTEGER NOT NULL PRIMARY KEY, stream_id VARCHAR(36) NOT NULL, catalog_updated_at FLOAT, checked_at FLOAT);
    CREATE TABLE watched_apps(appid INTEGER NOT NULL, branch VARCHAR(32) NOT NULL, title TEXT NOT NULL, active BOOLEAN NOT NULL, buildid VARCHAR(64), last_success_at FLOAT, error_code VARCHAR(64), PRIMARY KEY(appid, branch));
    CREATE TABLE watcher_events(seq INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, appid INTEGER NOT NULL, branch VARCHAR(32) NOT NULL, title TEXT NOT NULL, previous_buildid VARCHAR(64) NOT NULL, buildid VARCHAR(64) NOT NULL, observed_at FLOAT NOT NULL);
";
const OBJECT_DDL: &str = "
    CREATE TABLE update_objects(id VARCHAR(40) NOT NULL PRIMARY KEY, provider VARCHAR(20) NOT NULL, active BOOLEAN NOT NULL, payload TEXT NOT NULL);
    CREATE TABLE update_journal(seq INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, payload TEXT NOT NULL);
    CREATE TABLE provider_status(id VARCHAR(20) NOT NULL PRIMARY KEY, payload TEXT NOT NULL);
";

fn public() -> String {
    "public".into()
}
fn steam() -> String {
    "steam".into()
}
fn game() -> String {
    "game".into()
}
fn windows() -> String {
    "windows".into()
}
fn full() -> String {
    "full".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Object {
    pub id: String,
    pub appid: Option<u32>,
    pub provider: String,
    pub external_id: String,
    pub platform: String,
    pub channel: String,
    pub kind: String,
    pub title: String,
    pub related_games: Vec<String>,
    pub linked_objects: Vec<String>,
    pub coverage: String,
    pub news_url: String,
    pub version: Option<String>,
    pub buildid: Option<String>,
    pub last_success_at: Option<String>,
    pub error_code: Option<String>,
}

impl Default for Object {
    fn default() -> Self {
        Self {
            id: String::new(),
            appid: None,
            provider: steam(),
            external_id: String::new(),
            platform: windows(),
            channel: public(),
            kind: game(),
            title: String::new(),
            related_games: vec![],
            linked_objects: vec![],
            coverage: full(),
            news_url: String::new(),
            version: None,
            buildid: None,
            last_success_at: None,
            error_code: None,
        }
    }
}

impl Object {
    pub fn from_steam(appid: u32, title: String) -> Self {
        Self {
            id: format!("steam:{appid}"),
            appid: Some(appid),
            external_id: appid.to_string(),
            title,
            news_url: format!("https://store.steampowered.com/news/app/{appid}"),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    #[serde(flatten)]
    pub object: Object,
    pub stream_id: String,
    pub seq: i64,
    #[serde(default = "public")]
    pub branch: String,
    pub previous_buildid: String,
    pub observed_at: String,
}

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub checked_at: Option<String>,
    pub total: u64,
    pub covered: u64,
    pub unmapped: u64,
    pub error_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Feed {
    pub games: Vec<Object>,
    pub objects: Vec<Object>,
    pub providers: BTreeMap<String, Status>,
    pub catalog_updated_at: Option<String>,
    pub checked_at: Option<String>,
    pub drova_product_map: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub events: Vec<Event>,
    pub next_cursor: String,
    pub has_more: bool,
}

#[derive(Debug)]
pub enum PageRead {
    Data(Page),
    Conflict(String),
    Invalid,
}

fn iso(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}
fn ts(time: DateTime<Utc>) -> f64 {
    time.timestamp() as f64 + f64::from(time.timestamp_subsec_nanos()) / 1e9
}
fn from_ts(time: f64) -> Result<String> {
    ensure!(time.is_finite(), "invalid stored timestamp");
    let secs = time.floor() as i64;
    let micros = ((time - time.floor()) * 1e6).round() as i64;
    let time = DateTime::from_timestamp(
        secs + micros.div_euclid(1_000_000),
        micros.rem_euclid(1_000_000) as u32 * 1000,
    )
    .context("invalid stored timestamp")?;
    Ok(iso(time))
}

mod readiness;

pub struct Store(
    Connection,
    Option<readiness::Progress>,
    Option<BTreeMap<String, String>>,
);

impl Store {
    pub fn open(path: &Path, enabled: &BTreeSet<String>) -> Result<Self> {
        Self::open_inner(path, false, enabled)
    }

    pub fn open_prepared(path: &Path, enabled: &BTreeSet<String>) -> Result<Self> {
        Self::open_inner(path, true, enabled)
    }

    fn open_inner(path: &Path, prepared: bool, enabled: &BTreeSet<String>) -> Result<Self> {
        ensure!(
            path.is_absolute(),
            "STEAM_DATABASE_URL must identify an absolute path"
        );
        let mut conn = if prepared {
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                .context("missing prepared watcher database")?
        } else {
            Connection::open(path)?
        };
        conn.busy_timeout(Duration::from_secs(5))?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let has_version: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='alembic_version')", [], |r| r.get(0))?;
        if !has_version {
            ensure!(!prepared, "watcher database has no prepared schema");
            let existing: u32 = tx.query_row("SELECT count(*) FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%'", [], |r| r.get(0))?;
            ensure!(
                existing == 0,
                "missing watcher Alembic revision in populated database"
            );
            tx.execute_batch(
                "CREATE TABLE alembic_version(version_num VARCHAR(32) NOT NULL PRIMARY KEY);",
            )?;
            tx.execute_batch(LEGACY_DDL)?;
            tx.execute_batch(OBJECT_DDL)?;
            tx.execute("INSERT INTO alembic_version VALUES ('0002_platforms')", [])?;
        } else {
            let mut query = tx.prepare("SELECT version_num FROM alembic_version")?;
            let versions = query
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(query);
            match versions.as_slice() {
                [version] if version == "0002_platforms" => {}
                [version] if version == "0001_watcher" && !prepared => {
                    migrate_legacy(&tx)?;
                    tx.execute(
                        "UPDATE alembic_version SET version_num='0002_platforms'",
                        [],
                    )?;
                }
                _ => bail!("unsupported watcher Alembic revision"),
            }
        }
        let existing_stream: Option<String> = tx
            .query_row("SELECT stream_id FROM watcher_meta WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(stream) = existing_stream {
            ensure!(
                Uuid::parse_str(&stream).is_ok(),
                "invalid existing watcher stream"
            );
        } else {
            ensure!(!prepared, "watcher database has no prepared stream");
            let history: u32 = tx.query_row("SELECT (SELECT count(*) FROM update_journal) + (SELECT count(*) FROM update_objects) + (SELECT count(*) FROM provider_status)", [], |r| r.get(0))?;
            ensure!(history == 0, "watcher stream missing in populated database");
            tx.execute(
                "INSERT INTO watcher_meta(id,stream_id) VALUES(1,?)",
                [Uuid::new_v4().to_string()],
            )?;
        }
        validate_active(&tx, Some(enabled))?;
        // Validate expected table shapes, including for previously migrated empty databases.
        tx.prepare("SELECT id,provider,active,payload FROM update_objects")?;
        tx.prepare("SELECT seq,payload FROM update_journal")?;
        tx.prepare("SELECT id,payload FROM provider_status")?;
        tx.commit()?;
        Ok(Self(conn, None, None))
    }

    fn snapshot_uri(path: &Path) -> Result<url::Url> {
        ensure!(
            path.is_absolute(),
            "watcher check needs an absolute SQLite path"
        );
        ensure!(path.is_file(), "watcher database copy does not exist");
        // Immutable mode guarantees this preflight creates neither a journal nor a shared-memory
        // sidecar. It must not be used on a live database or an incomplete raw copy of one.
        for suffix in ["-wal", "-journal", "-shm"] {
            let mut sidecar = path.as_os_str().to_os_string();
            sidecar.push(suffix);
            ensure!(
                !Path::new(&sidecar).try_exists()?,
                "sidecar present; use a standalone SQLite backup copy"
            );
        }
        let mut uri = url::Url::from_file_path(path)
            .map_err(|()| anyhow::anyhow!("invalid watcher SQLite path"))?;
        uri.set_query(Some("mode=ro&immutable=1"));
        Ok(uri)
    }

    pub fn check_copy(path: &Path) -> Result<()> {
        let uri = Self::snapshot_uri(path)?;
        let conn = Connection::open_with_flags(
            uri.as_str(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )?;
        let result: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        ensure!(result == "ok", "watcher SQLite quick_check failed");
        let (version, count): (String, i64) = conn.query_row(
            "SELECT coalesce(max(version_num),''),count(*) FROM alembic_version",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        ensure!(
            version == "0002_platforms" && count == 1,
            "watcher copy must use Alembic revision 0002_platforms"
        );
        let (stream, _, _) = meta(&conn)?;
        ensure!(Uuid::parse_str(&stream).is_ok(), "invalid watcher stream");
        validate_active(&conn, None)?;
        let store = Self(conn, None, None);
        store.games()?;
        store.events(None, 1)?;
        Ok(())
    }

    pub fn replace_catalog(&mut self, catalog: Catalog, now: DateTime<Utc>) -> Result<()> {
        let Catalog {
            objects,
            unmapped,
            product_map,
        } = catalog;
        let tx = self.0.transaction()?;
        let active: HashSet<_> = objects.iter().map(|o| o.id.as_str()).collect();
        let mut query = tx.prepare("SELECT id FROM update_objects WHERE active=1")?;
        let previous = query
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        let mut removed = Vec::new();
        for id in previous {
            if !active.contains(id.as_str()) {
                tx.execute("UPDATE update_objects SET active=0 WHERE id=?", [&id])?;
                removed.push(id);
            }
        }
        for mut obj in objects {
            if let Some(old) = lookup(&tx, &obj.id)? {
                obj.buildid = old.buildid;
                obj.version = old.version;
                obj.error_code = old.error_code;
                obj.last_success_at = old.last_success_at;
            }
            tx.execute("INSERT INTO update_objects(id,provider,active,payload) VALUES(?,?,1,?) ON CONFLICT(id) DO UPDATE SET provider=excluded.provider,active=1,payload=excluded.payload",
                params![obj.id, obj.provider, serde_json::to_string(&obj)?])?;
        }
        tx.execute(
            "UPDATE watcher_meta SET catalog_updated_at=? WHERE id=1",
            [ts(now)],
        )?;
        for (provider, count) in unmapped {
            let mut status = get_status(&tx, &provider)?;
            status.unmapped = count;
            save_status(&tx, &provider, &status)?;
        }
        tx.commit()?;
        // Mapping and object snapshot become visible together under the same Store lock.
        // Never persist the map or trust a stale map after restart/catalog failure.
        self.2 = product_map;
        if let Some(progress) = &mut self.1 {
            progress.catalog_failed = false;
            for id in removed {
                progress.observed.remove(&id);
            }
        }
        Ok(())
    }

    pub fn provider_objects(&self, provider: &str) -> Result<Vec<Object>> {
        let mut stmt = self.0.prepare(
            "SELECT payload FROM update_objects WHERE active=1 AND provider=? ORDER BY rowid",
        )?;
        let rows = stmt.query_map([provider], |r| r.get::<_, String>(0))?;
        let mut objects = Vec::new();
        for row in rows {
            let object: Object = serde_json::from_str(&row?)?;
            if object.coverage == "full" {
                objects.push(object);
            }
        }
        Ok(objects)
    }

    pub fn observe(
        &mut self,
        id: &str,
        build: &str,
        version: &str,
        now: DateTime<Utc>,
    ) -> Result<()> {
        ensure!(
            !build.is_empty() && build.chars().count() <= 256 && version.chars().count() <= 100,
            "invalid observation"
        );
        ensure!(
            !id.starts_with("steam:") || valid_build(build),
            "invalid Steam build ID"
        );
        let tx = self.0.transaction()?;
        let current = lookup(&tx, id)?;
        let active = current.is_some();
        if let Some(mut object) = current {
            if let Some(old) = object.buildid.as_ref().filter(|old| *old != build) {
                let mut event_object = object.clone();
                if !crate::public_registry::retain_current_games(&mut event_object) {
                    return Ok(());
                }
                let (stream_id, _, _) = meta(&tx)?;
                tx.execute("INSERT INTO update_journal(payload) VALUES('{}')", [])?;
                let seq = tx.last_insert_rowid();
                let mut event = Event {
                    object: event_object,
                    stream_id,
                    seq,
                    branch: object.channel.clone(),
                    previous_buildid: old.clone(),
                    observed_at: iso(now),
                };
                event.object.buildid = Some(build.into());
                event.object.version = Some(version.into());
                tx.execute(
                    "UPDATE update_journal SET payload=? WHERE seq=?",
                    params![serde_json::to_string(&event)?, seq],
                )?;
            }
            object.buildid = Some(build.into());
            object.version = Some(version.into());
            object.last_success_at = Some(iso(now));
            object.error_code = None;
            save_object(&tx, &object)?;
        }
        tx.commit()?;
        if active && let Some(progress) = &mut self.1 {
            progress
                .observed
                .insert(id.to_owned(), std::time::Instant::now());
            progress.storage_failed = false;
        }
        Ok(())
    }

    pub fn mark_errors(&mut self, objects: &[Object], code: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        for object in objects {
            if let Some(mut current) = lookup(&tx, &object.id)? {
                current.error_code = Some(code.into());
                save_object(&tx, &current)?;
            }
        }
        tx.commit()?;
        if let Some(progress) = &mut self.1 {
            for obj in objects {
                progress.observed.remove(&obj.id);
            }
        }
        Ok(())
    }

    pub fn mark_checked(
        &mut self,
        provider: &str,
        now: DateTime<Utc>,
        error: Option<&str>,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute("UPDATE watcher_meta SET checked_at=? WHERE id=1", [ts(now)])?;
        let mut status = get_status(&tx, provider)?;
        status.checked_at = Some(iso(now));
        status.error_code = error.map(str::to_string);
        save_status(&tx, provider, &status)?;
        tx.commit()?;
        Ok(())
    }

    pub fn games(&self) -> Result<Feed> {
        let (_, catalog, checked) = meta(&self.0)?;
        let objects = query_objects(
            &self.0,
            "SELECT payload FROM update_objects WHERE active=1 ORDER BY rowid",
        )?;
        let mut providers = BTreeMap::new();
        let mut stmt = self.0.prepare("SELECT id,payload FROM provider_status")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (id, payload) = row?;
            let status = serde_json::from_str::<Status>(&payload)?;
            providers.insert(
                id,
                Status {
                    total: 0,
                    covered: 0,
                    ..status
                },
            );
        }
        let mut games = Vec::new();
        for object in &objects {
            let status = providers.entry(object.provider.clone()).or_default();
            if object.coverage == "full" {
                status.total += 1;
                status.covered +=
                    u64::from(object.buildid.is_some() && object.error_code.is_none());
            }
            if object.kind == "game" {
                games.push(object.clone());
            }
        }
        games.sort_by_cached_key(|o| {
            (
                o.title.as_str().case_fold().collect::<String>(),
                o.id.clone(),
            )
        });
        Ok(Feed {
            games,
            objects,
            providers,
            catalog_updated_at: catalog.map(from_ts).transpose()?,
            checked_at: checked.map(from_ts).transpose()?,
            drova_product_map: self.2.clone(),
        })
    }

    pub fn events(&self, cursor: Option<&str>, limit: usize) -> Result<PageRead> {
        if !(1..=500).contains(&limit) {
            return Ok(PageRead::Invalid);
        }
        let (stream, _, _) = meta(&self.0)?;
        let position = if let Some(cursor) = cursor {
            let Some((id, number)) = cursor.split_once(':') else {
                return Ok(PageRead::Invalid);
            };
            if Uuid::parse_str(id).is_err()
                || number.is_empty()
                || !number.bytes().all(|b| b.is_ascii_digit())
            {
                return Ok(PageRead::Invalid);
            }
            let maximum: i64 =
                self.0
                    .query_row("SELECT coalesce(max(seq),0) FROM update_journal", [], |r| {
                        r.get(0)
                    })?;
            let number = number.trim_start_matches('0');
            let position = if number.is_empty() {
                Some(0)
            } else {
                number.parse::<i64>().ok()
            };
            match position {
                Some(position) if id == stream && position <= maximum => position,
                _ => return Ok(PageRead::Conflict(format!("{stream}:0"))),
            }
        } else {
            0
        };
        let mut query = self
            .0
            .prepare("SELECT payload FROM update_journal WHERE seq>? ORDER BY seq LIMIT ?")?;
        let rows = query.query_map(params![position, i64::try_from(limit)? + 1], |r| {
            r.get::<_, String>(0)
        })?;
        let mut events = Vec::new();
        let mut has_more = false;
        for row in rows {
            if events.len() == limit {
                has_more = true;
                break;
            }
            events.push(serde_json::from_str::<Event>(&row?)?);
        }
        let seq = events.last().map(|e| e.seq).unwrap_or(position);
        Ok(PageRead::Data(Page {
            events,
            next_cursor: format!("{stream}:{seq}"),
            has_more,
        }))
    }
}

fn validate_active(conn: &Connection, enabled: Option<&BTreeSet<String>>) -> Result<()> {
    let mut stmt = conn.prepare("SELECT id,provider,payload FROM update_objects WHERE active=1")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let provider: String = row.get(1)?;
        let object: Object = serde_json::from_str(&row.get::<_, String>(2)?)?;
        ensure!(
            enabled.is_none_or(|names| names.contains(&provider)),
            "active provider disabled"
        );
        ensure!(
            object.id == id && object.provider == provider && registry::supports(&object),
            "unsupported or inconsistent active watcher object"
        );
    }
    Ok(())
}

pub fn valid_build(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.bytes().any(|b| b != b'0')
}

fn meta(conn: &Connection) -> Result<(String, Option<f64>, Option<f64>)> {
    Ok(conn.query_row(
        "SELECT stream_id,catalog_updated_at,checked_at FROM watcher_meta WHERE id=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?)
}

fn query_objects(conn: &Connection, sql: &str) -> Result<Vec<Object>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}

fn lookup(conn: &Connection, id: &str) -> Result<Option<Object>> {
    let payload: Option<String> = conn
        .query_row(
            "SELECT payload FROM update_objects WHERE id=? AND active=1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    payload.map(|p| Ok(serde_json::from_str(&p)?)).transpose()
}

fn save_object(conn: &Connection, object: &Object) -> Result<()> {
    conn.execute(
        "UPDATE update_objects SET payload=? WHERE id=?",
        params![serde_json::to_string(object)?, object.id],
    )?;
    Ok(())
}

fn get_status(conn: &Connection, id: &str) -> Result<Status> {
    let payload: Option<String> = conn
        .query_row(
            "SELECT payload FROM provider_status WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(payload
        .map(|p| serde_json::from_str(&p))
        .transpose()?
        .unwrap_or_default())
}

fn save_status(conn: &Connection, id: &str, status: &Status) -> Result<()> {
    conn.execute("INSERT INTO provider_status(id,payload) VALUES(?,?) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",
        params![id,serde_json::to_string(status)?])?;
    Ok(())
}

fn migrate_legacy(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(OBJECT_DDL)?;
    let mut stmt = tx.prepare(
        "SELECT appid,title,active,buildid,last_success_at,error_code FROM watched_apps",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, u32>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, bool>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<f64>>(4)?,
            r.get::<_, Option<String>>(5)?,
        ))
    })?;
    for row in rows {
        let (appid, title, active, buildid, success, error) = row?;
        let mut obj = Object::from_steam(appid, title);
        obj.buildid = buildid;
        obj.error_code = error;
        obj.last_success_at = success.filter(|v| *v != 0.0).map(from_ts).transpose()?;
        tx.execute(
            "INSERT INTO update_objects(id,provider,active,payload) VALUES(?,'steam',?,?)",
            params![obj.id, active, serde_json::to_string(&obj)?],
        )?;
    }
    let stream: Option<String> = tx
        .query_row("SELECT stream_id FROM watcher_meta WHERE id=1", [], |r| {
            r.get(0)
        })
        .optional()?;
    let mut stmt = tx.prepare("SELECT seq,appid,branch,title,previous_buildid,buildid,observed_at FROM watcher_events ORDER BY seq")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, u32>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, f64>(6)?,
        ))
    })?;
    for row in rows {
        let (seq, appid, branch, title, previous_buildid, buildid, observed) = row?;
        let mut object = Object::from_steam(appid, title);
        object.buildid = Some(buildid);
        let event = Event {
            object,
            stream_id: stream.clone().context("missing legacy watcher stream")?,
            seq,
            branch,
            previous_buildid,
            observed_at: from_ts(observed)?,
        };
        tx.execute(
            "INSERT INTO update_journal(seq,payload) VALUES(?,?)",
            params![seq, serde_json::to_string(&event)?],
        )?;
    }
    Ok(())
}

pub fn projection(value: Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .map(|&field| {
                (
                    field.to_owned(),
                    value.get(field).cloned().unwrap_or(json!(null)),
                )
            })
            .collect(),
    )
}

#[cfg(test)]
mod replay_tests;
