"""Contract for offline MMDB files used by cross-language renderer tests."""

import json
import subprocess
import sys
from pathlib import Path

import maxminddb
import pytest

from drova_bot.geoip import GeoLiteResolver
from scripts.geoip_fixtures import write_fixtures


def test_geoip_fixture_cli_is_reproducible(tmp_path: Path) -> None:
    script = Path(__file__).resolve().parents[1] / "scripts" / "geoip_fixtures.py"
    cli = [sys.executable, "-I", "-S", str(script), "cli-geo"]
    run = subprocess.run(cli, cwd=tmp_path, check=True, capture_output=True, timeout=5)
    paths = json.loads(run.stdout)
    assert paths == {
        "GEOLITE_CITY_DB": str(tmp_path / "cli-geo" / "GeoLite2-City.mmdb"),
        "GEOLITE_ASN_DB": str(tmp_path / "cli-geo" / "GeoLite2-ASN.mmdb"),
    }
    second = write_fixtures(tmp_path / "api-geo")
    for key, path in paths.items():
        assert Path(path).read_bytes() == Path(second[key]).read_bytes()
        assert 0 < Path(path).stat().st_size < 4096
    with pytest.raises(FileExistsError):
        write_fixtures(tmp_path / "api-geo")
    prior = Path(paths["GEOLITE_CITY_DB"])
    prior.write_bytes(b"synthetic sentinel")
    assert subprocess.run(cli, cwd=tmp_path, capture_output=True, timeout=5).returncode != 0
    assert prior.read_bytes() == b"synthetic sentinel"


@pytest.mark.parametrize("mode", [maxminddb.MODE_AUTO, maxminddb.MODE_MEMORY])
def test_geoip_fixture_real_mmdb_lookup(tmp_path: Path, mode: int) -> None:
    paths = write_fixtures(tmp_path / "geo")
    with (
        maxminddb.open_database(paths["GEOLITE_CITY_DB"], mode=mode) as city,
        maxminddb.open_database(paths["GEOLITE_ASN_DB"], mode=mode) as asn,
    ):
        assert city.metadata().database_type == "GeoLite2-City"
        assert asn.metadata().database_type == "GeoLite2-ASN"
        for addr in ("192.0.2.1", "2001:db8::1"):
            assert city.get(addr) == {
                "city": {"names": {"en": "Test City", "ru": "Тестоград"}},
                "location": {"latitude": 0.0, "longitude": 1.0},
            }
            assert asn.get(addr) == {
                "autonomous_system_number": 64496,
                "autonomous_system_organization": "Пример <Сеть>",
            }
        for addr in ("192.0.2.2", "2001:db8::2", "198.51.100.29", "203.0.113.21"):
            assert city.get(addr) is asn.get(addr) is None


def test_synthetic_databases_match_renderer_inputs(tmp_path: Path) -> None:
    paths = write_fixtures(tmp_path / "geo")
    reader = GeoLiteResolver(
        city_db_path=paths["GEOLITE_CITY_DB"], asn_db_path=paths["GEOLITE_ASN_DB"]
    )
    try:
        cases = {
            "198.51.100.30": ("Testburg", "Test & Network"),
            "203.0.113.20": (None, "Example Network"),
            "203.0.113.10": ("City Only", None),
            "192.0.2.1": ("Тестоград", "Пример <Сеть>"),
        }
        for address, expected in cases.items():
            value = reader.lookup_ip(address)
            assert value is not None
            assert (value.city, value.provider) == expected
            assert (value.latitude, value.longitude) == (
                (0.0, 1.0) if expected[0] is not None else (None, None)
            )
        assert reader.lookup_ip("192.0.2.2") is None
    finally:
        reader.close()
