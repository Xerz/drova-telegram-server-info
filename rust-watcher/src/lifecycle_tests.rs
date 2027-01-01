use super::*;
use crate::metadata::serve_test;
use axum::http::Uri;
use uuid::Uuid;

fn product(id: &str, account: &str, url: &str) -> Product {
    Product {
        product_id: id.into(),
        title: "Fortnite".into(),
        in_shop_url: Some(url.into()),
        required_account: Some(account.into()),
    }
}

#[test]
fn explicit_registry_and_unmapped_counts() -> Result<()> {
    for invalid in ["", "steam,", "steam,unknown", "Steam"] {
        assert!(registry::parse_providers(invalid).is_err());
    }
    let enabled = registry::parse_providers("hoyo, epic , steam,epic")?;
    let products = vec![
        product("d5f88d94-87d5-11e7-bb31-000000003778", "Steam", ""),
        product("unknown", "Epic Games", ""),
        product(
            "fake",
            "hoYoverse",
            "https://honkaiimpact3.hoyoverse.com.invalid/global/",
        ),
        product("jp", "hoYoverse", "https://honkaiimpact3.hoyoverse.com/jp/"),
        product(
            "global",
            "hoYoverse",
            "https://honkaiimpact3.hoyoverse.com/global/en-us/",
        ),
        product(
            "duplicate",
            "hoYoverse",
            "https://honkaiimpact3.hoyoverse.com/global",
        ),
        product("steam", "Steam", "https://store.steampowered.com/app/730/"),
        product(
            "cdb6d8f4-6b6f-4f92-a240-56447ed9b42d",
            "Escape from Tarkov",
            "",
        ),
    ];
    let catalog = registry::catalog(products, &enabled);
    assert_eq!(catalog.unmapped["epic"], 1);
    assert_eq!(catalog.unmapped["hoyo"], 2);
    assert_eq!(catalog.unmapped["steam"], 1);
    assert_eq!(catalog.objects.len(), 2);
    assert_eq!(catalog.objects[0].id, "steam:730");
    assert_eq!(catalog.objects[1].id, "hoyo:hi3-global");
    assert!(catalog.objects.iter().all(registry::supports));
    let mut invalid = catalog.objects[1].clone();
    invalid.external_id = "unregistered".into();
    assert!(!registry::supports(&invalid));
    Ok(())
}

