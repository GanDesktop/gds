#!/usr/bin/env python3
"""Real GreenMail quota and COPYUID, interrupted schema upgrades, and rebuild from damaged FTS5."""

from email import policy
from email.parser import BytesParser
import imaplib
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]
SQL = ROOT / "bin/mail/src/entities/inbox"
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


def run(binary, env, *args, ok=True):
    p = subprocess.run(
        [binary, *map(str, args)], env=env, capture_output=True, timeout=25
    )
    assert (p.returncode == 0) == ok, (args, p.stderr.decode())
    return json.loads(p.stdout) if ok and p.stdout else p.stderr.decode()


def migrations(binary, env, account, raw):
    for version in range(8):
        with tempfile.TemporaryDirectory() as tmp:
            dbpath = Path(tmp) / "gds-mail/inbox.sqlite3"
            dbpath.parent.mkdir()
            db = sqlite3.connect(dbpath)
            db.executescript((SQL / "schema.sql").read_text())
            db.execute("INSERT INTO imap_folders VALUES(?,?,42,2)", (account, "INBOX"))
            for uid, msg in enumerate(raw, 1):
                db.execute(
                    "INSERT INTO imap_messages VALUES(?,?,42,?,?)",
                    (account, "INBOX", uid, msg),
                )
            for v in range(2, version + 1):
                db.executescript((SQL / f"v{v}.sql").read_text())
            db.execute(f"PRAGMA user_version={version}")
            db.commit()
            cfg = env | {"XDG_DATA_HOME": tmp}
            if version == 7:
                # Keep an old confirmed copy distinct from an unrelated duplicate Message-ID.
                db.execute(
                    "INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES(?, 'PriorCopy',43,1)",
                    [account],
                )
                db.execute(
                    "INSERT INTO imap_headers SELECT account,'PriorCopy',43,99,header,size,flags FROM imap_headers WHERE folder='INBOX' AND uid=1"
                )
                db.execute(
                    "INSERT INTO imap_messages SELECT account,'PriorCopy',43,99,raw FROM imap_messages WHERE folder='INBOX' AND uid=1"
                )
                db.execute(
                    "INSERT INTO imap_actions(account,folder,epoch,uid,kind,target,target_epoch,target_uid,state) VALUES(?,'INBOX',42,1,'copy','PriorCopy',43,99,'applied')",
                    [account],
                )
                db.commit()
                # A held SQLite reader makes the migration wait for its final
                # exclusive commit. Kill the actual production process mid-transaction.
                db.execute("BEGIN")
                db.execute("SELECT count(*) FROM imap_headers").fetchone()
                p = subprocess.Popen(
                    [binary, "headers", "--cached"],
                    env=cfg,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                journal = Path(str(dbpath) + "-journal")
                try:
                    deadline = time.monotonic() + 4
                    while not journal.exists() and time.monotonic() < deadline:
                        time.sleep(0.005)
                    assert journal.exists() and p.poll() is None
                    os.kill(p.pid, signal.SIGKILL)
                    p.wait(timeout=5)
                finally:
                    if p.poll() is None:
                        p.kill()
                        p.wait()
                    db.rollback()
                db.close()
                db = sqlite3.connect(dbpath)
                assert db.execute("PRAGMA user_version").fetchone() == (7,)
                assert (
                    db.execute(
                        "SELECT name FROM sqlite_schema WHERE name='imap_memberships'"
                    ).fetchone()
                    is None
                )
                # A conflicting trigger makes SQLite abort after backfilling all members.
                db.execute(
                    "CREATE TRIGGER imap_assign_local_id AFTER INSERT ON imap_headers BEGIN SELECT 1; END"
                )
                db.commit()
                assert "already exists" in run(
                    binary, cfg, "headers", "--cached", ok=False
                )
                assert db.execute("PRAGMA user_version").fetchone() == (7,)
                assert (
                    db.execute(
                        "SELECT name FROM sqlite_schema WHERE name='imap_memberships'"
                    ).fetchone()
                    is None
                )
                db.execute("DROP TRIGGER imap_assign_local_id")
                db.commit()
            page = run(binary, cfg, "headers", "--cached")
            ids = {m["local_id"] for m in page["messages"]}
            assert len(ids) == 2 and all(len(i) == 32 for i in ids)
            if version == 7:
                (prior,) = run(
                    binary, cfg, "headers", "--cached", "--folder", "PriorCopy"
                )["messages"]
                assert prior["local_id"] == next(
                    m["local_id"] for m in page["messages"] if m["uid"] == 1
                )
            assert ids == {
                m["local_id"]
                for m in run(binary, cfg, "headers", "--cached")["messages"]
            }
            assert [
                r[0]
                for r in db.execute(
                    "SELECT raw FROM imap_messages WHERE folder='INBOX' ORDER BY uid"
                )
            ] == raw
            db.close()


def exercise(binary):
    with (
        local_server(False) as (cfg, ports, _),
        imaplib.IMAP4("127.0.0.1", ports["imap"]) as peer,
    ):
        peer.login(cfg["GDS_MAIL_USER"], cfg["GDS_MAIL_PASSWORD"])
        quota = run(binary, cfg, "storage", "quota")
        assert quota == {"supported": True, "resources": []}, quota
        assert peer.setquota("INBOX", "(STORAGE 888)")[0] == "OK"
        quota = run(binary, cfg, "storage", "quota")
        assert any(
            r == {"root": "INBOX", "resource": "STORAGE", "used": 0, "limit": 888}
            for r in quota["resources"]
        ), quota
        raw = [
            f"From: local@localhost\r\nSubject: Storage-{i}\r\nMessage-ID: <same@localhost>\r\n\r\nNeedle{i}\r\n".encode()
            for i in range(2)
        ]
        for message in raw:
            assert peer.append("INBOX", None, None, message)[0] == "OK"
        dbpath = Path(cfg["XDG_DATA_HOME"]) / "gds-mail/inbox.sqlite3"
        page = run(binary, cfg, "headers")
        epoch = page["uid_validity"]
        original = sorted(page["messages"], key=lambda m: m["uid"])
        first, second = [m["local_id"] for m in original]
        assert first != second
        with sqlite3.connect(dbpath) as db:
            key = db.execute("SELECT account FROM imap_folders").fetchone()[0]
        migrations(binary, cfg, key, raw)
        run(binary, cfg, "actions", "create", "CopyTarget")
        run(binary, cfg, "actions", "create", "MoveTarget")
        for kind, dest in [("copy", "CopyTarget"), ("move", "MoveTarget")]:
            (a,) = run(
                binary,
                cfg,
                "actions",
                "apply",
                kind,
                "--folder",
                "INBOX",
                "--epoch",
                epoch,
                "--uid",
                "1",
                "--to",
                dest,
            )
            assert a["state"] == "applied", a
            (r,) = run(binary, cfg, "headers", "--cached", "--folder", dest)["messages"]
            assert r["local_id"] == first
        run(binary, cfg, "actions", "rename", "MoveTarget", "Renamed")
        (r,) = run(binary, cfg, "headers", "--cached", "--folder", "Renamed")[
            "messages"
        ]
        assert r["local_id"] == first
        # A separate real outbox MIME remains byte-identical through the repair.
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / "payload.bin"
            f.write_bytes(b"unique-pending-content\x00\xff")
            title = Path(tmp) / "text"
            title.write_text("Persistent content")
            run(
                binary,
                cfg,
                "send",
                "--queue",
                "--to",
                cfg["GDS_MAIL_USER"],
                "--subject",
                "Retain payload",
                "--body-file",
                title,
                "--attach",
                f,
            )
        qdb = dbpath.parent / "outbox/queue.sqlite3"

        def frozen():
            with sqlite3.connect(qdb) as d:
                return d.execute("SELECT mime FROM messages").fetchone()[0]

        before = frozen()
        # Hold a real read transaction so the submitting process reaches a
        # journaled but uncommitted insertion, including the new MIME bytes.
        with tempfile.TemporaryDirectory() as tmp, sqlite3.connect(qdb) as held:
            f = Path(tmp) / "new.txt"
            f.write_text("attachment from the interrupted submission")
            held.execute("BEGIN")
            held.execute("SELECT count(*) FROM messages").fetchone()
            p = subprocess.Popen(
                [
                    binary,
                    "send",
                    "--queue",
                    "--to",
                    cfg["GDS_MAIL_USER"],
                    "--subject",
                    "Interrupted",
                    "--body-file",
                    f,
                    "--attach",
                    f,
                ],
                env=cfg,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            try:
                deadline = time.monotonic() + 4
                while (
                    not Path(str(qdb) + "-journal").exists()
                    and time.monotonic() < deadline
                ):
                    time.sleep(0.01)
                assert Path(str(qdb) + "-journal").exists() and p.poll() is None
                p.kill()
                p.wait(timeout=5)
            finally:
                if p.poll() is None:
                    p.kill()
                    p.wait()
                held.rollback()
        assert len(run(binary, cfg, "outbox", "list")) == 1
        assert frozen() == before
        folder = run(binary, cfg, "archive", "create", "Protected objects")["id"]
        with tempfile.TemporaryDirectory() as tmp:
            files = []
            for i, data in enumerate(raw):
                path = Path(tmp) / f"original-{i}.eml"
                path.write_bytes(data)
                files.append(path)
            run(binary, cfg, "archive", "import", folder, *files)
        archived = run(binary, cfg, "archive", "list", folder)
        assert len(archived) == 2 and len({m["id"] for m in archived}) == 2
        recovered_mime = [
            subprocess.check_output([binary, "archive", "read", m["id"]], env=cfg)
            for m in archived
        ]
        assert sorted(recovered_mime) == sorted(raw)
        (payload,) = (
            BytesParser(policy=policy.default).parsebytes(before).iter_attachments()
        )
        assert payload.get_payload(decode=True) == b"unique-pending-content\x00\xff"
        repaired = run(binary, cfg, "storage", "repair-index")
        assert repaired["indexed"] == 3 and repaired["pending"] == 0, repaired
        with sqlite3.connect(dbpath) as db:
            originals = list(
                db.execute(
                    "SELECT folder,uid,raw FROM imap_messages ORDER BY folder,uid"
                )
            )
            local_ids = list(
                db.execute(
                    "SELECT folder,uid,local_id FROM imap_memberships ORDER BY folder,uid"
                )
            )
            # Damage only an FTS segment block, leaving the MIME and headers intact.
            assert (
                db.execute(
                    "UPDATE mail_search_text_data SET block=x'ff' WHERE id=(SELECT max(id) FROM mail_search_text_data)"
                ).rowcount
                == 1
            )
        assert "full-text" in run(binary, cfg, "storage", "check", ok=False)
        assert run(binary, cfg, "storage", "repair-index")["indexed"] == 3
        assert run(binary, cfg, "storage", "check")["pending"] == 0
        assert frozen() == before
        with sqlite3.connect(dbpath) as db:
            assert (
                list(
                    db.execute(
                        "SELECT folder,uid,raw FROM imap_messages ORDER BY folder,uid"
                    )
                )
                == originals
            )
            assert (
                list(
                    db.execute(
                        "SELECT folder,uid,local_id FROM imap_memberships ORDER BY folder,uid"
                    )
                )
                == local_ids
            )
        print(
            "PASS schema versions 0–7, killed migration, rollback after failure, duplicate Message-ID, COPY/MOVE/RENAME, real STORAGE quota, damaged FTS rebuild with outgoing attachment preserved"
        )


if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
