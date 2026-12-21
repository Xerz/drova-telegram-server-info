//! Shared transport for metadata only. The cache lasts one provider poll.
use crate::epic::Auth;
use flate2::{Decompress, FlushDecompress, Status, read::MultiGzDecoder};
use reqwest::{Client, RequestBuilder, StatusCode, Url, header};
use serde_json::Value;
use std::{collections::HashMap, io::Read, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

pub const MAX_BYTES: usize = 2 * 1024 * 1024;
pub type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, PartialEq, Eq)]
pub struct Observation {
    pub fingerprint: String,
    pub version: String,
}

const INVALID: &str = "invalid_metadata";

pub(crate) fn checked_text(s: &str) -> Result<&str> {
    if s.trim().is_empty() || s.chars().count() > 100 || s.bytes().any(|b| b < 32) {
        return Err(INVALID);
    }
    Ok(s)
}

pub(crate) fn text(value: &Value) -> Result<&str> {
    checked_text(value.as_str().ok_or(INVALID)?)
}

pub(crate) fn checksum(raw: &str) -> Result<String> {
    if !(16..=64).contains(&raw.len()) || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid_checksum");
    }
    Ok(raw.to_ascii_lowercase())
}

pub(crate) fn version_hash(version: &Value, hash: &Value) -> Result<Observation> {
    let version = text(version)?;
    Ok(Observation {
        fingerprint: format!("{version}:{}", checksum(text(hash)?)?),
        version: version.into(),
    })
}

pub struct Metadata {
    pub(crate) http: Client,
    pub(crate) auth: Auth,
    limiter: Arc<Semaphore>,
    cache: HashMap<Url, Vec<u8>>,
    #[cfg(test)]
    test_base: Option<Url>,
}

impl Metadata {
    pub fn new(
        http: Client,
        limiter: Arc<Semaphore>,
        client_id: String,
        client_secret: String,
    ) -> Self {
        Self {
            http,
            auth: Auth::new(client_id, client_secret),
            limiter,
            cache: HashMap::new(),
            #[cfg(test)]
            test_base: None,
        }
    }

    pub fn clear(&mut self) {
        self.cache.clear();
    }

    pub async fn get(&mut self, url: &str, params: &[(&str, &str)]) -> Result<Vec<u8>> {
        let mut url = self.endpoint(url)?;
        if !params.is_empty() {
            url.query_pairs_mut().extend_pairs(params.iter().copied());
        }
        if let Some(body) = self.cache.get(&url) {
            return Ok(body.clone());
        }
        let body = self
            .download(self.http.get(url.clone()), |_| "upstream_unavailable")
            .await?;
        self.cache.insert(url, body.clone());
        Ok(body)
    }

    pub async fn json(&mut self, url: &str, params: &[(&str, &str)]) -> Result<Value> {
        serde_json::from_slice(&self.get(url, params).await?).map_err(|_| "invalid_json")
    }

    // Keep credentials, response bodies and URLs out of error reports.
    pub(crate) async fn download(
        &self,
        request: RequestBuilder,
        status_error: fn(StatusCode) -> &'static str,
    ) -> Result<Vec<u8>> {
        let _permit = self
            .limiter
            .acquire()
            .await
            .map_err(|_| "upstream_unavailable")?;
        let mut response = request
            .header(header::ACCEPT_ENCODING, "identity")
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|_| "upstream_unavailable")?;
        if response.status() != StatusCode::OK {
            return Err(status_error(response.status()));
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_BYTES as u64)
        {
            return Err("response_too_large");
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "upstream_unavailable")? {
            if chunk.len() > MAX_BYTES - body.len() {
                return Err("response_too_large");
            }
            body.extend_from_slice(&chunk);
        }
        // Some launchers ignore Accept-Encoding. Bound both wire and inflated bytes.
        let Some(encoding) = response.headers().get(header::CONTENT_ENCODING) else {
            return Ok(body);
        };
        match encoding.as_bytes().to_ascii_lowercase().as_slice() {
            b"identity" => Ok(body),
            // Some HTTP servers send raw DEFLATE without its zlib wrapper.
            b"deflate" => match decode_zlib(&body) {
                Err("invalid_compression") => inflate(&body, false),
                result => result,
            },
            b"gzip" => {
                let mut decoded = Vec::new();
                MultiGzDecoder::new(body.as_slice())
                    .take(MAX_BYTES as u64 + 1)
                    .read_to_end(&mut decoded)
                    .map_err(|_| "invalid_compression")?;
                if decoded.len() > MAX_BYTES {
                    return Err("response_too_large");
                }
                Ok(decoded)
            }
            _ => Err("invalid_compression"),
        }
    }

    pub(crate) fn endpoint(&self, url: &str) -> Result<Url> {
        let url = Url::parse(url).map_err(|_| "upstream_unavailable")?;
        #[cfg(test)]
        {
            // Test builds cannot contact the real endpoints, even if a fixture is missing.
            let mut base = self.test_base.clone().ok_or("upstream_unavailable")?;
            let host = url.host_str().ok_or("upstream_unavailable")?;
            base.set_path(&format!("/{host}{}", url.path()));
            base.set_query(url.query());
            Ok(base)
        }
        #[cfg(not(test))]
        Ok(url)
    }

    #[cfg(test)]
    pub fn for_test(base: &str) -> Self {
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        Self::new(
            http,
            Arc::new(Semaphore::new(4)),
            "fixture".into(),
            "key".into(),
        )
        .with_test_base(base)
    }

    #[cfg(test)]
    pub fn with_test_base(mut self, base: &str) -> Self {
        let base = Url::parse(base).unwrap();
        assert_eq!(base.scheme(), "http");
        assert_eq!(base.host_str(), Some("127.0.0.1"));
        self.test_base = Some(base);
        self
    }
}

