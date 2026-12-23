use anyhow::{Context, Result, bail};
use fernet::Fernet;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

pub struct Store {
    pub(crate) connection: Connection,
    cipher: Fernet,
}

// Keep the verified owner and subscription keys. The encrypted tag is not a
// legal HTTP header, including for a pre-upgrade binary after a rollback.
const PAUSED: &str = "\0drova:reauth:v1\0";

pub(crate) struct Credential<'a> {
    store: &'a Store,
    chat: i64,
    owner: String,
    sealed: String,
}

impl Credential<'_> {
    // The compare-and-swap also detects re-login with the same plaintext.
    pub(crate) fn replace(&mut self, value: &str) -> Result<()> {
        let next = self.store.cipher.encrypt(value.as_bytes());
        let changed = self.store.connection.execute(
            "UPDATE profiles SET encrypted_token=?
             WHERE chat_id=? AND owner=? AND encrypted_token=?",
            params![next, self.chat, self.owner, self.sealed],
        )?;
        anyhow::ensure!(changed == 1, "credential changed during renewal");
        self.sealed = next;
        Ok(())
    }

    pub(crate) fn pause(&mut self, old: &str) -> Result<()> {
        self.replace(&format!("{PAUSED}{old}"))
    }

    pub(crate) fn revoke(&mut self) -> Result<()> {
        self.replace(PAUSED)
    }
}

