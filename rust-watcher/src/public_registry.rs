//! Public Windows sources are staged while the preceding image learns their identities.
//! A later release may enable them without making that image unable to open the store.
use crate::{Object, Product, registry};
use anyhow::{Result, ensure};
use regex::Regex;
use serde::{Deserialize, Deserializer, de::Error};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;
use unicode_casefold::UnicodeCaseFold;
use uuid::Uuid;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub(crate) key: String,
    pub(crate) account: String,
    pub(crate) channel: String,
    pub(crate) external_id: String,
    pub(crate) kind: String,
    pub(crate) title: String,
    pub(crate) enabled: bool,
    #[serde(default, deserialize_with = "product_id")]
    pub(crate) product_id: Option<String>,
    #[serde(default, deserialize_with = "links")]
    pub(crate) games: Vec<String>,
    #[serde(default, deserialize_with = "links")]
    pub(crate) launchers: Vec<String>,
}

// Optional fields can be omitted. An explicit null or empty list is malformed.
fn product_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

fn links<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let v = Vec::<String>::deserialize(d)?;
    if !(1..=256).contains(&v.len()) || v.iter().collect::<HashSet<_>>().len() != v.len() {
        return Err(D::Error::custom("invalid links"));
    }
    Ok(v)
}

struct Legacy {
    account: &'static str,
    product_id: Option<&'static str>,
    object: Object,
}

static LEGACY: LazyLock<HashMap<String, Legacy>> = LazyLock::new(|| {
    registry::legacy_targets()
        .map(|(account, product_id, object)| {
            (
                object.id.clone(),
                Legacy {
                    account,
                    product_id,
                    object,
                },
            )
        })
        .collect()
});

static ENTRIES: LazyLock<Result<Vec<Entry>>> =
    LazyLock::new(|| parse(include_str!("public_registry.json")));

pub(crate) fn validate() -> Result<()> {
    ensure!(ENTRIES.is_ok(), "invalid public registry");
    Ok(())
}

pub(crate) fn entries() -> &'static [Entry] {
    ENTRIES.as_deref().expect("invalid public registry")
}

fn label(value: &str, limit: usize) -> bool {
    static PRINTABLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}\p{N}\p{P}\p{S} ]+$").unwrap());
    value.chars().count() <= limit
        && value.trim() == value
        && PRINTABLE.is_match(value)
        && !value.contains("://")
        && !value.to_ascii_lowercase().contains("www.")
}

fn parse(raw: &str) -> Result<Vec<Entry>> {
    ensure!(raw.len() <= 256 * 1024, "public registry too large");
    // Struct deserializers also accept positional arrays. Require named fields.
    let shape: Vec<serde_json::Value> = serde_json::from_str(raw)?;
    ensure!(
        shape.len() <= 512 && shape.iter().all(serde_json::Value::is_object),
        "invalid public registry shape"
    );
    let records: Vec<Entry> = serde_json::from_str(raw)?;
    let key = Regex::new(r"^[a-z][a-z0-9_-]{0,32}$")?;
    let channel = Regex::new(r"^[a-z0-9][a-z0-9_-]{0,31}$")?;
    let external = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$")?;
    let mut products = HashSet::new();
    let mut targets = HashMap::new();
    let mut identities = HashSet::new();
    for legacy in LEGACY.values() {
        let o = &legacy.object;
        products.extend(legacy.product_id);
        targets.insert(
            o.id.clone(),
            (legacy.account, o.channel.as_str(), o.kind.as_str(), true),
        );
        identities.insert((
            legacy.account,
            o.channel.as_str(),
            o.kind.as_str(),
            o.external_id.as_str(),
        ));
    }
    for e in &records {
        let account = e
            .account
            .case_fold()
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        ensure!(
            key.is_match(&e.key)
                && channel.is_match(&e.channel)
                && external.is_match(&e.external_id)
                && label(&e.title, 100)
                && label(&e.account, 64)
                && !matches!(account.as_str(), "steam" | "epic games"),
            "invalid public fields"
        );
        match (e.kind.as_str(), e.product_id.as_deref()) {
            ("game", Some(pid)) => ensure!(
                e.games.is_empty()
                    && Uuid::parse_str(pid)?.to_string() == pid
                    && products.insert(pid),
                "invalid public game"
            ),
            ("launcher", None) => ensure!(
                !e.games.is_empty() && e.launchers.is_empty(),
                "invalid public launcher"
            ),
            _ => anyhow::bail!("invalid public kind"),
        }
        let (account, channel, kind) = (e.account.as_str(), e.channel.as_str(), e.kind.as_str());
        ensure!(
            targets
                .insert(e.id(), (account, channel, kind, e.enabled))
                .is_none()
                && identities.insert((account, channel, kind, e.external_id.as_str())),
            "duplicate public target"
        );
    }
    for e in &records {
        for id in e.games.iter().chain(&e.launchers) {
            let Some(&(account, channel, kind, enabled)) = targets.get(id) else {
                anyhow::bail!("unknown public link")
            };
            let valid_kind = if e.kind == "game" {
                kind == "launcher" && !id.starts_with("public:")
            } else {
                kind == "game"
            };
            ensure!(
                valid_kind
                    && e.account == account
                    && e.channel == channel
                    && (!e.enabled || enabled),
                "invalid public link"
            );
        }
    }
    Ok(records)
}

