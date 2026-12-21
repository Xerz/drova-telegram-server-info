//! Opt-in replay on a sealed, standalone watcher backup. No service or network.
use super::*;

#[test]
#[ignore = "requires WATCHER_TEST_SNAPSHOT pointing to a verified offline SQLite backup"]
fn replay_platform_snapshot() -> Result<()> {
    let path =
        std::env::var_os("WATCHER_TEST_SNAPSHOT").context("missing WATCHER_TEST_SNAPSHOT")?;
    let path = Path::new(&path);
    Store::check_copy(path)?;
    let uri = Store::snapshot_uri(path)?;
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(LEGACY_DDL)?;
    conn.execute_batch(OBJECT_DDL)?;
    conn.execute("ATTACH DATABASE ? AS source", [uri.as_str()])?;
    ensure!(
        conn.is_readonly(rusqlite::DatabaseName::Attached("source"))?,
        "expected read-only backup"
    );
    conn.execute_batch(
        "INSERT INTO main.watcher_meta SELECT * FROM source.watcher_meta;
         INSERT INTO main.update_objects SELECT * FROM source.update_objects;
         INSERT INTO main.provider_status SELECT * FROM source.provider_status;
         INSERT INTO main.update_journal SELECT * FROM source.update_journal;
         DETACH DATABASE source;",
    )?;
    let mut store = Store(conn);
    let stream = meta(&store.0)?.0;
    let tail: i64 =
        store
            .0
            .query_row("SELECT COALESCE(max(seq),0) FROM update_journal", [], |r| {
                r.get(0)
            })?;
    let cursor = format!("{stream}:{tail}");
    let feed = store.games()?;
    let platforms = feed
        .objects
        .iter()
        .filter(|o| o.provider != "steam")
        .collect::<Vec<_>>();
    let polled = platforms
        .iter()
        .copied()
        .filter(|o| o.coverage == "full")
        .collect::<Vec<_>>();
    ensure!(!polled.is_empty(), "expected active platforms");
    let now = Utc::now();
    for obj in &polled {
        let build = obj.buildid.as_deref().context("missing baseline")?;
        let version = obj.version.as_deref().context("missing version")?;
        store.observe(&obj.id, build, version, now)?;
    }
    ensure!(
        matches!(store.events(Some(&cursor), 500)?, PageRead::Data(p) if p.events.is_empty()),
        "replaying existing fingerprints emitted events"
    );

    // Same display version, changed fingerprint, duplicate read, and rollback.
    for obj in &polled {
        let version = obj.version.as_deref().unwrap();
        let build = obj.buildid.as_deref().unwrap();
        for change in ["synthetic-repack", "synthetic-repack", build] {
            store.observe(&obj.id, change, version, now)?;
        }
    }
    let PageRead::Data(page) = store.events(Some(&cursor), 500)? else {
        bail!("lost original cursor")
    };
    ensure!(
        !page.has_more && page.events.len() == 2 * polled.len(),
        "unexpected number of changes"
    );
    for (index, event) in page.events.iter().enumerate() {
        let obj = polled[index / 2];
        let (old, new) = if index % 2 == 0 {
            (obj.buildid.as_deref().unwrap(), "synthetic-repack")
        } else {
            ("synthetic-repack", obj.buildid.as_deref().unwrap())
        };
        ensure!(
            event.stream_id == stream
                && event.seq == tail + index as i64 + 1
                && event.object.id == obj.id
                && event.object.related_games == obj.related_games
                && event.object.linked_objects == obj.linked_objects
                && event.object.version == obj.version
                && event.object.buildid.as_deref() == Some(new)
                && event.previous_buildid == old,
            "inconsistent event after replay"
        );
    }
    println!(
        "objects={}, baselines={}, replayed=0, changes and rollbacks={}",
        platforms.len(),
        polled.len(),
        page.events.len()
    );
    Ok(())
}
