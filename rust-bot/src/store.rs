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
        self.connection.execute(
            "INSERT INTO profiles(chat_id,owner,encrypted_token) VALUES(?,?,?)
             ON CONFLICT(chat_id) DO UPDATE SET owner=excluded.owner, encrypted_token=excluded.encrypted_token, station=NULL",
            params![chat,owner,self.cipher.encrypt(token.as_bytes())])?;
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
