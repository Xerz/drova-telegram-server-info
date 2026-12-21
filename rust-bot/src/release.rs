//! Optional release interlock for the single, serial bot worker.
//! The durable marker brackets each unit of work. Effects are sticky within it,
//! even if a handler converts an error into a normal user-facing reply.
use anyhow::{Context, Result, bail, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Flags {
    stopping: Cell<bool>,
    ambiguous: Cell<bool>,
    renewing: Cell<bool>,
}

#[derive(Clone, Default)]
pub struct Effects(Option<Rc<Flags>>);

impl Effects {
    pub fn check(&self) -> Result<()> {
        ensure!(
            !self.0.as_ref().is_some_and(|f| f.ambiguous.get()),
            "external outcome unknown"
        );
        Ok(())
    }
    pub fn ambiguous(&self) {
        if let Some(f) = &self.0 {
            f.ambiguous.set(true);
        }
    }
    pub fn renewing(&self, active: bool) {
        if let Some(f) = &self.0 {
            f.renewing.set(active);
        }
    }
    fn unresolved(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|f| f.ambiguous.get() || f.renewing.get())
    }
    pub fn stop_notices(&self) -> bool {
        self.unresolved() || self.0.as_ref().is_some_and(|f| f.stopping.get())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Starting,
    Polling,
    PollFailed,
    Update,
    Notification,
    Stopping,
    Drained,
    ExternalUncertain,
    Interrupted,
}

impl Reason {
    fn uncertain(self) -> bool {
        matches!(
            self,
            Self::Update
                | Self::Notification
                | Self::Stopping
                | Self::ExternalUncertain
                | Self::Interrupted
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: u8,
    reason: Reason,
    ready: bool,
    drained: bool,
    uncertain: bool,
    updated_at: i64,
    next_offset: i64,
    offset_at: i64,
}

struct Journal {
    path: PathBuf,
    lock: File,
}

fn private_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.write(true);
    options
}

impl Journal {
    fn open(path: PathBuf, database: &Path) -> Result<Self> {
        ensure!(
            path.is_absolute() && path.file_name().is_some(),
            "RUST_RELEASE_STATE_FILE must be an absolute file path"
        );
        let path = path
            .parent()
            .unwrap()
            .canonicalize()?
            .join(path.file_name().unwrap());
        let mut lock_path = path.as_os_str().to_owned();
        lock_path.push(".lock");
        let database = std::env::current_dir()?.join(database);
        if let Some(parent) = database.parent().filter(|p| p.exists()) {
            let db = parent
                .canonicalize()?
                .join(database.file_name().context("missing SQLite filename")?);
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let mut reserved = db.as_os_str().to_owned();
                reserved.push(suffix);
                ensure!(
                    path != Path::new(&reserved) && lock_path != reserved,
                    "release file conflicts with SQLite"
                );
            }
        }
        if let Ok(meta) = fs::symlink_metadata(&lock_path) {
            ensure!(meta.is_file() && meta.len() <= 1, "invalid release lock");
        }
        let lock = private_file().create(true).open(lock_path)?;
        lock.try_lock().context("release file already in use")?;
        Ok(Self { path, lock })
    }
    fn load(&self) -> Result<Option<Marker>> {
        match fs::symlink_metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                ensure!(
                    self.lock.metadata()?.len() == 0,
                    "missing previously initialized release marker"
                );
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
            Ok(meta) => ensure!(
                meta.is_file() && meta.len() <= 4096,
                "invalid release marker"
            ),
        }
        let m: Marker = serde_json::from_slice(&fs::read(&self.path)?)
            .map_err(|_| anyhow::anyhow!("malformed release marker"))?;
        ensure!(
            m.version == 1
                && m.ready == (m.reason == Reason::Polling)
                && m.drained == (m.reason == Reason::Drained)
                && m.uncertain == m.reason.uncertain()
                && m.updated_at > 0
                && m.offset_at >= 0
                && m.offset_at <= m.updated_at
                && m.next_offset >= 0
                && (m.next_offset == 0) == (m.offset_at == 0),
            "invalid release state"
        );
        Ok(Some(m))
    }
    fn save(&self, marker: &Marker) -> Result<()> {
        let mut tmp = self.path.as_os_str().to_owned();
        tmp.push(format!(
            ".tmp.{}.{}",
            std::process::id(),
            Utc::now().timestamp_micros()
        ));
        let mut file = private_file().create_new(true).open(&tmp)?;
        file.write_all(&serde_json::to_vec(marker)?)?;
        file.sync_all()?;
        fs::rename(tmp, &self.path)?;
        File::open(self.path.parent().unwrap())?.sync_all()?;
        Ok(())
    }
}

