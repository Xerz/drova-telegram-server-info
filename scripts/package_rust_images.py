"""CI producer only. Repackage local Docker output by the exact IDs that passed smoke."""

from __future__ import annotations

import hashlib
import io
import json
import os
import shutil
import tarfile
import tempfile
import zipfile
from pathlib import Path
from typing import Any

from scripts import rust_release_images as images


def blob(digest: str) -> str:
    if not images.ID.fullmatch(digest):
        raise ValueError("invalid digest")
    return "blobs/sha256/" + digest[7:]


def metadata(src: tarfile.TarFile, digest: str) -> dict[str, Any]:
    member = src.getmember(blob(digest))
    if not member.isfile() or member.size > images.MAX_JSON:
        raise ValueError("invalid metadata")
    f = src.extractfile(member)
    if f is None:
        raise ValueError("missing metadata")
    with f:
        data = f.read()
    if "sha256:" + hashlib.sha256(data).hexdigest() != digest:
        raise ValueError("digest mismatch")
    result = json.loads(data)
    if not isinstance(result, dict):
        raise ValueError("invalid metadata")
    return result


def emit(tar: tarfile.TarFile, name: str, obj: object) -> None:
    data = json.dumps(obj, separators=(",", ":")).encode()
    info = tarfile.TarInfo(name)
    info.size = len(data)
    tar.addfile(info, io.BytesIO(data))


def by_manifest(src: tarfile.TarFile, dest: Path, ids: dict[str, str]) -> bool:
    names = src.getnames()
    if len(set(names)) != len(names) or len(names) > 1024:
        raise ValueError("unexpected archive directory")
    if all(blob(d) not in names for d in ids.values()):
        return False  # Classic Docker archive. Validate it as-is below.
    if not all(blob(d) in names for d in ids.values()):
        raise ValueError("missing image descriptor")
    records = {d: metadata(src, d) for d in ids.values()}
    if all("rootfs" in doc and "layers" not in doc for doc in records.values()):
        return False  # Moby emits configuration IDs.
    keep: set[str] = set()
    index = []
    classic = []
    for digest, doc in records.items():
        name = blob(digest)
        if doc.get("schemaVersion") != 2 or doc.get("mediaType") not in images.MANIFEST:
            raise ValueError("expected image manifest")
        cfg = blob(doc["config"]["digest"])
        layers = [blob(layer["digest"]) for layer in doc["layers"]]
        keep.update((name, cfg, *layers))
        index.append(
            {"digest": digest, "mediaType": doc["mediaType"], "size": src.getmember(name).size}
        )
        classic.append({"Config": cfg, "Layers": layers, "RepoTags": None})
    with tarfile.open(dest, mode="x:", format=tarfile.USTAR_FORMAT) as tar:
        emit(tar, "oci-layout", {"imageLayoutVersion": "1.0.0"})
        emit(tar, "index.json", {"schemaVersion": 2, "manifests": index})
        emit(tar, "manifest.json", classic)
        for name in sorted(keep):
            obj = src.getmember(name)
            if not obj.isfile() or obj.size > images.MAX_TAR_BYTES:
                raise ValueError("invalid blob")
            info = tarfile.TarInfo(name)
            info.size = obj.size
            source = src.extractfile(obj)
            if source is None:
                raise ValueError("missing blob")
            with source:
                tar.addfile(info, source)
    return True


def package(root: Path, head: str) -> None:
    ids = {k: (root / f"{k}.iid").read_text().strip() for k in images.EXECUTABLES}
    source = root / "source.tar"
    dest = root / "pair.tar"
    with tarfile.open(source, mode="r:") as src:
        if not by_manifest(src, dest, ids):
            shutil.copyfile(source, dest)
    with tempfile.TemporaryDirectory() as tmp:
        archive = Path(tmp) / "check.zip"
        with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED) as out:
            for name in ("bot.iid", "watcher.iid", "pair.tar"):
                out.write(root / name, name)
        try:
            if images.inspect_pair(archive, head) != ids:
                raise ValueError("tested IDs changed")
        except ValueError as exc:
            # Expose only the check name on the synthetic GitHub runner.
            cause = exc.__context__
            if isinstance(cause, ValueError) and str(cause).startswith("release archive rejected:"):
                raise RuntimeError(str(cause)) from None
            raise


if __name__ == "__main__":
    package(Path(os.environ["RUNNER_TEMP"]), os.environ["REVISION"])
