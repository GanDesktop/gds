#!/usr/bin/env python3
"""Private TLS EWS endpoint, isolated keyring and optionally native desktop."""

from email.parser import BytesHeaderParser
import json
from email.message import EmailMessage
from email.parser import BytesParser
from email.policy import SMTP
import os
import re
from pathlib import Path
import secrets
import sqlite3
import subprocess
import sys
import time

import accounts
from ews_server import Service, OWNER, LOGIN, SHARED, OTHER
from object_mail_window import window


def meeting_mail(peer, selected, raw):
    folder = ("--folder", "Archive")
    box = peer.folder(SHARED, "archive")

    def add(kind, method=None):
        msg = EmailMessage(policy=SMTP)
        msg["From"], msg["To"], msg["Subject"] = OTHER, SHARED, kind
        msg["Message-ID"] = f"<{kind}@lab.invalid>"
        msg.set_content(f"Private Exchange {kind} notice." +
                        (" Preliminaryagenda." if kind == "MeetingRequest" else ""))
        if method:
            organizer, attendee = (
                (SHARED, OTHER) if method == "REPLY" else (OTHER, SHARED)
            )
            lines = [
                "BEGIN:VCALENDAR",
                "VERSION:2.0",
                "PRODID:-//Exchange fixture//EN",
                f"METHOD:{method}",
                "BEGIN:VEVENT",
                "UID:review@lab.invalid",
                "DTSTAMP:20260310T080000Z",
                "DTSTART:20260312T110000Z",
                "DTEND:20260312T120000Z",
                "SUMMARY:Release review",
                f"ORGANIZER:mailto:{organizer}",
                f"ATTENDEE:mailto:{attendee}",
                "END:VEVENT",
                "END:VCALENDAR",
                "",
            ]
            msg.add_attachment(
                "\r\n".join(lines).encode(),
                maintype="text",
                subtype="calendar",
                filename="review.ics",
                params={"method": method},
            )
        wire = msg.as_bytes()
        return peer.add(SHARED, wire=wire, box="archive", item_type=kind), wire

    request = add("MeetingRequest", "REQUEST")
    # This folder was scanned by an older client while the request already existed.
    (mirror,) = (Path(os.environ["XDG_DATA_HOME"]) / "gds-mail").glob("ews-*.sqlite3")
    with sqlite3.connect(mirror) as db:
        db.execute(
            "INSERT OR REPLACE INTO meta VALUES (?,?)",
            ("ews:" + box, f"{peer.generation}:{len(peer.changes[box])}"),
        )
    notices = {
        "MeetingRequest": request,
        "MeetingMessage": add("MeetingMessage"),
        "MeetingResponse": add("MeetingResponse", "REPLY"),
        "MeetingCancellation": add("MeetingCancellation", "CANCEL"),
    }
    add("CalendarItem")
    selected("download", "set", *folder, "--headers-only")
    page = selected("headers", *folder)
    rows = {r["subject"]: r for r in page["messages"]}
    assert rows.keys() == notices.keys(), rows.keys()
    epoch = page["uid_validity"]
    for kind, (_, wire) in notices.items():
        uid = rows[kind]["uid"]
        assert not rows[kind]["body_cached"]
        assert raw("receive", *folder, "--uid-validity", epoch, "--uid", uid) == wire
        assert (
            raw("receive", *folder, "--uid-validity", epoch, "--uid", uid, "--cached")
            == wire
        )
        if kind in ("MeetingRequest", "MeetingCancellation"):
            prompt = selected(
                "meetings", "show", *folder, "--epoch", epoch, "--uid", uid
            )
            assert prompt["event"]["uid"] == "review@lab.invalid"
            assert prompt["event"]["method"] == (
                "request" if kind == "MeetingRequest" else "cancel"
            )
            assert SHARED in prompt["identities"]
    first = rows["MeetingRequest"]
    assert [hit["uid"] for hit in selected("search", "Preliminaryagenda", *folder)] == [first["uid"]]
    selected(
        "actions",
        "label",
        "--scope",
        "local",
        "--name",
        "planning",
        *folder,
        "--epoch",
        epoch,
        "--uid",
        first["uid"],
    )
    # A v16 installation has fully cached originals, but no provider revisions.
    with sqlite3.connect(mirror.with_name("inbox.sqlite3")) as db:
        db.execute("DROP TABLE imap_object_versions")
        db.execute("PRAGMA user_version=16")
    read = ("receive", *folder, "--uid-validity", epoch, "--uid", first["uid"])
    msg = BytesParser(policy=SMTP).parsebytes(request[1])
    msg.replace_header("Subject", "Rescheduled review")
    msg.get_body(preferencelist=("plain",)).set_content("Confirmedagenda for the rescheduled meeting.")
    (calendar,) = msg.iter_attachments()
    changed = calendar.get_payload(decode=True).replace(b"T110000Z", b"T113000Z")
    calendar.set_content(
        changed,
        maintype="text",
        subtype="calendar",
        filename="review.ics",
        params={"method": "REQUEST"},
    )
    revised_wire = msg.as_bytes()
    peer.mail[request[0]][1] = revised_wire
    peer.mail[request[0]][2] = True
    peer.mail[request[0]][3] += 1
    peer.changes[box].append(("Update", request[0]))
    peer.remove(notices["MeetingResponse"][0])
    selected("download", "inherit", *folder)
    peer.unavailable_mime.add(request[0])
    # Offline callers may read the last observed version until the new metadata is known.
    calls = len(peer.calls)
    assert raw(*read, "--cached") == request[1] and len(peer.calls) == calls
    updated = selected("headers", *folder)
    remaining = {r["subject"]: r for r in updated["messages"]}
    assert remaining.keys() == {
        "MeetingCancellation",
        "MeetingMessage",
        "Rescheduled review",
    }
    row = remaining["Rescheduled review"]
    assert (row["uid"], row["local_id"]) == (first["uid"], first["local_id"])
    assert r"\Seen" in row["flags"] and not row["body_cached"]
    assert any(
        label["scope"] == "local" and label["name"] == "planning"
        for label in row["labels"]
    )
    assert b"offline" in raw(*read, "--cached", ok=False)
    assert not selected("search", "Preliminaryagenda", *folder)
    assert b"ErrorAccessDenied" in raw(*read, ok=False)
    assert b"offline" in raw(*read, "--cached", ok=False)
    peer.unavailable_mime.clear()
    # A newer version can arrive between the header refresh and the on-demand MIME read.
    peer.mail[request[0]][3] += 1
    peer.changes[box].append(("Update", request[0]))
    assert b"ErrorStaleObject" in raw(*read, ok=False)
    assert b"offline" in raw(*read, "--cached", ok=False)
    recovered = selected("headers", *folder)
    assert next(r["body_cached"] for r in recovered["messages"] if r["uid"] == first["uid"])
    calls = len(peer.calls)
    assert raw(*read, "--cached") == revised_wire and len(peer.calls) == calls
    selected("headers", *folder)
    calls = len(peer.calls)
    assert raw(*read, "--cached") == revised_wire and len(peer.calls) == calls
    assert [hit["uid"] for hit in selected("search", "Confirmedagenda", *folder)] == [first["uid"]]
    prompt = selected(
        "meetings", "show", *folder, "--epoch", epoch, "--uid", first["uid"]
    )
    assert prompt["event"]["start"] == "20260312T113000Z"
    print(
        "PASS four EWS meeting types, legacy cursor and v16 cache, unchanged UID, read flag, "
        "rescheduled MIME, stale/failed read recovery, offline access and deletion"
    )


