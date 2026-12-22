use maxminddb::{PathElement, Reader};
use std::net::IpAddr;
use std::path::Path;
use std::sync::OnceLock;

/// Read each database independently. Missing/corrupt files and records are normal
/// optional-enrichment failures; neither paths nor addresses are logged.
#[derive(Default)]
pub(crate) struct GeoIp {
    city: Option<Reader<Vec<u8>>>,
    asn: Option<Reader<Vec<u8>>>,
}

impl GeoIp {
    pub(crate) fn new(city: Option<&Path>, asn: Option<&Path>) -> Self {
        Self {
            city: city.and_then(|path| Reader::open_readfile(path).ok()),
            asn: asn.and_then(|path| Reader::open_readfile(path).ok()),
        }
    }

    pub(crate) fn configured() -> &'static Self {
        static GEO: OnceLock<GeoIp> = OnceLock::new();
        GEO.get_or_init(|| {
            Self::new(
                std::env::var_os("GEOLITE_CITY_DB")
                    .as_deref()
                    .map(Path::new),
                std::env::var_os("GEOLITE_ASN_DB").as_deref().map(Path::new),
            )
        })
    }

    pub(crate) fn coordinates(&self, address: IpAddr) -> Option<(f64, f64)> {
        use PathElement::Key;
        let result = self.city.as_ref()?.lookup(address).ok()?;
        let latitude = result
            .decode_path::<f64>(&[Key("location"), Key("latitude")])
            .ok()
            .flatten()?;
        let longitude = result
            .decode_path::<f64>(&[Key("location"), Key("longitude")])
            .ok()
            .flatten()?;
        if (-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude) {
            Some((latitude, longitude))
        } else {
            None
        }
    }

    pub(crate) fn names(&self, address: IpAddr) -> (Option<&str>, Option<&str>) {
        use PathElement::Key;
        let city = self.city.as_ref().and_then(|db| {
            let city = db.lookup(address).ok()?;
            ["ru", "en"].into_iter().find_map(|lang| {
                city.decode_path::<&str>(&[Key("city"), Key("names"), Key(lang)])
                    .ok()
                    .flatten()
                    .filter(|name| !name.trim().is_empty())
            })
        });
        let asn = self.asn.as_ref().and_then(|db| {
            db.lookup(address)
                .ok()?
                .decode_path::<&str>(&[Key("autonomous_system_organization")])
                .ok()
                .flatten()
                .filter(|name| !name.trim().is_empty())
        });
        (city, asn)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{fs, path::PathBuf, process::Command};

    pub(crate) fn fixture(directory: &Path) -> (PathBuf, PathBuf) {
        let project = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let output = Command::new("python3")
            .arg(project.join("scripts/geoip_fixtures.py"))
            .arg(directory)
            .output()
            .expect("Python 3 is required for the synthetic MMDB fixture");
        assert!(output.status.success());
        let paths: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let city = PathBuf::from(paths["GEOLITE_CITY_DB"].as_str().unwrap());
        let asn = PathBuf::from(paths["GEOLITE_ASN_DB"].as_str().unwrap());
        (city, asn)
    }

    #[test]
    fn synthetic_city_and_asn_are_independent() {
        let temp = tempfile::tempdir().unwrap();
        let (city, asn) = fixture(&temp.path().join("geo"));
        let (city, asn) = (city.as_path(), asn.as_path());
        let full = GeoIp::new(Some(city), Some(asn));
        for address in ["192.0.2.1", "2001:db8::1"] {
            assert_eq!(
                full.names(address.parse().unwrap()),
                (Some("Тестоград"), Some("Пример <Сеть>"))
            );
        }
        assert_eq!(
            full.names("198.51.100.30".parse().unwrap()),
            (Some("Testburg"), Some("Test & Network"))
        );
        assert_eq!(full.names("192.0.2.2".parse().unwrap()), (None, None));
        let corrupt = temp.path().join("corrupt");
        fs::write(&corrupt, b"not MMDB").unwrap();
        assert_eq!(
            GeoIp::new(Some(&corrupt), Some(asn)).names("192.0.2.1".parse().unwrap()),
            (None, Some("Пример <Сеть>"))
        );
        assert_eq!(
            GeoIp::new(Some(city), Some(&corrupt)).names("192.0.2.1".parse().unwrap()),
            (Some("Тестоград"), None)
        );
        assert_eq!(
            GeoIp::new(None, Some(asn)).names("203.0.113.20".parse().unwrap()),
            (None, Some("Example Network"))
        );
    }
}
