//! Shared public JSON fields for adapters and stand-alone probes.
use crate::metadata::{Observation, Result};
use serde_json::Value;

const INVALID: &str = "invalid_metadata";

pub(super) fn checked_text(s: &str) -> Result<&str> {
    if s.trim().is_empty() || s.chars().count() > 100 || s.bytes().any(|b| b < 32) {
        return Err(INVALID);
    }
    Ok(s)
}

pub(super) fn text(value: &Value) -> Result<&str> {
    checked_text(value.as_str().ok_or(INVALID)?)
}

pub(super) fn checksum(raw: &str) -> Result<String> {
    if !(16..=64).contains(&raw.len()) || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid_checksum");
    }
    Ok(raw.to_ascii_lowercase())
}

pub(super) fn version_hash(version: &Value, hash: &Value) -> Result<Observation> {
    let version = text(version)?;
    Ok(Observation {
        fingerprint: format!("{version}:{}", checksum(text(hash)?)?),
        version: version.into(),
    })
}
