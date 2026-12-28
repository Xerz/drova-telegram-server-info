//! Run the real provider cycles and SQLite store against one loopback service.
use super::*;
use crate::metadata::{Metadata, serve_test};
use axum::http::Uri;
use std::sync::atomic::AtomicUsize;

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../../specs/v2/fixtures/platforms/", $name))
    };
}

fn reply(uri: &Uri) -> String {
    let mut data: Value = serde_json::from_str(fixture!("metadata.json")).unwrap();
    let (host, path) = uri.path()[1..].split_once('/').unwrap();
    match (host, path) {
        ("sg-hyp-api.hoyoverse.com", "hyp/hyp-connect/api/getGameBranches") => {
            let branches = data["hoyo_branches"]["data"]["game_branches"]
                .as_array_mut()
                .unwrap();
            for id in ["4ziysqXOQ8", "U5hbdsT9W7"] {
                let mut branch = branches[0].clone();
                branch["game"]["id"] = json!(id);
                branch["main"]["package_id"] = json!(id);
                branches.push(branch);
            }
            data["hoyo_branches"].to_string()
        }
        ("sg-public-api.hoyoverse.com", "downloader/sophon_chunk/api/getBuild") => {
            let (_, package) = form_urlencoded::parse(uri.query().unwrap().as_bytes())
                .find(|(k, _)| k == "package_id")
                .unwrap();
            data["hoyo_build"]["data"]["build_id"] = json!(package);
            data["hoyo_build"].to_string()
        }
        ("prod-alicdn-gamestarter.kurogame.com", p) if p.starts_with("launcher/game/") => {
            data["wuwa_game"].to_string()
        }
        ("prod-alicdn-gamestarter.kurogame.com", p) if p.starts_with("launcher/launcher/") => {
            data["wuwa_launcher"].to_string()
        }
        ("launcher.gryphline.com", "api/game/get_latest") => data["endfield_game"].to_string(),
        ("launcher.gryphline.com", "api/launcher/get_latest") => {
            data["endfield_launcher"].to_string()
        }
        ("launcher.gryphline.com", "api/game/get_latest_resources") => {
            data["endfield_resources"].to_string()
        }
        ("us.patch.battle.net", p) => {
            let app = p.strip_suffix("/versions").unwrap();
            data["battlenet"]
                .as_str()
                .unwrap()
                .replace("|42|1.0", &format!("|42|1.0-{app}"))
        }
        ("launcher.escapefromtarkov.ru", "launcher/GetLauncherDistrib") => data["bsg"].to_string(),
        ("account-public-service-prod03.ol.epicgames.com", "account/api/oauth/token") => {
            json!({"access_token":"fixture","expires_in":3600}).to_string()
        }
        ("launcher-public-service-prod06.ol.epicgames.com", p)
            if p.ends_with("/app/Fortnite/label/Live") =>
        {
            fixture!("epic.json").into()
        }
        ("wgus-woteu.wargaming.net", "api/v1/metadata/") => fixture!("wot-meta.xml").into(),
        ("wgus-woteu.wargaming.net", "api/v1/patches_chain/") => fixture!("wot-chain.xml").into(),
        ("wguswgc-eu.wargaming.net", "api/v1/metadata/") => fixture!("wgc-meta.xml").into(),
        ("wguswgc-eu.wargaming.net", "api/v1/patches_chain/") => fixture!("wgc-chain.xml").into(),
        ("lstus-ru.lesta.ru", "api/v1/metadata/") => fixture!("mk-meta.xml").into(),
        ("lstus-ru.lesta.ru", "api/v1/patches_chain/") => fixture!("mk-chain.xml").into(),
        ("ntecdn2.perfectworld.com", "clientRes/publish_PC/Version/Windows/config.xml") => {
            fixture!("nte.xml").into()
        }
        _ => panic!("unexpected metadata request"),
    }
}