pub struct Profile {
    sealed: Option<String>,
    pub token: Option<String>,
    pub limit: u32,
    pub owner: Option<String>,
    pub station: Option<String>,
    pub timezone: Option<String>,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            sealed: None,
            token: None,
            limit: 5,
            owner: None,
            station: None,
            timezone: None,
        }
    }
}
impl Store {
    pub fn open_migrated(path: &Path, key: &str) -> Result<Self> {
        let marker = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .context("missing imported Rust database")?;
        let revision: String = marker
            .query_row(
                "SELECT source_revision FROM migration_info WHERE name='python'",
                [],
                |r| r.get(0),
            )
            .context("Rust database is missing a verified Python import")?;
        if revision != crate::migration::REVISION {
            bail!("unsupported Python source revision");
        }
        let cipher = Fernet::new(key).context("invalid BOT_SECRET_KEY; expected a Fernet key")?;
        let sample: Option<String> = marker
            .query_row(
                "SELECT encrypted_token FROM profiles WHERE encrypted_token IS NOT NULL LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(sample) = sample {
            cipher.decrypt(&sample).map_err(|_| {
                anyhow::anyhow!("BOT_SECRET_KEY does not match the imported profiles")
            })?;
        }
        drop(marker);
        let store = Self::open(path, key)?;
        store.require_migrated()?;
        Ok(store)
    }
    pub fn open(path: &Path, key: &str) -> Result<Self> {
        let cipher = Fernet::new(key).context("invalid BOT_SECRET_KEY; expected a Fernet key")?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(3))?;
        let populated: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
            [],
            |r| r.get(0),
        )?;
        let application_id: i64 =
            connection.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        const APPLICATION_ID: i64 = 0x44525253;
        if application_id != APPLICATION_ID && (populated || application_id != 0) {
            bail!("database is not a Drova Rust database; use a fresh SQLite path");
        }
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.execute_batch(
            "BEGIN IMMEDIATE;
            PRAGMA application_id=1146245715;
            CREATE TABLE IF NOT EXISTS profiles(
                chat_id INTEGER PRIMARY KEY,
                owner TEXT,
                encrypted_token TEXT,
                station TEXT,
                session_limit INTEGER NOT NULL DEFAULT 5 CHECK(session_limit BETWEEN 1 AND 100),
                timezone TEXT
            );
            CREATE TABLE IF NOT EXISTS notice_subscriptions(
                chat_id INTEGER NOT NULL,
                kind TEXT NOT NULL,
                target INTEGER NOT NULL,
                mode TEXT NOT NULL,
                cursor TEXT,
                initialized INTEGER NOT NULL DEFAULT 0,
                revision TEXT,
                suspended INTEGER NOT NULL DEFAULT 0,
                game_policy TEXT,
                PRIMARY KEY(chat_id,kind),
                FOREIGN KEY(chat_id) REFERENCES profiles(chat_id) ON DELETE CASCADE
            );
            CREATE UNIQUE INDEX IF NOT EXISTS single_channel
                ON notice_subscriptions(target) WHERE kind='channel';
            CREATE TABLE IF NOT EXISTS notice_events(
                chat_id INTEGER NOT NULL,
                kind TEXT NOT NULL,
                event_key TEXT NOT NULL,
                body TEXT,
                due INTEGER NOT NULL,
                exact INTEGER NOT NULL DEFAULT 0,
                attempts INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(chat_id,kind,event_key),
                FOREIGN KEY(chat_id,kind) REFERENCES notice_subscriptions(chat_id,kind) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS migration_info(
                name TEXT PRIMARY KEY, source_revision TEXT NOT NULL
            );
            COMMIT;",
        )?;
        let tx = connection.unchecked_transaction()?;
        for (table, name, definition) in [
            ("profiles", "timezone", "TEXT"),
            ("notice_subscriptions", "revision", "TEXT"),
            (
                "notice_subscriptions",
                "suspended",
                "INTEGER NOT NULL DEFAULT 0",
            ),
            ("notice_subscriptions", "game_policy", "TEXT"),
            ("notice_events", "exact", "INTEGER NOT NULL DEFAULT 0"),
            ("notice_events", "attempts", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
                params![table, name],
                |r| r.get(0),
            )?;
            if !exists {
                tx.execute_batch(&format!(
                    "ALTER TABLE {table} ADD COLUMN {name} {definition}"
                ))?;
            }
        }
        tx.commit()?;
        Ok(Self { connection, cipher })
    }
    pub fn profile(&self, chat: i64) -> Result<Profile> {
        type ProfileRow = (
            Option<String>,
            Option<String>,
            Option<String>,
            u32,
            Option<String>,
        );
        let row: Option<ProfileRow> = self.connection.query_row(
            "SELECT owner, encrypted_token, station, session_limit, timezone FROM profiles WHERE chat_id=?",
            [chat], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
        let Some((owner, cipher, station, limit, timezone)) = row else {
            return Ok(Profile::default());
        };
        let token = cipher
            .as_deref()
            .map(|token| -> Result<_> {
                let bytes = self
                    .cipher
                    .decrypt(token)
                    .map_err(|_| anyhow::anyhow!("could not decrypt stored token"))?;
                Ok(String::from_utf8(bytes)?)
            })
            .transpose()?
            .filter(|value| !value.starts_with(PAUSED));
        Ok(Profile {
            sealed: cipher,
            token,
            owner,
            station,
            limit,
            timezone,
        })
    }
    pub fn connect(&self, chat: i64, owner: &str, token: &str) -> Result<()> {
        if token.is_empty() || token.contains('\0') || owner.is_empty() {
            bail!("empty account or token")
        }
        let encrypted = self.cipher.encrypt(token.as_bytes());
        let tx = self.connection.unchecked_transaction()?;
        let same_owner = tx.execute(
            "UPDATE profiles SET encrypted_token=? WHERE chat_id=? AND owner=?",
            params![encrypted, chat, owner],
        )?;
        if same_owner == 1 {
            // Invalidate old feedback controls without lifting Telegram suspensions.
            tx.execute(
                "UPDATE notice_subscriptions SET revision='r'||lower(hex(randomblob(8)))
                 WHERE chat_id=? AND kind IN ('personal','channel')",
                [chat],
            )?;
        } else {
            tx.execute("DELETE FROM notice_subscriptions WHERE chat_id=?", [chat])?;
            tx.execute(
                "INSERT INTO profiles(chat_id,owner,encrypted_token) VALUES(?,?,?)
                 ON CONFLICT(chat_id) DO UPDATE SET owner=excluded.owner,
                    encrypted_token=excluded.encrypted_token, station=NULL",
                params![chat, owner, encrypted],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn credential(&self, chat: i64, profile: &Profile) -> Result<Credential<'_>> {
        anyhow::ensure!(profile.token.is_some(), "not connected");
        Ok(Credential {
            store: self,
            chat,
            owner: profile.owner.clone().context("missing owner")?,
            sealed: profile
                .sealed
                .clone()
                .context("missing stored credential")?,
        })
    }

    pub fn limit(&self, chat: i64, limit: u32) -> Result<()> {
        if !(1..=100).contains(&limit) {
            bail!("invalid session limit")
        }
        self.connection.execute(
            "INSERT INTO profiles(chat_id,session_limit) VALUES(?,?)
            ON CONFLICT(chat_id) DO UPDATE SET session_limit=excluded.session_limit",
            params![chat, limit],
        )?;
        Ok(())
    }
    pub fn select(&self, chat: i64, station: Option<&str>) -> Result<()> {
        self.connection.execute(
            "UPDATE profiles SET station=? WHERE chat_id=?",
            params![station, chat],
        )?;
        Ok(())
    }
    pub fn logout(&self, chat: i64) -> Result<()> {
        self.connection
            .execute("DELETE FROM profiles WHERE chat_id=?", [chat])?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct Notice {
    pub chat: i64,
    pub kind: String,
    pub target: i64,
    pub mode: String,
    pub cursor: Option<String>,
    pub initialized: bool,
    pub revision: Option<String>,
    pub suspended: bool,
    pub game_policy: Option<String>,
}
const MAX_MANUAL_GAMES: usize = 4096;

fn selection_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b":_-".contains(&c))
}

fn mode_name(mode: &str) -> &str {
    if mode.starts_with("selected:") {
        "selected"
    } else {
        mode
    }
}

fn game_selection_policy(notice: Option<&Notice>) -> Result<serde_json::Value> {
    use serde_json::{Value, json};
    let mode = notice.map(|s| s.mode.as_str()).unwrap_or("off");
    let base = mode_name(mode);
    if !matches!(base, "off" | "all" | "all_supported" | "selected") {
        bail!("invalid stored game mode");
    }
    let ids = mode
        .strip_prefix("selected:")
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .collect::<std::collections::BTreeSet<_>>();
    if ids.iter().any(|id| !selection_id(id)) {
        bail!("invalid stored game selection");
    }
    let mut policy: Value = match notice.and_then(|s| s.game_policy.as_deref()) {
        Some(raw) => serde_json::from_str(raw).context("invalid stored game policy")?,
        None => json!({
            "mode": base, "enabled_since": 0.0, "suspended": notice.is_some_and(|s| s.suspended),
            "selected": ids.iter().map(|id| (id, 0.0)).collect::<std::collections::BTreeMap<_,_>>(),
        }),
    };
    if !policy.is_object() {
        bail!("invalid stored game policy");
    }
    // The accepted older policy contract permits omitted fields with defaults.
    if policy.get("enabled_since").is_none() {
        policy["enabled_since"] = json!(0.0);
    }
    if policy.get("suspended").is_none() {
        policy["suspended"] = json!(false);
    }
    if policy.get("selected").is_none() {
        policy["selected"] = json!({});
    }
    if policy["mode"].as_str() != Some(base)
        || policy["enabled_since"]
            .as_f64()
            .is_none_or(|t| !t.is_finite())
        || policy["suspended"].as_bool().is_none()
    {
        bail!("invalid stored game policy");
    }
    let selected = policy
        .get_mut("selected")
        .and_then(Value::as_object_mut)
        .context("invalid stored game selection")?;
    if selected.len() > MAX_MANUAL_GAMES
        || selected
            .iter()
            .any(|(id, at)| !selection_id(id) || at.as_f64().is_none_or(|t| !t.is_finite()))
    {
        bail!("invalid stored game selection");
    }
    if base == "selected"
        && ids
            != selected
                .keys()
                .map(String::as_str)
                .collect::<std::collections::BTreeSet<_>>()
    {
        bail!("inconsistent stored game selection");
    }
    Ok(policy)
}

pub fn saved_game_selection(notice: Option<&Notice>) -> Result<std::collections::BTreeSet<String>> {
    let policy = game_selection_policy(notice)?;
    Ok(policy["selected"]
        .as_object()
        .expect("validated policy")
        .keys()
        .cloned()
        .collect())
}

pub struct QueuedNotice {
    pub chat: i64,
    pub kind: String,
    pub target: i64,
    pub key: String,
    pub text: String,
    pub exact: bool,
    attempts: u32,
}
impl Store {
    pub fn notice(&self, chat: i64, kind: &str) -> Result<Option<Notice>> {
        Ok(self.connection.query_row(
            "SELECT chat_id,kind,target,mode,cursor,initialized,revision,suspended,game_policy FROM notice_subscriptions WHERE chat_id=? AND kind=?",
            params![chat,kind],Self::decode_notice).optional()?)
    }
    fn decode_notice(row: &rusqlite::Row<'_>) -> rusqlite::Result<Notice> {
        Ok(Notice {
            chat: row.get(0)?,
            kind: row.get(1)?,
            target: row.get(2)?,
            mode: row.get(3)?,
            cursor: row.get(4)?,
            initialized: row.get(5)?,
            revision: row.get(6)?,
            suspended: row.get(7)?,
            game_policy: row.get(8)?,
        })
    }
    pub fn enabled_notices(&self) -> Result<Vec<Notice>> {
        let mut stmt=self.connection.prepare("SELECT chat_id,kind,target,mode,cursor,initialized,revision,suspended,game_policy FROM notice_subscriptions WHERE mode!='off' AND suspended=0")?;
        Ok(stmt
            .query_map([], Self::decode_notice)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn channel_available(&self, chat: i64, target: i64) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM notice_subscriptions WHERE kind='channel' AND target=? AND chat_id<>?)",
            params![target,chat], |r| r.get(0),
        )?)
    }

    pub fn set_notice(&self, chat: i64, kind: &str, target: i64, mode: &str) -> Result<()> {
        if !matches!(kind, "personal" | "channel" | "games") {
            bail!("invalid notice kind")
        }
        if kind == "channel" && !self.channel_available(chat, target)? {
            bail!("channel is already connected to another owner");
        }

        let existing = self.notice(chat, kind)?;
        if existing
            .as_ref()
            .is_some_and(|s| s.mode == mode && s.target == target && !s.suspended)
        {
            return Ok(());
        }
        let tx = self.connection.unchecked_transaction()?;
        if kind != "games" && existing.is_some_and(|s| s.target == target) {
            tx.execute(
                "UPDATE notice_subscriptions SET mode=?,initialized=0,suspended=0,
                 revision='r'||lower(hex(randomblob(8))) WHERE chat_id=? AND kind=?",
                params![mode, chat, kind],
            )?;
            tx.execute(
                "UPDATE notice_events SET body=NULL WHERE chat_id=? AND kind=? AND body IS NOT NULL",
                params![chat,kind],
            )?;
            tx.commit()?;
            return Ok(());
        }
        tx.execute(
            "DELETE FROM notice_subscriptions WHERE chat_id=? AND kind=?",
            params![chat, kind],
        )?;
        tx.execute(
            "INSERT INTO notice_subscriptions(chat_id,kind,target,mode,revision) VALUES(?,?,?,?,
              CASE WHEN ? IN ('personal','channel') THEN 'r'||lower(hex(randomblob(8))) ELSE NULL END)",
            params![chat, kind, target, mode, kind],
        )?;
        tx.commit()?;
        Ok(())
    }
    // Change only the selected set. Unlike set_notice this preserves the
    // subscription period, cursor, initialized flag, retries and pending parts.
    // Previously accepted unrelated events and exact legacy parts are never cleared.
    pub fn edit_game_selection(
        &self,
        chat: i64,
        ids: &std::collections::BTreeSet<String>,
        add: bool,
        now: f64,
        cancel_keys: &[String],
    ) -> Result<usize> {
        if !now.is_finite() || ids.iter().any(|id| !selection_id(id)) {
            bail!("invalid game selection");
        }
        let existing = self.notice(chat, "games")?;
        let mut policy = game_selection_policy(existing.as_ref())?;
        let mode = policy["mode"]
            .as_str()
            .expect("validated policy")
            .to_owned();
        let selected = policy["selected"]
            .as_object_mut()
            .expect("validated policy");
        let mut changed = 0;
        for id in ids {
            if add {
                if !selected.contains_key(id) {
                    selected.insert(id.clone(), serde_json::json!(now));
                    changed += 1;
                }
            } else if selected.remove(id).is_some() {
                changed += 1;
            }
        }
        if selected.len() > MAX_MANUAL_GAMES {
            bail!("too many selected games");
        }
        if changed == 0 {
            return Ok(0);
        }
        let mode = if mode == "selected" {
            format!(
                "selected:{}",
                selected
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            )
        } else {
            mode
        };
        let tx = self.connection.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO notice_subscriptions(chat_id,kind,target,mode,game_policy)
             VALUES(?,'games',?,?,?)
             ON CONFLICT(chat_id,kind) DO UPDATE SET mode=excluded.mode,game_policy=excluded.game_policy",
            params![chat, chat, mode, policy.to_string()],
        )?;
        if !add && mode.starts_with("selected:") {
            for key in cancel_keys {
                tx.execute(
                    "UPDATE notice_events SET body=NULL WHERE chat_id=? AND kind='games'
                     AND event_key=? AND exact=0 AND body IS NOT NULL",
                    params![chat, key],
                )?;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn pending_game_events(&self, chat: i64) -> Result<Vec<(String, String)>> {
        let mut stmt = self.connection.prepare(
            "SELECT event_key,body FROM notice_events WHERE chat_id=? AND kind='games'
             AND body IS NOT NULL AND exact=0",
        )?;
        Ok(stmt
            .query_map([chat], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    // Explicit mode changes begin a new period and discard the old period's
    // pending notifications (as specified), but preserve the saved choices and
    // cursor/ack history. An identical active-mode callback is idempotent.
    pub fn set_game_mode(&self, chat: i64, mode: &str, now: f64) -> Result<()> {
        if !matches!(mode, "off" | "all" | "all_supported" | "selected") || !now.is_finite() {
            bail!("invalid game mode");
        }
        let existing = self.notice(chat, "games")?;
        let mut policy = game_selection_policy(existing.as_ref())?;
        if policy["mode"] == mode
            && !existing.as_ref().is_some_and(|s| s.suspended)
            && policy["suspended"] != true
        {
            return Ok(());
        }
        let encoded = if mode == "selected" {
            format!(
                "selected:{}",
                policy["selected"]
                    .as_object()
                    .expect("validated policy")
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            )
        } else {
            mode.to_owned()
        };
        policy["mode"] = serde_json::json!(mode);
        policy["enabled_since"] = serde_json::json!(now);
        policy["suspended"] = serde_json::json!(false);
        let tx = self.connection.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO notice_subscriptions(chat_id,kind,target,mode,game_policy)
             VALUES(?,'games',?,?,?)
             ON CONFLICT(chat_id,kind) DO UPDATE SET mode=excluded.mode,game_policy=excluded.game_policy,suspended=0",
            params![chat, chat, encoded, policy.to_string()],
        )?;
        tx.execute("UPDATE notice_events SET body=NULL WHERE chat_id=? AND kind='games' AND body IS NOT NULL", [chat])?;
        tx.commit()?;
        Ok(())
    }

    pub fn drop_notice(&self, chat: i64, kind: &str) -> Result<()> {
        self.connection.execute(
            "DELETE FROM notice_subscriptions WHERE chat_id=? AND kind=?",
            params![chat, kind],
        )?;
        Ok(())
    }
    pub fn ingest(
        &self,
        chat: i64,
        kind: &str,
        items: &[(String, String)],
        cursor: Option<&str>,
        due: i64,
    ) -> Result<()> {
        self.ingest_page(chat, kind, items, cursor, due, true)
    }
    pub fn ingest_page(
        &self,
        chat: i64,
        kind: &str,
        items: &[(String, String)],
        cursor: Option<&str>,
        due: i64,
        final_page: bool,
    ) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let state:Option<bool>=tx.query_row("SELECT initialized FROM notice_subscriptions WHERE chat_id=? AND kind=? AND mode!='off' AND suspended=0",
            params![chat,kind],|r|r.get(0)).optional()?;
        let Some(initialized) = state else {
            return Ok(());
        };
        {
            let mut statement=tx.prepare(
                "INSERT OR IGNORE INTO notice_events(chat_id,kind,event_key,body,due) VALUES(?,?,?,?,?)")?;
            for (key, body) in items {
                statement.execute(params![chat, kind, key, initialized.then_some(body), due])?;
            }
        }
        tx.execute("UPDATE notice_subscriptions SET initialized=(initialized OR ?),cursor=COALESCE(?,cursor) WHERE chat_id=? AND kind=?",
            params![final_page,cursor,chat,kind])?;
        tx.commit()?;
        Ok(())
    }
    pub fn ingest_feedback(
        &self,
        chat: i64,
        kind: &str,
        items: &[(String, Vec<String>)],
        due: i64,
    ) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let state: Option<bool> = tx.query_row(
            "SELECT initialized FROM notice_subscriptions WHERE chat_id=? AND kind=? AND mode!='off' AND suspended=0",
            params![chat,kind], |r| r.get(0),
        ).optional()?;
        let Some(initialized) = state else {
            return Ok(());
        };
        {
            let mut statement = tx.prepare(
                "INSERT OR IGNORE INTO notice_events(chat_id,kind,event_key,body,due,exact) VALUES(?,?,?,?,?,1)"
            )?;
            for (key, parts) in items {
                let Some(first) = parts.first() else { continue };
                let n = statement.execute(params![
                    chat,
                    kind,
                    key,
                    initialized.then_some(first),
                    due
                ])?;
                if initialized && n == 1 {
                    for (n, part) in parts.iter().enumerate().skip(1) {
                        statement.execute(params![
                            chat,
                            kind,
                            format!("{key}:part:{n}"),
                            part,
                            due
                        ])?;
                    }
                }
            }
        }
        tx.execute(
            "UPDATE notice_subscriptions SET initialized=1 WHERE chat_id=? AND kind=?",
            params![chat, kind],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn rebase(&self, chat: i64, kind: &str, cursor: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE notice_subscriptions SET cursor=?,initialized=0 WHERE chat_id=? AND kind=?",
            params![cursor, chat, kind],
        )?;
        Ok(())
    }
    pub fn outbox(&self, now: i64) -> Result<Vec<QueuedNotice>> {
        self.outbox_except_paused(now, &BTreeSet::new())
    }

    // Exclude paused feedback before LIMIT so it cannot starve other chats.
    pub fn outbox_except_paused(
        &self,
        now: i64,
        paused: &BTreeSet<i64>,
    ) -> Result<Vec<QueuedNotice>> {
        let mut stmt = self.connection.prepare(
            "SELECT e.chat_id,e.kind,s.target,e.event_key,e.body,e.exact,e.attempts
            FROM notice_events e JOIN notice_subscriptions s USING(chat_id,kind)
            WHERE e.body IS NOT NULL AND s.mode!='off' AND s.suspended=0 AND e.due<=?
            AND (e.kind='games' OR e.chat_id NOT IN (SELECT value FROM json_each(?)))
            AND NOT EXISTS (
               SELECT 1 FROM notice_events pre WHERE pre.chat_id=e.chat_id AND pre.kind=e.kind
                 AND pre.body IS NOT NULL AND pre.exact=1 AND (e.exact=0 OR pre.rowid<e.rowid)
            )
            ORDER BY e.due,e.rowid LIMIT 100",
        )?;
        Ok(stmt
            .query_map(params![now, serde_json::to_string(paused)?], |r| {
                Ok(QueuedNotice {
                    chat: r.get(0)?,
                    kind: r.get(1)?,
                    target: r.get(2)?,
                    key: r.get(3)?,
                    text: r.get(4)?,
                    exact: r.get(5)?,
                    attempts: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn suspend_channel_target(&self, target: i64) -> Result<()> {
        let owner: Option<i64> = self
            .connection
            .query_row(
                "SELECT chat_id FROM notice_subscriptions WHERE kind='channel' AND target=?",
                [target],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(chat) = owner {
            self.suspend_notice(chat, "channel")?;
        }
        Ok(())
    }
    pub fn suspend_notice(&self, chat: i64, kind: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE notice_subscriptions SET suspended=1, revision=
             CASE WHEN kind='games' THEN NULL ELSE 'r'||lower(hex(randomblob(8))) END
             WHERE chat_id=? AND kind=? AND suspended=0",
            params![chat, kind],
        )?;
        Ok(())
    }
    pub fn retry(&self, item: &QueuedNotice, now: i64) -> Result<()> {
        let delay = (60_i64 << item.attempts.min(6)).min(3600);
        self.connection.execute(
            "UPDATE notice_events SET attempts=attempts+1,due=? WHERE chat_id=? AND kind=? AND event_key=?",
            params![now.saturating_add(delay), item.chat, item.kind, item.key],
        )?;
        Ok(())
    }
    pub fn require_migrated(&self) -> Result<()> {
        let migrated: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM migration_info WHERE name='python')",
            [],
            |r| r.get(0),
        )?;
        if !migrated {
            bail!("Rust database is missing a verified Python import");
        }
        Ok(())
    }
    pub fn sent(&self, notice: &QueuedNotice) -> Result<()> {
        let changed = self.connection.execute(
            "UPDATE notice_events SET body=NULL WHERE chat_id=? AND kind=? AND event_key=?",
            params![notice.chat, notice.kind, notice.key],
        )?;
        if changed != 1 {
            bail!("notice acknowledgement was not recorded");
        }
        Ok(())
    }
}

#[cfg(test)]
mod credential_tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn only_ambiguous_rotation_retains_the_encrypted_old_secret() -> Result<()> {
        let dir = tempdir()?;
        let key = Fernet::generate_key();
        let db = Store::open(&dir.path().join("profiles.db"), &key)?;
        db.connect(1, "same", "original")?;
        let mut credential = db.credential(1, &db.profile(1)?)?;
        credential.pause("original")?;
        let paused = db.profile(1)?;
        assert!(paused.token.is_none());
        assert_eq!(
            db.cipher.decrypt(&paused.sealed.unwrap()).unwrap(),
            format!("{PAUSED}original").as_bytes()
        );
        credential.revoke()?;
        let revoked = db.profile(1)?;
        assert!(revoked.token.is_none());
        assert_eq!(revoked.owner.as_deref(), Some("same"));
        assert_eq!(
            db.cipher.decrypt(&revoked.sealed.unwrap()).unwrap(),
            PAUSED.as_bytes()
        );
        Ok(())
    }

    #[test]
    fn stale_refresh_cannot_overwrite_reconnect_logout_or_another_refresh() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("profiles.db");
        let key = Fernet::generate_key();
        let db = Store::open(&path, &key)?;
        db.connect(1, "same", "original")?;
        let profile = db.profile(1)?;
        let mut stale = db.credential(1, &profile)?;
        let mut active = db.credential(1, &profile)?;
        active.pause("original")?;
        assert!(stale.pause("original").is_err());
        let reopened = Store::open(&path, &key)?;
        let paused = reopened.profile(1)?;
        assert!(paused.token.is_none());
        assert_eq!(paused.owner.as_deref(), Some("same"));
        reopened.connect(1, "same", "original")?;
        assert!(active.replace("late").is_err());
        assert!(stale.replace("late").is_err());
        let mut second = db.credential(1, &db.profile(1)?)?;
        second.pause("original")?;
        second.replace("new")?;
        second.pause("new")?;
        second.replace("newer")?;
        assert_eq!(reopened.profile(1)?.token.as_deref(), Some("newer"));
        reopened.logout(1)?;
        assert!(second.replace("late").is_err());
        assert!(db.profile(1)?.owner.is_none());
        Ok(())
    }
}
