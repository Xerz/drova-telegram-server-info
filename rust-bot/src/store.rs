use anyhow::{Context, Result, bail};
use fernet::Fernet;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::time::Duration;

pub struct Store {
    connection: Connection,
    cipher: Fernet,
}

pub struct Profile {
    pub token: Option<String>,
    pub limit: u32,
    pub owner: Option<String>,
    pub station: Option<String>,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            token: None,
            limit: 5,
            owner: None,
            station: None,
        }
    }
}
impl Store {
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
                session_limit INTEGER NOT NULL DEFAULT 5 CHECK(session_limit BETWEEN 1 AND 100)
            );
            CREATE TABLE IF NOT EXISTS notice_subscriptions(
                chat_id INTEGER NOT NULL,
                kind TEXT NOT NULL,
                target INTEGER NOT NULL,
                mode TEXT NOT NULL,
                cursor TEXT,
                initialized INTEGER NOT NULL DEFAULT 0,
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
                PRIMARY KEY(chat_id,kind,event_key),
                FOREIGN KEY(chat_id,kind) REFERENCES notice_subscriptions(chat_id,kind) ON DELETE CASCADE
            );
            COMMIT;",
        )?;
        Ok(Self { connection, cipher })
    }
    pub fn profile(&self, chat: i64) -> Result<Profile> {
        let row: Option<(Option<String>,Option<String>,Option<String>,u32)> = self.connection.query_row(
            "SELECT owner, encrypted_token, station, session_limit FROM profiles WHERE chat_id=?",
            [chat], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        let Some((owner, cipher, station, limit)) = row else {
            return Ok(Profile::default());
        };
        let token = cipher
            .map(|token| -> Result<_> {
                let bytes = self
                    .cipher
                    .decrypt(&token)
                    .map_err(|_| anyhow::anyhow!("could not decrypt stored token"))?;
                Ok(String::from_utf8(bytes)?)
            })
            .transpose()?;
        Ok(Profile {
            token,
            owner,
            station,
            limit,
        })
    }
    pub fn connect(&self, chat: i64, owner: &str, token: &str) -> Result<()> {
        if token.is_empty() || owner.is_empty() {
            bail!("empty account or token")
        }
        let tx = self.connection.unchecked_transaction()?;
        tx.execute("DELETE FROM notice_subscriptions WHERE chat_id=?", [chat])?;
        tx.execute(
            "INSERT INTO profiles(chat_id,owner,encrypted_token) VALUES(?,?,?)
             ON CONFLICT(chat_id) DO UPDATE SET owner=excluded.owner, encrypted_token=excluded.encrypted_token, station=NULL",
            params![chat,owner,self.cipher.encrypt(token.as_bytes())])?;
        tx.commit()?;
        Ok(())
    }
    pub fn renew(&self, chat: i64, old: &str, token: &str) -> Result<()> {
        if self.profile(chat)?.token.as_deref() == Some(old) {
            self.connection.execute(
                "UPDATE profiles SET encrypted_token=? WHERE chat_id=?",
                params![self.cipher.encrypt(token.as_bytes()), chat],
            )?;
        }
        Ok(())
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
}
pub struct QueuedNotice {
    pub chat: i64,
    pub kind: String,
    pub target: i64,
    pub key: String,
    pub text: String,
}
impl Store {
    pub fn notice(&self, chat: i64, kind: &str) -> Result<Option<Notice>> {
        Ok(self.connection.query_row(
            "SELECT chat_id,kind,target,mode,cursor,initialized FROM notice_subscriptions WHERE chat_id=? AND kind=?",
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
        })
    }
    pub fn enabled_notices(&self) -> Result<Vec<Notice>> {
        let mut stmt=self.connection.prepare("SELECT chat_id,kind,target,mode,cursor,initialized FROM notice_subscriptions WHERE mode!='off'")?;
        Ok(stmt
            .query_map([], Self::decode_notice)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn set_notice(&self, chat: i64, kind: &str, target: i64, mode: &str) -> Result<()> {
        if !matches!(kind, "personal" | "channel" | "games") {
            bail!("invalid notice kind")
        }
        if self
            .notice(chat, kind)?
            .is_some_and(|s| s.mode == mode && s.target == target)
        {
            return Ok(());
        }
        let tx = self.connection.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM notice_subscriptions WHERE chat_id=? AND kind=?",
            params![chat, kind],
        )?;
        tx.execute(
            "INSERT INTO notice_subscriptions(chat_id,kind,target,mode) VALUES(?,?,?,?)",
            params![chat, kind, target, mode],
        )?;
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
        let tx = self.connection.unchecked_transaction()?;
        let state:Option<bool>=tx.query_row("SELECT initialized FROM notice_subscriptions WHERE chat_id=? AND kind=? AND mode!='off'",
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
        tx.execute("UPDATE notice_subscriptions SET initialized=1,cursor=COALESCE(?,cursor) WHERE chat_id=? AND kind=?",
            params![cursor,chat,kind])?;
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
        let mut stmt=self.connection.prepare("SELECT e.chat_id,e.kind,s.target,e.event_key,e.body
            FROM notice_events e JOIN notice_subscriptions s USING(chat_id,kind)
            WHERE e.body IS NOT NULL AND s.mode!='off' AND e.due<=? ORDER BY e.due,e.rowid LIMIT 100")?;
        Ok(stmt
            .query_map([now], |r| {
                Ok(QueuedNotice {
                    chat: r.get(0)?,
                    kind: r.get(1)?,
                    target: r.get(2)?,
                    key: r.get(3)?,
                    text: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn sent(&self, notice: &QueuedNotice) -> Result<()> {
        self.connection.execute(
            "UPDATE notice_events SET body=NULL WHERE chat_id=? AND kind=? AND event_key=?",
            params![notice.chat, notice.kind, notice.key],
        )?;
        Ok(())
    }
}
