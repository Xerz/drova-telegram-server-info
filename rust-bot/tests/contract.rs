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