#[tokio::test]
async fn linked_change_recovery_rollback_and_mixed_cursors() -> Result<()> {
    let path = env::temp_dir().join(format!("mixed-{}.db", Uuid::new_v4()));
    let enabled = registry::parse_providers("steam,bsg")?;
    let mut store = Store::open(&path, &enabled)?;
    let catalog = move || {
        let mut products = registry::test_products();
        products.push(product(
            "s",
            "Steam",
            "https://store.steampowered.com/app/730",
        ));
        registry::catalog(products, &enabled)
    };
    store.replace_catalog(catalog(), Utc::now())?;
    store.observe("steam:730", "100", "100", Utc::now())?;
    let api = Api {
        store: Arc::new(Mutex::new(store)),
        bearer: "Bearer token".into(),
    };
    let base = serve_test(router(api.clone())).await;
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()?;
    let fetch = async |url: &str| -> Result<Value> {
        Ok(client
            .get(format!("{base}{url}"))
            .bearer_auth("token")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    };
    for url in [
        "/v2/events",
        "/v1/events",
        "/v2/games",
        "/v1/games",
        "/health",
    ] {
        assert_eq!(
            client.get(format!("{base}{url}")).send().await?.status(),
            401
        );
    }
    let server = serve_test(Router::new().fallback(|_: Uri| async { "invalid metadata" })).await;
    let mut broken = Metadata::for_test(&server);
    let response =
        |hash: &str| json!({"err":0,"data":{"Version":"1.0","hash":hash.repeat(32)}}).to_string();
    let first = response("a");
    let second = response("b");
    let host_a = serve_test(Router::new().fallback(move || async move { first })).await;
    let host_b = serve_test(Router::new().fallback(move || async move { second })).await;
    let mut a = Metadata::for_test(&host_a);
    let mut b = Metadata::for_test(&host_b);
    assert!(metadata_cycle(&api, "bsg", &mut a).await?);
    assert!(!metadata_cycle(&api, "bsg", &mut broken).await?);
    let before = fetch("/v2/games").await?;
    assert_eq!(before["providers"]["bsg"]["covered"], 0);
    assert_eq!(
        before["providers"]["bsg"]["error_code"],
        "metadata_unavailable"
    );
    assert_eq!(
        before["objects"][1]["buildid"],
        format!("1.0:{}", "a".repeat(32))
    );
    assert_eq!(
        fetch("/v1/games").await?["games"].as_array().unwrap().len(),
        1
    );
    api.db(move |s| s.replace_catalog(catalog(), Utc::now()))
        .await?;
    assert!(metadata_cycle(&api, "bsg", &mut a).await?);
    assert_eq!(fetch("/health").await?["providers"]["bsg"]["covered"], 1);
    assert_eq!(fetch("/v2/events").await?["events"], json!([]));
    assert!(metadata_cycle(&api, "bsg", &mut b).await?);
    api.db(|s| s.observe("steam:730", "101", "101", Utc::now()))
        .await?;
    assert!(metadata_cycle(&api, "bsg", &mut a).await?);
    let page = fetch("/v2/events").await?;
    let events = page["events"].as_array().unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["id"], "bsg:launcher");
    assert_eq!(events[0]["related_games"], json!(["bsg:eft", "bsg:arena"]));
    assert_eq!(events[0]["branch"], "global");
    assert_eq!(events[0]["version"], "1.0");
    assert_eq!(events[0]["buildid"], events[2]["previous_buildid"]);
    assert_eq!(events[0]["previous_buildid"], events[2]["buildid"]);
    let first = fetch("/v1/events?limit=1").await?;
    assert_eq!(first["events"], json!([]));
    assert_eq!(first["has_more"], true);
    let cursor = first["next_cursor"].as_str().unwrap();
    assert!(cursor.ends_with(":1"));
    let rest = fetch(&format!("/v1/events?cursor={cursor}")).await?;
    assert_eq!(rest["events"].as_array().unwrap().len(), 1);
    assert_eq!(rest["events"][0]["appid"], 730);
    assert_eq!(rest["next_cursor"], page["next_cursor"]);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn catalog_removal_resets_baseline_and_recomputes_links() -> Result<()> {
    let path = env::temp_dir().join(format!("links-{}.db", Uuid::new_v4()));
    let enabled = registry::parse_providers("bsg")?;
    let mut store = Store::open(&path, &enabled)?;
    let now = Utc::now();
    store.replace_catalog(registry::catalog(registry::test_products(), &enabled), now)?;
    store.observe("bsg:launcher", "first", "1.0", now)?;
    let mut products = registry::test_products();
    products.retain(|p| p.title != "eft");
    store.replace_catalog(registry::catalog(products, &enabled), now)?;
    let objects = store.provider_objects("bsg")?;
    assert_eq!(objects.len(), 1);
    assert_eq!(objects[0].related_games, ["bsg:arena"]);
    assert_eq!(objects[0].buildid.as_deref(), Some("first"));
    store.replace_catalog(
        registry::catalog(vec![product("unknown", "other", "")], &enabled),
        now,
    )?;
    assert!(store.games()?.objects.is_empty());
    store.observe("bsg:launcher", "late", "2.0", now)?;
    store.replace_catalog(registry::catalog(registry::test_products(), &enabled), now)?;
    assert!(store.provider_objects("bsg")?[0].buildid.is_none());
    store.observe("bsg:launcher", "new", "3.0", now)?;
    assert!(matches!(store.events(None, 500)?, PageRead::Data(p) if p.events.is_empty()));
    drop(store);
    assert!(Store::open_prepared(&path, &registry::parse_providers("steam")?).is_err());
    Store::check_copy(&path)?;
    std::fs::remove_file(path)?;
    Ok(())
}

#[tokio::test]
async fn broken_catalog_preserves_active_platforms_and_baselines() -> Result<()> {
    let path = env::temp_dir().join(format!("catalog-{}.db", Uuid::new_v4()));
    let enabled = registry::parse_providers("epic")?;
    let mut store = Store::open(&path, &enabled)?;
    store.replace_catalog(
        registry::catalog(registry::test_products(), &enabled),
        Utc::now(),
    )?;
    store.observe("epic:fortnite", "old", "1.0", Utc::now())?;
    let mut expected = json!(store.games()?);
    assert_eq!(
        expected["drova_product_map"]["d5f88d94-87d5-11e7-bb31-000000003778"],
        "epic:fortnite"
    );
    // Failed refresh preserves the catalog/observations but no longer
    // represents a complete current UUID mapping for merchant selection.
    expected["drova_product_map"] = Value::Null;
    let api = Api {
        store: Arc::new(Mutex::new(store)),
        bearer: "Bearer token".into(),
    };
    let base = serve_test(
        Router::new()
            .route("/empty", get(|| async { "[]" }))
            .route("/invalid", get(|| async { "[{}]" })),
    )
    .await;
    let client = Client::builder().no_proxy().build()?;
    for route in ["empty", "invalid"] {
        let url = Url::parse(&format!("{base}/{route}"))?;
        assert!(!refresh_catalog(&api, &client, &url, &enabled).await);
        assert_eq!(json!(api.store.lock().unwrap().games()?), expected);
    }
    drop(api);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn product_mapping_is_process_local_and_restored_only_by_complete_catalog() -> Result<()> {
    let path = env::temp_dir().join(format!("mapping-{}.db", Uuid::new_v4()));
    let enabled = registry::parse_providers("steam")?;
    let pid = "00000000-0000-4000-8000-000000000001";
    let catalog = || {
        registry::catalog(
            vec![product(
                pid,
                "Steam",
                "https://store.steampowered.com/app/123",
            )],
            &enabled,
        )
    };
    {
        let mut store = Store::open(&path, &enabled)?;
        store.replace_catalog(catalog(), Utc::now())?;
        assert_eq!(store.games()?.drova_product_map.unwrap()[pid], "steam:123");
        store.catalog_failed();
        assert!(store.games()?.drova_product_map.is_none());
        assert_eq!(store.games()?.games[0].id, "steam:123");
        store.replace_catalog(catalog(), Utc::now())?;
        assert!(store.games()?.drova_product_map.is_some());
    }
    {
        let store = Store::open(&path, &enabled)?;
        assert!(store.games()?.drova_product_map.is_none());
        assert_eq!(store.games()?.games[0].id, "steam:123");
    }
    std::fs::remove_file(path)?;
    Ok(())
}

#[tokio::test]
async fn paginated_catalog_restores_tail_and_rejects_incomplete_refresh() -> Result<()> {
    // All IDs and titles are synthetic. The shared Steam alias is near the start,
    // a distinct Steam game is beyond the old default 1,000-row window.
    let rows: Vec<_> = (0..1100)
        .map(|n| json!({
            "productId": format!("00000000-0000-4000-8000-{n:012x}"),
            "title": format!("Synthetic {n}"),
            "requiredAccount": "Steam",
            "inShopUrl": format!("https://store.steampowered.com/app/{}/", if n == 1099 { 9999 } else { 730 })
        }))
        .collect();
    let expected_tail = rows[1099]["productId"].as_str().unwrap().to_owned();
    let route = move |uri: Uri| {
        let rows = rows.clone();
        async move {
            let query: std::collections::BTreeMap<_, _> =
                form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
                    .into_owned()
                    .collect();
            let limit = query
                .get("limit")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1000);
            let offset = query
                .get("offset")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            if uri.path() == "/failure" && offset > 0 {
                return (StatusCode::SERVICE_UNAVAILABLE, Json(json!([])));
            }
            if uri.path() == "/shift" && offset > 0 {
                // A changing catalog has shifted by one; its boundary no longer matches.
                return (
                    StatusCode::OK,
                    Json(json!(
                        rows.iter().skip(offset + 1).take(limit).collect::<Vec<_>>()
                    )),
                );
            }
            let count = if uri.path() == "/exact" {
                500
            } else {
                rows.len()
            };
            (
                StatusCode::OK,
                Json(json!(
                    rows.iter()
                        .take(count)
                        .skip(offset)
                        .take(limit)
                        .collect::<Vec<_>>()
                )),
            )
        }
    };
    let base = serve_test(
        Router::new()
            .route("/good", get(route.clone()))
            .route("/failure", get(route.clone()))
            .route("/shift", get(route.clone()))
            .route("/exact", get(route)),
    )
    .await;
    let enabled = registry::parse_providers("steam")?;
    let path = env::temp_dir().join(format!("catalog-pages-{}.db", Uuid::new_v4()));
    let store = Store::open(&path, &enabled)?;
    let api = Api {
        store: Arc::new(Mutex::new(store)),
        bearer: "Bearer token".into(),
    };
    let client = Client::builder().no_proxy().build()?;
    let url = |route: &str| Url::parse(&format!("{base}/{route}")).unwrap();
    assert!(refresh_catalog(&api, &client, &url("good"), &enabled).await);
    {
        let mut store = api.store.lock().unwrap();
        let data = json!(store.games()?);
        assert_eq!(data["drova_product_map"].as_object().unwrap().len(), 1100);
        assert_eq!(data["drova_product_map"][&expected_tail], "steam:9999");
        store.observe("steam:9999", "100", "100", Utc::now())?;
    }
    for bad in ["failure", "shift"] {
        assert!(!refresh_catalog(&api, &client, &url(bad), &enabled).await);
        let store = api.store.lock().unwrap();
        assert!(json!(store.games()?)["drova_product_map"].is_null());
        let objects = store.provider_objects("steam")?;
        assert_eq!(
            objects
                .iter()
                .find(|o| o.id == "steam:9999")
                .unwrap()
                .buildid
                .as_deref(),
            Some("100")
        );
    }
    assert!(refresh_catalog(&api, &client, &url("good"), &enabled).await);
    api.store
        .lock()
        .unwrap()
        .observe("steam:9999", "101", "101", Utc::now())?;
    assert!(
        matches!(api.store.lock().unwrap().events(None, 500)?, PageRead::Data(p) if p.events.len() == 1)
    );
    // A genuinely complete smaller catalog may remove objects. Exactly 500
    // products requires a final one-row overlap page, not an empty first page.
    assert!(refresh_catalog(&api, &client, &url("exact"), &enabled).await);
    assert_eq!(
        json!(api.store.lock().unwrap().games()?)["drova_product_map"]
            .as_object()
            .unwrap()
            .len(),
        500
    );
    assert!(
        !api.store
            .lock()
            .unwrap()
            .provider_objects("steam")?
            .iter()
            .any(|o| o.id == "steam:9999")
    );
    drop(api);
    std::fs::remove_file(path)?;
    Ok(())
}
