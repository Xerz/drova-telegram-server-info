"""Validate a pair of immutable image IDs and the complete untagged Docker save archive."""

from __future__ import annotations

import gzip
import hashlib
import io
import json
import re
import stat
import subprocess
import tarfile
import tempfile
import zipfile
import zlib
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Self

MAX_ZIP_BYTES = 350 * 1024**2
MAX_TAR_BYTES = 1 << 30
MAX_LAYERS_BYTES = 2 << 30
MAX_JSON = 2 << 20
CHUNK = 1 << 20
ID = re.compile(r"sha256:[0-9a-f]{64}")
REVISION = "org.opencontainers.image.revision"
EXECUTABLES = {"bot": "drova-telegram-rust", "watcher": "/usr/local/bin/steam-watcher-rust"}
OCI = "application/vnd.oci.image."
DOCKER = "application/vnd.docker."
MANIFEST = {OCI + "manifest.v1+json", DOCKER + "distribution.manifest.v2+json"}
CONFIG = {OCI + "config.v1+json", DOCKER + "container.image.v1+json"}
LAYER = {OCI + "layer.v1.tar", DOCKER + "image.rootfs.diff.tar"}
GZIP_LAYER = {OCI + "layer.v1.tar+gzip", DOCKER + "image.rootfs.diff.tar.gzip"}
BLOB = re.compile(r"blobs/sha256/([0-9a-f]{64})")
CLASSIC = re.compile(r"([0-9a-f]{64})/layer\.tar")
Image = tuple[str, tuple[str, ...]]  # config path, ordered layer paths


def _check(condition: bool, reason: str) -> None:
    if not condition:
        raise ValueError(f"release archive rejected: {reason}")


def _creation_metadata(item: dict[str, Any]) -> bool:
    values = item.get("annotations", {})
    return isinstance(values, dict) and all(
        key in {"org.opencontainers.image.created", "buildkit/createdat"}
        and isinstance(value, str)
        and re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]{8,18}(?:Z|[+-][0-9:]{5})", value)
        for key, value in values.items()
    )


def _unique(items: list[tuple[str, Any]]) -> dict[str, Any]:
    obj = dict(items)
    # Docker decodes struct field names case-insensitively.
    _check(len(items) == len({key.casefold() for key in obj}), "duplicate JSON key")
    return obj


def _json(raw: bytes) -> Any:
    return json.loads(raw.decode("utf-8"), object_pairs_hook=_unique)


class _ZipReader(io.BufferedReader):
    """Bound even the central directory, before ZipFile builds its list of items."""

    def read(self, size: int | None = -1) -> bytes:
        limit = CHUNK * 2
        if size is None or size < 0:
            data = super().read(limit + 1)
            _check(len(data) <= limit, "oversized ZIP directory")
            return data
        _check(size <= limit, "oversized ZIP read")
        return super().read(size)


def _unpack(archive: Path, target: Path) -> dict[str, str]:
    meta = archive.lstat()
    _check(stat.S_ISREG(meta.st_mode) and meta.st_size <= MAX_ZIP_BYTES, "ZIP size or type")
    with _ZipReader(io.FileIO(archive, "rb")) as raw_zip, zipfile.ZipFile(raw_zip) as source:
        expected = {"bot.iid", "watcher.iid", "pair.tar"}
        entries = source.infolist()
        _check(len(entries) == 3 and set(source.namelist()) == expected, "ZIP members")
        _check(min(entry.header_offset for entry in entries) == 0, "unexpected ZIP prefix")
        for entry in entries:
            _check(
                entry.orig_filename == entry.filename
                and stat.S_IFMT(entry.external_attr >> 16) in (0, stat.S_IFREG)
                and entry.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                and not (entry.flag_bits & 1),
                "ZIP entry type",
            )
            limit = MAX_TAR_BYTES if entry.filename == "pair.tar" else 72
            _check(0 < entry.file_size <= limit, "ZIP entry size")
        ids = {}
        for role in EXECUTABLES:
            raw = source.read(role + ".iid").decode("ascii").removesuffix("\n")
            _check(bool(ID.fullmatch(raw)), "invalid image ID")
            ids[role] = raw
        _check(ids["bot"] != ids["watcher"], "roles require distinct images")
        total = 0
        with source.open("pair.tar") as src, target.open("xb") as out:
            while chunk := src.read(CHUNK):
                total += len(chunk)
                _check(total <= MAX_TAR_BYTES, "tar too large")
                out.write(chunk)
        _check(total == source.getinfo("pair.tar").file_size, "truncated tar")
        return ids


