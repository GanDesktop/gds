#!/usr/bin/env python3
"""Seed a new, isolated 100,000-header cache for offline list navigation QA.

Run under the GDS development shell:
  python3 bin/mail/tests/list_scale.py /path/to/gds-mail NEW-DIRECTORY
Run the printed command in a private Wayland session, click the three column
headers, and run "list_scale.py --check NEW-DIRECTORY" to verify all indexed keys.
"""
import json
import os
import shlex
import sqlite3
import subprocess
import sys
from datetime import datetime, timedelta, timezone
from email.utils import format_datetime
from pathlib import Path
from time import monotonic
from statistics import median


def prepare(binary, destination, count=100_000):
    destination.mkdir(mode=0o700)
    data = destination / "data"
    env = {
        "XDG_DATA_HOME": str(data),
        "GDS_MAIL_IMAP_HOST": "127.0.0.1", "GDS_MAIL_IMAP_PORT": "61483",
        "GDS_MAIL_IMAP_USER": "reader@example.test", "GDS_MAIL_IMAP_SECURITY": "plain-local",
    }
    cli_env = {k: v for k, v in os.environ.items() if not k.startswith("GDS_MAIL_")}
    cli_env.update(env, HOME=str(destination), XDG_CONFIG_HOME=str(destination / "config"),
                   DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(destination / "no-bus"))
    result = subprocess.run([binary, "headers", "--cached"], env=cli_env, capture_output=True,
                            text=True, check=False, timeout=20)
    assert "No saved mailbox" in result.stderr, result.stderr
    db = data / "gds-mail/inbox.sqlite3"
    account = json.dumps(["IMAP", "127.0.0.1", 61483, "reader@example.test"], separators=(",", ":"))
    epoch = 203
    start = monotonic()
    date = datetime(2025, 1, 1, tzinfo=timezone.utc)
    # All 100k keys are deliberately independent of UID. Two recurring identical
    # display names exercise address tie-breaking, including on deep result pages.
    def headers():
        for uid in range(1, count + 1):
            subject_key = (uid * 71_029) % count
            when = format_datetime(date + timedelta(seconds=(uid * 59_843) % count))
            sender = ("Alex", "Robin")[uid % 2]
            raw = (f"From: {sender} <u{uid:06}@example.test>\r\n"
                   f"Subject: Item {subject_key:06} (UID {uid:06})\r\n"
                   f"Date: {when}\r\nMessage-ID: <{uid}@example.test>\r\n\r\n").encode()
            yield account, epoch, uid, raw, len(raw)
    with sqlite3.connect(db) as connection:
        connection.execute("PRAGMA foreign_keys=ON")
        connection.execute("INSERT INTO imap_folders VALUES (?,'INBOX',?,?,1,?)",
                           (account, epoch, count, count))
        connection.execute("INSERT INTO imap_mailboxes VALUES (?,'INBOX','/',1,'[]',1)", (account,))
        connection.execute("INSERT INTO imap_folders VALUES (?,'Reference',204,0,NULL,0)", (account,))
        connection.execute("INSERT INTO imap_mailboxes VALUES (?,'Reference','/',1,'[]',1)", (account,))
        connection.executemany("INSERT INTO imap_headers VALUES (?,'INBOX',?,?,?,?,'[]')", headers())
    print(f"{count:,} summaries in {monotonic()-start:.2f}s", flush=True)
    argv = ["env", *(f"{k}={v}" for k,v in env.items()), str(binary), "--offline"]
    print(shlex.join(argv))
    return argv


def verify(destination):
    database = destination / "data/gds-mail/inbox.sqlite3"
    with sqlite3.connect(database.as_uri() + "?mode=ro", uri=True) as conn:
        account, folder, epoch, total = conn.execute(
            "SELECT account,folder,uid_validity,server_count FROM imap_folders WHERE folder='INBOX'"
        ).fetchone()
        assert total == 100_000
        indexed, = conn.execute("SELECT count(*) FROM imap_list_entries WHERE list_subject IS NOT NULL").fetchone()
        assert indexed == total, f"Only {indexed} of {total} headers have been prepared"
        orders = {
            "list_subject": lambda uid: (uid * 71_029) % total,
            "list_date": lambda uid: (uid * 59_843) % total,
            "list_sender": lambda uid: (uid % 2, uid),
        }
        for key, expected in orders.items():
            query = (f"SELECT uid FROM imap_list_entries WHERE account=? AND folder=? AND epoch=? "
                     f"ORDER BY {key} DESC,uid DESC LIMIT 20 OFFSET ?")
            params = (account, folder, epoch, 90_000)
            plan = conn.execute("EXPLAIN QUERY PLAN " + query, params).fetchall()
            assert any("COVERING INDEX" in line[-1] for line in plan), plan
            assert all("TEMP B-TREE" not in line[-1] for line in plan), plan
            rows = sorted(range(1, total + 1), key=expected, reverse=True)[90_000:90_020]
            timings = []
            for _ in range(20):
                start = monotonic()
                assert [r[0] for r in conn.execute(query, params)] == rows
                timings.append(1000 * (monotonic() - start))
            print(f"{key}: deep page agrees with independent sort. SQL median {median(timings):.2f} ms")


if __name__ == "__main__":
    if sys.argv[1] == "--check":
        verify(Path(sys.argv[2]).resolve())
    else:
        prepare(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
