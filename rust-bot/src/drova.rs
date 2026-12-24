use crate::release::Effects;
use crate::store::{Credential, Profile, Store};
use anyhow::{Context, Result, bail};
use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::future::Future;
use tokio::time::Instant;
use url::Url;

#[derive(Clone, Deserialize)]
pub struct Session {
    pub uuid: String,
    pub server_id: String,
    pub created_on: i64,
    pub finished_on: Option<i64>,
    pub product_id: Option<String>,
    pub client_id: Option<String>,
    pub merchant_id: Option<String>,
    pub creator_ip: Option<String>,
    pub billing_type: Option<String>,
    pub status: Option<String>,
    pub score_text: Option<String>,
    #[serde(default, deserialize_with = "valid_score")]
    pub score: Option<u32>,
}
fn valid_score<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    Ok(Value::deserialize(d)?
        .as_u64()
        .filter(|n| (1..=5).contains(n))
        .map(|n| n as u32))
}

#[derive(Clone, Deserialize)]
pub struct Station {
    pub uuid: String,
    pub name: String,
    #[serde(default, alias = "state")]
    pub status: String,
    pub published: Option<bool>,
    pub allow_desktop: Option<bool>,
    pub disable_updates: Option<bool>,
    pub city_name: Option<String>,
    #[serde(default, deserialize_with = "optional_coordinate")]
    pub latitude: Option<f64>,
    #[serde(default, deserialize_with = "optional_coordinate")]
    pub longitude: Option<f64>,
    #[serde(default)]
    pub groups_list: Vec<String>,
}
fn optional_coordinate<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Ok(Value::deserialize(d)?.as_f64().filter(|v| v.is_finite()))
}
#[derive(Deserialize)]
pub struct Account {
    pub uuid: String,
}

pub fn sessions(value: Value) -> Result<Vec<Session>> {
    if value.is_array() {
        return Ok(serde_json::from_value(value)?);
    }
    let payload = value.get("sessions").context("missing sessions")?;
    Ok(serde_json::from_value(payload.clone())?)
}
pub fn id(value: &str) -> Result<&str> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        bail!("invalid Drova identifier")
    }
    Ok(value)
}
#[derive(Debug)]
pub struct Rejected(pub StatusCode);
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Drova HTTP {}", self.0)
    }
}
impl std::error::Error for Rejected {}

#[derive(Debug)]
enum RenewalFailure {
    Unconfirmed,
    Denied,
}

impl std::fmt::Display for RenewalFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unconfirmed => "Drova renewal unconfirmed",
            Self::Denied => "Drova renewal denied",
        })
    }
}
impl std::error::Error for RenewalFailure {}

pub fn needs_token(error: &anyhow::Error) -> bool {
    error.is::<RenewalFailure>()
        || error
            .downcast_ref::<Rejected>()
            .is_some_and(|e| matches!(e.0, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN))
}

pub struct Drova<'a> {
    base: &'a Url,
    http: &'a Client,
    pub token: String,
    effects: Effects,
    credential: Option<Credential<'a>>,
    auth_blocked: Option<StatusCode>,
}
impl<'a> Drova<'a> {
    // A user-supplied /token is provisional until the account is verified.
    pub fn new(base: &'a Url, http: &'a Client, token: &str, effects: Effects) -> Self {
        Self {
            base,
            http,
            token: token.to_owned(),
            effects,
            credential: None,
            auth_blocked: None,
        }
    }

    pub fn bind(mut self, store: &'a Store, chat: i64, profile: &Profile) -> Result<Self> {
        anyhow::ensure!(
            profile.token.as_ref() == Some(&self.token),
            "credential mismatch"
        );
        self.credential = Some(store.credential(chat, profile)?);
        Ok(self)
    }