pub struct Release {
    journal: Option<Journal>,
    effects: Effects,
    next_offset: i64,
    offset_at: i64,
    last_poll: Option<Instant>,
}

impl Release {
    pub fn start(database: &Path) -> Result<Self> {
        let journal = std::env::var_os("RUST_RELEASE_STATE_FILE")
            .map(|path| Journal::open(PathBuf::from(path), database))
            .transpose()?;
        let mut state = Self {
            effects: Effects(journal.as_ref().map(|_| Rc::default())),
            journal,
            next_offset: 0,
            offset_at: 0,
            last_poll: None,
        };
        if let Some(j) = &state.journal
            && let Some(previous) = j.load()?
        {
            state.next_offset = previous.next_offset;
            state.offset_at = previous.offset_at;
            if previous.uncertain {
                if !matches!(
                    previous.reason,
                    Reason::Interrupted | Reason::ExternalUncertain
                ) {
                    state.publish(Reason::Interrupted)?;
                }
                bail!("unresolved release operation requires manual reconciliation");
            }
        }
        state.offset()?;
        state.publish(Reason::Starting)?;
        // The lock survives replacement of the journal and detects losing just that file.
        if let Some(j) = &mut state.journal
            && j.lock.metadata()?.len() == 0
        {
            j.lock.write_all(b"1")?;
            j.lock.sync_all()?;
        }
        Ok(state)
    }
    pub fn effects(&self) -> Effects {
        self.effects.clone()
    }
    pub fn enabled(&self) -> bool {
        self.journal.is_some()
    }
    pub fn offset(&mut self) -> Result<i64> {
        if self.journal.is_some() && self.next_offset > 0 {
            let age = Utc::now().timestamp() - self.offset_at;
            ensure!(age >= 0, "release offset is in the future");
            if age >= 86400 {
                self.next_offset = 0;
                self.offset_at = 0;
            }
        }
        Ok(self.next_offset)
    }
    fn publish(&self, reason: Reason) -> Result<()> {
        if let Some(journal) = &self.journal {
            journal.save(&Marker {
                version: 1,
                reason,
                ready: reason == Reason::Polling,
                drained: reason == Reason::Drained,
                uncertain: reason.uncertain(),
                updated_at: Utc::now().timestamp(),
                next_offset: self.next_offset,
                offset_at: self.offset_at,
            })?;
        }
        Ok(())
    }
    pub fn polled(&mut self) {
        self.last_poll = Some(Instant::now());
    }
    pub fn poll_failed(&mut self) -> Result<()> {
        self.last_poll = None;
        self.publish(Reason::PollFailed)
    }
    pub fn idle(&self) -> Result<()> {
        if self
            .last_poll
            .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
        {
            self.publish(Reason::Polling)
        } else {
            self.publish(Reason::Starting)
        }
    }
    pub fn drained(&self) -> Result<()> {
        ensure!(!self.effects.unresolved(), "unsafe release shutdown");
        self.publish(Reason::Drained)
    }
    // A shutdown may interrupt a long poll but never drops an in-flight handler.
    // On success the next offset and the cleared in-flight bit share one rename.
    pub async fn work(
        &mut self,
        next: Option<i64>,
        job: impl Future<Output = Result<()>>,
        mut shutdown: Pin<&mut impl Future<Output = Result<()>>>,
    ) -> Result<bool> {
        self.publish(if next.is_some() {
            Reason::Update
        } else {
            Reason::Notification
        })?;
        tokio::pin!(job);
        let (result, stop) = tokio::select! {
            biased;
            signal = &mut shutdown => {
                if let Some(flags) = &self.effects.0 {
                    flags.stopping.set(true);
                }
                self.publish(Reason::Stopping)?;
                let result = job.await;
                signal?;
                (result, true)
            }
            result = &mut job => (result, false)
        };
        if self.effects.unresolved() {
            self.publish(Reason::ExternalUncertain)?;
            bail!("external operation requires manual reconciliation");
        }
        if result.is_err() {
            eprintln!("bot work item failed");
        }
        if let Some(next) = next {
            self.next_offset = next;
            self.offset_at = Utc::now().timestamp();
        }
        if !stop {
            self.idle()?;
        }
        Ok(stop)
    }
}
