//! Private, opt-in evidence for a release supervisor. HTTP liveness stays independent.
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Starting,
    NoData,
    UpstreamUnavailable,
    Stalled,
    Ok,
    Partial,
    StorageError,
    Stopping,
    Drained,
    Interrupted,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u8,
    ready: bool,
    drained: bool,
    uncertain: bool,
    updated_at: i64,
    reason: Reason,
}

impl From<Reason> for State {
    fn from(reason: Reason) -> Self {
        Self {
            version: 1,
            ready: matches!(reason, Reason::Ok | Reason::Partial),
            drained: matches!(reason, Reason::Drained),
            uncertain: matches!(
                reason,
                Reason::StorageError | Reason::Stopping | Reason::Interrupted
            ),
            updated_at: Utc::now().timestamp(),
            reason,
        }
    }
}

pub struct Release(Option<(PathBuf, fs::File)>);

impl Release {
    pub fn from_env() -> Result<Self> {
        let Some(raw) = std::env::var_os("RUST_RELEASE_STATE_FILE") else {
            return Ok(Self(None));
        };
        let path = normalized(&PathBuf::from(raw))?;
        let mut lock_path = path.clone().into_os_string();
        lock_path.push(".lock");
        let lock_path = Path::new(&lock_path);
        let db = super::Settings::database()?;
        if db.parent().is_some_and(Path::exists) {
            let db = normalized(&db)?;
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let mut reserved = db.as_os_str().to_owned();
                reserved.push(suffix);
                ensure!(
                    path != Path::new(&reserved) && lock_path != Path::new(&reserved),
                    "release path conflicts with SQLite"
                );
            }
        }
        // The marker itself is replaced on every write. Lock a stable sibling.
        ensure!(!lock_path.is_symlink(), "invalid watcher release lock");
        let lock = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(lock_path)?;
        lock.try_lock()
            .context("watcher release state already in use")?;
        // Never replace an unrelated file (especially the watcher database).
        if let Ok(meta) = path.symlink_metadata() {
            ensure!(
                meta.is_file() && meta.len() <= 4096,
                "invalid release state file"
            );
            if meta.len() > 0 {
                let old: State = serde_json::from_slice(&fs::read(&path)?)
                    .context("invalid previous release state")?;
                ensure!(old.version == 1, "unsupported previous release state");
            }
        }
        let release = Self(Some((path, lock)));
        release.publish(Reason::Starting)?;
        Ok(release)
    }

    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }

    pub fn publish(&self, reason: Reason) -> Result<()> {
        if let Some((path, _lock)) = &self.0 {
            Self::replace(path, State::from(reason))
                .context("cannot publish watcher release state")?;
        }
        Ok(())
    }

    fn replace(path: &Path, state: State) -> Result<()> {
        let tmp = path.with_file_name(format!(".watcher-{}.tmp", Uuid::new_v4()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = (|| {
            serde_json::to_writer(&file, &state)?;
            file.sync_all()?;
            fs::rename(&tmp, path)?;
            fs::File::open(path.parent().context("missing release directory")?)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

fn normalized(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "release state needs an absolute path");
    let parent = path
        .parent()
        .context("missing parent directory")?
        .canonicalize()?;
    Ok(parent.join(path.file_name().context("missing file name")?))
}
