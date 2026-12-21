"""Image intake tests use only in-memory fixtures and a stub Docker CLI."""

from __future__ import annotations

import gzip
import hashlib
import io
import json
import stat
import subprocess
import tarfile
import zipfile
from pathlib import Path
from typing import Any

import pytest

from scripts import rust_release_images as images

HEAD = "a" * 40
LABEL = "org.opencontainers.image.revision"
OCI = "application/vnd.oci.image."


def docker_entrypoint(role: str) -> str:
    dockerfile = Path(__file__).resolve().parents[1] / f"rust-{role}" / "Dockerfile"
    (entry,) = [
        line for line in dockerfile.read_text().splitlines() if line.startswith("ENTRYPOINT ")
    ]
    (name,) = json.loads(entry.removeprefix("ENTRYPOINT "))
    assert isinstance(name, str)
    return name


EXE = {role: docker_entrypoint(role) for role in ("bot", "watcher")}


def test_image_intake_matches_real_dockerfiles() -> None:
    assert images.EXECUTABLES == EXE


def packed(value: object) -> bytes:
    return json.dumps(value, separators=(",", ":")).encode()


def digest(value: bytes) -> str:
    return "sha256:" + hashlib.sha256(value).hexdigest()


def archive(files: list[tuple[str, bytes]], link: bool = False) -> bytes:
    result = io.BytesIO()
    with tarfile.open(fileobj=result, mode="w") as tar:
        for name, body in files:
            info = tarfile.TarInfo(name)
            info.size = len(body)
            tar.addfile(info, io.BytesIO(body))
        if link:
            info = tarfile.TarInfo("alias")
            info.type, info.linkname = tarfile.SYMTYPE, "manifest.json"
            tar.addfile(info)
    return result.getvalue()


class Pair:
    def __init__(self, mode: str = "dual", *, label: str = HEAD, use_manifest_id: bool = False):
        self.ids: dict[str, str] = {}
        self.files: dict[str, bytes] = {}
        self.legacy: list[dict[str, Any]] = []
        self.index: dict[str, Any] = {"schemaVersion": 2, "manifests": []}
        self.mode = mode
        for role, exe in EXE.items():
            layer = archive([(exe, role.encode())])
            config = packed(
                {
                    "architecture": "amd64",
                    "os": "linux",
                    "config": {"Labels": {LABEL: label}, "Entrypoint": [exe]},
                    "rootfs": {"type": "layers", "diff_ids": [digest(layer)]},
                }
            )
            self.ids[role] = digest(config)
            if mode == "classic":
                cfg = digest(config)[7:] + ".json"
                prefix = digest(layer)[7:]
                blob = f"{prefix}/layer.tar"
                self.files[cfg] = config
                self.files[blob] = layer
                self.files[f"{prefix}/json"] = packed({"id": prefix})
                self.files[f"{prefix}/VERSION"] = b"1.0"
            else:
                cfg, descriptor = self.add_blob(config, "config.v1+json")
                blob, layer_desc = self.add_blob(gzip.compress(layer, mtime=0), "layer.v1.tar+gzip")
                layer_desc["annotations"] = {"buildkit/createdat": "2026-01-03T11:00:00.123456789Z"}
                _, manifest = self.add_blob(
                    packed(
                        {
                            "schemaVersion": 2,
                            "mediaType": OCI + "manifest.v1+json",
                            "annotations": {
                                "org.opencontainers.image.created": "2026-01-03T11:00:00Z"
                            },
                            "config": descriptor,
                            "layers": [layer_desc],
                        }
                    ),
                    "manifest.v1+json",
                )
                if use_manifest_id:
                    self.ids[role] = manifest["digest"]
                self.index["manifests"].append(manifest)
            self.legacy.append({"Config": cfg, "RepoTags": None, "Layers": [blob]})

    def add_blob(self, data: bytes, kind: str) -> tuple[str, dict[str, Any]]:
        path = "blobs/sha256/" + digest(data)[7:]
        self.files[path] = data
        return path, {"mediaType": OCI + kind, "digest": digest(data), "size": len(data)}

    def zip(
        self, root: Path, *, extra: str = "", link: bool = False, duplicate: bool = False
    ) -> Path:
        files = list(self.files.items())
        if self.mode != "classic":
            files.extend(
                [
                    ("oci-layout", packed({"imageLayoutVersion": "1.0.0"})),
                    ("index.json", packed(self.index)),
                ]
            )
        if self.mode != "oci":
            files.append(("manifest.json", packed(self.legacy)))
        if duplicate:
            files.append(files[0])
        path = root / "fixture.zip"
        with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as z:
            for role, iid in self.ids.items():
                z.writestr(f"{role}.iid", iid + "\n")
            z.writestr("pair.tar", archive(files, link))
            if extra:
                z.writestr(extra, "surprise")
        return path


