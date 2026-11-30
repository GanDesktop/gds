#!/usr/bin/env python3
"""A09 on private Stalwart, Secret Service, D-Bus and Sway. Requires STALWART_BIN (0.15.x)."""

import json
import os
from email import policy
from email.parser import BytesParser
from pathlib import Path
import secrets
import sqlite3
import subprocess as sp
import sys
import time

import accounts
from jmap_server import Stalwart
from desktop_open import windows
from notifications import process, wait

CORE = "urn:ietf:params:jmap:core"
MAIL = "urn:ietf:params:jmap:mail"


def exercise(binary):
    root = Path(os.environ["HOME"]).parent
    assert str(root) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    env = dict(
        os.environ,
        GDS_MAIL_PYTHON=sys.executable,
        LC_ALL="C.UTF-8",
        LANGUAGE="en",
        DBUS_SYSTEM_BUS_ADDRESS="unix:path=" + str(root / "no-system-bus"),
    )
    evidence = (
        Path(os.environ["JMAP_EVIDENCE"]) if os.environ.get("JMAP_EVIDENCE") else root
    )
    evidence.mkdir(parents=True, exist_ok=True)

    def cli(*args, stdin=None, ok=True):
        result = sp.run(
            [binary, *map(str, args)],
            input=stdin,
            env=env,
            capture_output=True,
            timeout=40,
        )
        if ok and result.returncode:
            raise AssertionError((args, result.stdout[-512:], result.stderr[-512:]))
        return result

    def cmd(*args, **kw):
        return json.loads(cli(*args, **kw).stdout)

    with (
        Stalwart(root / "stalwart") as server,
        accounts.keyring(secrets.token_urlsafe(16)),
    ):
        alice, bob = server.mails

        def session(user):
            return server.request("/.well-known/jmap", user, server.password)

        def api(user, method, **params):
            aid = session(user)["primaryAccounts"][MAIL]
            result = server.request(
                "/jmap/",
                user,
                server.password,
                json.dumps(
                    dict(
                        using=[CORE, MAIL],
                        methodCalls=[[method, dict(accountId=aid, **params), "p"]],
                    )
                ).encode(),
            )["methodResponses"][0]
            assert result[0] == method, result
            return result[1]

        def add(label, user, aid=None):
            p = root / (label + ".json")
            j = {"session_url": server.url + "/.well-known/jmap", "user": user}
            if aid:
                j["account_id"] = aid
            p.write_text(json.dumps({"name": label, "from": user, "jmap": j}))
            return cmd(
                "accounts",
                "add",
                "--settings",
                p,
                stdin=json.dumps({"imap": server.password}).encode(),
            )["id"]

        a, b = add("Alice", alice), add("Bob", bob)

        def mail(profile, *args, **kw):
            return cmd("--account", profile, *args, **kw)

        caps = mail(a, "jmap-session")
        assert caps["submission"] and not caps["readOnly"], caps
        assert mail(b, "headers")["total"] == 0
        source = root / "note.txt"
        source.write_text("A09 private message body\n")
        subject = "JMAP 实际投递"

        def send(profile, to, title, ok=True):
            return mail(
                profile,
                "send",
                "--to",
                to,
                "--subject",
                title,
                "--body-file",
                source,
                ok=ok,
            )

        item = send(a, bob, subject)
        assert item["delivery"] == "accepted" and item["archive"] == "complete", item

        def received():
            data = mail(b, "headers")
            return data if data["total"] == 1 else None

        data = wait(received, "JMAP local recipient did not receive the message")
        row = data["messages"][0]
        epoch = data["uid_validity"]
        uid = row["uid"]
        assert row["subject"] == subject, row
        raw = cli(
            "--account", b, "receive", "--uid", uid, "--uid-validity", epoch
        ).stdout
        assert (
            BytesParser(policy=policy.default)
            .parsebytes(raw)
            .get_body(("plain",))
            .get_content()
            .strip()
            == "A09 private message body"
        )

        def boxes():
            return {box["name"]: box["id"] for box in api(bob, "Mailbox/get")["list"]}

        mailbox = next(
            box["id"]
            for box in api(bob, "Mailbox/get")["list"]
            if box["role"] == "inbox"
        )
        email = api(bob, "Email/query", filter={"inMailbox": mailbox})["ids"][0]
        for name in ["Keep", "Chosen"]:
            mail(b, "actions", "create", name)
        ids = boxes()
        # Another client adds a second membership before moving only INBOX to Chosen.
        result = api(
            bob, "Email/set", update={email: {"mailboxIds/" + ids["Keep"]: True}}
        )
        assert email in result["updated"]
        saved = mail(b, "headers", "--folder", "Keep")["messages"][0]
        assert saved["local_id"] == row["local_id"]
        mail(b, "headers")
        mail(
            b,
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
            "Chosen",
        )
        current = api(bob, "Email/get", ids=[email], properties=["id", "mailboxIds"])[
            "list"
        ][0]
        assert set(current["mailboxIds"]) == {ids["Chosen"], ids["Keep"]}, current
        assert mail(b, "headers")["total"] == 0
        chosen = mail(b, "headers", "--folder", "Chosen")
        assert chosen["messages"][0]["local_id"] == row["local_id"]
        store = Path(env["XDG_DATA_HOME"]) / "gds-mail"
        mirrors = []
        for path in store.glob("jmap-*.sqlite3"):
            with sqlite3.connect(path) as db:
                if not db.execute(
                    "SELECT 1 FROM sqlite_master WHERE name='meta'"
                ).fetchone():
                    continue
                if db.execute("SELECT v FROM meta WHERE k='account'").fetchone() == (
                    session(bob)["primaryAccounts"][MAIL],
                ):
                    mirrors.append(path)
        assert len(mirrors) == 1
        with sqlite3.connect(mirrors[0]) as db:
            assert db.execute("SELECT v FROM meta WHERE k='syncMode'").fetchone() == (
                "changes",
            )
            db.execute(
                "UPDATE meta SET v='expired-cursor-from-other-server' WHERE k='state'"
            )
        rebuilt = mail(b, "headers", "--folder", "Chosen")
        assert (
            rebuilt["messages"][0]["local_id"] == row["local_id"]
            and rebuilt["uid_validity"] == chosen["uid_validity"]
        )
        with sqlite3.connect(mirrors[0]) as db:
            assert db.execute("SELECT v FROM meta WHERE k='syncMode'").fetchone() == (
                "rebuild",
            )
        # Stalwart exposes a read-only shared mailbox with mayReadItems only. Its Session
        # can still advertise Submission; effective mailbox rights take precedence.
        aid = session(alice)["primaryAccounts"][MAIL]
        bid = session(bob)["primaryAccounts"][MAIL]
        assert (
            ids["Chosen"]
            in api(
                bob,
                "Mailbox/set",
                update={ids["Chosen"]: {"shareWith": {aid: {"mayReadItems": True}}}},
            )["updated"]
        )
        shared = add("Readonly", alice, bid)
        assert mail(shared, "jmap-session")["readOnly"]
        assert (
            mail(shared, "headers", "--folder", "Chosen")["messages"][0]["subject"]
            == subject
        )
        denied = send(shared, alice, "must not be submitted", False)
        assert denied["delivery"] != "accepted" and "read-only" in denied["detail"], (
            denied
        )
        assert not api(
            alice, "Email/query", filter={"subject": "must not be submitted"}
        )["ids"]
        if os.environ.get("JMAP_NO_GUI") != "1":
            # Put Chosen mail back in the recipient inbox for a live native reading window.
            api(bob, "Email/set", update={email: {"mailboxIds/" + mailbox: True}})
            window(binary, b, alice, env, root, evidence, api)
        assert (
            cli(
                "--account",
                b,
                "receive",
                "--cached",
                "--folder",
                "Chosen",
                "--uid",
                uid,
                "--uid-validity",
                chosen["uid_validity"],
            ).stdout
            == raw
        )
        print(
            "PASS Stalwart JMAP Session, saved keyring profiles, real Submission + Sent and delivery, "
            "multi-mailbox identity, targeted MOVE, delta/rebuild, offline raw MIME and read-only ACL"
        )


