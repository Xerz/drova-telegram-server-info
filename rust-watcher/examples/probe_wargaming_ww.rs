//! Manual anonymous WGC worldwide Windows retail probe. Never called by CI.
#![allow(dead_code)]

#[path = "../src/epic.rs"]
mod epic;
#[path = "../src/metadata.rs"]
mod metadata;
#[path = "../src/adapters/wargaming_ww.rs"]
mod wargaming_ww;

use std::{process::ExitCode, sync::Arc};
use tokio::sync::Semaphore;
use wargaming_ww::Target;

#[tokio::main]
async fn main() -> ExitCode {
    let args = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string().ok())
        .collect::<Option<Vec<_>>>();
    let Some(options) = args.as_deref().and_then(options) else {
        eprintln!(
            "Usage: cargo run --locked --example probe_wargaming_ww -- --live [--configured-proxy] [--diagnose]"
        );
        return ExitCode::from(2);
    };
    let mut builder = probe_builder().https_only(true);
    let mode = if options.configured_proxy {
        // Match the worker's priority but accept only an anonymous HTTP(S) proxy.
        // Never log its address, parse errors, credentials, or environment contents.
        let configured = ["HTTPS_PROXY", "HTTP_PROXY"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.trim().is_empty());
        let Some(proxy) = configured.as_deref().and_then(anonymous_proxy) else {
            eprintln!("configured_proxy_unavailable");
            return ExitCode::FAILURE;
        };
        builder = builder.proxy(proxy);
        "configured"
    } else {
        "direct"
    };
    let Ok(http) = builder.build() else {
        eprintln!("http_client_unavailable");
        return ExitCode::FAILURE;
    };
    if options.diagnose {
        let mut complete = true;
        for target in [Target::Warships, Target::Warplanes] {
            let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let receipt = transport_receipt(
                &http,
                "https://wgus-eu.wargaming.net/api/v1/metadata/",
                &[
                    ("guid", target.guid()),
                    ("chain_id", "f00"),
                    ("protocol_version", "7.10"),
                ],
            )
            .await;
            println!(
                "{at} {} transport={mode} {}",
                target.guid(),
                receipt.label()
            );
            complete &= receipt == TransportReceipt::Complete;
        }
        // Diagnostic success is only a complete wire read, not an Observation.
        return if complete {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let mut metadata = metadata::Metadata::new(
        http,
        Arc::new(Semaphore::new(1)),
        String::new(),
        String::new(),
    );
    let mut succeeded = true;
    for target in [Target::Warships, Target::Warplanes] {
        let mut observations = Vec::new();
        for sample in 1..=2 {
            metadata.clear();
            let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            match target.observe(&mut metadata).await {
                Ok(obs) => {
                    println!(
                        "{at} {} game/ww transport={mode} sample={sample} version={} fingerprint={}",
                        target.guid(),
                        obs.version,
                        obs.fingerprint
                    );
                    observations.push(obs);
                }
                Err(code) => {
                    eprintln!(
                        "{at} {} game/ww transport={mode} sample={sample} error={code}",
                        target.guid()
                    );
                    succeeded = false;
                }
            }
        }
        if let [first, second] = observations.as_slice()
            && first != second
        {
            eprintln!("{} game/ww error=observations_disagree", target.guid());
            succeeded = false;
        }
    }
    if succeeded {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[derive(Debug, PartialEq, Eq)]
enum TransportReceipt {
    RequestFailed,
    Http(u16),
    BodyFailed,
    TooLarge,
    Complete,
}

#[derive(Debug, PartialEq, Eq)]
struct ProbeOptions {
    configured_proxy: bool,
    diagnose: bool,
}

fn options(args: &[String]) -> Option<ProbeOptions> {
    let (mut live, mut configured_proxy, mut diagnose) = (false, false, false);
    for arg in args {
        let flag = match arg.as_str() {
            "--live" => &mut live,
            "--configured-proxy" => &mut configured_proxy,
            "--diagnose" => &mut diagnose,
            _ => return None,
        };
        if *flag {
            return None;
        }
        *flag = true;
    }
    live.then_some(ProbeOptions {
        configured_proxy,
        diagnose,
    })
}

fn probe_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("DrovaUpdateWatcher/2")
        .redirect(reqwest::redirect::Policy::none())
}

fn anonymous_proxy(raw: &str) -> Option<reqwest::Proxy> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    reqwest::Proxy::all(url.as_str()).ok()
}

impl TransportReceipt {
    fn label(&self) -> String {
        match self {
            Self::RequestFailed => "request_failed".into(),
            Self::Http(status) => format!("http_status={status}"),
            Self::BodyFailed => "body_read_failed".into(),
            Self::TooLarge => "response_too_large".into(),
            Self::Complete => "complete_wire_body".into(),
        }
    }
}

// Probe-only receipt of one fixed metadata request. No bytes escape this
// function: the existing observation path still runs the shared decoder.
async fn transport_receipt(
    http: &reqwest::Client,
    url: &str,
    params: &[(&str, &str)],
) -> TransportReceipt {
    let Ok(mut response) = http
        .get(url)
        .query(params)
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .await
    else {
        return TransportReceipt::RequestFailed;
    };
    if response.status() != reqwest::StatusCode::OK {
        return TransportReceipt::Http(response.status().as_u16());
    }
    let declared = response.content_length();
    if declared.is_some_and(|len| len > metadata::MAX_BYTES as u64) {
        return TransportReceipt::TooLarge;
    }
    let mut size = 0;
    loop {
        match response.chunk().await {
            Err(_) => return TransportReceipt::BodyFailed,
            Ok(None) => break,
            Ok(Some(chunk)) => {
                if chunk.len() > metadata::MAX_BYTES - size {
                    return TransportReceipt::TooLarge;
                }
                size += chunk.len();
            }
        }
    }
    if declared.is_some_and(|len| len != size as u64) {
        return TransportReceipt::BodyFailed;
    }
    TransportReceipt::Complete
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Duration,
    };

    // Raw HTTP lets the test deliberately send fewer bytes than Content-Length.
    // The local thread returns the header only to the fixture, never to output.
    fn local_response(response: &'static [u8]) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 8192);
                let mut byte = [0];
                assert_eq!(socket.read(&mut byte).unwrap(), 1);
                request.push(byte[0]);
            }
            socket.write_all(response).unwrap();
            socket.flush().unwrap();
            // The header has been sent, EOF on a short body must be a body error.
            std::thread::sleep(Duration::from_millis(50));
            String::from_utf8(request).unwrap()
        });
        (format!("http://{addr}/metadata"), worker)
    }

    fn local_client() -> reqwest::Client {
        probe_builder()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap()
    }

    async fn assert_receipt(response: &'static [u8], expected: TransportReceipt) {
        let (url, worker) = local_response(response);
        assert_eq!(
            transport_receipt(&local_client(), &url, &[("guid", "synthetic")]).await,
            expected
        );
        let request = worker.join().unwrap();
        assert!(request.starts_with("GET /metadata?guid=synthetic HTTP/1.1\r\n"));
        let headers = request.to_ascii_lowercase();
        assert!(headers.contains("\r\nuser-agent: drovaupdatewatcher/2\r\n"));
        assert!(headers.contains("\r\naccept-encoding: identity\r\n"));
        assert!(!headers.contains("\r\nauthorization:"));
        assert!(!headers.contains("\r\ncookie:"));
    }

    #[test]
    fn options_require_live_and_reject_unknown_or_duplicate_flags() {
        let parse = |s: &str| options(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(
            parse("--live"),
            Some(ProbeOptions {
                configured_proxy: false,
                diagnose: false
            })
        );
        assert_eq!(
            parse("--live --configured-proxy --diagnose"),
            Some(ProbeOptions {
                configured_proxy: true,
                diagnose: true
            })
        );
        assert_eq!(
            parse("--diagnose --live --configured-proxy"),
            Some(ProbeOptions {
                configured_proxy: true,
                diagnose: true
            })
        );
        for bad in [
            "",
            "--diagnose",
            "--configured-proxy",
            "--live --live",
            "--live --diagnose --diagnose",
            "--live --url evil",
        ] {
            assert_eq!(parse(bad), None);
        }
    }

    #[test]
    fn anonymous_proxy_rejects_credentials_and_payload_paths() {
        assert!(anonymous_proxy("http://127.0.0.1:8080").is_some());
        for bad in [
            "http://user:password@127.0.0.1:8080",
            "http://127.0.0.1:8080/path",
            "http://127.0.0.1:8080/?token=x",
            "socks5://127.0.0.1:8080",
        ] {
            assert!(anonymous_proxy(bad).is_none());
        }
    }

    #[tokio::test]
    async fn receipt_separates_http_failure_and_incomplete_body() {
        assert_receipt(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            TransportReceipt::Http(503),
        )
        .await;
        assert_receipt(
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nshort",
            TransportReceipt::BodyFailed,
        )
        .await;
    }

    #[tokio::test]
    async fn receipt_complete_wire_body_is_not_a_decoder_result() {
        assert_receipt(
            b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nnot xml",
            TransportReceipt::Complete,
        )
        .await;
        let base = metadata::serve_test(
            axum::Router::new().fallback(axum::routing::get(|| async { "not xml" })),
        )
        .await;
        assert_eq!(
            Target::Warships
                .observe(&mut metadata::Metadata::for_test(&base))
                .await,
            Err("invalid_xml")
        );
    }

    #[tokio::test]
    async fn receipt_rejects_redirect_and_oversize() {
        assert_receipt(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/never\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", TransportReceipt::Http(302)).await;
        assert_receipt(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2097153\r\nConnection: close\r\n\r\n",
            TransportReceipt::TooLarge,
        )
        .await;
    }

    #[tokio::test]
    async fn receipt_reports_refused_connection_without_url() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        assert_eq!(
            transport_receipt(&local_client(), &format!("http://{addr}/metadata"), &[]).await,
            TransportReceipt::RequestFailed
        );
    }
}
