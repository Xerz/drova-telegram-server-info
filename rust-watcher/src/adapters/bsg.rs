//! BSG Launcher distribution metadata only.
use super::fields::version_hash;
use crate::metadata::{MAX_BYTES, Metadata, Observation, Result, decode_zlib};
use serde_json::Value;

const INVALID: &str = "invalid_metadata";

pub(super) async fn observe(client: &mut Metadata) -> Result<Observation> {
    let body = client
        .get(
            "https://launcher.escapefromtarkov.ru/launcher/GetLauncherDistrib",
            &[("launcherVersion", "15.0.0.4607"), ("provider", "bsg")],
        )
        .await?;
    decode(&body)
}

pub(super) fn decode(body: &[u8]) -> Result<Observation> {
    if body.len() > MAX_BYTES {
        return Err("response_too_large");
    }
    // Some BSG servers wrap the JSON in zlib without Content-Encoding.
    let inflated;
    let body = if body.trim_ascii_start().starts_with(b"{") {
        body
    } else {
        inflated = decode_zlib(body)?;
        &inflated
    };
    let data: Value = serde_json::from_slice(body).map_err(|_| INVALID)?;
    if data["err"] != 0 {
        return Err("upstream_error");
    }
    version_hash(&data["data"]["Version"], &data["data"]["hash"])
}
