#!/usr/bin/env python3
"""Private TLS EWS endpoint, isolated keyring and optionally native desktop."""

import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time

import accounts
from ews_server import Service, OWNER, LOGIN, SHARED, OTHER
from object_mail_window import window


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
