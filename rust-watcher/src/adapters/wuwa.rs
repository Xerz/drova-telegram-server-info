//! WuWa Global Windows package and launcher are independent sources.
use super::fields::version_hash;
use crate::metadata::{Metadata, Observation, Result};
use serde_json::Value;

const WUWA_BASE: &str = "https://prod-alicdn-gamestarter.kurogame.com/launcher";
const WUWA_KEY: &str = "50004_obOHXFrFanqsaIEOmuKroCcbZkQRBC7c";

#[derive(Clone, Copy)]
pub(super) enum Target {
    Game,
    Launcher,
}

impl Target {
    pub(super) async fn observe(self, client: &mut Metadata) -> Result<Observation> {
        let url = match self {
            Self::Game => format!("{WUWA_BASE}/game/G153/{WUWA_KEY}/index.json"),
            Self::Launcher => format!("{WUWA_BASE}/launcher/{WUWA_KEY}/G153/index.json"),
        };
        self.decode(&client.json(&url, &[]).await?)
    }

    fn decode(self, data: &Value) -> Result<Observation> {
        match self {
            Self::Game => {
                let config = &data["default"]["config"];
                version_hash(&config["version"], &config["indexFileMd5"])
            }
            Self::Launcher => {
                let resource = &data["default"]["resource"];
                version_hash(&resource["version"], &resource["md5"])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn published_fields_do_not_fall_back_to_preload_or_the_other_target() {
        let config = json!({"version":"3.7.1","indexFileMd5":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                            "url":"https://ignored.invalid/download"});
        let resource = json!({"version":"3.0.1.0","md5":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"});
        let later = json!({"version":"4.0.0","indexFileMd5":"cccccccccccccccccccccccccccccccc"});
        let payload = json!({"default":{"config":config,"resource":resource},
                             "preload":{"config":later}});
        let game = Target::Game.decode(&payload).unwrap();
        let launcher = Target::Launcher.decode(&payload).unwrap();
        assert_eq!(game.fingerprint, "3.7.1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert_eq!(
            launcher.fingerprint,
            "3.0.1.0:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        );
        assert!(
            Target::Game
                .decode(&json!({"preload":{"config":later}}))
                .is_err()
        );
        assert!(
            Target::Launcher
                .decode(&json!({"default":{"config":config}}))
                .is_err()
        );
    }
}
