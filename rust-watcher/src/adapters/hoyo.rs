//! HoYoPlay branch diagnostics: safe version projection, without package access.
use super::fields::text;
use crate::metadata::{Metadata, Result};
use serde_json::Value;

#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq)]
pub struct BranchTags {
    pub main: String,
    pub preload: Option<String>,
}

pub const BRANCHES_URL: &str =
    "https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api/getGameBranches";
pub const LAUNCHER: &str = "VYTpXlbWo8";

pub async fn branches(client: &mut Metadata) -> Result<Value> {
    client
        .json(BRANCHES_URL, &[("launcher_id", LAUNCHER)])
        .await
}

// Preserve the production selector and its ambiguity handling exactly.
pub fn unique_entry<'a>(data: &'a Value, game: &str) -> Result<&'a Value> {
    if data["retcode"] != 0 {
        return Err("upstream_error");
    }
    let entries = data["data"]["game_branches"]
        .as_array()
        .ok_or("invalid_metadata")?;
    let mut candidate = None;
    for entry in entries {
        if text(&entry["game"]["id"])? == game && candidate.replace(entry).is_some() {
            return Err("branch_missing");
        }
    }
    candidate.ok_or("branch_missing")
}

fn safe_tag(value: &Value) -> Result<String> {
    let v = text(value)?;
    if v.len() <= 40
        && (2..=6).contains(&v.split('.').count())
        && v.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        Ok(v.into())
    } else {
        Err("invalid_version")
    }
}

// This projection is for the diagnostic only; tags never replace the production build ID.
#[allow(dead_code)]
pub fn branch_tags(data: &Value, game: &str) -> Result<BranchTags> {
    let entry = unique_entry(data, game)?;
    let main = safe_tag(&entry["main"]["tag"])?;
    let preload = match &entry["pre_download"]["tag"] {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        v => Some(safe_tag(v)?),
    };
    Ok(BranchTags { main, preload })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        let data: Value = serde_json::from_str(include_str!(
            "../../../specs/v2/fixtures/platforms/metadata.json"
        ))
        .unwrap();
        data["hoyo_branches"].clone()
    }

    #[test]
    fn separate_main_and_preload_and_never_promote_preload() {
        let mut data = fixture();
        let game = "gopR6Cufr3";
        assert_eq!(
            branch_tags(&data, game),
            Ok(BranchTags {
                main: "7.0.0".into(),
                preload: Some("8.0.0".into())
            })
        );
        let entry = &mut data["data"]["game_branches"][0];
        entry["main"]["tag"] = json!("8.0.0");
        entry["pre_download"] = Value::Null;
        assert_eq!(
            branch_tags(&data, game),
            Ok(BranchTags {
                main: "8.0.0".into(),
                preload: None
            })
        );
        data["data"]["game_branches"][0]["main"] = Value::Null;
        data["data"]["game_branches"][0]["pre_download"] = json!({"tag":"9.0.0"});
        assert!(branch_tags(&data, game).is_err());
    }

    #[test]
    fn rejects_unknown_duplicate_and_nonversion_values() {
        let mut data = fixture();
        assert!(branch_tags(&data, "wrong-region").is_err());
        data["data"]["game_branches"][0]["main"]["tag"] = json!("https://example.invalid/path");
        assert!(branch_tags(&data, "gopR6Cufr3").is_err());
        let again = fixture()["data"]["game_branches"][0].clone();
        data["data"]["game_branches"] = json!([again, again]);
        assert!(branch_tags(&data, "gopR6Cufr3").is_err());
    }
}
