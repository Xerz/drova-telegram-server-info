//! Fortnite Windows/Live. Only the two fixed endpoints receive credentials.
use crate::metadata::{Metadata, Observation, Result};
use reqwest::{RequestBuilder, StatusCode};
use serde_json::Value;
use std::time::{Duration, Instant};

const TOKEN: &str =
    "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/token";
const ASSET: &str = concat!(
    "https://launcher-public-service-prod06.ol.epicgames.com/launcher/api/public/assets/v2/",
    "platform/Windows/namespace/fn/catalogItem/4fe75bbc5a674f4f9b356b5c90567da5/",
    "app/Fortnite/label/Live"
);
const INVALID_AUTH: &str = "epic_invalid_auth";
const INVALID_METADATA: &str = "epic_invalid_metadata";

pub(crate) struct Auth {
    client_id: String,
    client_secret: String,
    token: String,
    expires: Option<Instant>,
}

impl Auth {
    pub(crate) fn new(client_id: String, client_secret: String) -> Self {
        Self {
            client_id,
            client_secret,
            token: String::new(),
            expires: None,
        }
    }
}

impl Metadata {
    async fn epic_request(&self, request: RequestBuilder) -> Result<Value> {
        let body = self
            .download(request, |status| match status {
                StatusCode::UNAUTHORIZED => "epic_unauthorized",
                StatusCode::FORBIDDEN => "epic_forbidden",
                StatusCode::TOO_MANY_REQUESTS => "epic_rate_limited",
                _ => "epic_upstream_unavailable",
            })
            .await
            .map_err(|error| match error {
                "upstream_unavailable" | "invalid_compression" => "epic_upstream_unavailable",
                other => other,
            })?;
        serde_json::from_slice(&body).map_err(|_| "epic_invalid_json")
    }

    async fn authorize(&mut self) -> Result<()> {
        if self.auth.client_id.is_empty() || self.auth.client_secret.is_empty() {
            return Err("epic_credentials_missing");
        }
        let started = Instant::now();
        if self.auth.expires.is_some_and(|expires| started < expires) {
            return Ok(());
        }
        self.auth.token.clear();
        let request = self
            .http
            .post(self.endpoint(TOKEN)?)
            .basic_auth(&self.auth.client_id, Some(&self.auth.client_secret))
            .form(&[("grant_type", "client_credentials"), ("token_type", "eg1")]);
        let data = self.epic_request(request).await?;
        let token = data["access_token"].as_str().ok_or(INVALID_AUTH)?;
        let lifetime = data["expires_in"].as_f64().ok_or(INVALID_AUTH)?;
        if token.is_empty()
            || token.len() > 16384
            || !token.bytes().all(|c| c.is_ascii_graphic())
            || lifetime <= 60.0
        {
            return Err(INVALID_AUTH);
        }
        let lifetime = Duration::try_from_secs_f64(lifetime - 60.0).map_err(|_| INVALID_AUTH)?;
        self.auth.expires = Some(started.checked_add(lifetime).ok_or(INVALID_AUTH)?);
        self.auth.token = token.to_owned();
        Ok(())
    }

    pub async fn epic(&mut self) -> Result<Observation> {
        // Only a 401 from the asset endpoint can trigger a single refresh.
        let mut retried = false;
        loop {
            self.authorize().await?;
            let request = self
                .http
                .get(self.endpoint(ASSET)?)
                .bearer_auth(&self.auth.token);
            match self.epic_request(request).await {
                Err("epic_unauthorized") => {
                    self.auth.expires = None;
                    self.auth.token.clear();
                    if retried {
                        return Err("epic_unauthorized");
                    }
                    retried = true;
                }
                Err(error) => return Err(error),
                Ok(data) => return observation(&data),
            }
        }
    }
}

