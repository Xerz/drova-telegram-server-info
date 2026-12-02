use drova_telegram_rust::command;

#[test]
fn routes_only_commands_for_this_bot() {
    assert_eq!(
        command("/token@DrovaBot abc", "drovabot"),
        Some(("token", "abc"))
    );
    assert_eq!(command("/token@OtherBot abc", "drovabot"), None);
    assert_eq!(command("text /start", "drovabot"), None);
    assert_eq!(command("/sessions", "drovabot"), Some(("sessions", "")));
}

#[test]
fn profiles_are_encrypted_isolated_persistent_and_removable() {
    use drova_telegram_rust::store::Store;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("fresh.sqlite3");
    let key = fernet::Fernet::generate_key();
    let token = "test-token-only-never-store-as-plain-text";
    let db = Store::open(&path, &key).unwrap();
    assert!(db.profile(1).unwrap().token.is_none());
    db.limit(1, 25).unwrap();
    assert!(db.limit(1, 101).is_err());
    db.connect(1, "merchant-1", token).unwrap();
    assert!(db.profile(2).unwrap().token.is_none());
    drop(db);
    assert!(
        !std::fs::read(&path)
            .unwrap()
            .windows(token.len())
            .any(|x| x == token.as_bytes())
    );
    let db = Store::open(&path, &key).unwrap();
    assert_eq!(db.profile(1).unwrap().token.as_deref(), Some(token));
    assert_eq!(db.profile(1).unwrap().limit, 25);
    db.logout(1).unwrap();
    assert!(db.profile(1).unwrap().token.is_none());
    assert_eq!(db.profile(1).unwrap().limit, 5);
}

#[test]
fn drova_session_fixture_decodes_and_malformed_payload_fails() {
    let raw = include_str!("../../specs/v2/fixtures/ui/sessions.json");
    let items = drova_telegram_rust::drova::sessions(serde_json::from_str(raw).unwrap()).unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].uuid, "session-3");
    assert!(items[0].finished_on.is_none());
    assert!(drova_telegram_rust::drova::sessions(serde_json::json!({"error":"invalid"})).is_err());
}

#[test]
fn feedback_starts_quietly_and_deduplicates_for_each_destination() {
    let path = tempfile::tempdir().unwrap();
    let db = drova_telegram_rust::store::Store::open(
        &path.path().join("notices.sqlite3"),
        &fernet::Fernet::generate_key(),
    )
    .unwrap();
    db.connect(5, "owner", "no-real-token").unwrap();
    db.set_notice(5, "personal", 5, "all").unwrap();
    db.set_notice(5, "channel", -100, "all").unwrap();
    db.ingest(5, "personal", &[("a".into(), "old".into())], None, 10)
        .unwrap();
    db.ingest(5, "channel", &[("a".into(), "old".into())], None, 10)
        .unwrap();
    assert!(db.outbox(10).unwrap().is_empty());
    let events = [("a".into(), "old".into()), ("b".into(), "new".into())];
    db.ingest(5, "personal", &events, None, 11).unwrap();
    db.ingest(5, "personal", &events, None, 11).unwrap();
    db.ingest(5, "channel", &events, None, 11).unwrap();
    assert_eq!(db.outbox(11).unwrap().len(), 2);
    db.set_notice(5, "personal", 5, "off").unwrap();
    assert_eq!(db.outbox(11).unwrap()[0].target, -100);
    db.logout(5).unwrap();
    assert!(db.outbox(11).unwrap().is_empty());
}

#[test]
fn csv_escapes_cells_that_look_like_formulas() {
    assert_eq!(drova_telegram_rust::export::safe_csv(" =2+2"), "' =2+2");
    assert_eq!(drova_telegram_rust::export::safe_csv("Game"), "Game");
}

#[test]
fn accepts_upstream_product_id_shape() {
    let v: serde_json::Value = serde_json::from_str(include_str!(
        "../../specs/v2/fixtures/api/products_full.json"
    ))
    .unwrap();
    let first = &v["response"][0];
    assert!(drova_telegram_rust::drova::product_id(first).is_some());
}
#[test]
fn export_headers_match_python_contract() {
    use drova_telegram_rust::export::SESSION_HEADERS;
    assert_eq!(
        &SESSION_HEADERS[..3],
        &["station_name", "game_name", "creator_ip"]
    );
    assert_eq!(SESSION_HEADERS.len(), 25);
}

#[test]
fn does_not_open_an_existing_python_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("python.sqlite3");
    let existing = rusqlite::Connection::open(&path).unwrap();
    existing
        .execute("CREATE TABLE alembic_version(version_num TEXT)", [])
        .unwrap();
    drop(existing);
    let key = fernet::Fernet::generate_key();
    assert!(drova_telegram_rust::store::Store::open(&path, &key).is_err());
    let existing = rusqlite::Connection::open(&path).unwrap();
    let tables: usize = existing
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='table'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
}