@pytest.fixture(autouse=True)
def no_docker(monkeypatch: pytest.MonkeyPatch) -> None:
    def forbidden(*args: object, **kwargs: object) -> None:
        pytest.fail("Docker must not run while validating")

    monkeypatch.setattr(subprocess, "run", forbidden)


@pytest.mark.parametrize("mode", ["classic", "dual", "oci"])
def test_inspect_valid_archive(tmp_path: Path, mode: str) -> None:
    pair = Pair(mode, use_manifest_id=mode == "oci")
    assert images.inspect_pair(pair.zip(tmp_path), HEAD) == pair.ids


@pytest.mark.parametrize("bad", ["", "broken_parent", "absent_manifest", "extra_legacy"])
def test_docker_save_by_id_with_partial_oci_index(
    tmp_path: Path, bad: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    # Moby emits one index descriptor, two manifest blobs and legacy layer records.
    pair = Pair()
    absent = pair.index["manifests"].pop()
    if bad == "absent_manifest":
        pair.files.pop("blobs/sha256/" + absent["digest"][7:])
    compatibility = set()
    for role, exe in EXE.items():
        old: dict[str, Any] = {
            "id": digest(role.encode())[7:],
            "created": "2026-01-01T00:00:00Z",
            "container_config": {},
            "config": {"Labels": {LABEL: HEAD}, "Entrypoint": [exe]},
            "architecture": "amd64",
            "os": "linux",
        }
        if bad == "broken_parent":
            old["parent"] = "b" * 64
        path, _ = pair.add_blob(packed(old), "unused")
        compatibility.add(path)
    if bad == "extra_legacy":
        pair.add_blob(packed({"id": "0" * 64, "container_config": {}, "os": "linux"}), "unused")
    archive_path = pair.zip(tmp_path)
    if bad:
        with pytest.raises(ValueError):
            images.import_pair(archive_path, HEAD)
        return
    assert images.inspect_pair(archive_path, HEAD) == pair.ids

    def fake(config: Path, action: str, *args: str) -> str:
        if action == "load":
            with tarfile.open(args[-1]) as checked:
                assert compatibility.isdisjoint(checked.getnames())
                index = checked.extractfile("index.json")
                assert index is not None
                assert json.load(index)["manifests"] == [*pair.index["manifests"], absent]
            return ""
        role = next(role for role, iid in pair.ids.items() if iid == args[0])
        return json.dumps(
            [
                {
                    "Id": args[0],
                    "Architecture": "amd64",
                    "Os": "linux",
                    "Config": {"Entrypoint": [EXE[role]], "Labels": {LABEL: HEAD}},
                }
            ]
        )

    monkeypatch.setattr(images, "_docker", fake)
    assert images.import_pair(archive_path, HEAD) == pair.ids


@pytest.mark.parametrize("kind", ["symlink", "duplicate", "extra_line", "trailing_tar", "prefix"])
def test_ambiguous_packaging_rejected(tmp_path: Path, kind: str) -> None:
    pair = Pair()
    with zipfile.ZipFile(pair.zip(tmp_path)) as source:
        contents = {name: source.read(name) for name in source.namelist()}
    path = tmp_path / "ambiguous.zip"
    if kind == "prefix":
        path.write_bytes(b"unexpected archive prefix")
    if kind == "extra_line":
        contents["bot.iid"] += b"\n"
    if kind == "trailing_tar":
        contents["pair.tar"] += archive([("manifest.json", b"[]")])
    with zipfile.ZipFile(path, "a") as out:
        for name, body in contents.items():
            info = zipfile.ZipInfo(name)
            if kind == "symlink" and name == "bot.iid":
                info.external_attr = (stat.S_IFLNK | 0o777) << 16
            out.writestr(info, body)
        if kind == "duplicate":
            with pytest.warns(UserWarning):
                out.writestr("bot.iid", contents["bot.iid"])
    with pytest.raises(ValueError):
        images.import_pair(path, HEAD)


@pytest.mark.parametrize(
    "bad",
    [
        "extra_zip",
        "zip_path",
        "tag",
        "name",
        "extra_tar",
        "duplicate",
        "link",
        "tar_path",
        "wrong_id",
        "wrong_role",
        "revision",
        "swapped_layer",
        "damaged_blob",
        "hidden_index",
        "descriptor_size",
        "duplicate_json",
        "stale_signature",
        "repositories",
        "classic_diff_id",
        "bad_head",
        "size",
        "expanded_size",
        "conflicting_config_keys",
        "wrong_type",
        "repeated_role",
    ],
)
def test_untrusted_zip_never_reaches_docker(
    bad: str, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    pair = Pair(
        "classic" if bad in {"classic_diff_id", "conflicting_config_keys"} else "dual",
        label="b" * 40 if bad == "revision" else HEAD,
    )
    expected = None
    if bad == "tag":
        pair.legacy[0]["RepoTags"] = ["bad:latest"]
    if bad == "name":
        pair.index["manifests"][0]["annotations"] = {"io.containerd.image.name": "bad:latest"}
    if bad == "extra_tar":
        pair.files["extra"] = b""
    if bad == "tar_path":
        pair.files["../path"] = b""
    if bad == "wrong_id":
        pair.ids["bot"] = "sha256:" + "0" * 64
    if bad == "wrong_role":
        pair.ids["bot"], pair.ids["watcher"] = pair.ids["watcher"], pair.ids["bot"]
    if bad == "swapped_layer":
        pair.legacy[0]["Layers"] = pair.legacy[1]["Layers"]
    if bad in {"damaged_blob", "classic_diff_id"}:
        pair.files[pair.legacy[0]["Layers"][0]] += b"damage"
    if bad == "hidden_index":
        pair.index["manifests"].append(pair.index["manifests"][0])
    if bad == "descriptor_size":
        pair.index["manifests"][0]["size"] += 1
    if bad == "duplicate_json":
        pair.files["repositories"] = b'{"a":1,"a":2}'
    if bad == "stale_signature":
        expected = dict(pair.ids, bot="sha256:" + "b" * 64)
    if bad == "repositories":
        pair.files["repositories"] = packed({"bad": {"latest": pair.ids["bot"]}})
    if bad == "size":
        monkeypatch.setattr(images, "MAX_TAR_BYTES", 10)
    if bad == "expanded_size":
        monkeypatch.setattr(images, "MAX_LAYERS_BYTES", 128)
    if bad == "conflicting_config_keys":
        old = pair.legacy[0]["Config"]
        config = json.loads(pair.files.pop(old))
        config["config"]["ENTRYPOINT"] = ["conflicting"]
        data = packed(config)
        pair.ids["bot"] = digest(data)
        replacement = pair.ids["bot"][7:] + ".json"
        pair.files[replacement] = data
        pair.legacy[0]["Config"] = replacement
    if bad == "wrong_type":
        pair.index["manifests"][0]["mediaType"] = "application/bogus"
    if bad == "repeated_role":
        pair.ids["bot"] = pair.ids["watcher"]
    extra = {"extra_zip": "unexpected", "zip_path": "../pair.tar"}.get(bad, "")
    path = pair.zip(tmp_path, extra=extra, link=bad == "link", duplicate=bad == "duplicate")
    with pytest.raises(ValueError):
        images.import_pair(path, HEAD[:8] if bad == "bad_head" else HEAD, expected=expected)


@pytest.mark.parametrize("fault", ["", "Id", "Os", "Architecture", "Entrypoint", "Labels", "load"])
def test_import_verifies_engine_result(
    fault: str, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    pair = Pair()
    actions = []

    def fake(cmd: list[str], **kwargs: Any) -> subprocess.CompletedProcess[str]:
        assert cmd[0] == "docker" and "unix:///var/run/docker.sock" in cmd
        assert not kwargs.get("shell")
        action = cmd[cmd.index("image") + 1]
        actions.append(action)
        assert action in {"inspect", "load"}
        result = []
        if action == "load":
            with tarfile.open(cmd[-1], mode="r:") as checked:
                assert "manifest.json" in checked.getnames()
                assert all(m.isfile() for m in checked)
        else:
            assert actions[0] == "load"
            for role, iid in pair.ids.items():
                if iid not in cmd:
                    continue
                actual: dict[str, Any] = {
                    "Id": iid,
                    "Architecture": "amd64",
                    "Os": "linux",
                    "Config": {"Entrypoint": [EXE[role]], "Labels": {LABEL: HEAD}},
                }
                if role == "watcher" and fault:
                    target = actual["Config"] if fault in {"Labels", "Entrypoint"} else actual
                    target[fault] = None
                result.append(actual)
        status = 1 if fault == "load" else 0
        return subprocess.CompletedProcess(cmd, status, json.dumps(result), "never print me")

    monkeypatch.setattr(subprocess, "run", fake)
    path = pair.zip(tmp_path)
    if fault:
        with pytest.raises(RuntimeError) as error:
            images.import_pair(path, HEAD)
        assert "never print me" not in str(error.value)
    else:
        assert images.import_pair(path, HEAD, expected=pair.ids) == pair.ids
    assert actions.count("load") == 1


def test_containerd_packaging_preserves_tested_ids_without_runner_names(tmp_path: Path) -> None:
    from scripts.package_rust_images import package

    pair = Pair("dual", use_manifest_id=True)
    for desc in pair.index["manifests"]:
        desc["annotations"] = {"io.containerd.image.name": "local-build:fixture"}
    for record in pair.legacy:
        record["RepoTags"] = ["local-build:fixture"]
    raw = pair.zip(tmp_path)
    with pytest.raises(ValueError):
        images.inspect_pair(raw, HEAD)
    with zipfile.ZipFile(raw) as z:
        for name in z.namelist():
            (tmp_path / ("source.tar" if name == "pair.tar" else name)).write_bytes(z.read(name))
    package(tmp_path, HEAD)
    with zipfile.ZipFile(raw, "w") as z:
        for name in ("bot.iid", "watcher.iid", "pair.tar"):
            z.write(tmp_path / name, name)
    assert images.inspect_pair(raw, HEAD) == pair.ids
    with tarfile.open(tmp_path / "pair.tar") as tar:
        for name, value in pair.files.items():
            remote = tar.extractfile(name)
            assert remote and remote.read() == value


def test_containerd_missing_manifest_blocks_upload(tmp_path: Path) -> None:
    from scripts.package_rust_images import package

    pair = Pair("dual", use_manifest_id=True)
    pair.files.pop("blobs/sha256/" + pair.ids["bot"][7:])
    with zipfile.ZipFile(pair.zip(tmp_path)) as z:
        for name in z.namelist():
            (tmp_path / ("source.tar" if name == "pair.tar" else name)).write_bytes(z.read(name))
    with pytest.raises(ValueError):
        package(tmp_path, HEAD)