def uncertain_gateway_submission(peer, selected, body, *, retry_after):
    subject = "Gateway acknowledgement " + (
        "missing" if retry_after is None else "interrupted"
    )
    item = selected(
        "send", "--queue", "--to", OTHER, "--subject", subject, "--body-file", body
    )
    creates = peer.calls.count("CreateItem")
    peer.http_failures["CreateItem"] = (503, retry_after, True)
    started = time.monotonic()
    response = selected("outbox", "submit", item["id"])
    requests = len(peer.calls)
    selected("outbox", "flush")
    assert len(peer.calls) == requests, "a new process ignored the HTTP gateway backoff"
    assert sum(row[2] == subject for row in peer.sends) == 1
    if retry_after is not None:
        time.sleep(int(retry_after) + 0.1)
        # Exercise the normal background flush, which used to retry a committed CreateItem.
        selected("outbox", "flush")
    state = selected("outbox", "show", item["id"])
    deliveries = sum(row[2] == subject for row in peer.sends)
    assert response["delivery"] == "unknown" and deliveries == 1, (
        f"HTTP 503 after committed CreateItem recorded {response['delivery']}, "
        f"{deliveries} copies reached the recipient"
    )
    assert peer.calls.count("CreateItem") == creates + 1
    assert len([a for a in state["attempts"] if a["operation"] == "smtp"]) == 1
    if retry_after is not None:
        assert (
            state["message"]["delivery"] == "observed"
            and state["message"]["archive"] == "complete"
        )
        assert "FindItem" in peer.calls[requests:]
        selected("outbox", "flush")
        assert peer.calls.count("CreateItem") == creates + 1
    else:
        assert state["message"]["delivery"] == "unknown"
        countdown = re.search(
            r"Retry after (\d+) seconds", state["message"]["archive_detail"]
        )
        assert (
            countdown and 30 - (time.monotonic() - started) <= int(countdown[1]) <= 31
        )

    matching = [
        folder
        for folder, raw, _, _ in peer.mail.values()
        if BytesHeaderParser().parsebytes(raw)["Message-ID"] == item["message_id"]
    ]
    assert sorted(matching) == sorted(
        (peer.folder(OTHER, "inbox"), peer.folder(SHARED, "sentitems"))
    )


