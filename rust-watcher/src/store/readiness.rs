use super::{Event, Store, meta};
use crate::release::Reason;
use anyhow::{Context, Result, ensure};
use rusqlite::OptionalExtension;
use std::collections::HashMap;
use std::time::{Duration, Instant};

// Only commits by this process count. Stored timestamps may be from an earlier
// run, or even in the future after a clock correction.
pub(super) struct Progress {
    stream: String,
    max_age: Duration,
    pub(super) observed: HashMap<String, Instant>,
    pub(super) catalog_failed: bool,
    pub(super) storage_failed: bool,
}

impl Store {
    pub fn track_release(&mut self, poll: Duration) -> Result<()> {
        self.1 = Some(Progress {
            stream: meta(&self.0)?.0,
            max_age: (poll * 3).max(Duration::from_secs(120)),
            observed: HashMap::new(),
            catalog_failed: false,
            storage_failed: false,
        });
        self.verify_storage()
    }

    pub fn catalog_failed(&mut self) {
        self.2 = None;
        if let Some(progress) = &mut self.1 {
            progress.catalog_failed = true;
        }
    }

    pub fn storage_failed(&mut self) {
        self.2 = None;
        if let Some(progress) = &mut self.1 {
            progress.storage_failed = true;
            progress.observed.clear();
        }
    }

    pub fn verify_storage(&self) -> Result<()> {
        let result: String = self
            .0
            .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        ensure!(result == "ok", "watcher integrity check failed");
        ensure!(
            !matches!(self.readiness()?, Reason::StorageError),
            "watcher storage failure"
        );
        Ok(())
    }

    pub fn readiness(&self) -> Result<Reason> {
        let progress = self.1.as_ref().context("missing release tracker")?;
        let stream = meta(&self.0)?.0;
        ensure!(stream == progress.stream, "watcher stream changed");
        let tail = self
            .0
            .query_row(
                "SELECT seq,payload FROM update_journal ORDER BY seq DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((seq, payload)) = tail {
            let event: Event = serde_json::from_str(&payload)?;
            ensure!(
                event.seq == seq && event.stream_id == stream,
                "invalid watcher tail"
            );
        }
        let feed = self.games()?;
        if progress.storage_failed {
            return Ok(Reason::StorageError);
        }
        let mut active = false;
        let mut failed = progress.catalog_failed;
        let mut recent = false;
        for object in feed.objects.iter().filter(|o| o.coverage == "full") {
            active = true;
            if object.error_code.is_some() {
                failed = true;
            } else if let Some(at) = progress.observed.get(&object.id) {
                ensure!(
                    object.last_success_at.is_some() && object.buildid.is_some(),
                    "missing observation"
                );
                recent |= at.elapsed() <= progress.max_age;
            }
        }
        Ok(match (recent, failed) {
            (true, false) => Reason::Ok,
            (true, true) => Reason::Partial,
            (false, true) => Reason::UpstreamUnavailable,
            (false, false) if !active => Reason::NoData,
            (false, false) if !progress.observed.is_empty() => Reason::Stalled,
            (false, false) => Reason::Starting,
        })
    }
}
