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
    let tables: i64 = existing
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='table'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
}

#[test]
fn game_pages_checkpoint_across_restart_and_keep_bootstrap_and_reset_quiet() {
    use drova_telegram_rust::store::Store;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("notices.sqlite3");
    let key = fernet::Fernet::generate_key();
    let db = Store::open(&path, &key).unwrap();
    db.connect(5, "owner", "no-real-token").unwrap();
    db.set_notice(5, "games", 5, "all").unwrap();
    db.ingest_page(
        5,
        "games",
        &[("old-1".into(), "history".into())],
        Some("stream:1"),
        10,
        false,
    )
    .unwrap();
    drop(db);
    let db = Store::open(&path, &key).unwrap();
    let sub = db.notice(5, "games").unwrap().unwrap();
    assert_eq!(sub.cursor.as_deref(), Some("stream:1"));
    assert!(!sub.initialized);
    db.ingest_page(
        5,
        "games",
        &[("old-2".into(), "history".into())],
        Some("stream:2"),
        10,
        true,
    )
    .unwrap();
    assert!(db.outbox(10).unwrap().is_empty());
    assert!(db.notice(5, "games").unwrap().unwrap().initialized);
    db.ingest_page(
        5,
        "games",
        &[("new".into(), "deliver".into())],
        Some("stream:3"),
        11,
        false,
    )
    .unwrap();
    drop(db);
    let db = Store::open(&path, &key).unwrap();
    assert_eq!(
        db.notice(5, "games").unwrap().unwrap().cursor.as_deref(),
        Some("stream:3")
    );
    let pending = db.outbox(11).unwrap();
    assert_eq!(pending.len(), 1);
    db.sent(&pending[0]).unwrap();
    db.rebase(5, "games", "new-stream:0").unwrap();
    db.ingest_page(
        5,
        "games",
        &[("new-stream:1".into(), "history".into())],
        Some("new-stream:1"),
        12,
        false,
    )
    .unwrap();
    db.ingest_page(
        5,
        "games",
        &[("new-stream:2".into(), "history".into())],
        Some("new-stream:2"),
        12,
        true,
    )
    .unwrap();
    assert!(db.outbox(12).unwrap().is_empty());
    db.ingest_page(
        5,
        "games",
        &[("new-stream:3".into(), "deliver".into())],
        Some("new-stream:3"),
        13,
        true,
    )
    .unwrap();
    assert_eq!(db.outbox(13).unwrap().len(), 1);
}

#[test]
fn export_respects_profile_timezone_at_the_date_boundary() {
    use drova_telegram_rust::{drova::Session, export::session_rows, view::Catalog};
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-04T20:30:00Z")
        .unwrap()
        .to_utc();
    let session: Session = serde_json::from_value(serde_json::json!({
        "uuid": "f", "server_id": "s", "created_on": now.timestamp_millis(), "score": 4
    }))
    .unwrap();
    let rows = |zone| {
        session_rows(
            std::slice::from_ref(&session),
            &[],
            &Catalog::new(),
            200,
            now,
            zone,
        )
        .unwrap()
    };
    assert_eq!(rows(chrono_tz::Europe::Moscow)[0][6], "2026-12-04");
    let yekat = rows(chrono_tz::Asia::Yekaterinburg);
    assert_eq!(yekat[0][6], "2026-12-05");
    assert_eq!(yekat[0][20], "4");
}

#[test]
fn game_selection_edits_preserve_modes_cursor_pending_and_activation() {
    use drova_telegram_rust::store::{Store, saved_game_selection};
    use serde_json::Value;
    let tmp = tempfile::tempdir().unwrap();
    let db = Store::open(
        &tmp.path().join("fresh.sqlite3"),
        &fernet::Fernet::generate_key(),
    )
    .unwrap();
    for (chat, mode) in [
        (1, "off"),
        (2, "all"),
        (3, "all_supported"),
        (4, "selected:steam:1"),
    ] {
        db.connect(chat, "merchant", "fixture-token").unwrap();
        db.set_notice(chat, "games", chat, mode).unwrap();
        db.ingest_page(chat, "games", &[], Some("fixture:1"), 0, true)
            .unwrap();
        db.ingest_page(
            chat,
            "games",
            &[("fixture:2".into(), "accepted".into())],
            Some("fixture:2"),
            0,
            true,
        )
        .unwrap();
        let before = db.notice(chat, "games").unwrap().unwrap();
        let selected = ["steam:2".to_string()].into_iter().collect();
        assert_eq!(
            db.edit_game_selection(chat, &selected, true, 10.0, &[])
                .unwrap(),
            1
        );
        let after = db.notice(chat, "games").unwrap().unwrap();
        assert_eq!(
            after.mode,
            if mode.starts_with("selected:") {
                "selected:steam:1,steam:2"
            } else {
                mode
            }
        );
        assert_eq!(after.cursor, before.cursor);
        assert_eq!(after.initialized, before.initialized);
        assert_eq!(after.suspended, before.suspended);
        let policy: Value = serde_json::from_str(after.game_policy.as_ref().unwrap()).unwrap();
        assert_eq!(policy["selected"]["steam:2"], 10.0);
        if chat == 4 {
            assert_eq!(policy["selected"]["steam:1"], 0.0);
        }
        assert!(
            saved_game_selection(Some(&after))
                .unwrap()
                .contains("steam:2")
        );
        assert_eq!(
            db.edit_game_selection(chat, &selected, true, 20.0, &[])
                .unwrap(),
            0
        );
        assert_eq!(
            db.notice(chat, "games").unwrap().unwrap().game_policy,
            after.game_policy
        );
        if mode != "off" {
            assert_eq!(
                db.pending_game_events(chat).unwrap(),
                [("fixture:2".into(), "accepted".into())]
            );
        }
        db.edit_game_selection(chat, &selected, false, 30.0, &[])
            .unwrap();
        assert!(
            !saved_game_selection(db.notice(chat, "games").unwrap().as_ref())
                .unwrap()
                .contains("steam:2")
        );
        let selected = ["steam:2".to_string()].into_iter().collect();
        db.edit_game_selection(chat, &selected, true, 40.0, &[])
            .unwrap();
        let before_activation = db.notice(chat, "games").unwrap().unwrap();
        if chat != 4 {
            db.set_game_mode(chat, "selected", 50.0).unwrap();
            let activated = db.notice(chat, "games").unwrap().unwrap();
            assert_eq!(activated.mode, "selected:steam:2");
            assert_eq!(activated.cursor, before_activation.cursor);
            assert_eq!(activated.initialized, before_activation.initialized);
            let policy: Value =
                serde_json::from_str(activated.game_policy.as_ref().unwrap()).unwrap();
            assert_eq!(policy["selected"]["steam:2"], 40.0);
            assert_eq!(policy["enabled_since"], 50.0);
            assert!(db.pending_game_events(chat).unwrap().is_empty());
        }
    }
}
