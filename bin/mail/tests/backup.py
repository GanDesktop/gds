#!/usr/bin/env python3
"""Full-profile restore on an independent XDG root with real GNOME Keyring and loopback GreenMail."""
import contextlib
import fcntl
import imaplib
import json
import os
from pathlib import Path
import secrets
import signal
import smtplib
import sqlite3
import subprocess
import sys
import time
import uuid
import zipfile

import accounts
import carddav

NIL = str(uuid.UUID(int=0))


def app_env(env):
    if loader := env.get("GDS_TEST_BACKUP_APP_LD"):
        return dict(env, LD_LIBRARY_PATH=loader)
    return env


def run(app, env, *args, secret=None, ok=True, raw=False, password_bytes=None):
    command = [app, *map(str, args)]
    response = subprocess.run(command, env=app_env(env), input=json.dumps(secret).encode() if secret else password_bytes,
                              capture_output=True, timeout=40)
    assert (response.returncode == 0) == ok, (args, response.stderr.decode())
    if not ok:
        return response.stderr.decode()
    if raw:
        return response.stdout
    return json.loads(response.stdout) if response.stdout.strip() else None


def database(path, query, parameters=()):
    with contextlib.closing(sqlite3.connect(path)) as db, db:
        return db.execute(query, parameters).fetchall()


def received(env, recipient):
    with imaplib.IMAP4("127.0.0.1", int(env["GDS_MAIL_IMAP_PORT"]), timeout=8) as conn:
        conn.login(recipient, env["GDS_MAIL_PASSWORD"])
        assert conn.select("INBOX")[0] == "OK"
        return conn.uid("SEARCH", None, "ALL")[1][0].split()


def change_manifest(bundle, destination, mutate):
    with zipfile.ZipFile(bundle) as original, zipfile.ZipFile(destination, "x") as edited:
        manifest = json.loads(original.read("manifest.json"))
        for entry in original.infolist():
            if entry.filename != "manifest.json":
                with original.open(entry) as source, edited.open(entry, "w", force_zip64=True) as target:
                    while block := source.read(1 << 20):
                        target.write(block)
        edited.writestr("manifest.json", json.dumps(mutate(manifest)))


