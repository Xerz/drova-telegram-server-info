//! Every staged or active public source needs reproducible anonymous HTTP evidence.
use super::*;
use axum::http::{HeaderMap, Uri};
use metadata::{Observation, serve_test};
use std::collections::VecDeque;
use std::fs;
use uuid::Uuid;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    path: String,
    body: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    requests: Vec<Reply>,
    fingerprint: String,
    version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    before: Sample,
    after: Sample,
}

async fn replay(obj: &Object, enabled: bool, sample: &Sample, broken: bool) {
    assert!((1..=16).contains(&sample.requests.len()));
    let mut replies: VecDeque<_> = sample.requests.clone().into();
    if broken {
        replies.back_mut().unwrap().body = "!malformed!".into();
    }
    let queue = Arc::new(Mutex::new(replies));
    let pending = queue.clone();
    let base = serve_test(Router::new().fallback(
        move |method: axum::http::Method, uri: Uri, headers: HeaderMap| {
            // A panic confined to a detached HTTP task could otherwise look like
            // the expected parse failure. Poison the queue on protocol violations.
            let mut queue = pending.lock().unwrap();
            assert_eq!(method, axum::http::Method::GET);
            assert!(!headers.contains_key(header::AUTHORIZATION));
            assert!(!headers.contains_key(header::COOKIE));
            let reply = queue.pop_front().expect("unexpected metadata request");
            assert_eq!(uri.path_and_query().unwrap().as_str(), reply.path);
            async move { reply.body }
        },
    ))
    .await;
    let mut client = Metadata::for_test(&base);
    let read = async {
        if enabled {
            observe_metadata(&mut client, obj).await
        } else {
            assert!(matches!(
                observe_metadata(&mut client, obj).await,
                Err("unsupported_app")
            ));
            assert_eq!(queue.lock().unwrap().len(), sample.requests.len());
            adapters::observe(&mut client, obj).await
        }
    };
    let result = tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .unwrap();
    assert!(
        queue.lock().unwrap().is_empty(),
        "incomplete HTTP evidence for {}",
        obj.id
    );
    if broken {
        assert!(result.is_err());
    } else {
        let Observation {
            version,
            fingerprint,
        } = result.expect("public adapter failed");
        assert!(!version.trim().is_empty() && !fingerprint.trim().is_empty());
        assert_eq!(version, sample.version);
        assert_eq!(fingerprint, sample.fingerprint);
    }
}

#[tokio::test]
async fn published_sources() -> Result<()> {
    let catalog = public_registry::synthetic_catalog();
    let providers = catalog
        .objects
        .iter()
        .map(|o| o.provider.clone())
        .chain(["steam".into(), "public".into()])
        .collect();
    let path = env::temp_dir().join(format!("public-{}.sqlite3", Uuid::new_v4()));
    let now = chrono::DateTime::from_timestamp(1_750_000_000, 0).unwrap();
    let mut store = Store::open(&path, &providers)?;
    store.replace_catalog(catalog, now)?;
    let objects = store.provider_objects("public")?;
    assert_eq!(objects.len(), public_registry::entries().len());
    let mut cursor = None;
    for entry in public_registry::entries() {
        let id = format!("public:{}", entry.key);
        let obj = objects
            .iter()
            .find(|obj| obj.id == id)
            .expect("missing catalog object");
        assert_eq!(entry.enabled, public_registry::polling_enabled(obj));
        let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../specs/v2/fixtures/platforms")
            .join(format!("public-{}.json", entry.key));
        ensure!(
            fixture_path.symlink_metadata()?.is_file()
                && fixture_path.metadata()?.len() <= 1024 * 1024
        );
        let Fixture { before, after } = serde_json::from_slice(&fs::read(fixture_path)?)?;
        assert_ne!(before.fingerprint, after.fingerprint);
        replay(obj, entry.enabled, &before, false).await;
        replay(obj, entry.enabled, &after, false).await;
        replay(obj, entry.enabled, &after, true).await;
        for sample in [&before, &before, &after, &after, &before] {
            store.observe(&id, &sample.fingerprint, &sample.version, now)?;
        }
        let PageRead::Data(page) = store.events(cursor.as_deref(), 10)? else {
            panic!("cursor")
        };
        assert_eq!(page.events.len(), 2);
        for (event, prev, next) in [
            (&page.events[0], &before, &after),
            (&page.events[1], &after, &before),
        ] {
            assert_eq!(event.object.id, id);
            assert_eq!(event.object.related_games, obj.related_games);
            assert_eq!(event.previous_buildid, prev.fingerprint);
            assert_eq!(event.object.buildid.as_ref(), Some(&next.fingerprint));
        }
        cursor = Some(page.next_cursor);
    }
    drop(store);
    let mut reopened = Store::open_prepared(&path, &providers)?;
    for obj in reopened.provider_objects("public")? {
        reopened.observe(
            &obj.id,
            obj.buildid.as_deref().unwrap(),
            obj.version.as_deref().unwrap(),
            now,
        )?;
    }
    let PageRead::Data(page) = reopened.events(cursor.as_deref(), 10)? else {
        panic!("reopen")
    };
    assert!(page.events.is_empty());
    drop(reopened);
    if let Some(output) = env::var_os("DROVA_SYNTHETIC_OUTPUT") {
        std::io::copy(
            &mut fs::File::open(&path)?,
            &mut fs::File::create_new(output)?,
        )?;
    }
    fs::remove_file(path)?;
    Ok(())
}