// Output of Python steam_watcher.providers.observe with the same fixtures.
// Distinct HoYo build IDs and Battle.net display versions detect crossed targets.
const BATTLE: &str = "42:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
#[rustfmt::skip]
const EXPECTED: &[(&str, &str, &str)] = &[
    ("wargaming:launcher-eu", "26.05.01.3645", "dde6492e0c55f8d47de60651a1904ab0fe62535edda7dada3bd69deecbde11ba"),
    ("wargaming:wot-eu", "2.4.1.5488", "fbbf4e862524f153943e6313f6c19887e9c366389920e175140727555df937a8"),
    ("lesta:mk-ru", "26.10.0.0.8867689", "42d77350bcfe411f4b6bfdbf408a73910be5d27e0d3c65749615886b063afbf3"),
    ("nte:resources", "1.3.10", "1.3.10:f8b872506015a4725391e4c8486a5325"),
    ("epic:fortnite", "++Fortnite+Release-42.40-CL-59086525-Windows", "++Fortnite+Release-42.40-CL-59086525-Windows:a7fefb939953fdaf91f546655a33e1233705cb85"),
    ("hoyo:genshin", "7.0.0", "public-package"),
    ("hoyo:hsr", "7.0.0", "4ziysqXOQ8"),
    ("hoyo:zzz", "7.0.0", "U5hbdsT9W7"),
    ("wuwa:launcher", "2.6.5.0", "2.6.5.0:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
    ("wuwa:global", "3.6.1", "3.6.1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
    ("endfield:launcher", "1.6.0", "1.6.0:dddddddddddddddddddddddddddddddd"),
    ("endfield:resources", "resources-A", "463c1b77f6e093888a6ed36336efcb471523e4c40ca57cdcb9ae7846df6912eb"),
    ("endfield:global", "1.5.3", "1.5.3:cccccccccccccccccccccccccccccccc"),
    ("bsg:launcher", "15.0.0.4607", "15.0.0.4607:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"),
    ("battlenet:launcher-eu", "1.0-bna", BATTLE),
    ("battlenet:wow-eu", "1.0-wow", BATTLE),
    ("battlenet:d3-eu", "1.0-d3", BATTLE),
    ("battlenet:d2-eu", "1.0-osi", BATTLE),
    ("battlenet:d4-eu", "1.0-fenris", BATTLE),
    ("battlenet:sc2-eu", "1.0-s2", BATTLE),
    ("battlenet:ow-eu", "1.0-pro", BATTLE),
    ("battlenet:hs-eu", "1.0-hsb", BATTLE),
];

fn assert_baseline(feed: &store::Feed) {
    assert_eq!(feed.games.len(), 18);
    assert_eq!(feed.objects.len(), 25);
    assert_eq!(feed.providers.len(), 9);
    for (name, status) in &feed.providers {
        let total = EXPECTED
            .iter()
            .filter(|(id, _, _)| id.split_once(':').unwrap().0 == name)
            .count() as u64;
        assert!(total > 0);
        assert_eq!(
            (status.covered, status.total, status.unmapped),
            (total, total, 0),
            "{name}"
        );
        assert!(
            status.checked_at.is_some() && status.error_code.is_none(),
            "{name}"
        );
    }
    let object = |id: &str| {
        feed.objects
            .iter()
            .find(|o| o.id == id)
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    for &(id, version, fingerprint) in EXPECTED {
        let o = object(id);
        assert_eq!(o.coverage, "full", "{id}");
        assert_eq!(o.version.as_deref(), Some(version), "{id}");
        assert_eq!(o.buildid.as_deref(), Some(fingerprint), "{id}");
        assert!(
            o.last_success_at.is_some() && o.error_code.is_none(),
            "{id}"
        );
    }
    for (id, coverage, linked) in [
        ("bsg:eft", "launcher_only", "bsg:launcher"),
        ("bsg:arena", "launcher_only", "bsg:launcher"),
        ("nte:global", "resources_only", "nte:resources"),
    ] {
        let o = object(id);
        assert_eq!(o.coverage, coverage);
        assert!(o.buildid.is_none() && o.version.is_none() && o.error_code.is_none());
        assert_eq!(o.linked_objects, [linked]);
    }
    for game in &feed.games {
        let links = feed
            .objects
            .iter()
            .filter(|o| o.provider == game.provider && o.kind != "game");
        let mut count = 0;
        for link in links {
            assert!(game.linked_objects.contains(&link.id));
            assert!(link.related_games.contains(&game.id));
            count += 1;
        }
        assert_eq!(game.linked_objects.len(), count);
    }
}

#[tokio::test]
async fn nine_providers_match_python_and_repeat_without_events() -> Result<()> {
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    let base = serve_test(Router::new().fallback(move |uri: Uri| async move {
        counter.fetch_add(1, Ordering::SeqCst);
        reply(&uri)
    }))
    .await;
    let enabled =
        registry::parse_providers("hoyo,wuwa,endfield,battlenet,bsg,epic,wargaming,lesta,nte")?;
    let path = env::temp_dir().join(format!("platforms-{}.db", uuid::Uuid::new_v4()));
    let mut store = Store::open(&path, &enabled)?;
    store.replace_catalog(
        registry::catalog(registry::test_products(), &enabled),
        Utc::now(),
    )?;
    let api = Api {
        store: Arc::new(Mutex::new(store)),
        bearer: "Bearer token".into(),
    };
    let mut clients: Vec<_> = enabled
        .iter()
        .map(|name| (name, Metadata::for_test(&base)))
        .collect();
    for cycle in 1..=2 {
        for (provider, client) in &mut clients {
            assert!(metadata_cycle(&api, provider, client).await?, "{provider}");
        }
        // Shared branches and game metadata are fetched once per cycle. OAuth lasts both.
        assert_eq!(requests.load(Ordering::SeqCst), cycle * 26 + 1);
        let store = api.store.lock().unwrap();
        assert_baseline(&store.games()?);
        let PageRead::Data(page) = store.events(None, 500)? else {
            panic!("expected an empty journal");
        };
        assert!(page.events.is_empty() && page.next_cursor.ends_with(":0") && !page.has_more);
    }
    drop(api);
    std::fs::remove_file(path)?;
    Ok(())
}

#[tokio::test]
async fn endfield_published_game_launcher_and_resources_remain_separate() -> Result<()> {
    // All values are synthetic. Changing a published resource row is not a
    // change in the game package; preload metadata is not a published update.
    let enabled = registry::parse_providers("endfield")?;
    let path = env::temp_dir().join(format!("endfield-{}.db", uuid::Uuid::new_v4()));
    let mut store = Store::open(&path, &enabled)?;
    store.replace_catalog(
        registry::catalog(registry::test_products(), &enabled),
        Utc::now(),
    )?;
    let mut api = Api {
        store: Arc::new(Mutex::new(store)),
        bearer: "Bearer fixture".into(),
    };
    let data: Value = serde_json::from_str(fixture!("metadata.json"))?;
    let replies = Arc::new(Mutex::new(data));
    let state = replies.clone();
    let base = serve_test(Router::new().fallback(move |uri: Uri| {
        let data = state.lock().unwrap();
        let body = match uri.path() {
            "/launcher.gryphline.com/api/game/get_latest" => &data["endfield_game"],
            "/launcher.gryphline.com/api/launcher/get_latest" => &data["endfield_launcher"],
            "/launcher.gryphline.com/api/game/get_latest_resources" => &data["endfield_resources"],
            _ => panic!("unexpected Endfield request"),
        }
        .to_string();
        async move { body }
    }))
    .await;
    let mut client = Metadata::for_test(&base);
    let steps: Vec<Value> = serde_json::from_str(fixture!("endfield-separated-updates.json"))?;
    let mut cursor = None;
    for step in steps {
        let name = step["step"].as_str().unwrap();
        if name == "restart-repeat" {
            drop(api);
            api = Api {
                store: Arc::new(Mutex::new(Store::open_prepared(&path, &enabled)?)),
                bearer: "Bearer fixture".into(),
            };
            client = Metadata::for_test(&base);
        }
        {
            let mut data = replies.lock().unwrap();
            for edit in step["edits"].as_array().unwrap() {
                *data.pointer_mut(edit[0].as_str().unwrap()).unwrap() = edit[1].clone();
            }
        }
        assert!(
            metadata_cycle(&api, "endfield", &mut client).await?,
            "{name}"
        );
        let store = api.store.lock().unwrap();
        let PageRead::Data(page) = store.events(cursor.as_deref(), 10)? else {
            panic!("unexpected cursor");
        };
        let expected = &step["event"];
        if expected.is_null() {
            assert!(page.events.is_empty(), "{name}");
        } else {
            assert_eq!(page.events.len(), 1, "{name}");
            let event = &page.events[0];
            assert_eq!(event.object.id, expected["id"].as_str().unwrap(), "{name}");
            assert_eq!(
                event.object.kind,
                expected["kind"].as_str().unwrap(),
                "{name}"
            );
            assert_eq!(
                event.object.version.as_deref(),
                expected["version"].as_str(),
                "{name}"
            );
            assert_eq!(
                event.previous_buildid,
                expected["previous"].as_str().unwrap(),
                "{name}"
            );
            assert_eq!(
                event.object.buildid.as_deref(),
                expected["fingerprint"].as_str(),
                "{name}"
            );
            if event.object.kind != "game" {
                assert_eq!(event.object.related_games, ["endfield:global"], "{name}");
            }
        }
        cursor = Some(page.next_cursor);
    }
    drop(api);
    std::fs::remove_file(path)?;
    Ok(())
}
