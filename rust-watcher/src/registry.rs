//! Registry revision 3, matching the public mappings in steam_watcher/registry.py.
//! No product is inferred from its title. Metadata endpoints are fixed in the adapters.
use super::{Object, Product, public_registry};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;
use unicode_casefold::UnicodeCaseFold;
use url::Url;

#[derive(Deserialize)]
struct Platform {
    account: String,
    channel: String,
    objects: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    key: String,
    product_id: Option<String>,
    external_id: String,
    title: Option<String>,
    news_url: Option<String>,
    kind: Option<String>,
    coverage: Option<String>,
}

static PLATFORMS: LazyLock<BTreeMap<String, Platform>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("registry.json")).expect("invalid bundled platform registry")
});

pub struct Catalog {
    pub objects: Vec<Object>,
    pub unmapped: BTreeMap<String, u64>,
    pub product_map: Option<BTreeMap<String, String>>,
}

pub fn parse_providers(raw: &str) -> Result<BTreeSet<String>> {
    let names = raw
        .split(',')
        .map(|s| s.trim().to_owned())
        .collect::<BTreeSet<_>>();
    ensure!(
        names
            .iter()
            .all(|n| n == "steam" || n == "public" || PLATFORMS.contains_key(n)),
        "invalid UPDATE_PROVIDERS"
    );
    if names.contains("public") {
        public_registry::validate()?;
    }
    Ok(names)
}

impl Entry {
    fn object(&self, name: &str, platform: &Platform, title: &str, news: &str) -> Object {
        Object {
            id: format!("{name}:{}", self.key),
            provider: name.to_owned(),
            external_id: self.external_id.clone(),
            title: self
                .title
                .as_deref()
                .unwrap_or(title)
                .chars()
                .take(1000)
                .collect(),
            news_url: self.news_url.as_deref().unwrap_or(news).to_owned(),
            channel: platform.channel.clone(),
            kind: self.kind.as_deref().unwrap_or("game").to_owned(),
            coverage: self.coverage.as_deref().unwrap_or("full").to_owned(),
            ..Object::default()
        }
    }
}

// A known provider alone does not make an arbitrary stored external ID safe to poll.
pub fn supports(object: &Object) -> bool {
    if object.platform != "windows" || object.title.is_empty() {
        return false;
    }
    if object.provider == "steam" {
        return object
            .appid
            .is_some_and(|id| id > 0 && object.id == format!("steam:{id}"))
            && object.kind == "game"
            && object.channel == "public"
            && object.coverage == "full";
    }
    if object.provider == "public" {
        return public_registry::supports(object);
    }
    let Some(platform) = PLATFORMS.get(&object.provider) else {
        return false;
    };
    object.appid.is_none()
        && object.channel == platform.channel
        && platform.objects.iter().any(|entry| {
            object.id == format!("{}:{}", object.provider, entry.key)
                && object.external_id == entry.external_id
                && object.kind == entry.kind.as_deref().unwrap_or("game")
                && object.coverage == entry.coverage.as_deref().unwrap_or("full")
        })
}

// Explicit legacy identities are reserved even when their provider is disabled.
pub(crate) fn legacy_targets() -> impl Iterator<Item = (&'static str, Option<&'static str>, Object)>
{
    PLATFORMS.iter().flat_map(|(name, platform)| {
        platform.objects.iter().map(move |entry| {
            (
                platform.account.as_str(),
                entry.product_id.as_deref(),
                entry.object(name, platform, "", ""),
            )
        })
    })
}

pub(crate) fn hi3_global(product: &Product) -> bool {
    let Some(url) = product
        .in_shop_url
        .as_deref()
        .and_then(|s| Url::parse(s).ok())
    else {
        return false;
    };
    url.scheme() == "https"
        && url.host_str() == Some("honkaiimpact3.hoyoverse.com")
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.path().trim_end_matches('/'),
            "/global" | "/global/en-us"
        )
}