// Require the zlib stream to actually end, even if truncated input yielded valid JSON.
pub(crate) fn decode_zlib(body: &[u8]) -> Result<Vec<u8>> {
    inflate(body, true)
}

fn inflate(body: &[u8], zlib_header: bool) -> Result<Vec<u8>> {
    let mut decoded = Vec::with_capacity(MAX_BYTES + 1);
    let status = Decompress::new(zlib_header)
        .decompress_vec(body, &mut decoded, FlushDecompress::Finish)
        .map_err(|_| "invalid_compression")?;
    if decoded.len() > MAX_BYTES {
        return Err("response_too_large");
    }
    if status != Status::StreamEnd {
        return Err("invalid_compression");
    }
    Ok(decoded)
}

#[cfg(test)]
pub(crate) async fn serve_test(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        http::{HeaderMap, StatusCode, Uri},
        response::Redirect,
        routing::get,
    };
    use flate2::{
        Compression,
        write::{DeflateEncoder, GzEncoder, ZlibEncoder},
    };
    use std::{
        io::Write,
        sync::atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test]
    async fn get_caches_only_success_per_url_and_cycle() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let base = serve_test(Router::new().route(
            "/example.invalid/versions",
            get(move |headers: HeaderMap, uri: Uri| {
                let number = counter.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert!(!headers.contains_key("authorization"));
                    assert_eq!(headers["accept-encoding"], "identity");
                    if number == 0 {
                        (StatusCode::SERVICE_UNAVAILABLE, "private".to_owned())
                    } else {
                        (StatusCode::OK, uri.query().unwrap().to_string())
                    }
                }
            }),
        ))
        .await;
        let mut metadata = Metadata::for_test(&base);
        let url = "https://example.invalid/versions";
        let a = &[("label", "a & b")];
        assert_eq!(
            metadata.get(url, a).await.unwrap_err(),
            "upstream_unavailable"
        );
        for _ in 0..2 {
            assert_eq!(metadata.get(url, a).await.unwrap(), b"label=a+%26+b");
        }
        assert_eq!(
            metadata.get(url, &[("label", "b")]).await.unwrap(),
            b"label=b"
        );
        metadata.clear();
        metadata.get(url, a).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn closed_shared_limit_blocks_public_and_epic_requests() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let base = serve_test(Router::new().fallback(move || async move {
            counter.fetch_add(1, Ordering::SeqCst);
            "{}"
        }))
        .await;
        let mut metadata = Metadata::for_test(&base);
        metadata.limiter.close();
        assert_eq!(
            metadata
                .get("https://example.invalid/versions", &[])
                .await
                .unwrap_err(),
            "upstream_unavailable"
        );
        assert_eq!(
            metadata.epic().await.unwrap_err(),
            "epic_upstream_unavailable"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn bounds_decoded_responses_and_does_not_follow_redirects() {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(&vec![b'a'; MAX_BYTES + 1]).unwrap();
        let oversized = gzip.finish().unwrap();
        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::fast());
        zlib.write_all(b"{}").unwrap();
        let valid = zlib.finish().unwrap();
        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::fast());
        deflate.write_all(b"{}").unwrap();
        let raw = deflate.finish().unwrap();
        let base = serve_test(
            Router::new()
                .route(
                    "/example.invalid/large",
                    get(|| async { vec![0u8; MAX_BYTES + 1] }),
                )
                .route(
                    "/example.invalid/gzip",
                    get(|| async move { ([("content-encoding", "gzip")], oversized) }),
                )
                .route(
                    "/example.invalid/raw",
                    get(|| async move { ([("content-encoding", "deflate")], raw) }),
                )
                .route(
                    "/example.invalid/ok",
                    get(|| async move { ([("content-encoding", "deflate")], valid) }),
                )
                .route(
                    "/example.invalid/redirect",
                    get(|| async { Redirect::temporary("/example.invalid/ok") }),
                ),
        )
        .await;
        let mut metadata = Metadata::for_test(&base);
        for path in ["large", "gzip"] {
            assert_eq!(
                metadata
                    .get(&format!("https://example.invalid/{path}"), &[])
                    .await
                    .unwrap_err(),
                "response_too_large"
            );
        }
        assert_eq!(
            metadata
                .get("https://example.invalid/redirect", &[])
                .await
                .unwrap_err(),
            "upstream_unavailable"
        );
        for path in ["ok", "raw"] {
            assert_eq!(
                metadata
                    .json(&format!("https://example.invalid/{path}"), &[])
                    .await
                    .unwrap(),
                serde_json::json!({})
            );
        }
    }
}
