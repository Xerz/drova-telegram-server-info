"""Fixed operations for a separately installed controller. No PR code on the host."""

from __future__ import annotations

import argparse
import base64
import fcntl
import hashlib
import json
import os
import re
import shutil
import tempfile
import time
from collections.abc import Callable, Iterator
from contextlib import closing, contextmanager
from datetime import datetime
from pathlib import Path
from typing import Protocol

from scripts import public_registry
from scripts import rust_release_db as db
from scripts import rust_release_github as github
from scripts import rust_release_policy as policy
from scripts import rust_release_sandbox as sandbox
from scripts.rust_release_policy import Pair, Record, require

ROOT = Path("/var/lib/drova-release")
CONFIG_FILES = (
    "bot.env",
    "watcher.env",
    "controller.json",
    "allowed_signers",
    "geoip/GeoLite2-ASN.mmdb",
    "geoip/GeoLite2-City.mmdb",
)
STORES = ("bot-data/drova_bot.rust.sqlite3", "watcher-data/steam_watcher.sqlite3")
FINAL = {"healthy", "rolled-back", "blocked", "reconcile"}


class RuntimePair(Protocol):
    def ready(self, images: Pair) -> None: ...
    def start(self, images: Pair) -> None: ...
    def stop(self, images: Pair) -> None: ...


def write(path: Path, record: Record) -> None:
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        out.write(policy.encode(record))
        out.flush()
        os.fsync(out.fileno())
    os.replace(out.name, path)
    fd = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def read(path: Path) -> Record:
    obj = json.loads(path.read_bytes())
    if not isinstance(obj, dict):
        raise ValueError("state")
    return obj