def restore_boundaries(app, target, bundle, tag):
    def cli(*args, **kwargs):
        return run(app, target, *args, **kwargs)
    live = Path(target["XDG_DATA_HOME"]) / "gds-mail"
    recovery = live.with_name("gds-mail-recovery")
    live.mkdir(mode=0o700, parents=True, exist_ok=True)
    (live / "prior-device").write_bytes(tag)
    # Real abrupt stop while a large original is being restored into a private, unpublished generation.
    proc = subprocess.Popen([app, "backup", "restore", bundle, "--confirm"], env=app_env(target),
                            start_new_session=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if any(recovery.glob(".extract-*/profile/local-mail.sqlite3")):
                os.killpg(proc.pid, signal.SIGSTOP)
                break
            assert proc.poll() is None, proc.communicate()
            time.sleep(.001)
        else:
            raise RuntimeError("No staged local mail store")
    finally:
        if proc.poll() is None:
            os.killpg(proc.pid, signal.SIGKILL)
        proc.communicate(timeout=5)
    assert (live / "prior-device").read_bytes() == tag and not (recovery / "pending").exists()
    assert not cli("backup", "status")["previous_profile"]
    first = cli("backup", "restore", bundle, "--confirm")
    assert not list(recovery.glob(".extract-*"))
    with (recovery / "session.lock").open("rb") as other:
        fcntl.flock(other, fcntl.LOCK_SH)
        assert "Close other" in cli("backup", "activate", ok=False)
        assert (live / "prior-device").read_bytes() == tag
    assert cli("backup", "cancel")["cancelled"]
    assert not Path(first["previous_profile"]).parent.exists()
    second = cli("backup", "restore", bundle, "--confirm")
    old = Path(second["previous_profile"])
    # Reconstruct the durable state after a crash between the two directory renames.
    os.rename(live, old)
    assert not live.exists()
    assert cli("backup", "activate")["pending"] is None
    assert (old / "prior-device").read_bytes() == tag and not (live / "prior-device").exists()
    assert not (recovery / "pending").exists()
    return live


def exercise(app):
    root = Path(os.environ["HOME"])
    env = dict(os.environ, GDS_MAIL_PYTHON=sys.executable)
    source = dict(env, XDG_DATA_HOME=str(root / "source"))
    clean = dict(env, XDG_DATA_HOME=str(root / "destination"))
    data = Path(source["XDG_DATA_HOME"]) / "gds-mail"
    bundle = root / "letters.gdsbackup"
    def cli(*args, **kwargs):
        return run(app, source, *args, **kwargs)
    def target(*args, **kwargs):
        return run(app, clean, *args, **kwargs)
    dav_root = root / "radicale"
    dav_root.mkdir()
    with (accounts.keyring(secrets.token_hex(24)),
          accounts.local_demo.local_server(False, extra_users=("recipient",)) as (fixture, ports, _),
          carddav.service(dav_root) as (dav_url, peer, _users, dav_password, _restart)):
        password = fixture["GDS_MAIL_PASSWORD"]
        auth = {"imap": password, "smtp": password}
        profile = {"name": "Restored mailbox", "from": "reader@localhost", "sent_mode": "server"}
        for protocol in ("imap", "smtp"):
            profile[protocol] = dict(host="127.0.0.1", port=ports[protocol], security="plain-local", user=fixture["GDS_MAIL_USER"])
        settings = root / "account.json"
        settings.write_text(json.dumps(profile))
        who = cli("accounts", "add", "--settings", settings, secret=auth)["id"]
        cli("accounts", "select", who)
        original_keys = accounts.stored(who)
        assert len(original_keys) == 1
        folder = cli("archive", "create", "Local originals")["id"]
        letter = root / "only.eml"
        # A large local-only MIME literal also makes the abrupt-stop boundary observable.
        mime = b"Subject: private original\r\nContent-Type: application/octet-stream\r\n\r\n" + secrets.token_bytes(14 << 20)
        letter.write_bytes(mime)
        cli("archive", "import", folder, letter)
        letter.unlink()
        letter_id = cli("archive", "list", folder)[0]["id"]
        body, attachment = root / "body.txt", root / "附件.bin"
        body.write_text("Local compose body with attachment")
        attachment_bytes = b"\x00\x80immutable attachment\xff"
        attachment.write_bytes(attachment_bytes)
        draft = cli("server-drafts", "save", "--body-file", body, "--subject", "Draft only", "--to", "recipient@localhost", "--attach", attachment)["id"]
        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as mail:
            mail.login(profile["imap"]["user"], password)
            assert mail.create("Drafts")[0] == "OK"
        with smtplib.SMTP("127.0.0.1",ports["smtp"],timeout=8) as smtp:
            smtp.login(profile["imap"]["user"],password)
            smtp.sendmail("reader@localhost",["reader@localhost"],b"Subject: Rebuild cache\r\nFrom: reader@localhost\r\nTo: reader@localhost\r\nMessage-ID: <rebuild@localhost>\r\n\r\nDownload this again.\r\n")
        headers = cli("headers")
        record = next(row for row in headers["messages"] if row["subject"]=="Rebuild cache")
        locator = ["--uid",record["uid"],"--uid-validity",headers["uid_validity"]]
        remote_raw = cli("receive",*locator,raw=True)
        cli("folders")
        cli("actions", "map", "drafts", "Drafts")
        assert cli("server-drafts", "sync")["conflicts"] == 0
        cli("rules", "save", "--name", "Invoices", "--subject", "invoice", "--move-to", "Archive")
        site = cli("sieve", "configure", "127.0.0.1", "--port", "4190", "--security", "plain-local")
        cli("contacts", "person", "--name", "Private address", "--email", "person@localhost")
        # Two local edits awaiting remote review. They must survive without contacting these services.
        with contextlib.closing(sqlite3.connect(data / "sieve.sqlite3")) as db, db:
            db.execute("INSERT INTO sieve_changes(account,site,prior,activated) SELECT account,site,?,? FROM sieve_sites",
                       ('{"name":"prior","digest":"abc","text":"keep;"}','{"name":"active","digest":"def","text":"discard;"}'))
        peer("PUT","lin.vcf",carddav.vcard("Before restore"),headers={"Content-Type":"text/vcard"})
        book = cli("contacts","carddav","add","--name","Work","--url",dav_url,"--login","lin",password_bytes=dav_password.encode())["id"]
        card = cli("contacts","carddav","cards",book)[0]
        cli("contacts","carddav","edit",book,card["href"],"--revision",card["revision"],
            "--name","Offline person","--email","lin@example.test")
        queued = cli("send", "--queue", "--subject", "Send after review", "--body-file", body,
                     "--to", "recipient@localhost", "--attach", attachment)
        attachment.unlink()
        qid = queued["id"]
        planned = cli("send", "--undo", "--subject", "Stay on hold", "--body-file", body, "--to", "recipient@localhost")["id"]
        assert not received(fixture, "recipient@localhost")

        # Historical readers stored one draft per account as JSON. Keep it next to the modern
        # database to verify the normal migration retains both drafts, without duplicating either.
        draft_store = next((data / "drafts").glob("*.sqlite3"))
        legacy_fields = json.loads(database(draft_store,"SELECT fields FROM drafts WHERE id=?", (draft,))[0][0])
        legacy_fields.update(subject="Draft from single-file version", body="Historical offline note", attachments=[])
        draft_store.with_suffix(".json").write_text(json.dumps(legacy_fields))
        # Store a real historical inbox schema, before the v15 notification tables.
        with contextlib.closing(sqlite3.connect(data / "inbox.sqlite3")) as inbox, inbox:
            inbox.executescript("DROP TABLE mail_desktop_pending; DROP TABLE mail_desktop_targets; PRAGMA user_version=14;")

        # Keep a committed record exclusively in WAL while the backup worker captures all stores.
        spool = data / "spelling.sqlite3"
        with contextlib.closing(sqlite3.connect(spool)) as db:
            assert db.execute("PRAGMA journal_mode=WAL").fetchone() == ("wal",)
            db.execute("CREATE TABLE spelling_settings(id INTEGER PRIMARY KEY CHECK(id=1), language TEXT NOT NULL,skip_quotes INTEGER NOT NULL,skip_code INTEGER NOT NULL)")
            db.execute("INSERT INTO spelling_settings VALUES(1,'de',1,1)")
            db.commit()
            assert spool.with_suffix(".sqlite3-wal").exists()
            made = cli("backup", "create", bundle)
        assert made["version"] == 2 and made["files"] >= 9
        assert made == cli("backup", "inspect", bundle)
        assert "new backup filename" in cli("backup", "create", bundle, ok=False)
        data_bytes = bundle.read_bytes()
        assert password.encode() not in data_bytes and dav_password.encode() not in data_bytes
        assert bundle.stat().st_mode & 0o077 == 0
        damaged = root / "corrupt.gdsbackup"
        def bad(m):
            m["entries"][0]["sha256"] = "0" * 64
            return m
        change_manifest(bundle, damaged, bad)
        assert "Checksum mismatch" in target("backup", "restore", damaged, "--confirm", ok=False)
        assert target("backup", "status")["previous_profile"] is None
        live = restore_boundaries(app, clean, bundle, b"older device")
        assert target("archive", "read", letter_id, raw=True) == mime
        restored = target("accounts", "list")
        assert restored["active"] is None and restored["accounts"][0]["id"] == who and not restored["accounts"][0]["enabled"]
        assert accounts.stored(who) == original_keys
        assert database(live/"accounts.sqlite3", "SELECT credential FROM profiles") == [(NIL,)]
        target("accounts", "enable", who, ok=False)
        target("accounts", "test", who, ok=False)
        target("accounts", "edit", who, "--passwords-stdin", secret=auth)
        target("accounts", "enable", who)
        target("accounts", "select", who)
        assert target("receive","--cached",*locator,raw=True) == remote_raw
        target("clear-bodies","--folder","INBOX")
        target("receive","--cached",*locator,ok=False)
        assert target("receive",*locator,raw=True) == remote_raw
        assert b"SMTP authenticated" in target("accounts", "test", who, raw=True)
        assert accounts.stored(who) > original_keys
        current = target("server-drafts", "show", draft)["local"]
        assert current["body"] == body.read_text() and current["attachments"][0]["name"] == "附件.bin"
        draft_db = next((live / "drafts").glob("*.sqlite3"))
        assert database(draft_db, "SELECT bytes FROM snapshots WHERE draft=?", (draft,)) == [(attachment_bytes,)]
        assert database(draft_db, "SELECT base IS NOT NULL,choice,intent FROM server_drafts WHERE id=?", (draft,)) == [(1,None,None)]
        for _ in range(2):
            drafts = target("server-drafts","list")["drafts"]
            assert [v["subject"] for v in drafts].count("Draft from single-file version") == 1 and len(drafts) == 2
        assert database(live/"inbox.sqlite3","PRAGMA user_version")[0][0] >= 15
        assert database(live/"inbox.sqlite3","SELECT count(*) FROM mail_desktop_pending") == [(0,)]
        assert target("rules", "list")[0]["definition"]["name"] == "Invoices"
        assert target("sieve", "endpoint") == site
        assert json.loads(database(live / "sieve.sqlite3", "SELECT prior FROM sieve_changes")[0][0])["text"] == "keep;"
        assert target("contacts","carddav","list")[0]["blocked"]
        assert uuid.UUID(database(live / "contacts.sqlite3","SELECT slot FROM dav_credential_slots WHERE book=?",(book,))[0][0])
        assert target("contacts","carddav","cards",book)[0]["pending"]["save"]["name"] == "Offline person"
        target("contacts","carddav","sync",book,ok=False)
        assert b"Before restore" in peer("GET","lin.vcf")
        target("contacts","carddav","reconnect",book,password_bytes=dav_password.encode())
        target("contacts","carddav","sync",book)
        assert b"Offline person" in peer("GET","lin.vcf")
        assert database(live / "spelling.sqlite3", "SELECT language FROM spelling_settings") == [("de",)]

        # Scheduled delivery, flush, direct submit/retry, and sent-copy checks cannot bypass the hold.
        for operation in ("submit", "send-now", "retry", "archive", "check"):
            assert "paused" in target("outbox", operation, qid, ok=False)
        assert all(row["restore_review"] for row in target("outbox", "flush"))
        assert not received(fixture, "recipient@localhost")
        target("outbox", "review-restored", qid, ok=False)
        target("outbox", "review-restored", qid, "--confirm")
        assert target("outbox", "submit", qid)["delivery"] == "accepted"
        assert len(received(fixture, "recipient@localhost")) == 1
        target("outbox", "flush")
        assert len(received(fixture, "recipient@localhost")) == 1
        assert target("outbox","show",planned)["message"]["restore_review"]
        print("PASS clean profile, WAL, identical local MIME/draft attachment, J15/CardDAV/Sieve, old keyring isolation, reauthorization, review, real SMTP exactly once")

        old_bundle = root / "format1.gdsbackup"
        def legacy(m):
            return dict(format=m["format"], version=1,files={e["path"]: e["sha256"] for e in m["entries"]})
        change_manifest(bundle, old_bundle, legacy)
        old_env = dict(env, XDG_DATA_HOME=str(root / "version-one-device"))
        assert run(app,old_env,"backup","restore",old_bundle,"--confirm")["contents"]["version"] == 1
        run(app,old_env,"backup","activate")
        assert run(app,old_env,"archive","read",letter_id, raw=True) == mime
        print("PASS version 1 manifest, checksum failure, forced interruption, process exclusion, cancellation and interrupted activation recovery")


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(binary)
    else:
        if loader := os.environ.pop("LD_LIBRARY_PATH", None):
            os.environ["GDS_TEST_BACKUP_APP_LD"] = loader
        accounts.isolated(binary, __file__)
