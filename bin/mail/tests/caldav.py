"""Exercise two Radicale collections with a second authenticated WebDAV client."""

import base64
import contextlib
import datetime as dt
import json
import os
from pathlib import Path
import secrets
import sqlite3
import subprocess
import sys
import tempfile
import urllib.request

import accounts
import carddav


@contextlib.contextmanager
def calendars(root):
    with carddav.service(root) as (contacts, _, _, password, restart):
        base = contacts.rsplit("/river/", 1)[0]

        def rights(access="rw"):
            (root / "rights").write_text(
                "[principal]\nuser = lin\ncollection = lin\npermissions = RW\n"
                f"[owner]\nuser = lin\ncollection = lin/(home|studio)\npermissions = {access}\n"
                "[editor]\nuser = editor\ncollection = lin/(home|studio)\npermissions = rw\n"
            )
            restart()

        rights()

        def peer(method, target, body=None, *, login="editor", headers=None):
            auth = base64.b64encode(f"{login}:{password}".encode()).decode()
            req = urllib.request.Request(
                target,
                body,
                method=method,
                headers={"Authorization": "Basic " + auth, **(headers or {})},
            )
            with urllib.request.urlopen(req, timeout=8) as r:
                return r.read(), dict(r.headers)

        urls = [base + "/" + n + "/" for n in ("home", "studio")]
        for url in urls:
            peer("MKCALENDAR", url, login="lin")
        yield urls, peer, password, rights


def series(title, uid, begin):
    def fmt(date):
        return date.strftime("%Y%m%dT%H%M%SZ")

    lines = [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "PRODID:-//Another CalDAV Client//EN",
        "BEGIN:VEVENT",
        "UID:" + uid,
        "DTSTAMP:" + fmt(dt.datetime.now(dt.UTC)),
        "DTSTART:" + fmt(begin),
        "DTEND:" + fmt(begin + dt.timedelta(hours=1)),
        "RRULE:FREQ=DAILY;COUNT=3",
        "SUMMARY:" + title,
        "LOCATION:East room",
        "X-PEER-PROPERTY:preserve",
        "BEGIN:VALARM",
        "ACTION:DISPLAY",
        "DESCRIPTION:Reminder",
        "TRIGGER:-PT5M",
        "END:VALARM",
        "END:VEVENT",
        "END:VCALENDAR",
    ]
    return ("\r\n".join(lines) + "\r\n").encode()


def seed(urls, peer):
    tomorrow = (dt.datetime.now(dt.UTC) + dt.timedelta(days=1)).replace(
        minute=0, second=0, microsecond=0
    )
    for n, (url, label) in enumerate(zip(urls, ["Personal plan", "Design review"])):
        peer(
            "PUT",
            url + "weekly.ics",
            series(label, "uid-" + str(n), tomorrow),
            headers={"Content-Type": "text/calendar", "If-None-Match": "*"},
        )
    return tomorrow


def account_env():
    return dict(
        os.environ,
        GDS_MAIL_IMAP_HOST="127.0.0.1",
        GDS_MAIL_IMAP_PORT="51143",
        GDS_MAIL_IMAP_USER="calendar@example.test",
        GDS_MAIL_IMAP_SECURITY="plain-local",
        GDS_MAIL_SMTP_HOST="127.0.0.1",
        GDS_MAIL_SMTP_PORT="51025",
        GDS_MAIL_SMTP_USER="calendar@example.test",
        GDS_MAIL_SMTP_SECURITY="plain-local",
        GDS_MAIL_CALENDAR_PYTHON=os.environ["GDS_TEST_CALENDAR_PYTHON"],
    )


def cli(binary, env, *args, stdin=None, error=None):
    call = subprocess.run(
        [binary, "meetings", "calendars", *args],
        input=stdin,
        text=True,
        capture_output=True,
        env=env,
        timeout=55,
    )
    if error is not None:
        assert call.returncode and error.lower() in call.stderr.lower(), (
            args,
            call.stderr,
        )
        return call.stderr
    assert not call.returncode, (args, call.stderr)
    return json.loads(call.stdout)


