#!/usr/bin/env python3
"""Microsoft Graph delegated account contract; all network destinations are numeric loopback."""

import json
import os
from pathlib import Path
import secrets
import sqlite3
import subprocess
import sys
import time

import accounts
from desktop_open import wait
from oauth import install_browser
from object_mail_window import window
from graph_server import Fixture, OWNER, SHARED, OTHER, TENANT


def verify_shared_folder_updates(peer, profile, selected, run):
    peer.shared_folders = {"inbox", "reports"}
    report_id = peer.add(SHARED, "Shared folder only", folder="reports")
    assert {row["name"] for row in selected("folders")} == {"INBOX", "INBOX/Reports"}
    nested = "INBOX/Reports"
    selected("download", "set", "--folder", nested, "--headers-only")
    restricted = selected("headers", "--folder", nested)
    (only,) = restricted["messages"]
    assert only["subject"] == "Shared folder only"
    source = ("--folder", nested, "--uid", only["uid"])
    wire = run(
        "--account",
        profile,
        "receive",
        *source,
        "--uid-validity",
        restricted["uid_validity"],
    ).stdout
    assert b"Private Graph body Shared folder only" in wire
    # A previously installed client has a delta token with a $select that omitted changeKey.
    (db,) = (Path(os.environ["XDG_DATA_HOME"]) / "gds-mail").glob("graph-*.sqlite3")
    with sqlite3.connect(db) as mirror:
        assert (
            mirror.execute(
                "UPDATE meta SET k='delta:reports' WHERE k='delta:v2:reports'"
            ).rowcount
            == 1
        )
    starts = len(peer.delta_starts)
    resynced = selected("headers", "--folder", nested)
    assert resynced["uid_validity"] == restricted["uid_validity"]
    assert resynced["messages"][0]["local_id"] == only["local_id"]
    assert any(
        box == "reports" and "changeKey" in fields
        for box, fields in peer.delta_starts[starts:]
    )
    receive = (
        "--account",
        profile,
        "receive",
        *source,
        "--uid-validity",
        restricted["uid_validity"],
    )
    for subject, body in [
        ("Updated report", "Version two"),
        ("Updated report", "Version three"),
    ]:
        peer.revise(SHARED, report_id, subject, body)
        revised = selected("headers", "--folder", nested)
        (latest,) = revised["messages"]
        assert (
            latest["subject"],
            latest["uid"],
            latest["local_id"],
            revised["uid_validity"],
        ) == (subject, only["uid"], only["local_id"], restricted["uid_validity"])
        run(*receive, "--cached", ok=False)
        wire = run(*receive).stdout
        assert body.encode() in wire and run(*receive, "--cached").stdout == wire
    assert any(
        box == "reports" and "changeKey" in fields for box, fields in peer.delta_starts
    )
    peer.revise(SHARED, report_id, "Refreshing report", "Intermediate body")
    selected("headers", "--folder", nested)
    peer.revise_on_read = (report_id, "Final report", "Concurrent edit")
    assert b"messageChanged" in run(*receive, ok=False).stderr
    run(*receive, "--cached", ok=False)
    assert (
        selected("headers", "--folder", nested)["messages"][0]["subject"]
        == "Final report"
    )
    assert b"Concurrent edit" in run(*receive).stdout
    selected("actions", "apply", "read", *source, "--epoch", restricted["uid_validity"])
    assert peer.records[SHARED][report_id][0]["isRead"]
    assert selected("headers")["total"] == 2
    peer.shared_folders.clear()
    assert b"ErrorAccessDenied" in run("--account", profile, "headers", ok=False).stderr
    peer.shared_folders = None