def confirmed_throttling(peer, selected, body):
    for response in ("HTTP 429", "SOAP ErrorServerBusy"):
        item = selected(
            "send", "--queue", "--to", OTHER, "--subject", response, "--body-file", body
        )
        count = len(peer.sends)
        if response == "HTTP 429":
            peer.http_failures["CreateItem"] = (429, "1", False)
        else:
            peer.faults["CreateItem"] = ("ErrorServerBusy", "Server busy", 1000)
        result = selected("outbox", "submit", item["id"])
        assert result["delivery"] == "deferred" and len(peer.sends) == count
        time.sleep(1.1)
        selected("outbox", "flush")
        row = selected("outbox", "show", item["id"])
        assert (
            row["message"]["delivery"] == "accepted"
            and row["message"]["archive"] == "complete"
        )
        assert len(peer.sends) == count + 1 and peer.sends[-1][2] == response


def exercise(binary):
    home = Path(os.environ["HOME"])
    assert str(home.parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    env = dict(os.environ, GDS_MAIL_PYTHON=sys.executable)

    def invoke(*args, secret=None):
        return subprocess.run(
            [binary, *map(str, args)],
            input=json.dumps({"imap": secret}).encode() if secret is not None else None,
            capture_output=True,
            timeout=35,
            env=env,
        )

    def run(*args, secret=None, ok=True):
        result = invoke(*args, secret=secret)
        assert (result.returncode == 0) == ok, (
            args,
            result.stdout[-600:],
            result.stderr[-800:],
        )
        return result.stdout if ok else result.stdout + result.stderr

    def cli(*args, **kw):
        return json.loads(run(*args, **kw))

    for f in ["service", "other"]:
        (home / f).mkdir()
    with (
        Service(home / "service").running() as peer,
        Service(home / "other").running() as isolated,
        accounts.keyring(secrets.token_urlsafe(18)),
    ):

        def config(host, target, send=True, write=True):
            return {
                "name": "On-premises Exchange",
                "from": OWNER,
                "ews": {
                    "url": host.url,
                    "user": LOGIN,
                    "mailbox": target,
                    "write": write,
                    "send": send,
                },
                "network": {"mode": "direct", "ca_file": host.cert},
            }

        def save(cfg, name):
            file = home / (name + ".json")
            file.write_text(json.dumps(cfg))
            return file

        test = save(config(peer, SHARED), "shared")
        profile = cli("accounts", "add", "--settings", test, secret=peer.pw)["id"]

        def selected(*args):
            return cli("--account", profile, *args)

        def raw(*args, **kw):
            return run("--account", profile, *args, **kw)

        cap = selected("ews-session")
        assert (
            cap["read"]
            and cap["write"]
            and cap["sendRequested"]
            and cap["delegated"]
            and cap["mailbox"] == SHARED
            and cap["serverVersion"]["MajorVersion"] == "15"
        )
        page = selected("headers")
        assert {r["subject"] for r in page["messages"]} == {"First", "Second"}
        first = next(r for r in page["messages"] if r["subject"] == "First")
        uid = first["uid"]
        epoch = page["uid_validity"]
        read = ("receive", "--uid", uid, "--uid-validity", epoch)
        assert b"Private EWS body" in raw(*read)
        peer.remove(peer.second)
        peer.add(SHARED, "Third")
        assert {r["subject"] for r in selected("headers")["messages"]} == {
            "First",
            "Third",
        }
        peer.generation += 1
        rebuilt = selected("headers")
        assert (
            rebuilt["uid_validity"] == epoch
            and next(r for r in rebuilt["messages"] if r["uid"] == uid)["local_id"]
            == first["local_id"]
        )
        meeting_mail(peer, selected, raw)
        peer.busy = True
        assert b"ErrorServerBusy" in raw("headers", ok=False)
        count = len(peer.calls)
        assert b"Retry after" in raw("headers", ok=False) and len(peer.calls) == count
        time.sleep(1.3)
        selected(
            "actions",
            "apply",
            "read",
            "--folder",
            "INBOX",
            "--epoch",
            epoch,
            "--uid",
            uid,
        )
        assert peer.mail[peer.first][2]
        body = home / "body.txt"
        body.write_text("Delegated test body\n")
        outgoing = (
            "send",
            "--to",
            OTHER,
            "--bcc",
            OWNER,
            "--subject",
            "Delegated test",
            "--body-file",
            body,
        )
        sent = selected(*outgoing)
        assert sent["delivery"] == "accepted" and sent["archive"] == "complete", sent
        assert peer.sends == [(SHARED, [OTHER, OWNER], "Delegated test")]
        if os.environ.get("EWS_NO_GUI") != "1":
            evidence = Path(os.environ.get("EWS_EVIDENCE", home.parent))
            evidence.mkdir(exist_ok=True, parents=True)
            window(
                binary,
                profile,
                dict(env),
                home.parent,
                evidence,
                "ews",
                lambda: any(s.startswith("Re:") for _, _, s in peer.sends),
            )
        uncertain_gateway_submission(peer, selected, body, retry_after="2")
        confirmed_throttling(peer, selected, body)
        deliveries = len(peer.sends)
        peer.delegate = False
        assert (
            b"ErrorSendAsDenied" in raw(*outgoing, ok=False)
            and len(peer.sends) == deliveries
        )
        denied = selected("send", "--queue", *outgoing[1:])
        named_denial = "Cannot submit on behalf of the shared mailbox."
        peer.faults["CreateItem"] = ("ErrorSendAsDenied", named_denial)
        selected("outbox", "flush")
        refused = selected("outbox", "show", denied["id"])
        delay_ms = 2500
        peer.faults["GetFolder"] = (
            "ErrorServerBusy",
            "Mailbox concurrency budget exhausted.",
            delay_ms,
        )
        busy_error = raw("headers", ok=False).decode()
        count = len(peer.calls)
        probe = invoke("--account", profile, "headers")
        print(
            f"Immediate retry in a new CLI process: exit={probe.returncode}, HTTPS requests={len(peer.calls) - count}."
        )
        print(
            f"HTTP 500 CreateItem: {refused['message']['delivery']} / {refused['message']['detail']}; "
            f"HTTP 500 GetFolder: {busy_error.strip()}",
            flush=True,
        )
        assert (
            refused["message"]["delivery"] == "rejected"
            and "ErrorSendAsDenied" in refused["message"]["detail"]
        )
        assert (
            named_denial in refused["message"]["detail"]
            and len(peer.sends) == deliveries
        )
        assert (
            "ErrorServerBusy" in busy_error
            and "Mailbox concurrency budget exhausted" in busy_error
        )
        assert (
            probe.returncode != 0
            and b"Retry after" in probe.stderr
            and len(peer.calls) == count
        )
        time.sleep(delay_ms / 2000)
        assert b"Retry after" in raw("headers", ok=False) and len(peer.calls) == count
        time.sleep(delay_ms / 2000 + 0.1)
        assert selected("headers")["messages"] and len(peer.calls) > count
        creates = peer.calls.count("CreateItem")
        selected("outbox", "flush")
        assert (
            peer.calls.count("CreateItem") == creates and len(peer.sends) == deliveries
        )
        attempts = [
            (x["operation"], x["result"])
            for x in selected("outbox", "show", denied["id"])["attempts"]
        ]
        assert (
            attempts.count(("smtp", "rejected")) == 1
            and sum(op == "smtp" for op, _ in attempts) == 1
        ), attempts
        print(
            "PASS persisted HTTP 500 SOAP backoff across CLI processes and resumed after the supplied interval; "
            "Send As denial recorded one rejected attempt and sent no message."
        )
        peer.write = False
        assert not selected("ews-session")["write"]
        unchanged = len(isolated.calls)
        changed = save(config(isolated, SHARED), "changed-service")
        assert b"password again" in run(
            "accounts", "edit", profile, "--settings", changed, ok=False
        )
        assert len(isolated.calls) == unchanged
        different = cli("accounts", "add", "--settings", changed, secret=isolated.pw)[
            "id"
        ]
        page2 = cli("--account", different, "headers")
        assert {r["subject"] for r in page2["messages"]} == {"First", "Second"}
        assert not {r["local_id"] for r in page2["messages"]} & {
            r["local_id"] for r in rebuilt["messages"]
        }
        uncertain_gateway_submission(
            isolated,
            lambda *args: cli("--account", different, *args),
            body,
            retry_after=None,
        )
        print(
            "PASS committed EWS CreateItem followed by HTTP 503 stays uncertain, survives restart, "
            "and is confirmed once in Sent without resubmission. Unhinted 503 backs off for 30 seconds. "
            "Explicit SOAP busy and HTTP 429 retry once after the server delay."
        )
        wrong_ca = config(isolated, SHARED)
        wrong_ca["network"]["ca_file"] = peer.cert
        test_ca = cli(
            "accounts",
            "add",
            "--settings",
            save(wrong_ca, "wrong-ca"),
            secret=isolated.pw,
        )["id"]
        assert b"CERTIFICATE_VERIFY_FAILED" in run(
            "--account", test_ca, "ews-session", ok=False
        )
        ro = cli(
            "accounts",
            "add",
            "--settings",
            save(config(peer, None, False, False), "primary"),
            secret=peer.pw,
        )["id"]
        caps = cli("--account", ro, "ews-session")
        assert (
            caps["mailbox"] == OWNER
            and not caps["delegated"]
            and not caps["sendRequested"]
        )
        assert b"disabled" in run("accounts", "test", ro, "smtp", ok=False)
        assert len(peer.sends) == deliveries
        peer.revoked = True
        assert b"Unauthorized" in raw("headers", ok=False)
        assert b"Private EWS body" in raw(*read, "--cached")
        blobs = b"".join(
            p.read_bytes()
            for p in (Path(os.environ["XDG_DATA_HOME"]) / "gds-mail").rglob("*")
            if p.is_file()
        )
        assert peer.pw.encode() not in blobs and isolated.pw.encode() not in blobs
        print(
            "PASS independent TLS EWS SOAP contract: Basic, owner and delegated folders, item cursors and deleted items, invalid state rebuild, persisted backoff, cached MIME, conditional read status, SendAndSaveCopy, exact Sent copy, hidden recipients, Send As denial, account/host/keyring separation, wrong CA, revoked credentials, independent recipients and offline reading"
        )


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(binary)
    else:
        if ptr := os.environ.get("GDS_MAIL_TEST_POINTER"):
            os.environ["OBJECT_MAIL_POINTER"] = ptr
        accounts.isolated(binary, __file__)