    async fn transmit(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
        auth: bool,
    ) -> Result<reqwest::Response> {
        self.effects.check()?;
        let url = self.base.join(path).context("invalid Drova request path")?;
        if url.origin() != self.base.origin() {
            bail!("unsafe Drova request URL")
        }
        let mut req = self.http.request(method, url).query(query);
        if auth {
            req = req.header("X-Auth-Token", &self.token);
        }
        if let Some(body) = body {
            req = req.json(body);
        }
        req.send()
            .await
            .map_err(|_| anyhow::anyhow!("Drova unavailable"))
    }
    async fn decode(response: reqwest::Response) -> Result<Value> {
        if !response.status().is_success() {
            return Err(Rejected(response.status()).into());
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|_| anyhow::anyhow!("Drova body unavailable"))?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid Drova response"))
    }
    // A lost rotation response affects this credential only. Persist a guard
    // before contacting Drova so another poll or restart cannot repeat the POST.
    async fn renew(&mut self) -> Result<()> {
        self.effects.check()?;
        self.auth_blocked = Some(StatusCode::UNAUTHORIZED);
        if let Some(binding) = &mut self.credential {
            binding.pause(&self.token)?;
        }
        let response = self
            .transmit(
                Method::POST,
                "/token-verifier/renewProxyToken",
                &[],
                Some(&json!({"proxy_token":self.token})),
                false,
            )
            .await;
        let response = response.context(RenewalFailure::Unconfirmed)?;
        match response.status() {
            StatusCode::TOO_MANY_REQUESTS => {
                // A definite rate limit permits a later, independent attempt.
                if let Some(binding) = &mut self.credential {
                    binding.replace(&self.token)?;
                }
                self.auth_blocked = Some(StatusCode::TOO_MANY_REQUESTS);
                return Err(Rejected(StatusCode::TOO_MANY_REQUESTS).into());
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                if let Some(binding) = &mut self.credential {
                    binding.revoke()?;
                }
                return Err(Rejected(response.status()).into());
            }
            _ => {}
        }
        let body = Self::decode(response)
            .await
            .context(RenewalFailure::Unconfirmed)?;
        // Drova also returns HTTP 200 on a rejected renewal. Never use the
        // free-form message or let a conflicting token override the verdict.
        match body.get("verificationStatus") {
            None => {} // Legacy token-only response.
            Some(status) if status == "success" => {}
            Some(status) if status == "failed" => {
                if let Some(binding) = &mut self.credential {
                    binding.revoke()?;
                }
                return Err(RenewalFailure::Denied.into());
            }
            Some(_) => return Err(RenewalFailure::Unconfirmed.into()),
        }
        let next = body["proxyToken"]
            .as_str()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()))
            .context(RenewalFailure::Unconfirmed)?;
        if let Some(binding) = &mut self.credential {
            binding.replace(next)?;
        }
        self.token = next.to_owned();
        self.auth_blocked = None;
        Ok(())
    }

    pub async fn read(&mut self, path: &str, query: &[(&str, &str)], auth: bool) -> Result<Value> {
        self.read_with_deadline(path, query, auth, None).await
    }

    pub async fn read_until(
        &mut self,
        path: &str,
        query: &[(&str, &str)],
        deadline: Instant,
    ) -> Result<Value> {
        self.read_with_deadline(path, query, true, Some(deadline))
            .await
    }

    // Deadline only cancels GETs, their bodies, and retry delays, never a renewal.
    async fn before_deadline<T>(
        deadline: Option<Instant>,
        future: impl Future<Output = T>,
    ) -> Result<T> {
        if let Some(deadline) = deadline {
            if Instant::now() >= deadline {
                bail!("Drova read deadline exceeded");
            }
            tokio::time::timeout_at(deadline, future)
                .await
                .context("Drova read deadline exceeded")
        } else {
            Ok(future.await)
        }
    }

    async fn read_with_deadline(
        &mut self,
        path: &str,
        query: &[(&str, &str)],
        auth: bool,
        deadline: Option<Instant>,
    ) -> Result<Value> {
        if auth && let Some(status) = self.auth_blocked {
            return Err(Rejected(status).into());
        }
        for attempt in 0..3 {
            let response = Self::before_deadline(
                deadline,
                self.transmit(Method::GET, path, query, None, auth),
            )
            .await?;
            match response {
                Ok(r) if r.status() == StatusCode::UNAUTHORIZED && auth => {
                    drop(r);
                    if deadline.is_some_and(|d| Instant::now() >= d) {
                        bail!("Drova read deadline exceeded");
                    }
                    // Once admitted, the bound renewal must finish its ambiguity accounting
                    // and persist the replacement even when the read deadline expires.
                    self.renew().await?;
                    // Never re-enter the transport retry loop after renewal.
                    let retry = Self::before_deadline(
                        deadline,
                        self.transmit(Method::GET, path, query, None, true),
                    )
                    .await??;
                    if retry.status() == StatusCode::UNAUTHORIZED {
                        self.auth_blocked = Some(StatusCode::UNAUTHORIZED);
                        if let Some(binding) = &mut self.credential {
                            binding.revoke()?;
                        }
                    }
                    return Self::before_deadline(deadline, Self::decode(retry)).await?;
                }
                Ok(r)
                    if (r.status().is_server_error()
                        || r.status() == StatusCode::TOO_MANY_REQUESTS)
                        && attempt < 2 => {}
                Err(_) if attempt < 2 => {}
                other => return Self::before_deadline(deadline, Self::decode(other?)).await?,
            }
            Self::before_deadline(
                deadline,
                tokio::time::sleep(std::time::Duration::from_millis(250 << attempt)),
            )
            .await?;
        }
        bail!("Drova retry limit exceeded")
    }
    pub async fn write_once(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value> {
        if let Some(status) = self.auth_blocked {
            return Err(Rejected(status).into());
        }
        // Promocode issuance is a GET. All business writes keep the global guard.
        let result = match self.transmit(method, path, &[], body, true).await {
            Ok(response) => Self::decode(response).await,
            Err(error) => Err(error),
        };
        if let Err(error) = &result
            && !error
                .downcast_ref::<Rejected>()
                .is_some_and(|e| e.0.is_client_error() && e.0 != StatusCode::REQUEST_TIMEOUT)
        {
            self.effects.ambiguous();
        }
        result
    }
    pub async fn account(&mut self) -> Result<Account> {
        let a: Account =
            serde_json::from_value(self.read("/accounting/myaccount", &[], true).await?)
                .context("invalid account shape")?;
        id(&a.uuid)?;
        Ok(a)
    }
    pub async fn stations(&mut self, owner: &str) -> Result<Vec<Station>> {
        let mut stations: Vec<Station> = serde_json::from_value(
            self.read("/server-manager/servers", &[("user_id", owner)], true)
                .await?,
        )
        .context("invalid station list")?;
        stations.retain(|s| id(&s.uuid).is_ok());
        stations.sort_by(|x, y| {
            x.name
                .to_lowercase()
                .cmp(&y.name.to_lowercase())
                .then_with(|| x.uuid.cmp(&y.uuid))
        });
        Ok(stations)
    }
    pub async fn session_page(
        &mut self,
        owner: &str,
        station: Option<&str>,
        limit: u32,
    ) -> Result<Vec<Session>> {
        let scope = station.map_or(("merchant_id", owner), |id| ("server_id", id));
        let limit = limit.to_string();
        let mut rows = sessions(
            self.read(
                "/session-manager/sessions",
                &[scope, ("limit", &limit)],
                true,
            )
            .await?,
        )?;
        rows.sort_by(|a, b| b.created_on.cmp(&a.created_on));
        Ok(rows)
    }
}

pub fn product_id(value: &Value) -> Option<&str> {
    value["productId"]
        .as_str()
        .or(value["product_id"].as_str())
        .or(value["uuid"].as_str())
        .or(value["product"]["uuid"].as_str())
}

impl Drova<'_> {
    pub async fn session_page_unlimited(
        &mut self,
        owner: &str,
        station: Option<&str>,
    ) -> Result<Vec<Session>> {
        let scope = station.map_or(("merchant_id", owner), |id| ("server_id", id));
        let mut rows = sessions(
            self.read("/session-manager/sessions", &[scope], true)
                .await?,
        )?;
        rows.sort_by(|a, b| b.created_on.cmp(&a.created_on));
        Ok(rows)
    }
}
