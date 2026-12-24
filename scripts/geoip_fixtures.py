"""Generate tiny offline MMDB fixtures. Only the standard library is required."""

import argparse
import json
import struct
from ipaddress import ip_address
from pathlib import Path


def _header(type_id: int, size: int) -> bytes:
    # MMDB v2 uses 5 size bits. The longest fixture field fits one extension byte.
    control = ((type_id if type_id <= 7 else 0) << 5) | min(size, 29)
    extended_type = bytes([type_id - 7]) if type_id > 7 else b""
    extended_size = bytes([size - 29]) if size >= 29 else b""
    return bytes([control]) + extended_type + extended_size


def _text(value: str) -> bytes:
    body = value.encode("utf-8")
    return _header(2, len(body)) + body


def _uint(number: int, width: int) -> bytes:
    kind = {2: 5, 4: 6, 8: 9}[width]
    return _header(kind, width) + number.to_bytes(width, "big")


def _map(**fields: bytes) -> bytes:
    return _header(7, len(fields)) + b"".join(_text(k) + v for k, v in fields.items())


def _city(en: str, ru: str | None = None) -> bytes:
    names = {"en": _text(en)}
    if ru:
        names["ru"] = _text(ru)
    return _map(
        city=_map(names=_map(**names)),
        location=_map(latitude=_header(3, 8) + struct.pack(">d", 0.0),
                      longitude=_header(3, 8) + struct.pack(">d", 1.0)),
    )


def _asn(organization: str) -> bytes:
    return _map(
        autonomous_system_number=_uint(64496, 4),
        autonomous_system_organization=_text(organization),
    )


def _database(kind: str, records: dict[str, bytes]) -> bytes:
    # An IPv6 tree also supports IPv4 lookups under the first 96 zero bits.
    # A branch stores a child node index, the empty sentinel, or a data pointer.
    leaves = {f"{int(ip_address(addr)):0128b}": value for addr, value in records.items()}
    nodes: dict[str, int] = {}
    for address in leaves:
        for length in range(128):
            nodes.setdefault(address[:length], len(nodes))
    tree = bytearray()
    data = bytearray(16)  # search-tree/data separator
    for prefix in nodes:
        for bit in "01":
            child = prefix + bit
            pointer = nodes.get(child, len(nodes))
            if child in leaves:
                pointer += len(data)
                data.extend(leaves[child])
            tree.extend(pointer.to_bytes(3, "big"))

    metadata = _map(
        binary_format_major_version=_uint(2, 2),
        binary_format_minor_version=_uint(0, 2),
        build_epoch=_uint(1_700_000_000, 8),
        database_type=_text(f"GeoLite2-{kind}"),
        description=_map(en=_text(f"Synthetic {kind} fixture")),
        ip_version=_uint(6, 2),
        languages=_header(11, 2) + _text("en") + _text("ru"),
        node_count=_uint(len(nodes), 4),
        record_size=_uint(24, 2),
    )
    return bytes(tree + data) + b"\xab\xcd\xefMaxMind.com" + metadata


def write_fixtures(directory: Path) -> dict[str, str]:
    """Create both test files in a new directory and return their environment mapping."""
    directory.mkdir(mode=0o700)
    directory = directory.resolve()
    city = _city("Test City", "Тестоград")
    provider = _asn("Пример <Сеть>")
    databases = {
        "City": {
            "198.51.100.30": _city("Testburg"),
            "203.0.113.10": _city("City Only"),
            "192.0.2.1": city,
            "2001:db8::1": city,
        },
        "ASN": {
            "198.51.100.30": _asn("Test & Network"),
            "203.0.113.20": _asn("Example Network"),
            "192.0.2.1": provider,
            "2001:db8::1": provider,
        },
    }
    paths = {}
    for kind, records in databases.items():
        path = directory / f"GeoLite2-{kind}.mmdb"
        with path.open("xb") as file:
            file.write(_database(kind, records))
        paths[f"GEOLITE_{kind.upper()}_DB"] = str(path)
    return paths


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="fresh directory in a temporary workspace")
    args = parser.parse_args()
    try:
        paths = write_fixtures(args.directory)
    except OSError as error:
        parser.error(f"Cannot create synthetic fixtures: {error.strerror}")
    print(json.dumps(paths))


if __name__ == "__main__":
    main()