class _Header(tarfile.TarInfo):
    @classmethod
    def frombuf(cls, buf: bytes, encoding: str, errors: str) -> Self:
        info = super().frombuf(buf, encoding, errors)
        # Reject extensions, paths and links before tarfile can expand them.
        _check(info.type in (tarfile.DIRTYPE, tarfile.REGTYPE, tarfile.AREGTYPE), "tar type")
        _check(not info.linkname and 0 <= info.size <= MAX_TAR_BYTES, "tar entry")
        return info


class _Pair:
    def __init__(self, tar: tarfile.TarFile):
        self.tar = tar
        self.files: dict[str, tarfile.TarInfo] = {}
        self.used: set[str] = set()
        self.layers: dict[str, tuple[str, bool]] = {}
        self.remaining = MAX_LAYERS_BYTES
        self.compatibility: dict[str, dict[str, Any]] = {}
        self.omit: set[str] = set()
        self.repaired_index: bytes | None = None
        names: set[str] = set()
        for item in tar:
            name = item.name
            _check(len(names) < 1024 and name not in names, "too many or repeated tar members")
            names.add(name)
            if item.isdir():
                _check(
                    item.size == 0 and bool(re.fullmatch(r"blobs(?:/sha256)?|[a-f0-9]{64}", name)),
                    "unexpected directory",
                )
            else:
                self.files[name] = item
        tar.fileobj.seek(tar.offset)
        tail = tar.fileobj.read(CHUNK + 1)
        _check(1024 <= len(tail) <= CHUNK and not any(tail), "unexpected tar trailer")

    def raw(self, name: str) -> bytes:
        entry = self.files[name]
        _check(entry.size <= MAX_JSON, "oversized metadata")
        source = self.tar.extractfile(entry)
        assert source is not None
        with source:
            data = source.read()
        if match := BLOB.fullmatch(name):
            _check(hashlib.sha256(data).hexdigest() == match[1], "blob digest")
        self.used.add(name)
        return data

    def layer(self, name: str) -> tuple[str, bool]:
        if name in self.layers:
            return self.layers[name]
        blob = BLOB.fullmatch(name)
        classic = CLASSIC.fullmatch(name)
        _check(bool(blob or classic), "layer path")
        source = self.tar.extractfile(self.files[name])
        assert source is not None
        digest = hashlib.sha256()
        with source:
            compressed = source.read(2) == b"\x1f\x8b"
            source.seek(0)
            if blob and compressed:
                encoded = hashlib.sha256()
                while encoded_chunk := source.read(CHUNK):
                    encoded.update(encoded_chunk)
                _check(encoded.hexdigest() == blob[1], "layer digest")
                source.seek(0)
            stream = gzip.GzipFile(fileobj=source, mode="rb") if compressed else source
            with stream:
                while chunk := stream.read(CHUNK):
                    self.remaining -= len(chunk)
                    _check(self.remaining >= 0, "expanded layer limit")
                    digest.update(chunk)
            if blob and not compressed:
                _check(digest.hexdigest() == blob[1], "layer digest")
        if classic:
            prefix = classic[1]
            if prefix + "/json" in self.files:
                _check(_json(self.raw(prefix + "/json")).get("id") == prefix, "legacy layer ID")
            if prefix + "/VERSION" in self.files:
                _check(self.raw(prefix + "/VERSION").strip() == b"1.0", "legacy layer version")
        self.used.add(name)
        self.layers[name] = ("sha256:" + digest.hexdigest(), compressed)
        return self.layers[name]

    def descriptor(self, desc: dict[str, Any], kinds: set[str]) -> str:
        _check(
            set(desc) <= {"digest", "mediaType", "size", "platform", "annotations"}
            and _creation_metadata(desc)
            and desc["mediaType"] in kinds
            and bool(ID.fullmatch(desc["digest"])),
            "image descriptor",
        )
        if "platform" in desc:
            platform = desc["platform"]
            _check((platform["os"], platform["architecture"]) == ("linux", "amd64"), "platform")
        path = f"blobs/sha256/{desc['digest'][7:]}"
        _check(type(desc["size"]) is int and self.files[path].size == desc["size"], "blob length")
        return path

    def moby(self, index: dict[str, Any], classic: set[Image]) -> None:
        # Moby's untagged two-image save can emit only one index entry. Its second
        # complete manifest and the v1 layer history still exist as hashed blobs.
        refs = {p for cfg, paths in classic for p in (cfg, *paths)}
        descriptors = index["manifests"]
        refs.update(self.descriptor(d, MANIFEST) for d in descriptors)
        extras = self.files.keys() - self.used - refs
        _check(len(extras) <= 1 + sum(len(paths) for _, paths in classic), "extra blobs")
        for path in extras:
            match = BLOB.fullmatch(path)
            if not match:
                raise ValueError("unexpected archive object")
            data = self.raw(path)
            record = _json(data)
            if "schemaVersion" in record:
                _check(len(descriptors) == 1, "unexpected manifest")
                descriptors.append(
                    {
                        "mediaType": record["mediaType"],
                        "digest": "sha256:" + match[1],
                        "size": len(data),
                    }
                )
                self.repaired_index = json.dumps(index, separators=(",", ":")).encode()
            else:
                key = record["id"]
                _check(
                    set(record)
                    <= {
                        "id",
                        "parent",
                        "created",
                        "container_config",
                        "config",
                        "architecture",
                        "os",
                        "author",
                        "comment",
                        "docker_version",
                    }
                    and bool(re.fullmatch(r"[a-f0-9]{64}", key))
                    and key not in self.compatibility
                    and record["os"] == "linux"
                    and isinstance(record["container_config"], dict),
                    "invalid v1 layer",
                )
                self.compatibility[key] = record
                self.omit.add(path)
        _check(self.repaired_index is None or bool(self.compatibility), "incomplete index")

    def check_history(self, lengths: dict[str, int], head: str) -> None:
        if not self.compatibility:
            return
        visited: set[str] = set()
        roles: set[str] = set()
        for key, record in self.compatibility.items():
            if "config" not in record:
                continue
            matches = [r for r in lengths if _config_matches(record["config"], r, head)]
            _check(
                len(matches) == 1 and matches[0] not in roles and record["architecture"] == "amd64",
                "invalid v1 config",
            )
            role = matches[0]
            roles.add(role)
            for _ in range(lengths[role]):
                visited.add(key)
                key = self.compatibility[key].get("parent", "")
            _check(not key, "invalid v1 parent")
        _check(roles == lengths.keys() and visited == self.compatibility.keys(), "orphan v1 record")

    def oci(self, classic: set[Image]) -> dict[Image, str]:
        layout = _json(self.raw("oci-layout"))
        _check(layout == {"imageLayoutVersion": "1.0.0"}, "OCI layout")
        index = _json(self.raw("index.json"))
        _check(
            set(index) <= {"schemaVersion", "mediaType", "manifests", "annotations"}
            and not index.get("annotations")
            and index["schemaVersion"] == 2
            and index.get("mediaType", OCI + "index.v1+json") == OCI + "index.v1+json"
            and isinstance(index["manifests"], list)
            and len(index["manifests"]) in (1, 2),
            "OCI index",
        )
        if classic:
            self.moby(index, classic)
        result = {}
        for desc in index["manifests"]:
            manifest = _json(self.raw(self.descriptor(desc, MANIFEST)))
            _check(
                set(manifest) <= {"schemaVersion", "mediaType", "config", "layers", "annotations"}
                and _creation_metadata(manifest)
                and manifest["schemaVersion"] == 2
                and manifest.get("mediaType", desc["mediaType"]) == desc["mediaType"],
                "OCI manifest",
            )
            cfg = self.descriptor(manifest["config"], CONFIG)
            paths = []
            for item in manifest["layers"]:
                path = self.descriptor(item, LAYER | GZIP_LAYER)
                _check(self.layer(path)[1] == (item["mediaType"] in GZIP_LAYER), "layer encoding")
                paths.append(path)
            result[(cfg, tuple(paths))] = desc["digest"]
        _check(len(result) == 2, "duplicate OCI image")
        return result

    def classic(self) -> set[Image]:
        records = _json(self.raw("manifest.json"))
        _check(isinstance(records, list) and len(records) == 2, "Docker manifest")
        result = set()
        for record in records:
            _check(
                set(record) <= {"Config", "RepoTags", "Layers", "LayerSources"}
                and record.get("RepoTags") in (None, [])
                and isinstance(record["Layers"], list),
                "Docker manifest entry",
            )
            paths = tuple(record["Layers"])
            for key, desc in (record.get("LayerSources") or {}).items():
                name = self.descriptor(desc, LAYER | GZIP_LAYER)
                _check(name in paths and self.layer(name)[0] == key, "layer source")
            result.add((record["Config"], paths))
        _check(len(result) == 2, "duplicate Docker image")
        return result

    def verify(self, ids: dict[str, str], head: str) -> None:
        if "repositories" in self.files:
            _check(_json(self.raw("repositories")) == {}, "named repositories")
        classic = self.classic() if "manifest.json" in self.files else set()
        oci = self.oci(classic) if "index.json" in self.files or "oci-layout" in self.files else {}
        images = classic or set(oci)
        _check(len(images) == 2 and (not oci or images == set(oci)), "inconsistent manifests")
        lengths = {}
        for cfg, paths in images:
            data = self.raw(cfg)
            digest = hashlib.sha256(data).hexdigest()
            _check(cfg in (digest + ".json", "blobs/sha256/" + digest), "config digest")
            matching = [
                r for r, iid in ids.items() if iid in ("sha256:" + digest, oci.get((cfg, paths)))
            ]
            _check(len(matching) == 1, "unexpected image")
            role = matching[0]
            lengths[role] = len(paths)
            doc = _json(data)
            _check(
                (doc["os"], doc["architecture"]) == ("linux", "amd64")
                and _config_matches(doc["config"], role, head),
                "image identity",
            )
            _check(
                bool(paths)
                and doc["rootfs"]["type"] == "layers"
                and doc["rootfs"]["diff_ids"] == [self.layer(p)[0] for p in paths],
                "image layer mismatch",
            )
        _check(
            lengths.keys() == EXECUTABLES.keys() and self.used == set(self.files),
            "unexpected content",
        )
        self.check_history(lengths, head)

    def copy(self, target: Path) -> None:
        # Construct plain regular headers from the allowlisted names. Never feed untrusted
        # input headers, alternate TAR streams or path extensions to Docker.
        with tarfile.open(target, mode="x:", format=tarfile.USTAR_FORMAT) as out:
            for name in sorted(self.used - self.omit):
                entry = self.files[name]
                info = tarfile.TarInfo(name)
                if name == "index.json" and self.repaired_index is not None:
                    info.size = len(self.repaired_index)
                    out.addfile(info, io.BytesIO(self.repaired_index))
                    continue
                info.size = entry.size
                source = self.tar.extractfile(entry)
                assert source is not None
                with source:
                    out.addfile(info, source)