fn observation(data: &Value) -> Result<Observation> {
    let elements = data["elements"].as_array().ok_or(INVALID_METADATA)?;
    if !elements.iter().all(Value::is_object) {
        return Err(INVALID_METADATA);
    }
    let mut matches = elements
        .iter()
        .filter(|item| item["appName"] == "Fortnite" && item["labelName"] == "Live-Windows");
    let item = matches.next().ok_or("epic_target_missing")?;
    if matches.next().is_some() {
        return Err("epic_target_missing");
    }
    if item["isPreloaded"].as_bool() != Some(false) {
        return Err("epic_publication_unconfirmed");
    }
    let version = item["buildVersion"].as_str().ok_or(INVALID_METADATA)?;
    let hash = item["hash"].as_str().ok_or(INVALID_METADATA)?;
    if version.is_empty()
        || version.chars().count() > 100
        || version.chars().any(|c| c < ' ')
        || hash.len() != 40
        || !hash.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(INVALID_METADATA);
    }
    Ok(Observation {
        fingerprint: format!("{version}:{}", hash.to_ascii_lowercase()),
        version: version.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{MAX_BYTES, serve_test};
    use axum::{
        Router,
        http::{HeaderMap, Method, StatusCode, Uri},
    };
    use serde_json::json;
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    const FIXTURE: &str = include_str!("../../specs/v2/fixtures/platforms/epic.json");

    #[test]
    fn only_a_single_published_live_windows_build_counts() {
        let mut data: Value = serde_json::from_str(FIXTURE).unwrap();
        let initial = observation(&data).unwrap();
        assert_eq!(
            initial.fingerprint,
            format!(
                "{}:a7fefb939953fdaf91f546655a33e1233705cb85",
                initial.version
            )
        );
        let original = data["elements"][0].clone();
        data["elements"][0]["manifests"] = json!([]);
        assert_eq!(observation(&data).unwrap(), initial);
        data["elements"][0]["hash"] = json!("B".repeat(40));
        let changed = observation(&data).unwrap();
        assert_eq!(changed.version, initial.version);
        assert_ne!(changed.fingerprint, initial.fingerprint);
        for (field, invalid) in [
            ("appName", json!("Other")),
            ("labelName", json!("Preload-Windows")),
            ("hash", json!("not-a-hash")),
            ("buildVersion", json!("")),
            ("isPreloaded", json!(true)),
            ("isPreloaded", json!("false")),
            ("isPreloaded", Value::Null),
        ] {
            data["elements"][0] = original.clone();
            data["elements"][0][field] = invalid;
            assert!(observation(&data).is_err());
        }
        data["elements"][0]
            .as_object_mut()
            .unwrap()
            .remove("isPreloaded");
        assert_eq!(
            observation(&data).unwrap_err(),
            "epic_publication_unconfirmed"
        );
        assert!(observation(&json!({"elements":[original,original]})).is_err());
        assert!(observation(&json!({"elements":[original,null]})).is_err());
        assert!(observation(&json!({})).is_err());
    }

    #[test]
    fn published_game_isolated_from_editor_and_preload() {
        // Synthetic mixed response: shared display version is not a shared
        // artifact. Neither an editor patch nor a future game preload alerts.
        let game = json!({
            "appName": "Fortnite",
            "labelName": "Live-Windows",
            "buildVersion": "++Fortnite+Release-1.0-CL-100-Windows",
            "hash": "a".repeat(40),
            "isPreloaded": false,
        });
        let mut editor = game.clone();
        editor["appName"] = json!("Fortnite_Studio");
        editor["hash"] = json!("b".repeat(40));
        let mut preload = game.clone();
        preload["labelName"] = json!("Preload-Windows");
        preload["isPreloaded"] = json!(true);
        preload["buildVersion"] = json!("++Fortnite+Release-1.1-CL-200-Windows");
        preload["hash"] = json!("c".repeat(40));
        let initial = observation(&json!({"elements": [game.clone()]})).unwrap();
        assert_eq!(
            observation(&json!({"elements": [editor.clone(), game.clone(), preload.clone()]}))
                .unwrap(),
            initial
        );
        editor["hash"] = json!("d".repeat(40));
        preload["hash"] = json!("e".repeat(40));
        assert_eq!(
            observation(&json!({"elements": [preload.clone(), editor.clone(), game.clone()]}))
                .unwrap(),
            initial
        );
        assert_eq!(
            observation(&json!({"elements": [editor.clone()]})).unwrap_err(),
            "epic_target_missing"
        );
        assert_eq!(
            observation(&json!({"elements": [preload.clone()]})).unwrap_err(),
            "epic_target_missing"
        );
        assert_eq!(
            observation(&json!({"elements": [editor.clone(), preload.clone()]})).unwrap_err(),
            "epic_target_missing"
        );
        preload["labelName"] = json!("Live-Windows");
        assert_eq!(
            observation(&json!({"elements": [preload.clone()]})).unwrap_err(),
            "epic_publication_unconfirmed"
        );
        assert_eq!(
            observation(&json!({"elements": [game.clone(), preload]})).unwrap_err(),
            "epic_target_missing"
        );
        let mut changed_game = game;
        changed_game["hash"] = json!("f".repeat(40));
        let changed = observation(&json!({"elements": [editor, changed_game]})).unwrap();
        assert_eq!(changed.version, initial.version);
        assert_ne!(changed.fingerprint, initial.fingerprint);
        assert_eq!(
            changed.fingerprint,
            format!("{}:{}", initial.version, "f".repeat(40))
        );
    }

    type Reply = (u16, &'static str, String);
    type Queue = Arc<Mutex<VecDeque<Reply>>>;

    fn auth(value: &str) -> Reply {
        (
            200,
            "Basic Zml4dHVyZTprZXk=",
            json!({"access_token":value,"expires_in":3600}).to_string(),
        )
    }

    async fn mock(replies: Vec<Reply>) -> (Metadata, Queue) {
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        let expected = queue.clone();
        let handler = move |method: Method, uri: Uri, headers: HeaderMap, body: String| {
            let (status, authorization, reply) = expected
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected request");
            async move {
                assert_eq!(headers["authorization"], authorization);
                assert!(uri.query().is_none());
                if authorization.starts_with("Basic ") {
                    assert_eq!(method, Method::POST);
                    assert_eq!(
                        uri.path(),
                        "/account-public-service-prod03.ol.epicgames.com/account/api/oauth/token"
                    );
                    assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
                    assert_eq!(body, "grant_type=client_credentials&token_type=eg1");
                } else {
                    assert_eq!(method, Method::GET);
                    let path = concat!(
                        "/launcher-public-service-prod06.ol.epicgames.com/launcher/api/public/assets/v2/",
                        "platform/Windows/namespace/fn/catalogItem/4fe75bbc5a674f4f9b356b5c90567da5/",
                        "app/Fortnite/label/Live"
                    );
                    assert_eq!(uri.path(), path);
                    assert!(body.is_empty());
                }
                (StatusCode::from_u16(status).unwrap(), reply)
            }
        };
        let base = serve_test(Router::new().fallback(handler)).await;
        (Metadata::for_test(&base), queue)
    }

    #[tokio::test]
    async fn caches_token_until_refresh_deadline_but_never_caches_metadata() {
        let (mut client, queue) = mock(vec![
            auth("a"),
            (200, "Bearer a", FIXTURE.into()),
            (401, "Bearer a", "private".into()),
            auth("b"),
            (200, "Bearer b", FIXTURE.into()),
            auth("c"),
            (200, "Bearer c", FIXTURE.into()),
        ])
        .await;
        let started = Instant::now();
        let first = client.epic().await.unwrap();
        let refresh_at = client.auth.expires.unwrap();
        let refresh_after = Duration::from_secs(3600 - 60);
        assert!(refresh_at >= started + refresh_after);
        assert!(refresh_at <= Instant::now() + refresh_after);
        client.clear();
        assert_eq!(client.epic().await.unwrap(), first);
        client.auth.expires = Some(Instant::now());
        assert_eq!(client.epic().await.unwrap(), first);
        assert!(queue.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn rollback_and_recovery_after_invalid_metadata() {
        let mut changed: Value = serde_json::from_str(FIXTURE).unwrap();
        changed["elements"][0]["hash"] = json!("c".repeat(40));
        let (mut client, queue) = mock(vec![
            auth("a"),
            (200, "Bearer a", FIXTURE.into()),
            (200, "Bearer a", changed.to_string()),
            (200, "Bearer a", FIXTURE.into()),
            (200, "Bearer a", "{}".into()),
            (200, "Bearer a", FIXTURE.into()),
        ])
        .await;
        let first = client.epic().await.unwrap();
        let changed = client.epic().await.unwrap();
        assert_eq!(changed.version, first.version);
        assert_ne!(changed.fingerprint, first.fingerprint);
        assert_eq!(client.epic().await.unwrap(), first);
        assert_eq!(client.epic().await.unwrap_err(), "epic_invalid_metadata");
        assert_eq!(client.epic().await.unwrap(), first);
        assert!(queue.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn only_metadata_401_retries_and_only_once() {
        for (status, code) in [
            (401, "epic_unauthorized"),
            (403, "epic_forbidden"),
            (429, "epic_rate_limited"),
            (500, "epic_upstream_unavailable"),
        ] {
            let mut replies = vec![auth("a"), (status, "Bearer a", "private".into())];
            if status == 401 {
                replies.extend([auth("b"), (401, "Bearer b", "private".into())]);
            }
            let (mut client, queue) = mock(replies).await;
            assert_eq!(client.epic().await.unwrap_err(), code);
            assert!(queue.lock().unwrap().is_empty());
        }
        let (mut client, queue) = mock(vec![(401, auth("a").1, "private".into())]).await;
        assert_eq!(client.epic().await.unwrap_err(), "epic_unauthorized");
        assert!(queue.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn missing_credentials_invalid_oauth_and_limits_fail_closed() {
        let basic = auth("a").1;
        let (mut client, queue) = mock(vec![
            (200, basic, "{".into()),
            (
                200,
                basic,
                json!({"access_token":"a","expires_in":60}).to_string(),
            ),
            (
                200,
                basic,
                json!({"access_token":"x y","expires_in":3600}).to_string(),
            ),
            (
                200,
                basic,
                json!({"access_token":"a","expires_in":true}).to_string(),
            ),
            (200, basic, "x".repeat(MAX_BYTES + 1)),
            auth("a"),
            (200, "Bearer a", "x".repeat(MAX_BYTES + 1)),
            (200, "Bearer a", FIXTURE.into()),
        ])
        .await;
        let secret = std::mem::take(&mut client.auth.client_secret);
        assert_eq!(client.epic().await.unwrap_err(), "epic_credentials_missing");
        client.auth.client_secret = secret;
        for code in [
            "epic_invalid_json",
            "epic_invalid_auth",
            "epic_invalid_auth",
            "epic_invalid_auth",
            "response_too_large",
            "response_too_large",
        ] {
            assert_eq!(client.epic().await.unwrap_err(), code);
        }
        client.epic().await.unwrap();
        assert!(queue.lock().unwrap().is_empty());
    }
}