def exercise(binary):
    home = Path(os.environ["HOME"])
    assert str(home.parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    install_browser(home)
    env = dict(os.environ, GDS_MAIL_PYTHON=sys.executable)

    def run(*args, ok=True):
        p = subprocess.run(
            [binary, *map(str, args)], env=env, capture_output=True, timeout=40
        )
        if ok and p.returncode:
            raise AssertionError((args, p.stdout[-400:], p.stderr[-800:]))
        if ok is False:
            assert p.returncode, (args, p.stdout)
        return p

    def cli(*args):
        return json.loads(run(*args).stdout)

    with Fixture().running() as peer, accounts.keyring(secrets.token_urlsafe(16)):

        def authorize(label, target, send, write=True):
            p = home / (label + ".json")
            settings = {
                "name": label,
                "from": OWNER,
                "oauth": {
                    "client_id": "graph-desktop",
                    "provider": "microsoft-graph",
                    "tenant": TENANT,
                    "mailbox": target,
                    "send": send,
                    "write": write,
                    "test_origin": peer.url,
                },
            }
            p.write_text(json.dumps(settings))
            return cli("accounts", "authorize", "--settings", p)["id"]

        profile = authorize("Shared", SHARED, True)
        original_key = accounts.stored(profile)
        peer.browser_mail = OTHER
        peer.browser_upn = "guest@organization.invalid"
        requests = len(peer.requests)
        changed = run(
            "accounts",
            "authorize",
            "--id",
            profile,
            "--settings",
            home / "Shared.json",
            ok=False,
        )
        assert (
            b"accountMismatch" in changed.stderr
            and accounts.stored(profile) == original_key
        )
        assert peer.requests[requests:] == [("GET", "/v1.0/me")]
        # User/mail and the sign-in UPN may legitimately differ in an organization.
        peer.browser_upn = OWNER.upper()
        assert cli("--account", profile, "graph-session")["mailbox"] == SHARED
        peer.browser_mail = OWNER
        peer.browser_upn = OWNER

        def selected(*args):
            return cli("--account", profile, *args)

        caps = selected("graph-session")
        assert (
            caps["mailbox"] == SHARED
            and caps["sendScope"]
            and caps["read"]
            and caps["write"]
            and caps["delegated"]
        )
        verify_shared_folder_updates(peer, profile, selected, run)
        page = selected("headers")
        messages = page["messages"]
        assert {m["subject"] for m in messages} == {"First", "Second"} and page[
            "total"
        ] == 2
        first = next(m for m in messages if m["subject"] == "First")
        obj = next(
            o for o, _ in peer.records[SHARED].values() if o["subject"] == "First"
        )
        uid, epoch = first["uid"], page["uid_validity"]
        assert (
            b"Private Graph body"
            in run(
                "--account", profile, "receive", "--uid", uid, "--uid-validity", epoch
            ).stdout
        )
        peer.remove(
            SHARED,
            next(
                i
                for i, (o, _) in peer.records[SHARED].items()
                if o["subject"] == "Second"
            ),
        )
        peer.add(SHARED, "Third")
        assert {m["subject"] for m in selected("headers")["messages"]} == {
            "First",
            "Third",
        }
        assert (
            next(o for o in selected("headers")["messages"] if o["uid"] == uid)[
                "local_id"
            ]
            == first["local_id"]
        )
        peer.expired = True
        assert selected("headers")["uid_validity"] == epoch and not peer.expired

        def backoff(status):
            count = len(peer.requests)
            peer.busy_status = status
            error = run("--account", profile, "headers", ok=False).stderr
            assert b"Retry after" in error, (status, error)
            assert len(peer.requests) == count + 1
            assert (
                b"Retry after" in run("--account", profile, "headers", ok=False).stderr
            )
            assert len(peer.requests) == count + 1
            wait(
                lambda: run("--account", profile, "headers", ok=None).returncode == 0,
                f"Graph headers recover after HTTP {status}",
            )

        backoff(429)
        backoff(503)
        assert selected("headers")["total"] == 2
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
        assert peer.records[SHARED][obj["id"]][0]["isRead"]
        selected(
            "actions",
            "apply",
            "move",
            "--folder",
            "INBOX",
            "--epoch",
            epoch,
            "--uid",
            uid,
            "--to",
            "Archive",
        )
        assert peer.records[SHARED][obj["id"]][0]["parentFolderId"] == "archive"
        assert (
            selected("headers", "--folder", "Archive")["messages"][0]["local_id"]
            == first["local_id"]
        )
        note = home / "body.txt"
        note.write_text("private delegated send\n")
        outgoing = [
            "--account",
            profile,
            "send",
            "--to",
            OTHER,
            "--bcc",
            OWNER,
            "--subject",
            "Graph reply",
            "--body-file",
            note,
        ]
        peer.delay_sent = True
        sent = cli(*outgoing)
        assert sent["delivery"] == "accepted" and sent["archive"] == "waiting", sent
        assert (
            selected("outbox", "archive", sent["id"])["archive"] == "complete"
            and len(peer.submitted) == 1
        )
        assert peer.submitted == [(SHARED, [OTHER, OWNER])]
        assert all(b"Bcc:" not in raw for _, raw in peer.records[OTHER].values())
        if os.environ.get("GRAPH_NO_GUI") != "1":
            evidence = Path(os.environ.get("GRAPH_EVIDENCE", str(home.parent)))
            evidence.mkdir(parents=True, exist_ok=True)
            window(
                binary,
                profile,
                dict(env),
                home.parent,
                evidence,
                "graph",
                lambda: any(
                    o["subject"].startswith("Re:")
                    for o, _ in peer.records[OTHER].values()
                ),
            )
        peer.busy_after_delivery = True
        ambiguous = json.loads(run(*outgoing, ok=False).stdout)
        assert ambiguous["delivery"] == "unknown" and not peer.busy_after_delivery
        request_count, delivery_count = len(peer.requests), len(peer.submitted)
        selected("outbox", "flush")
        assert selected("outbox", "check", ambiguous["id"])["delivery"] == "unknown"
        assert len(peer.requests) == request_count
        wait(
            lambda: (
                selected("outbox", "check", ambiguous["id"])["delivery"] == "observed"
            ),
            "confirm ambiguous Graph send through the exact Sent copy",
        )
        selected("outbox", "flush")
        assert len(peer.submitted) == delivery_count
        assert (
            sum(
                o["internetMessageId"] == ambiguous["message_id"]
                for o, _ in peer.records[OTHER].values()
            )
            == 1
        )
        submissions = len(peer.submitted)
        peer.send_as = False
        denied = run(*outgoing, ok=False)
        assert (
            "ErrorSendAsDenied" in (denied.stdout + denied.stderr).decode()
            and len(peer.submitted) == submissions
        )
        # Syntactic scopes alone are not evidence of Exchange Send As rights.
        peer.force_readonly = True
        readonly = authorize("ReadOnly", SHARED, True)
        assert not cli("--account", readonly, "graph-session")["sendScope"]
        denied = run("--account", readonly, *outgoing[2:], ok=False)
        assert (
            b"missingDelegatedScope" in denied.stdout + denied.stderr
            and len(peer.submitted) == submissions
        )
        peer.revoked.update(peer.tokens)
        assert (
            b"InvalidAuthenticationToken"
            in run("--account", profile, "headers", ok=False).stderr
        )
        assert (
            b"Private Graph body"
            in run(
                "--account",
                profile,
                "receive",
                "--cached",
                "--folder",
                "Archive",
                "--uid",
                uid,
                "--uid-validity",
                selected("headers", "--cached", "--folder", "Archive")["uid_validity"],
            ).stdout
        )
        peer.force_readonly = False
        peer.lifetime = 1
        personal = authorize("Primary", None, False, False)
        assert cli("--account", personal, "graph-session")["delegated"] is False
        peer.refresh.clear()
        time.sleep(1.1)
        assert (
            "revoked"
            in run("--account", personal, "headers", ok=False).stderr.decode().lower()
        )
        assert not next(
            p["enabled"]
            for p in cli("accounts", "list")["accounts"]
            if p["id"] == personal
        )
        material = b"".join(
            p.read_bytes()
            for p in Path(os.environ["XDG_DATA_HOME"]).joinpath("gds-mail").rglob("*")
            if p.is_file()
        )
        assert not any(
            key.encode() in material for key in [*peer.tokens, *peer.refresh]
        )
        print(
            "PASS private Graph v1.0 fixture, system-browser PKCE, saved credentials, dated/deleted headers, delta paging and HTTP 410 recovery, "
            "cross-process HTTP 429/503 Retry-After, ambiguous 503 submission reconciled with one delivered copy, shared immutable MOVE, MIME and hidden recipients, 202/Sent, Send As denial, reduced grant, revoked token and offline reading"
        )


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(binary)
    else:
        if "GDS_MAIL_TEST_POINTER" in os.environ:
            os.environ["OBJECT_MAIL_POINTER"] = os.environ["GDS_MAIL_TEST_POINTER"]
        accounts.isolated(binary, __file__)
