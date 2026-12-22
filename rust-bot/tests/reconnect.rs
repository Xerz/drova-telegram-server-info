use anyhow::Result;
use drova_telegram_rust::store::Store;
use fernet::Fernet;
use rusqlite::Connection;
use std::path::Path;
use std::sync::LazyLock;
use tempfile::tempdir;

const CHAT: i64 = 101;
const CHANNEL: i64 = -1000000000101;
const POLICY: &str =
    r#"{"mode":"selected","selected":{"steam:730":123.0},"suspended":false,"enabled_since":100.0}"#;

static CASE: LazyLock<serde_json::Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../specs/v2/fixtures/api/token_renewal.json"
    ))
    .unwrap()
});

fn reconnect(store: &Store) -> Result<()> {
    store.connect(
        CHAT,
        CASE["owner"].as_str().unwrap(),
        CASE["success"]["proxyToken"].as_str().unwrap(),
    )
}

fn subscribed(path: &Path, key: &str) -> Result<Store> {
    let store = Store::open(path, key)?;
    store.connect(
        CHAT,
        CASE["owner"].as_str().unwrap(),
        CASE["initial"].as_str().unwrap(),
    )?;
    store.select(CHAT, CASE["station"].as_str())?;
    store.limit(CHAT, 17)?;
    store.set_notice(CHAT, "personal", CHAT, "on")?;
    store.set_notice(CHAT, "channel", CHANNEL, "on")?;
    store.set_notice(CHAT, "games", CHAT, "selected:steam:730")?;
    store.ingest(CHAT, "games", &[], Some("stream:41"), 100)?;
    store.ingest(
        CHAT,
        "games",
        &[("stream:42".into(), "digest".into())],
        Some("stream:42"),
        200,
    )?;
    let conn = Connection::open(path)?;
    conn.execute("UPDATE profiles SET timezone='UTC' WHERE chat_id=?", [CHAT])?;
    conn.execute(
        "UPDATE notice_subscriptions SET game_policy=? WHERE chat_id=? AND kind='games'",
        (POLICY, CHAT),
    )?;
    store.ingest_feedback(CHAT, "channel", &[], 100)?;
    store.ingest_feedback(
        CHAT,
        "channel",
        &[("review-1".into(), vec!["first".into(), "second".into()])],
        101,
    )?;
    Ok(store)
}

#[test]
fn same_owner_keeps_settings_cursors_baselines_and_multipart_retry_after_restart() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("bot.sqlite3");
    let key = Fernet::generate_key();
    let store = subscribed(&path, &key)?;
    let old = store.notice(CHAT, "channel")?.unwrap();
    let first = store.outbox(101)?.pop().unwrap();
    store.sent(&first)?;
    let second = store.outbox(101)?.pop().unwrap();
    store.retry(&second, 101)?;
    reconnect(&store)?;
    drop(store);

    let store = Store::open(&path, &key)?;
    let profile = store.profile(CHAT)?;
    assert_eq!(
        profile.token.as_deref(),
        CASE["success"]["proxyToken"].as_str()
    );
    assert_eq!(profile.station.as_deref(), CASE["station"].as_str());
    assert_eq!(profile.limit, 17);
    assert_eq!(profile.timezone.as_deref(), Some("UTC"));
    let channel = store.notice(CHAT, "channel")?.unwrap();
    assert_eq!(channel.target, CHANNEL);
    assert!(channel.initialized && !channel.suspended);
    assert_ne!(channel.revision, old.revision);
    assert_eq!(store.notice(CHAT, "personal")?.unwrap().mode, "on");
    let games = store.notice(CHAT, "games")?.unwrap();
    assert_eq!(games.mode, "selected:steam:730");
    assert_eq!(games.game_policy.as_deref(), Some(POLICY));
    assert_eq!(games.cursor.as_deref(), Some("stream:42"));
    assert!(games.initialized);

    store.ingest_feedback(
        CHAT,
        "channel",
        &[("review-1".into(), vec!["changed".into()])],
        102,
    )?;
    assert!(store.outbox(160)?.is_empty());
    let pending = store.outbox(161)?.pop().unwrap();
    assert_eq!(pending.text, "second");
    store.sent(&pending)?;
    let digest = store.outbox(200)?.pop().unwrap();
    assert_eq!(digest.text, "digest");
    store.sent(&digest)?;
    assert!(store.outbox(1000)?.is_empty());
    Ok(())
}

#[test]
fn reconnect_does_not_restore_lost_telegram_rights() -> Result<()> {
    let dir = tempdir()?;
    let store = subscribed(&dir.path().join("bot.sqlite3"), &Fernet::generate_key())?;
    store.suspend_channel_target(CHANNEL)?;
    reconnect(&store)?;
    assert!(store.notice(CHAT, "channel")?.is_some_and(|c| c.suspended));
    assert!(store.outbox(199)?.is_empty());
    Ok(())
}

#[test]
fn missing_previous_owner_cannot_prove_ownership_of_queued_messages() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("bot.sqlite3");
    let store = subscribed(&path, &Fernet::generate_key())?;
    Connection::open(&path)?.execute(
        "UPDATE profiles SET owner=NULL, encrypted_token=NULL WHERE chat_id=?",
        [CHAT],
    )?;
    reconnect(&store)?;
    assert!(store.notice(CHAT, "channel")?.is_none());
    assert!(store.outbox(1000)?.is_empty());
    Ok(())
}

#[test]
fn switching_owner_clears_old_destinations_and_pending_work_only_for_that_chat() -> Result<()> {
    let dir = tempdir()?;
    let store = subscribed(&dir.path().join("bot.sqlite3"), &Fernet::generate_key())?;
    store.connect(202, CASE["owner"].as_str().unwrap(), "fixture-other-chat")?;
    store.set_notice(202, "games", 202, "all")?;
    store.connect(
        CHAT,
        CASE["other_owner"].as_str().unwrap(),
        "fixture-other-account",
    )?;
    let profile = store.profile(CHAT)?;
    assert_eq!(profile.owner.as_deref(), CASE["other_owner"].as_str());
    assert!(profile.station.is_none());
    for kind in ["personal", "channel", "games"] {
        assert!(store.notice(CHAT, kind)?.is_none());
    }
    assert!(store.outbox(1000)?.is_empty());
    assert!(store.channel_available(202, CHANNEL)?);
    assert!(store.notice(202, "games")?.is_some());
    Ok(())
}

#[test]
fn suspended_profiles_cannot_fill_the_entire_delivery_page() -> Result<()> {
    let dir = tempdir()?;
    let db = Store::open(&dir.path().join("page.db"), &Fernet::generate_key())?;
    for chat in 1..=101 {
        db.connect(chat, "owner", "test-token")?;
        db.set_notice(chat, "personal", chat, "on")?;
        db.ingest_feedback(chat, "personal", &[], 0)?;
        db.ingest_feedback(chat, "personal", &[("key".into(), vec!["body".into()])], 1)?;
    }
    let paused = (1..=100).collect();
    let queue = db.outbox_except_paused(1, &paused)?;
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].chat, 101);
    assert_eq!(db.outbox(1)?.len(), 100);
    Ok(())
}