fn steam_id(product: &Product) -> Option<u32> {
    let url = Url::parse(product.in_shop_url.as_deref()?).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str() != Some("store.steampowered.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.port(), None | Some(80 | 443))
        || product.title.trim().is_empty()
    {
        return None;
    }
    let id = url.path().strip_prefix("/app/")?.split('/').next()?;
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.trim_start_matches('0').parse::<u32>().ok()
}

pub fn catalog(products: Vec<Product>, enabled: &BTreeSet<String>) -> Catalog {
    let mut objects = Vec::new();
    let mut unmapped = BTreeMap::new();
    // This optional read-only mapping is only used for merchant bulk selection.
    // Duplicate/invalid product identities make it unavailable, without changing
    // normal watcher coverage, baselines, or journal behavior.
    let mut identities = HashSet::new();
    let mut product_map = products
        .iter()
        .all(|p| {
            uuid::Uuid::parse_str(&p.product_id).is_ok_and(|id| id.to_string() == p.product_id)
                && identities.insert(p.product_id.as_str())
        })
        .then(BTreeMap::new);

    if enabled.contains("steam") {
        let mut steam: Vec<_> = products
            .iter()
            .filter(|p| p.required_account.as_deref() == Some("Steam"))
            .collect();
        steam.sort_by_cached_key(|p| {
            (
                p.title.as_str().case_fold().collect::<String>(),
                p.product_id.as_str(),
            )
        });
        let mut seen = HashSet::new();
        let mut errors = 0;
        for product in steam {
            match steam_id(product) {
                Some(id) => {
                    if let Some(map) = product_map.as_mut() {
                        map.insert(product.product_id.clone(), format!("steam:{id}"));
                    }
                    if seen.insert(id) {
                        objects.push(Object::from_steam(
                            id,
                            product.title.chars().take(1000).collect(),
                        ));
                    }
                }
                None => errors += 1,
            }
        }
        unmapped.insert("steam".into(), errors);
    }
    let by_id: HashMap<_, _> = products
        .iter()
        .map(|p| (p.product_id.as_str(), p))
        .collect();
    for (name, platform) in PLATFORMS.iter().filter(|(name, _)| enabled.contains(*name)) {
        let matches_account =
            |p: &Product| p.required_account.as_deref() == Some(&platform.account);
        let mut games = Vec::new();
        let mut matched = HashSet::new();
        for entry in platform.objects.iter().filter(|e| e.kind.is_none()) {
            let product = if let Some(pid) = entry.product_id.as_deref() {
                by_id.get(pid).copied().filter(|p| matches_account(p))
            } else if name == "hoyo" && entry.key == "hi3-global" {
                // No fixed UUID yet. Exclude all other regions and lookalike pages.
                let mut eligible = products
                    .iter()
                    .filter(|p| matches_account(p) && hi3_global(p));
                let first = eligible.next();
                if let Some(map) = product_map.as_mut() {
                    for p in first.into_iter().chain(eligible.clone()) {
                        map.insert(p.product_id.clone(), format!("{name}:{}", entry.key));
                    }
                }
                matched.extend(eligible.map(|p| p.product_id.as_str()));
                first
            } else {
                None
            };
            if let Some(product) = product {
                matched.insert(product.product_id.as_str());
                let game = entry.object(name, platform, &product.title, "");
                if let Some(map) = product_map.as_mut() {
                    map.insert(product.product_id.clone(), game.id.clone());
                }
                games.push(game);
            }
        }
        let count = products
            .iter()
            .filter(|p| matches_account(p) && !matched.contains(p.product_id.as_str()))
            .count();
        unmapped.insert(name.clone(), count as u64);
        if games.is_empty() {
            continue;
        }
        for link in platform.objects.iter().filter(|e| e.kind.is_some()) {
            let mut object = link.object(name, platform, "", &games[0].news_url);
            for game in &mut games {
                game.linked_objects.push(object.id.clone());
                object.related_games.push(game.id.clone());
            }
            objects.push(object);
        }
        objects.extend(games);
    }
    let mut catalog = Catalog {
        objects,
        unmapped,
        product_map,
    };
    if enabled.contains("public") {
        public_registry::extend(&mut catalog, &products, enabled, public_registry::entries());
    }
    catalog
}

#[cfg(test)]
pub fn test_products() -> Vec<Product> {
    PLATFORMS
        .values()
        .flat_map(|platform| {
            platform.objects.iter().filter_map(|entry| {
                Some(Product {
                    product_id: entry.product_id.clone()?,
                    title: entry.key.clone(),
                    required_account: Some(platform.account.clone()),
                    in_shop_url: None,
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod product_map_tests {
    use super::*;

    #[test]
    fn exact_product_map_includes_duplicate_steam_app_and_registered_games_only() {
        let product = |id: &str, account: &str, url: Option<&str>| Product {
            product_id: id.into(),
            title: "Synthetic title".into(),
            required_account: Some(account.into()),
            in_shop_url: url.map(str::to_owned),
        };
        let one = "00000000-0000-4000-8000-000000000001";
        let two = "00000000-0000-4000-8000-000000000002";
        let unknown = "00000000-0000-4000-8000-000000000003";
        let genshin = "b05acb00-93ab-4b6d-ab6c-792f72e43665";
        let enabled = ["steam".into(), "hoyo".into()].into_iter().collect();
        let products = vec![
            product(one, "Steam", Some("https://store.steampowered.com/app/123")),
            product(two, "Steam", Some("https://store.steampowered.com/app/123")),
            product(unknown, "Steam", Some("https://example.test/app/123")),
            product(genshin, "hoYoverse", None),
        ];
        let mapped = catalog(products.clone(), &enabled).product_map.unwrap();
        assert_eq!(mapped.get(one).map(String::as_str), Some("steam:123"));
        assert_eq!(mapped.get(two).map(String::as_str), Some("steam:123"));
        assert!(
            mapped
                .get(genshin)
                .is_some_and(|id| id.starts_with("hoyo:"))
        );
        assert!(!mapped.contains_key(unknown));
        let mut duplicate = products;
        duplicate.push(product(
            one,
            "Steam",
            Some("https://store.steampowered.com/app/456"),
        ));
        assert!(catalog(duplicate, &enabled).product_map.is_none());
    }
}