@contextmanager
def exclusive(root: Path) -> Iterator[None]:
    with (root / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def switch(
    journal: Path,
    runtime: RuntimePair,
    old: Pair,
    new: Pair,
    preflight: Callable[[], None],
    backup: Callable[[], None],
    compatibility: Callable[[], None],
    check: Callable[[], None],
    *,
    reauthorize: Callable[[], None] | None = None,
    never_started: type[Exception] | None = None,
) -> str:
    """One attempt. Never rewind live databases or retry an ambiguous operation."""
    if journal.exists():
        state = read(journal)["state"]
        return str(state) if state in FINAL else "reconcile"

    def mark(state: str) -> str:
        write(journal, dict(state=state, previous=old, images=new, updated=int(time.time())))
        return state

    try:
        mark("preflight")
        preflight()
        runtime.ready(old)
        if reauthorize:
            reauthorize()
    except Exception:
        return mark("blocked")
    try:
        mark("draining")
        runtime.stop(old)
    except Exception:
        return mark("reconcile")
    attempted = False
    try:
        mark("backup")
        backup()
        mark("starting")
        if reauthorize:
            reauthorize()
        attempted = True
        runtime.start(new)
    except Exception as exc:
        if attempted and not (never_started and isinstance(exc, never_started)):
            return mark("reconcile")
    else:
        try:
            runtime.ready(new)
            check()
            return mark("healthy")
        except Exception:
            try:
                mark("draining-candidate")
                runtime.stop(new)
                mark("testing-previous")
                compatibility()
            except Exception:
                return mark("reconcile")
    try:
        mark("rolling-back")
        runtime.start(old)
        runtime.ready(old)
    except Exception:
        return mark("reconcile")
    return mark("rolled-back")


def config_hash(root: Path) -> str:
    hashes = {}
    for name in CONFIG_FILES:
        path = root / name
        require(path.is_file() and not path.is_symlink())
        with path.open("rb") as f:
            hashes[name] = hashlib.file_digest(f, "sha256").hexdigest()
    return hashlib.sha256(policy.encode(hashes)).hexdigest()


def binding(ticket: Record, current: Record, config: str) -> None:
    require(ticket["candidate"]["base"] == current["main"])
    require(ticket["previous"] == current["images"] and ticket["config"] == config)


def _setting(path: Path, name: str) -> str:
    lines = path.read_text().splitlines()
    found = [line.split("=", 1)[1] for line in lines if line.startswith(name + "=")]
    require(len(found) == 1 and found[0])
    if name == "UPDATE_PROVIDERS" and any(s.startswith("PUBLIC_AFTER_WATCHER=") for s in lines):
        require("public" not in found[0].split(","))
        return found[0] + ",public"
    return found[0]


PUBLIC = "rust-watcher/src/public_registry.json"
# A stage may touch only the public adapter surface, even on installations
# which also admit unrelated dependency or bot changes without a signature.
STAGE_PATH = re.compile(
    r"rust-watcher/src/(?:adapters|platform_tests)\.rs"
    r"|rust-watcher/src/adapters/[a-z][a-z0-9_]{0,62}\.rs"
    r"|rust-watcher/examples/probe_[a-z][a-z0-9_]{0,55}\.rs"
    r"|rust-watcher/tests/source_[a-z][a-z0-9_]{0,55}\.rs"
    r"|specs/v2/fixtures/platforms/(?!epic)[a-z][a-z0-9_-]{0,80}\.(?:json|xml|txt)"
    r"|specs/v2/(?:platform-updates|update-source-admission)\.md"
    r"|docs/update-sources/[a-z][a-z0-9_-]{0,80}\.(?:md|json)"
)


def _registry_file(client: github.Reader, ref: str) -> bytes:
    data = client.get(f"/contents/{PUBLIC}?ref={ref}")
    require(data["type"] == "file" and data["encoding"] == "base64" and data["path"] == PUBLIC)
    require(0 < data["size"] <= public_registry.MAX_BYTES)
    raw = base64.b64decode("".join(data["content"].split()), validate=True)
    require(len(raw) == data["size"])
    return raw


def registry_update(
    client: github.Reader, candidate: Record, *, installed: bool = True, bootstrap: bool = False
) -> list[Record]:
    """Validate immutable GitHub refs as data. Never load modules from the candidate."""
    require(candidate["changes"][PUBLIC] == "100644")
    legacy = json.loads(db.REGISTRY.read_bytes())
    after = _registry_file(client, candidate["head"])
    local = db.REGISTRY.with_name("public_registry.json")
    if bootstrap and not public_registry.validate(after, legacy):
        # The signed release that introduces the empty file has no base blob.
        require(installed and not public_registry.validate(local.read_bytes(), legacy))
        return []
    before = _registry_file(client, candidate["base"])
    records = public_registry.transition(before, after, legacy)
    old = public_registry.validate(before, legacy)
    if installed:
        require(
            not local.is_symlink() and public_registry.validate(local.read_bytes(), legacy) == old
        )
    changes = candidate["changes"]
    if len(records) == len(old):
        # A separate, data-only activation means the previous image has these IDs.
        require(set(changes) == {PUBLIC})
    else:
        require(any(p.startswith("docs/update-sources/") and p.endswith(".md") for p in changes))
        for row in records[len(old) :]:
            fixture = f"specs/v2/fixtures/platforms/public-{row['key']}.json"
            require(changes.get(fixture) == "100644")
    return records


def backup_registry(folder: Path) -> None:
    local = db.REGISTRY.with_name("public_registry.json")
    require(local.is_file() and not local.is_symlink())
    old = folder / local.name
    raw = local.read_bytes()
    public_registry.validate(raw, json.loads(db.REGISTRY.read_bytes()))
    with old.open("xb") as out:
        os.fchmod(out.fileno(), 0o600)
        out.write(raw)
        out.flush()
        os.fsync(out.fileno())
    require(old.read_bytes() == raw)


def save_registry(folder: Path, records: list[Record]) -> None:
    """Save both versions outside the containers before starting the new writer."""
    local = db.REGISTRY.with_name("public_registry.json")
    folder.mkdir(mode=0o700, exist_ok=True)
    backup_registry(folder)
    # The file is a JSON array, unlike the controller's other JSON records.
    with tempfile.NamedTemporaryFile(dir=local.parent, delete=False) as f:
        f.write(json.dumps(records, ensure_ascii=False, separators=(",", ":")).encode())
        f.flush()
        os.fsync(f.fileno())
    os.replace(f.name, local)
    for path in (folder, local.parent):
        fd = os.open(path, os.O_RDONLY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


def observed(path: Path, ids: set[str], since: float) -> bool:
    """Health of unrelated providers cannot prove a new target was polled."""
    found = set()
    with closing(db._connect(path, standalone=False)) as con:
        con.execute("BEGIN")
        catalog = con.execute("SELECT catalog_updated_at FROM watcher_meta WHERE id=1").fetchone()
        if not catalog or not catalog[0] or catalog[0] < since:
            return False
        for obj_id, payload in con.execute(
            "SELECT id,payload FROM update_objects WHERE active=1 AND provider='public'"
        ):
            if obj_id not in ids:
                continue
            row = db._parse(payload, "provider")
            ts = row.get("last_success_at")
            if (
                row.get("id") == obj_id
                and row.get("buildid")
                and row.get("version")
                and not row.get("error_code")
                and ts
                and since <= datetime.fromisoformat(ts).timestamp() <= time.time()
            ):
                found.add(obj_id)
    return found == ids


def manual(client: github.Reader, candidate: Record) -> bool:
    changes = candidate["changes"]
    files = {}
    for path in changes.keys() & policy.MANIFESTS:
        if changes[path] != "100644":
            return True

        def content(ref: str, path: str = path) -> bytes:
            result = client.get(f"/contents/{path}?ref={ref}")
            require(result["type"] == "file" and result["encoding"] == "base64")
            raw = base64.b64decode("".join(result["content"].split()), validate=True)
            require(len(raw) == result["size"])
            return raw

        files[path] = (content(candidate["base"]), content(candidate["head"]))
    if PUBLIC not in changes:
        return policy.sensitive(changes, files)
    other = {p: mode for p, mode in changes.items() if p != PUBLIC}
    if any(mode != "100644" or not STAGE_PATH.fullmatch(p) for p, mode in other.items()):
        return True
    try:
        registry_update(client, candidate, installed=False)
    except (ValueError, KeyError, TypeError):
        return True
    return False


class Stores:
    def __init__(self, root: Path, helper: str):
        self.root = root
        self.providers = _setting(root / "watcher.env", "UPDATE_PROVIDERS")
        self.predecessor = next(
            (
                s.split("=", 1)[1]
                for s in (root / "watcher.env").read_text().splitlines()
                if s.startswith("PUBLIC_AFTER_WATCHER=")
            ),
            None,
        )
        self.helper = helper

    def capture(self, folder: Path) -> None:
        bot, watcher = (self.root / name for name in STORES)
        with tempfile.TemporaryDirectory(dir=self.root) as d:
            key = Path(d) / "key"
            key.write_text(_setting(self.root / "bot.env", "BOT_SECRET_KEY"))
            key.chmod(0o600)
            db.snapshot(
                bot, watcher, folder / "sealed", folder / "pin", self.providers, key_file=key
            )
            db.check(folder / "sealed", folder / "pin", self.providers, key_file=key)

    def verify(self, images: Pair | None = None) -> None:
        with tempfile.TemporaryDirectory(dir=self.root) as temp:
            folder = Path(temp)
            if images and images["watcher"] == self.predecessor:
                # The pre-bootstrap binary rejects unknown provider names.
                prior = Stores(self.root, self.helper)
                prior.providers = self.providers.removesuffix(",public")
                prior.capture(folder)
                prior.rehearse(folder, images)
                return
            self.capture(folder)
            if images:
                self.rehearse(folder, images)

    def rehearse(self, folder: Path, images: Pair) -> None:
        with tempfile.TemporaryDirectory(dir=self.root) as d:
            prepared = Path(d) / "prepared"
            db.prepare(folder / "sealed", folder / "pin", self.providers, prepared)
            sandbox.rehearse(
                prepared, self.providers, images["bot"], images["watcher"], self.helper
            )

    def backup(self, dest: Path, previous: Pair) -> None:
        dest.mkdir(mode=0o700)
        self.capture(dest)
        backup_registry(dest)
        for name in (
            *CONFIG_FILES,
            "accepted.json",
            "bot-data/release.json",
            "watcher-data/release.json",
        ):
            target = dest / name
            target.parent.mkdir(exist_ok=True, mode=0o700)
            source = self.root / name
            require(source.is_file() and not source.is_symlink())
            shutil.copyfile(source, target)
            target.chmod(0o600)
        require(config_hash(dest) == config_hash(self.root))
        # Restore the actual sealed files to an independent location, then check
        # bot credentials and the complete journal. Only sanitized copies reach Docker.
        with tempfile.TemporaryDirectory(dir=self.root) as d:
            restore = Path(d)
            shutil.copytree(dest / "sealed", restore / "sealed")
            key = restore / "key"
            key.write_text(_setting(dest / "bot.env", "BOT_SECRET_KEY"))
            key.chmod(0o600)
            db.check(restore / "sealed", dest / "pin", self.providers, key_file=key)
        write(dest / "images.json", previous)
        for path in dest.rglob("*"):
            if path.is_file():
                with path.open("rb") as f:
                    os.fsync(f.fileno())


def space(root: Path) -> None:
    size = sum((root / name).stat().st_size for name in STORES)
    require(shutil.disk_usage(root).free > (2450 << 20) + size * 6)


def keep_images(dest: Path, images: Pair) -> None:
    import subprocess

    archive = dest / "previous.tar"
    with tempfile.TemporaryDirectory(dir=dest) as cfg:
        subprocess.run(
            [
                "docker",
                "--host",
                "unix:///var/run/docker.sock",
                "--config",
                cfg,
                "image",
                "save",
                "-o",
                str(archive),
                images["bot"],
                images["watcher"],
            ],
            env={"PATH": "/usr/bin:/bin:/usr/local/bin"},
            capture_output=True,
            check=True,
            timeout=180,
        )
    require(0 < archive.stat().st_size <= 1 << 30)
    with archive.open("rb") as src:
        os.fsync(src.fileno())
        write(dest / "archive.json", {"sha256": hashlib.file_digest(src, "sha256").hexdigest()})


class Controller:
    """Trusted state is owner-only. The sole untrusted input is a positive PR number."""

    def __init__(self, root: Path, pr: int):
        from scripts.rust_release_runtime import Runtime

        require(type(pr) is int and pr > 0)
        self.root = root
        self.pr = pr
        self.token = root / "installation.token"
        self.client = github.Client(self.token)
        self.opts = read(root / "controller.json")
        self.runtime = Runtime(root)
        self.stores = Stores(root, self.opts["helper"])
        self.job = root / "operations" / str(pr)
        self.job.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.request = self.job / "request.json"
        self.signature = self.job / "request.sig"
        self.passed = self.job / "tested.json"
        self.journal = self.job / "switch.json"
        self.active = root / "active.json"
        self.accepted = root / "accepted.json"

    def protected(self) -> None:
        from scripts.rust_release_status import verify_protection

        verify_protection(self.client, self.opts["app_id"])

    def report(self, head: str, state: str) -> None:
        from scripts.rust_release_status import publish

        publish(self.token, head, state)

    def verify(self, ticket: Record) -> None:
        require(ticket["pr"] == self.pr)
        binding(ticket, read(self.accepted), config_hash(self.root))
        if self.opts.get("autonomous") is not True:
            require(ticket["manual"] is True)
        policy.authorize(
            ticket, self.root / "allowed_signers", self.signature, now=int(time.time())
        )

    def propose(self) -> str:
        from scripts.rust_release_images import inspect_pair

        require(not self.active.exists() and not self.journal.exists())
        self.protected()
        c = github.discover(self.client, self.pr)
        current = read(self.accepted)
        require(current["main"] == c["base"])
        needs_owner = self.opts.get("autonomous") is not True or manual(self.client, c)
        self.report(c["head"], "pending")
        space(self.root)
        with tempfile.TemporaryDirectory(dir=self.job) as temp:
            path = Path(temp) / "pair.zip"
            self.client.download(c["artifact_id"], c["digest"], path)
            images = inspect_pair(path, c["head"])
        ticket = policy.issue(
            self.pr,
            c,
            images,
            current["images"],
            config_hash(self.root),
            needs_owner,
            now=int(time.time()),
        )
        write(self.request, ticket)
        return "owner-required" if needs_owner else "proposed"

    def test(self) -> str:
        from scripts.rust_release_images import import_pair

        require(not self.active.exists() and not self.journal.exists())
        self.protected()
        ticket = read(self.request)
        self.verify(ticket)
        require(not (self.root / "consumed" / ticket["nonce"]).exists())
        c = ticket["candidate"]
        require(github.discover(self.client, self.pr) == c)
        require(ticket["manual"] or not manual(self.client, c))
        if PUBLIC in c["changes"]:
            require("public" in self.stores.providers.split(","))
            registry_update(self.client, c, bootstrap=ticket["manual"])
        space(self.root)
        self.runtime.verify(ticket["previous"])
        self.runtime.ready(ticket["previous"])
        with tempfile.TemporaryDirectory(dir=self.job) as temp:
            path = Path(temp) / "pair.zip"
            self.client.download(c["artifact_id"], c["digest"], path)
            actual = import_pair(path, c["head"], expected=ticket["images"])
            require(actual == ticket["images"])
        self.runtime.verify(actual)
        self.stores.verify(actual)
        require(github.discover(self.client, self.pr) == c)
        self.protected()
        self.verify(ticket)
        consumed = self.root / "consumed"
        consumed.mkdir(exist_ok=True, mode=0o700)
        policy.consume(consumed, ticket)
        write(self.passed, ticket)
        write(self.active, ticket)
        # A failed response can mean a successful POST. Preserve the active request.
        self.report(c["head"], "success")
        return "tested"

    def revoke(self) -> str:
        ticket = read(self.active)
        require(ticket["pr"] == self.pr and not self.journal.exists())
        c = ticket["candidate"]
        pr = self.client.get(f"/pulls/{self.pr}")
        require(pr["merged"] is False and pr["head"]["sha"] == c["head"])
        self.report(c["head"], "failure")
        self.active.unlink()
        return "revoked"

    def activate(self) -> str:
        from scripts.rust_release_runtime import NeverStarted

        if self.journal.exists():
            return self.status()
        ticket = read(self.active)
        require(self.opts.get("activate") is True and ticket == read(self.passed))
        require(ticket == read(self.root / "consumed" / ticket["nonce"]))
        self.verify(ticket)
        c = ticket["candidate"]
        old, new = ticket["previous"], ticket["images"]
        self.protected()
        require(github.merged(self.client, self.pr, c))
        merged_sha = self.client.get(f"/pulls/{self.pr}")["merge_commit_sha"]
        require(re.fullmatch("[a-f0-9]{40}", merged_sha))
        folder = self.job / "recovery"
        records = (
            registry_update(self.client, c, bootstrap=ticket["manual"])
            if PUBLIC in c["changes"]
            else None
        )

        activated = (
            {f"public:{r['key']}" for r in records if r["enabled"]}
            - db._registry()["public"]["entries"].keys()
            if records is not None
            else set()
        )
        since = 0.0

        def preflight() -> None:
            space(self.root)
            self.runtime.verify(old)
            self.runtime.verify(new)
            self.stores.verify(new)
            folder.mkdir(mode=0o700)
            keep_images(folder, old)
            self.verify(ticket)
            self.protected()
            require(github.merged(self.client, self.pr, c))
            require(self.client.get(f"/pulls/{self.pr}")["merge_commit_sha"] == merged_sha)

        def backup() -> None:
            nonlocal since
            self.stores.backup(folder / "backup", old)
            self.protected()
            require(github.merged(self.client, self.pr, c))
            if records is not None:
                save_registry(folder, records)
                since = time.time()

        def postflight() -> None:
            if activated:
                deadline = time.monotonic() + 120
                while not observed(self.root / STORES[1], activated, since):
                    require(time.monotonic() < deadline)
                    time.sleep(2)
            self.stores.verify()
            self.runtime.ready(new)

        state = switch(
            self.journal,
            self.runtime,
            old,
            new,
            preflight,
            backup,
            lambda: self.stores.verify(old),
            postflight,
            reauthorize=lambda: self.verify(ticket),
            never_started=NeverStarted,
        )
        if state == "healthy":
            write(self.accepted, {"main": merged_sha, "images": new})
            self.active.unlink()
        return state

    def status(self) -> str:
        if self.journal.exists():
            record = read(self.journal)
            if record["state"] == "healthy" and self.active.exists():
                if read(self.active)["pr"] == self.pr:
                    return "reconcile"
            return str(record["state"]) if record["state"] in FINAL else "reconcile"
        if self.active.exists() and read(self.active)["pr"] == self.pr:
            return "tested"
        if self.request.exists():
            return "owner-required" if read(self.request)["manual"] else "proposed"
        return "unknown"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("operation", choices=["propose", "test", "activate", "status", "revoke"])
    parser.add_argument("pr", type=int)
    args = parser.parse_args()
    os.umask(0o077)
    try:
        require(
            os.geteuid() == 0
            and ROOT.resolve() == ROOT
            and ROOT.stat().st_uid == 0
            and not ROOT.stat().st_mode & 0o077
        )
        with exclusive(ROOT):
            app = Controller(ROOT, args.pr)
            result = {
                "propose": app.propose,
                "test": app.test,
                "activate": app.activate,
                "status": app.status,
                "revoke": app.revoke,
            }[args.operation]()
    except Exception:
        result = "blocked"
    print(json.dumps({"pr": args.pr, "state": result}))
    return 0 if result in {"proposed", "tested", "healthy", "revoked"} else 1


if __name__ == "__main__":
    raise SystemExit(main())