def window(binary, profile, recipient, env, root, evidence, api):
    runtime = Path(env["XDG_RUNTIME_DIR"])
    env.update(
        WLR_BACKENDS="headless",
        WLR_HEADLESS_OUTPUTS="1",
        WLR_RENDERER="pixman",
        WLR_LIBINPUT_NO_DEVICES="1",
        XDG_CURRENT_DESKTOP="sway",
    )
    helper = accounts.ROOT / "target/servo-view/debug/gds-mail-servo-view"
    if helper.exists():
        env["GDS_MAIL_SERVO_VIEW"] = str(helper)
    cfg = root / "sway.conf"
    cfg.write_text("output * mode 1100x740\ndefault_border none\n")

    def call(*args):
        return sp.check_output(list(map(str, args)), env=env, timeout=15)

    with process(["sway", "-c", str(cfg)], env, root / "sway.log"):
        env["SWAYSOCK"] = str(
            wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "private Sway IPC")
        )
        env["WAYLAND_DISPLAY"] = wait(
            lambda: next(
                (p.name for p in runtime.glob("wayland-*") if p.is_socket()), None
            ),
            "private Wayland",
        )
        with (
            process(["wtype", "-s", "3600000"], env, root / "keyboard.log"),
            process([binary, "--account", profile], env, evidence / "window.log"),
        ):
            wait(lambda: windows(env), "JMAP mailbox window")
            time.sleep(1.2)
            call("wtype", "-k", "F5")
            time.sleep(1)
            call(
                "wtype",
                "-M",
                "ctrl",
                "-k",
                "k",
                "-m",
                "ctrl",
                "-k",
                "F6",
                "-k",
                "Return",
            )
            time.sleep(0.7)
            call("grim", evidence / "jmap-reader.png")
            call("wtype", "-M", "ctrl", "-k", "r", "-m", "ctrl")
            time.sleep(1)
            call("grim", evidence / "jmap-compose.png")
            call("wtype", "-M", "ctrl", "-k", "Return", "-m", "ctrl")

            def delivered():
                inbox = next(
                    b["id"]
                    for b in api(recipient, "Mailbox/get")["list"]
                    if b["role"] == "inbox"
                )
                ids = api(recipient, "Email/query", filter={"inMailbox": inbox})["ids"]
                return any(
                    obj["subject"].startswith("Re:")
                    for obj in api(
                        recipient, "Email/get", ids=ids, properties=["id", "subject"]
                    )["list"]
                )

            wait(delivered, "Native compose did not submit to other JMAP mailbox")
            if os.environ.get("JMAP_POINTER"):
                with sp.Popen(
                    [os.environ["JMAP_POINTER"]], stdin=sp.PIPE, text=True, env=env
                ) as pointer:

                    def click(x, y):
                        pointer.stdin.write(f"{x} {y} 1\n{x} {y} 0\n")
                        pointer.stdin.flush()
                        time.sleep(0.5)

                    click(70, 690)
                    call("grim", evidence / "jmap-accounts.png")
                    click(903, 156)
                    call("grim", evidence / "jmap-profile.png")
                    pointer.terminate()


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if "--private-session" not in sys.argv:
        if os.environ.get("GDS_MAIL_TEST_POINTER"):
            os.environ["JMAP_POINTER"] = os.environ["GDS_MAIL_TEST_POINTER"]
        accounts.isolated(binary, __file__)
    else:
        exercise(binary)