@contextmanager
def _validated(archive: Path, head: str) -> Iterator[tuple[_Pair, dict[str, str], Path]]:
    _check(bool(re.fullmatch(r"[a-f0-9]{40}", head)), "invalid head SHA")
    with tempfile.TemporaryDirectory(prefix="drova-images-") as directory:
        root = Path(directory)
        try:
            path = root / "input.tar"
            ids = _unpack(archive, path)
            with tarfile.open(path, mode="r:", tarinfo=_Header) as tar:
                pair = _Pair(tar)
                pair.verify(ids, head)
                yield pair, ids, root
        except (
            OSError,
            EOFError,
            KeyError,
            TypeError,
            AttributeError,
            IndexError,
            ValueError,
            RecursionError,
            tarfile.TarError,
            zipfile.BadZipFile,
            zlib.error,
        ):
            raise ValueError("invalid or inconsistent release image archive") from None


def inspect_pair(archive: Path, head: str) -> dict[str, str]:
    """Validate identities and content without contacting Docker."""
    with _validated(archive, head) as (_, ids, _root):
        return ids


def _config_matches(config: dict[str, Any], role: str, head: str) -> bool:
    return (
        config.get("Entrypoint") == [EXECUTABLES[role]]
        and config.get("Labels", {}).get(REVISION) == head
    )


