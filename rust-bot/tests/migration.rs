use drova_telegram_rust::{migration::import_python, store::Store};
use fernet::Fernet;
use rusqlite::{Connection, params};
use std::path::Path;
use tempfile::tempdir;

// Match the Python Alembic column names/types used by the importer. No live data.
fn python_snapshot(path: &Path, key: &str) -> Connection {
    let c = Connection::open(path).unwrap();
    c.execute_batch(
        "CREATE TABLE alembic_version(version_num TEXT PRIMARY KEY);
         INSERT INTO alembic_version VALUES('0005_feedback_channels');
         CREATE TABLE chat_profiles(telegram_chat_id INTEGER PRIMARY KEY,drova_user_id TEXT,encrypted_proxy_token BLOB,selected_station_id TEXT,session_limit INTEGER,timezone TEXT);
         CREATE TABLE export_jobs(status TEXT);
         INSERT INTO export_jobs VALUES('done');
         CREATE TABLE feedback_channel_drafts(expires_at REAL);
         CREATE TABLE feedback_subscriptions(chat_id INTEGER,account_id TEXT,suspended TEXT);
         CREATE TABLE feedback_destinations(id INTEGER,chat_id INTEGER,account_id TEXT,kind TEXT,target_chat_id INTEGER,enabled INTEGER,initialized INTEGER,generation INTEGER,suspended TEXT);
         CREATE TABLE feedback_seen(destination_id INTEGER,chat_id INTEGER,account_id TEXT,session_id TEXT);
         CREATE TABLE feedback_parts(id INTEGER,destination_id INTEGER,chat_id INTEGER,account_id TEXT,status TEXT,text TEXT,attempts INTEGER,next_attempt_at REAL);
         CREATE TABLE update_feed(id INTEGER,cursor TEXT);
         INSERT INTO update_feed VALUES(1,'f1a2ed0a-7862-4feb-9aec-36353c0fa0b0:41');
         CREATE TABLE update_subscriptions(chat_id INTEGER,payload TEXT);
         CREATE TABLE update_digest_parts(id TEXT,chat_id INTEGER,status TEXT,text TEXT,attempts INTEGER,next_attempt_at REAL,created_at REAL,part_number INTEGER);
         CREATE TABLE pending_updates(chat_id INTEGER,job_id TEXT);
         INSERT INTO feedback_subscriptions VALUES(42,'account',NULL);
         INSERT INTO feedback_destinations VALUES(8,42,'account','channel',-1000,1,1,3,NULL);
         INSERT INTO feedback_destinations VALUES(9,42,'account','personal',42,1,1,5,'forbidden');
         INSERT INTO feedback_seen VALUES(8,42,'account','seen-review'),(9,42,'account','seen-review');
         INSERT INTO feedback_parts VALUES(19,8,42,'account','sent','sent part',2,100);
         INSERT INTO feedback_parts VALUES(20,8,42,'account','pending','retry part',2,150.5);
         INSERT INTO feedback_parts VALUES(21,8,42,'account','pending','following part',0,100);
         INSERT INTO feedback_parts VALUES(22,9,42,'account','pending','suspended',0,100);
         INSERT INTO update_digest_parts VALUES('job',42,'pending','old digest',1,200,100,0);
         INSERT INTO pending_updates VALUES(42,'job');"
    ).unwrap();
    let token = Fernet::new(key).unwrap().encrypt(b"synthetic-token");
    c.execute(
        "INSERT INTO chat_profiles VALUES(42,'account',?,'station',7,'Asia/Yekaterinburg')",
        [token.as_bytes()],
    )
    .unwrap();
    c.execute(
        "INSERT INTO chat_profiles VALUES(43,NULL,NULL,NULL,5,'Europe/Moscow')",
        [],
    )
    .unwrap();
    c.execute("INSERT INTO update_subscriptions VALUES(42,?)", [r#"{"mode":"selected","selected":{"steam:730":123.0},"suspended":false,"enabled_since":100.0,"last_digest_hour":2}"#]).unwrap();
    c
}

#[test]
fn copies_binary_fernet_profiles_and_pending_parts_without_replay() {
    let d = tempdir().unwrap();
    let source = d.path().join("python.sqlite3");
    let output = d.path().join("rust.sqlite3");
    let key = Fernet::generate_key();
    let original = python_snapshot(&source, &key);
    let bytes = std::fs::read(&source).unwrap();
    import_python(&source, &output, &key).unwrap();
    assert_eq!(std::fs::read(&source).unwrap(), bytes);
    assert!(Store::open_migrated(&output, &Fernet::generate_key()).is_err());
    let store = Store::open_migrated(&output, &key).unwrap();
    store.require_migrated().unwrap();
    let p = store.profile(42).unwrap();
    assert_eq!(p.token.as_deref(), Some("synthetic-token"));
    assert_eq!(p.station.as_deref(), Some("station"));
    assert_eq!(p.timezone.as_deref(), Some("Asia/Yekaterinburg"));
    assert_eq!(p.limit, 7);
    assert!(store.profile(43).unwrap().token.is_none());
    let channel = store.notice(42, "channel").unwrap().unwrap();
    assert_eq!(channel.revision.as_deref(), Some("8-3"));
    assert_eq!(channel.target, -1000);
    assert!(store.notice(42, "personal").unwrap().unwrap().suspended);
    let games = store.notice(42, "games").unwrap().unwrap();
    assert_eq!(games.mode, "selected:steam:730");
    assert!(games.initialized);
    assert!(games.cursor.unwrap().ends_with(":41"));
    assert!(games.game_policy.unwrap().contains("enabled_since"));

    store
        .ingest_feedback(
            42,
            "channel",
            &[
                (
                    "seen-review".into(),
                    vec!["do not replay".into(), "nor its continuation".into()],
                ),
                (
                    "new-review".into(),
                    vec!["new part 1".into(), "new part 2".into()],
                ),
            ],
            101,
        )
        .unwrap();
    assert!(store.outbox(150).unwrap().is_empty());
    let first = store.outbox(151).unwrap().pop().unwrap();
    assert_eq!(first.text, "retry part");
    assert!(first.exact);
    store.retry(&first, 151).unwrap();
    assert!(store.outbox(199).unwrap().is_empty());
    let digest = store.outbox(200).unwrap().pop().unwrap();
    assert_eq!(digest.text, "old digest");
    assert!(digest.exact);
    store.sent(&digest).unwrap();
    let mut actual = vec![];
    while let Some(item) = store.outbox(1000).unwrap().pop() {
        actual.push(item.text.clone());
        store.sent(&item).unwrap();
    }
    assert_eq!(
        actual,
        ["retry part", "following part", "new part 1", "new part 2"]
    );
    assert_eq!(
        original
            .query_row(
                "SELECT text FROM feedback_parts WHERE id=?",
                params![20],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "retry part"
    );
}

#[test]
fn refuses_unmapped_jobs_wrong_key_or_existing_destination() {
    let d = tempdir().unwrap();
    let source = d.path().join("python.sqlite3");
    let output = d.path().join("rust.sqlite3");
    let key = Fernet::generate_key();
    let original = python_snapshot(&source, &key);
    assert!(Store::open_migrated(&output, &key).is_err());
    assert!(!output.exists());
    assert!(import_python(&source, &output, &Fernet::generate_key()).is_err());
    assert!(!output.exists());
    original
        .execute("INSERT INTO pending_updates VALUES(42,NULL)", [])
        .unwrap();
    let err = import_python(&source, &output, &key).unwrap_err();
    assert!(err.to_string().contains("game events not attached"));
    assert!(!output.exists());
    original
        .execute("DELETE FROM pending_updates WHERE job_id IS NULL", [])
        .unwrap();
    assert!(import_python(&source, &source, &key).is_err());
    std::fs::write(&output, b"keep me").unwrap();
    assert!(import_python(&source, &output, &key).is_err());
    assert_eq!(std::fs::read(&output).unwrap(), b"keep me");
}