impl Entry {
    fn id(&self) -> String {
        format!("public:{}", self.key)
    }
    fn object(&self) -> Object {
        Object {
            id: self.id(),
            provider: "public".into(),
            external_id: self.external_id.clone(),
            kind: self.kind.clone(),
            channel: self.channel.clone(),
            title: self.title.clone(),
            ..Object::default()
        }
    }
}

fn matched<'a>(rows: &'a [Entry], obj: &Object) -> Option<&'a Entry> {
    let key = obj.id.strip_prefix("public:")?;
    let entry = rows.iter().find(|e| e.key == key)?;
    let mut seen = HashSet::new();
    if !obj
        .related_games
        .iter()
        .chain(&obj.linked_objects)
        .all(|id| seen.insert(id))
    {
        return None;
    }
    let links_ok = if obj.kind == "game" {
        obj.related_games.is_empty()
            && obj.linked_objects.iter().all(|id| {
                entry.launchers.contains(id)
                    || id.strip_prefix("public:").is_some_and(|key| {
                        rows.iter()
                            .any(|e| e.key == key && e.games.contains(&obj.id))
                    })
            })
    } else {
        obj.linked_objects.is_empty()
            && !obj.related_games.is_empty()
            && obj.related_games.iter().all(|id| entry.games.contains(id))
    };
    (obj.provider == "public"
        && obj.platform == "windows"
        && obj.coverage == "full"
        && obj.appid.is_none()
        && !obj.title.is_empty()
        && obj.news_url.is_empty()
        && obj.channel == entry.channel
        && obj.external_id == entry.external_id
        && obj.kind == entry.kind
        && links_ok)
        .then_some(entry)
}

pub(crate) fn supports(obj: &Object) -> bool {
    ENTRIES
        .as_deref()
        .is_ok_and(|rows| matched(rows, obj).is_some())
}

pub(crate) fn polling_enabled(obj: &Object) -> bool {
    ENTRIES
        .as_deref()
        .is_ok_and(|rows| matched(rows, obj).is_some_and(|e| e.enabled))
}

// A stale catalog can link a legacy launcher to a game that was just rolled
// back. Restrict both the work queue and the event copy, never the saved row.
pub(crate) fn retain_current_games(obj: &mut Object) -> bool {
    if obj.kind != "launcher" || obj.provider == "public" || obj.related_games.is_empty() {
        return true;
    }
    obj.related_games.retain(|id| {
        let Some(key) = id.strip_prefix("public:") else {
            return true;
        };
        ENTRIES.as_deref().is_ok_and(|rows| {
            rows.iter()
                .any(|e| e.key == key && e.enabled && e.launchers.contains(&obj.id))
        })
    });
    !obj.related_games.is_empty()
}