def _docker(config: Path, *args: str) -> str:
    try:
        proc = subprocess.run(
            [
                "docker",
                "--host",
                "unix:///var/run/docker.sock",
                "--config",
                str(config),
                "image",
                *args,
            ],
            env={"PATH": "/usr/bin:/bin:/usr/local/bin", "HOME": str(config)},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=300,
        )
    except (OSError, UnicodeError, subprocess.TimeoutExpired):
        raise RuntimeError("Docker image operation unavailable") from None
    if proc.returncode:
        raise RuntimeError(f"Docker image {args[0]} failed")
    return proc.stdout


def import_pair(
    archive: Path, head: str, *, expected: dict[str, str] | None = None
) -> dict[str, str]:
    """Revalidate the archive, optionally bind signed IDs, load and verify the actual pair."""
    with _validated(archive, head) as (pair, ids, root):
        _check(expected is None or expected == ids, "image IDs changed since inspection")
        clean = root / "verified.tar"
        pair.copy(clean)
        config = root / "docker"
        config.mkdir()
        _docker(config, "load", "--input", str(clean))
        for role, iid in ids.items():
            raw = _docker(config, "inspect", iid)
            try:
                (actual,) = json.loads(raw, object_pairs_hook=_unique)
                ok = (
                    actual["Id"] == iid
                    and (actual["Os"], actual["Architecture"]) == ("linux", "amd64")
                    and _config_matches(actual["Config"], role, head)
                )
            except (ValueError, KeyError, TypeError, AttributeError):
                ok = False
            if not ok:
                raise RuntimeError("Docker returned unexpected image identity")
        return ids
