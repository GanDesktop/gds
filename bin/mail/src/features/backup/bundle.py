"""Local, versioned GDS Mail store snapshots. Only documented profile files may enter a bundle."""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import sys
import tempfile
import uuid
import zipfile

MANIFEST = "manifest.json"
FORMAT = "org.gandesktop.mail.profile"
VERSIONS = {
    "extensions": 0, "smime": 0, "cloud": 0, "accounts": 1, "calendars": 0, "contacts": 0, "diagnostics": 0, "folder-roles": 0,
    "identities": 0, "inbox": int(sys.argv[4]), "local-mail": 1, "pop3": 1,
    "privacy": 0, "saved-searches": 0, "sieve": 0, "snippets": 0,
    "spelling": 0, "workspace": 0, "outbox/queue": 0,
}
STORES = {f"{key}.sqlite3": version for key, version in VERSIONS.items()}
REMOTE_STATE = re.compile(r"(?:jmap|graph|ews)-[0-9a-f]{64}\.sqlite3\Z")
DRAFT = re.compile(r"drafts/[0-9a-f]{64}\.(sqlite3|json)\Z")
CHUNK = 1024 * 1024


def ensure(value, message):
    if not value:
        raise ValueError(message)


def sync_dir(folder):
    fd = os.open(folder, os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def discover(root):
    names = set()
    for relative in STORES:
        file = root / relative
        if file.is_symlink() or file.parent.is_symlink():
            raise ValueError(f"Profile store is a symbolic link: {relative}")
        if file.is_file():
            names.add(relative)
    drafts = root / "drafts"
    ensure(not drafts.is_symlink(), "Draft directory is a symbolic link")
    if drafts.is_dir():
        for file in drafts.iterdir():
            relative = f"drafts/{file.name}"
            if DRAFT.fullmatch(relative):
                ensure(file.is_file() and not file.is_symlink(), "Invalid draft file")
                names.add(relative)
    # Refuse to silently omit a new top-level store from a later application.
    for file in root.glob("*.sqlite3"):
        if REMOTE_STATE.fullmatch(file.name):
            ensure(file.is_file() and not file.is_symlink(), "Invalid remote mailbox state store")
            names.add(file.name)
    ensure(not (set(p.name for p in root.glob("*.sqlite3")) - names),
           "Profile contains an unrecognized database; use a newer GDS Mail")
    return names


def copy_bytes(source, dest):
    digest, size = hashlib.sha256(), 0
    while block := source.read(CHUNK):
        digest.update(block)
        dest.write(block)
        size += len(block)
    return digest.hexdigest(), size


def open_database(path, mode):
    return sqlite3.connect(path.resolve().as_uri() + "?mode=" + mode, uri=True, timeout=6)


def checked(db, name):
    version = db.execute("PRAGMA user_version").fetchone()[0]
    ensure(0 <= version <= STORES.get(name, 1), f"Unsupported database version: {name} v{version}")
    result = db.execute("PRAGMA quick_check").fetchone()
    ensure(result == ("ok",), f"Database integrity check failed: {name}")
    return version


def create(root, destination):
    destination = destination.absolute()
    ensure(not destination.parent.resolve().is_relative_to(root.resolve()), "Choose a backup location outside the mail profile")
    ensure(not destination.exists(), "Choose a new backup filename")
    rows = []
    with tempfile.TemporaryDirectory(prefix=".gds-mail-backup-", dir=destination.parent) as tmp, contextlib.ExitStack() as locks:
        tmp = Path(tmp)
        while True:
            paths = discover(root)
            new = sorted(p for p in paths if p.endswith(".sqlite3") and p not in [r[0] for r in rows])
            if not new:
                break
            for name in new:
                # Hold one reservation per store so the last lock defines a common snapshot.
                guard = locks.enter_context(contextlib.closing(open_database(root / name, "rw")))
                guard.execute("BEGIN IMMEDIATE")
                rows.append((name, guard))
        archive = tmp / "profile.zip"
        entries = []
        with zipfile.ZipFile(archive, "x", allowZip64=True) as dst:
            for name in sorted(paths):
                version = None
                snapshot = tmp / "store"
                src = root / name
                if name.endswith(".sqlite3"):
                    with contextlib.closing(open_database(src, "ro")) as db, contextlib.closing(sqlite3.connect(snapshot)) as out:
                        db.backup(out)
                        out.execute("PRAGMA journal_mode=DELETE")
                        version = checked(out, name)
                    src = snapshot
                with src.open("rb") as original, dst.open(name, "w", force_zip64=True) as target:
                    digest, size = copy_bytes(original, target)
                entries.append(dict(path=name, size=size, sha256=digest, schema=version))
                snapshot.unlink(missing_ok=True)
            dst.writestr(MANIFEST, json.dumps(dict(format=FORMAT, version=2, entries=entries)))
        with archive.open("rb") as f:
            os.fsync(f.fileno())
        os.chmod(archive, 0o600)
        os.link(archive, destination)
        sync_dir(destination.parent)
    return summary(2, entries)


def catalog(bundle):
    names = bundle.namelist()
    ensure(len(names) == len(set(names)) and MANIFEST in names, "Invalid or duplicate archive entries")
    ensure(bundle.getinfo(MANIFEST).file_size <= 8 * CHUNK, "Backup manifest exceeds the supported size")
    manifest = json.loads(bundle.read(MANIFEST))
    version = manifest.get("version")
    ensure(manifest.get("format") == FORMAT and version in (1, 2), "Unsupported mail backup format or version")
    if version == 1:
        # Earlier flat manifest maps each relative store name to its checksum.
        entries = [dict(path=n, sha256=d, size=bundle.getinfo(n).file_size, schema=None)
                   for n, d in manifest["files"].items()]
    else:
        entries = manifest["entries"]
    expected = set()
    for e in entries:
        name = e["path"]
        ensure(name in STORES or DRAFT.fullmatch(name) or REMOTE_STATE.fullmatch(name), "Unrecognized mail backup store")
        ensure(name not in expected, "Duplicate manifest entry")
        expected.add(name)
        info = bundle.getinfo(name)
        ensure(isinstance(e["size"], int) and e["size"] == info.file_size
               and re.fullmatch("[0-9a-f]{64}", e["sha256"]), "Invalid file metadata")
        ensure(info.compress_type == zipfile.ZIP_STORED and not info.is_dir(), "Unsupported archive entry")
    ensure(expected | {MANIFEST} == set(names), "Manifest does not match backup contents")
    return version, entries


def summary(version, entries):
    fingerprint = hashlib.sha256(json.dumps(sorted((e['path'], e['size'], e['sha256']) for e in entries)).encode()).hexdigest()
    return dict(fingerprint=fingerprint, version=version, files=len(entries), bytes=sum(e["size"] for e in entries),
                stores=[e["path"] for e in entries])


def unpack(source, stage):
    with zipfile.ZipFile(source) as bundle:
        version, entries = catalog(bundle)
        for row in entries:
            name = row["path"]
            path = stage / name
            path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with bundle.open(name) as src, path.open("xb") as dest:
                result = copy_bytes(src, dest)
            ensure(result == (row["sha256"], row["size"]), f"Checksum mismatch: {name}")
            if name.endswith(".sqlite3"):
                with contextlib.closing(open_database(path, "rw")) as db:
                    schema = checked(db, name)
                    if version == 2:
                        ensure(schema == row["schema"], f"Schema mismatch: {name}")
                    protect(db, name)
            else:
                with path.open("rb") as f:
                    legacy = json.load(f)
                ensure(legacy is None or isinstance(legacy, dict), "Invalid legacy draft")
            with path.open("rb") as f:
                os.fsync(f.fileno())
            sync_dir(path.parent)
        return summary(version, entries)


def protect(db, name):
    # Only operate on tables introduced in the corresponding historical schema.
    tables = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
    with db:
        if name == "accounts.sqlite3" and "profiles" in tables:
            db.execute("UPDATE profiles SET enabled=0,revision=revision+1,credential=?", (str(uuid.UUID(int=0)),))
            db.execute("DELETE FROM selected")
            if "retired_credentials" in tables:
                db.execute("DELETE FROM retired_credentials")
        if name == "cloud.sqlite3" and "sites" in tables:
            db.execute("UPDATE sites SET slot=?", (str(uuid.UUID(int=0)),))
        if name == "pop3.sqlite3" and "sources" in tables:
            db.execute("UPDATE sources SET credential=?,revision=revision+1", (str(uuid.UUID(int=0)),))
            db.execute("DELETE FROM previews")
            db.execute("DELETE FROM retired")
        if name == "calendars.sqlite3" and "calendars" in tables:
            db.executemany("UPDATE calendars SET denied=2,credential=? WHERE id=?",
                           [(str(uuid.uuid4()), key) for key, in db.execute("SELECT id FROM calendars")])
        if name == "contacts.sqlite3" and "dav_books" in tables:
            db.execute("UPDATE dav_books SET blocked=1")
            db.execute("CREATE TABLE IF NOT EXISTS dav_credential_slots(book TEXT PRIMARY KEY REFERENCES dav_books(id) ON DELETE CASCADE,slot TEXT NOT NULL)")
            db.executemany("INSERT OR REPLACE INTO dav_credential_slots VALUES(?,?)",
                           [(book, str(uuid.uuid4())) for book, in db.execute("SELECT id FROM dav_books")])
        if name.startswith("drafts/") and "server_drafts" in tables:
            # Missing local drafts can be old deletion tombstones. Reobserve server copies first.
            db.execute("DELETE FROM server_drafts WHERE conflict IS NULL AND NOT EXISTS (SELECT 1 FROM drafts WHERE drafts.id=server_drafts.id)")
            db.execute("UPDATE server_drafts SET choice=NULL,intent=NULL")
        if name == "inbox.sqlite3":
            if "imap_actions" in tables:
                db.execute("""UPDATE imap_actions SET detail='Restored backup: check the server before retrying',
                    state=CASE WHEN state='dispatching' THEN 'uncertain' ELSE 'failed' END
                    WHERE state IN ('pending','dispatching')""")
            for transient in ("mail_desktop_pending", "mail_desktop_targets"):
                if transient in tables:
                    db.execute("DELETE FROM " + transient)
            if "mail_rule_previews" in tables:
                db.execute("DELETE FROM mail_rule_previews")
        if name == "extensions.sqlite3" and "extensions" in tables:
            db.execute("UPDATE extensions SET enabled=0, read_headers=0, send_mail=0, revision=revision+1")
        if name == "outbox/queue.sqlite3" and "messages" in tables:
            db.execute("CREATE TABLE IF NOT EXISTS restore_holds(item TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE)")
            db.execute("INSERT OR IGNORE INTO restore_holds SELECT id FROM messages")


def main():
    operation, root, source = sys.argv[1:4]
    root, source = Path(root), Path(source)
    os.umask(0o077)
    if operation == "create":
        return create(root, source)
    if operation == "inspect":
        with tempfile.TemporaryDirectory(prefix="gds-mail-inspect-") as tmp:
            return unpack(source, Path(tmp))
    if operation == "unpack":
        return unpack(source, root)
    raise ValueError("Invalid backup operation")


if __name__ == "__main__":
    try:
        print(json.dumps(main()))
    except (ValueError, KeyError, OSError, sqlite3.Error, zipfile.BadZipFile) as error:
        sys.exit(f"Mail backup: {error}")