def probe(binary, root, urls, peer, pw, rights):
    env = account_env()

    def run(*args, **kw):
        return cli(binary, env, *args, **kw)

    def add(url, name):
        return run("add", "--name", name, "--url", url, "--login", "lin", stdin=pw)[
            "id"
        ]

    first = add(urls[0], "Personal")
    second = add(urls[1], "Studio")
    assert set(s["id"] for s in run("list")) == {first, second}
    assert not cli(binary, env | {"GDS_MAIL_IMAP_USER": "another@example.test"}, "list")

    def events(book=first):
        return run("events", book)["snapshot"]["rows"]

    def edit(e, kind, value=None, **kw):
        return run(
            "edit",
            first,
            "--href",
            e["href"],
            "--rid",
            e["rid"],
            "--etag",
            e["etag"],
            kind,
            *([value] if value is not None else []),
            **kw,
        )

    start = dt.datetime.fromisoformat(events()[0]["start"])
    a, b, c = events()
    edit(b, "move", "invalid time", error="format shown")
    edit(b, "alarm", "bad", error="minutes")
    assert (
        len(events(second)) == 3
        and len({e["title"] for e in events() + events(second)}) == 2
    )
    seen = peer("GET", urls[0] + "weekly.ics")[0]
    assert b"X-PEER-PROPERTY:preserve" in seen
    future = (start + dt.timedelta(days=1, hours=4)).isoformat()
    edit(b, "move", future)
    a2, b2, c2 = events()
    assert (
        a2["start"] == a["start"]
        and b2["rid"] == b["rid"]
        and b2["start"] == future
        and c2["start"] == c["start"]
    )
    assert (
        b2["end"]
        == (dt.datetime.fromisoformat(future) + dt.timedelta(hours=1)).isoformat()
    )
    wire = peer("GET", urls[0] + "weekly.ics")[0]
    assert (
        wire.count(b"BEGIN:VEVENT") == 2
        and b"RECURRENCE-ID:" in wire
        and wire.count(b"RRULE:") == 1
        and b"X-PEER-PROPERTY:preserve" in wire
    )
    edit(b2, "alarm", "20")
    b3 = events()[1]
    assert b3["alarms"] == [int(dt.datetime.fromisoformat(future).timestamp()) - 1200]
    assert b"TRIGGER:-PT20M" in peer("GET", urls[0] + "weekly.ics")[0]
    # Simulate another editor changing the same ETag between preview and submission.
    body, headers = peer("GET", urls[0] + "weekly.ics")
    peer(
        "PUT",
        urls[0] + "weekly.ics",
        body.replace(b"East room", b"West room"),
        headers={"Content-Type": "text/calendar", "If-Match": headers["ETag"]},
    )
    edit(b3, "cancel", error="server version changed")
    assert b"STATUS:CANCELLED" not in peer("GET", urls[0] + "weekly.ics")[0]
    run("sync", first)
    edit(events()[1], "cancel")
    assert len(events()) == 2 and [e["rid"] for e in events()] == [a["rid"], c["rid"]]
    assert (
        b"STATUS:CANCELLED" in peer("GET", urls[0] + "weekly.ics")[0]
        and len(events(second)) == 3
    )
    rights("r")
    run("sync", first)
    snapshot = run("events", first)
    edit(
        events()[0],
        "move",
        future,
        error=("permission" if snapshot["snapshot"]["writable"] is False else "403"),
    )
    assert len(events()) == 2
    rights("")
    run("sync", first, error="denied")
    assert run("events", first)["denied"] == 2 and len(events()) == 2
    rights()
    run("reconnect", first, stdin=pw)
    assert run("events", first)["denied"] == 0
    # A peer cancellation removes a pending alarm before dispatch. Other occurrences stay due once.
    now = dt.datetime.now(dt.UTC).replace(microsecond=0)
    for key in ["kept", "removed"]:
        body = series(key, key, now + dt.timedelta(minutes=3))
        peer(
            "PUT",
            urls[0] + key + ".ics",
            body,
            headers={"Content-Type": "text/calendar"},
        )
    run("sync", first)
    assert {e["title"] for e in events()} >= {"removed", "kept"}
    gone = urls[0] + "removed.ics"
    body, headers = peer("GET", gone)
    peer(
        "PUT",
        gone,
        body.replace(b"SUMMARY:removed", b"STATUS:CANCELLED\r\nSUMMARY:removed"),
        headers={"Content-Type": "text/calendar", "If-Match": headers["ETag"]},
    )
    assert run("due") == ["kept"] and run("due") == []
    run("forget", first)
    assert [s["id"] for s in run("list")] == [second] and peer(
        "GET", urls[0] + "weekly.ics"
    )[0]
    db = Path(os.environ["XDG_DATA_HOME"]) / "gds-mail/calendars.sqlite3"
    with sqlite3.connect(db) as connection:
        assert pw not in str(list(connection.iterdump()))
    # A restored profile on the same real keyring must not reuse the original slot.
    backup = root / "profile.gdsbackup"
    restored = root / "restored"
    restored.mkdir()
    restored_env = env | {"XDG_DATA_HOME": str(restored)}
    for environment, args in [
        (env, ["create", backup]),
        (restored_env, ["restore", backup, "--confirm"]),
        (restored_env, ["activate"]),
    ]:
        subprocess.run(
            [binary, "backup", *args],
            env=environment,
            capture_output=True,
            check=True,
            timeout=20,
        )
    assert cli(binary, restored_env, "events", second)["denied"] == 2
    cli(binary, restored_env, "sync", second, error="password")
    cli(binary, restored_env, "reconnect", second, stdin=pw)
    assert cli(binary, restored_env, "events", second)["denied"] == 0
    print(
        "Two Radicale calendars, second-client recurrence move and cancellation, conditional writes, per-occurrence display alarms, read-only/revoked/restored permissions, account isolation and idempotent reminders passed."
    )


def main():
    binary = Path(sys.argv[1]).resolve()
    if "--private-session" not in sys.argv:
        os.environ["GDS_TEST_CALENDAR_PYTHON"] = os.environ["GDS_MAIL_CALENDAR_PYTHON"]
        subprocess.run(
            [
                os.environ["GDS_TEST_CALENDAR_PYTHON"],
                "-B",
                Path(__file__).with_name("caldav_dates.py"),
            ],
            check=True,
        )
        return accounts.isolated(binary, __file__)
    with (
        tempfile.TemporaryDirectory(dir=os.environ["HOME"]) as work,
        accounts.keyring(secrets.token_hex(12)),
        calendars(Path(work)) as (urls, peer, password, rights),
    ):
        seed(urls, peer)
        probe(binary, Path(work), urls, peer, password, rights)


if __name__ == "__main__":
    main()