// Only named, present games acquire a link. Existing launchers may serve public
// games even if the last legacy game disappeared from the Drova catalog.
pub(crate) fn extend(
    catalog: &mut registry::Catalog,
    products: &[Product],
    enabled: &BTreeSet<String>,
    rows: &[Entry],
) {
    let mut unique = HashMap::new();
    for p in products {
        unique
            .entry(p.product_id.as_str())
            .and_modify(|v| *v = None)
            .or_insert(Some(p));
    }
    let mut accounts = HashSet::new();
    let mut mapped = HashSet::new();
    for entry in rows.iter().filter(|e| e.enabled && e.kind == "game") {
        let Some(pid) = entry.product_id.as_deref() else {
            continue;
        };
        accounts.insert(entry.account.as_str());
        let Some(Some(p)) = unique.get(pid) else {
            continue;
        };
        if p.required_account.as_deref() != Some(&entry.account)
            || (entry.account == "hoYoverse" && registry::hi3_global(p))
        {
            continue;
        }
        mapped.insert(pid);
        let mut game = entry.object();
        for id in &entry.launchers {
            let template = &LEGACY[id].object;
            if !enabled.contains(&template.provider) {
                continue;
            }
            let link = match catalog.objects.iter_mut().find(|o| o.id == *id) {
                Some(link) => link,
                None => {
                    catalog.objects.push(template.clone());
                    catalog.objects.last_mut().unwrap()
                }
            };
            game.linked_objects.push(id.clone());
            link.related_games.push(game.id.clone());
        }
        if let Some(map) = catalog.product_map.as_mut() {
            map.insert(pid.to_owned(), game.id.clone());
        }
        catalog.objects.push(game);
    }
    for entry in rows.iter().filter(|e| e.enabled && e.kind == "launcher") {
        let mut link = entry.object();
        for id in &entry.games {
            let Some(game) = catalog.objects.iter_mut().find(|o| o.id == *id) else {
                continue;
            };
            if let Some(legacy) = LEGACY.get(id) {
                let pid = if id == "hoyo:hi3-global" {
                    let mut eligible = products.iter().filter(|p| {
                        p.required_account.as_deref() == Some(legacy.account)
                            && registry::hi3_global(p)
                    });
                    let first = eligible.next();
                    first
                        .filter(|_| eligible.next().is_none())
                        .map(|p| p.product_id.as_str())
                } else {
                    legacy.product_id
                };
                if !matches!(pid.and_then(|pid| unique.get(pid)), Some(Some(_))) {
                    continue;
                }
            }
            link.related_games.push(id.clone());
            game.linked_objects.push(link.id.clone());
        }
        if !link.related_games.is_empty() {
            catalog.objects.push(link);
        }
    }
    // A mapped public game no longer contributes to its legacy account's gap.
    let mut gaps = 0;
    for p in products {
        let Some(account) = p
            .required_account
            .as_deref()
            .filter(|a| accounts.contains(a))
        else {
            continue;
        };
        let legacy = LEGACY
            .values()
            .find(|l| l.account == account && enabled.contains(&l.object.provider));
        if let Some(l) = legacy {
            if mapped.contains(p.product_id.as_str())
                && let Some(n) = catalog.unmapped.get_mut(&l.object.provider)
            {
                *n = n.saturating_sub(1);
            }
        } else if !mapped.contains(p.product_id.as_str()) {
            gaps += 1;
        }
    }
    catalog.unmapped.insert("public".into(), gaps);
}

#[cfg(test)]
pub(crate) fn synthetic_catalog() -> registry::Catalog {
    let mut products = registry::test_products();
    products.push(Product {
        product_id: "fixture-hi3".into(),
        title: "HI3".into(),
        required_account: Some("hoYoverse".into()),
        in_shop_url: Some("https://honkaiimpact3.hoyoverse.com/global/".into()),
    });
    let mut enabled: BTreeSet<_> = LEGACY.values().map(|l| l.object.provider.clone()).collect();
    let mut catalog = registry::catalog(products.clone(), &enabled);
    let mut staged = entries().to_vec();
    for entry in &mut staged {
        entry.enabled = true;
        if let Some(pid) = &entry.product_id {
            products.push(Product {
                product_id: pid.clone(),
                title: entry.title.clone(),
                required_account: Some(entry.account.clone()),
                in_shop_url: None,
            });
        }
    }
    enabled.insert("public".into());
    extend(&mut catalog, &products, &enabled, &staged);
    catalog
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const PID: &str = "11111111-2222-4333-8444-555555555555";
    const ACCOUNT: &str = "Battle.net";

    fn game() -> Value {
        json!({"key":"sample", "account":ACCOUNT, "channel":"eu", "external_id":"demo",
            "kind":"game", "title":"Sample game", "enabled":true, "product_id": PID,
            "launchers":["battlenet:launcher-eu"]})
    }

    fn launcher() -> Value {
        json!({"key":"app", "account":ACCOUNT,"channel":"eu", "external_id":"client",
               "kind":"launcher","title":"Shared app","enabled":true, "games":["public:sample","battlenet:wow-eu"]})
    }

    fn product(id: &str) -> Product {
        Product {
            product_id: id.into(),
            required_account: Some(ACCOUNT.into()),
            title: "Same public title".into(),
            in_shop_url: None,
        }
    }

    #[test]
    fn public_requires_opt_in() {
        assert!(
            !registry::parse_providers("steam")
                .unwrap()
                .contains("public")
        );
        assert!(
            registry::parse_providers("steam,public")
                .unwrap()
                .contains("public")
        );
        assert!(registry::parse_providers("steam,Public").is_err());
    }
    fn fixture(records: Value) -> Vec<Entry> {
        parse(&records.to_string()).unwrap()
    }

    fn catalog(records: &[Entry], products: Vec<Product>, legacy: bool) -> registry::Catalog {
        let mut enabled = BTreeSet::new();
        if legacy {
            enabled.insert("battlenet".to_owned());
        }
        let mut catalog = registry::catalog(products.clone(), &enabled);
        enabled.insert("public".into());
        extend(&mut catalog, &products, &enabled, records);
        catalog
    }

    #[test]
    fn exact_unique_match_and_explicit_links_only() {
        let rows = fixture(json!([launcher(), game()]));
        let wow = "d5f88d94-87d5-11e7-bb31-000000003604";
        let d3 = "7ef2d90d-b082-4f9a-928f-e8779cd0439f";
        let all = catalog(&rows, vec![product(PID), product(wow), product(d3)], true);
        let object = |id: &str| all.objects.iter().find(|o| o.id == id).unwrap();
        assert_eq!(
            object("public:sample").linked_objects,
            ["battlenet:launcher-eu", "public:app"]
        );
        assert_eq!(
            object("public:app").related_games,
            ["public:sample", "battlenet:wow-eu"]
        );
        assert_eq!(
            object("battlenet:wow-eu").linked_objects,
            ["battlenet:launcher-eu", "public:app"]
        );
        assert_eq!(
            object("battlenet:d3-eu").linked_objects,
            ["battlenet:launcher-eu"]
        );
        assert_eq!(
            object("battlenet:launcher-eu").related_games,
            ["battlenet:wow-eu", "battlenet:d3-eu", "public:sample"]
        );
        assert_eq!(all.unmapped["battlenet"], 0);
        let one = catalog(&rows, vec![product(PID)], true);
        assert!(
            one.objects
                .iter()
                .any(|o| o.id == "battlenet:launcher-eu" && o.related_games == ["public:sample"])
        );
        let one = catalog(&rows, vec![product(PID)], false);
        assert_eq!(one.objects.len(), 2);
        assert_eq!(one.objects[0].linked_objects, ["public:app"]);
        assert_eq!(one.objects[1].related_games, ["public:sample"]);
        let mut wrong = product(PID);
        wrong.required_account = Some("Other".into());
        for selection in [
            vec![product("unknown")],
            vec![wrong],
            vec![product(PID), product(PID)],
            vec![],
        ] {
            assert!(catalog(&rows, selection, true).objects.is_empty());
        }
    }

    #[test]
    fn staged_entries_are_readable_but_not_eligible_for_polling() {
        let mut rows = fixture(json!([game(), launcher()]));
        let before = catalog(&rows, vec![product(PID)], false);
        for row in &mut rows {
            row.enabled = false;
        }
        for obj in &before.objects {
            let restored = matched(&rows, obj).unwrap();
            assert!(!restored.enabled);
            let mut bad = obj.clone();
            bad.channel = "other".into();
            assert!(matched(&rows, &bad).is_none());
            let mut bad = obj.clone();
            bad.external_id = "other".into();
            assert!(matched(&rows, &bad).is_none());
            let mut bad = obj.clone();
            bad.related_games.extend_from_within(..);
            bad.linked_objects.extend_from_within(..);
            assert!(matched(&rows, &bad).is_none());
        }
        let mut bad = before.objects[1].clone();
        bad.related_games.push("battlenet:d3-eu".into());
        assert!(matched(&rows, &bad).is_none());
        assert!(catalog(&rows, vec![product(PID)], true).objects.is_empty());
    }

    #[test]
    fn rollback_excludes_inactive_games_from_legacy_launcher_events() -> Result<()> {
        use crate::store::{PageRead, Store};
        use chrono::Utc;
        let mut rows = fixture(json!([game()]));
        // Use an ID known to be absent in this image, even as the file grows.
        rows[0].key = format!("t{}", Uuid::new_v4().simple());
        let wow = "d5f88d94-87d5-11e7-bb31-000000003604";
        let stale = catalog(&rows, vec![product(wow), product(PID)], true);
        let path = std::env::temp_dir().join(format!("rollback-{}.db", Uuid::new_v4()));
        let mut store = Store::open(&path, &registry::parse_providers("battlenet,public")?)?;
        let id = "battlenet:launcher-eu";
        let now = Utc::now();
        store.replace_catalog(stale, now)?;
        store.observe(id, "a", "1", now)?;
        store.observe(id, "b", "2", now)?;
        let PageRead::Data(page) = store.events(None, 10)? else {
            panic!()
        };
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].object.related_games, ["battlenet:wow-eu"]);
        let saved = store
            .provider_objects("battlenet")?
            .into_iter()
            .find(|o| o.id == id)
            .unwrap();
        assert_eq!(saved.related_games.len(), 2);
        store.replace_catalog(catalog(&rows, vec![product(PID)], true), now)?;
        store.observe(id, "c", "3", now)?;
        let PageRead::Data(page) = store.events(None, 10)? else {
            panic!()
        };
        assert_eq!(page.events.len(), 1);
        assert_eq!(
            store.provider_objects("battlenet")?[0].buildid.as_deref(),
            Some("b")
        );
        drop(store);
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[tokio::test]
    async fn forged_provider_does_not_dispatch() {
        let mut target = fixture(json!([game()]))[0].object();
        target.provider = "epic".into();
        let mut client = crate::Metadata::for_test("http://127.0.0.1:1");
        assert!(matches!(
            crate::observe_metadata(&mut client, &target).await,
            Err("unsupported_app")
        ));
    }

    #[test]
    fn invalid_or_ambiguous_registrations_are_rejected() {
        let mut dormant = game();
        dormant["enabled"] = json!(false);
        for records in [
            json!([game(), game()]),
            json!([launcher()]),
            json!([dormant, launcher()]),
        ] {
            assert!(parse(&records.to_string()).is_err());
        }
        for (field, value) in [
            ("key", json!("steam:1")),
            ("enabled", json!(1)),
            ("news_url", json!("ignored")),
            ("channel", json!("us")),
            ("external_id", json!("wow")),
            ("launchers", json!(["battlenet:wow-eu"])),
            ("launchers", json!(["bsg:launcher"])),
            ("launchers", json!([])),
            ("launchers", Value::Null),
            ("product_id", json!("d5f88d94-87d5-11e7-bb31-000000003604")),
            ("product_id", Value::Null),
            ("games", json!(["battlenet:wow-eu"])),
        ] {
            let mut item = game();
            item[field] = value;
            assert!(parse(&json!([item]).to_string()).is_err(), "{field}");
        }
        for account in ["Steam", "ePIC  GAMES", " bad", "bad\nname"] {
            let mut item = game();
            item.as_object_mut().unwrap().remove("launchers");
            item["account"] = json!(account);
            assert!(parse(&json!([item]).to_string()).is_err());
        }
    }

    #[test]
    fn legacy_dynamic_hoyo_mapping_wins() {
        let mut game = game();
        game.as_object_mut().unwrap().remove("launchers");
        game["channel"] = json!("global");
        game["account"] = json!("hoYoverse");
        let records = fixture(json!([game]));
        let mut p = product(PID);
        p.required_account = Some("hoYoverse".into());
        p.in_shop_url = Some("https://honkaiimpact3.hoyoverse.com/global/".into());
        assert!(catalog(&records, vec![p.clone()], false).objects.is_empty());

        let mut launcher = launcher();
        launcher["account"] = json!("hoYoverse");
        launcher["channel"] = json!("global");
        launcher["games"] = json!(["hoyo:hi3-global"]);
        let links = fixture(json!([launcher]));
        let enabled = registry::parse_providers("hoyo").unwrap();
        let check = |products: Vec<Product>| {
            let mut catalog = registry::catalog(products.clone(), &enabled);
            extend(&mut catalog, &products, &enabled, &links);
            catalog.objects.iter().any(|o| o.id == "public:app")
        };
        assert!(check(vec![p.clone()]));
        assert!(!check(vec![p.clone(), p]));
    }
}
