"""Verify saved Sent-copy preferences in the native UI with an independent IMAP observer."""
import imaplib
import json
import os
import secrets
import subprocess
import sys
from pathlib import Path

import accounts
from desktop_open import local_server, wait, windows
from private_controls import private_controls
from workspace_settings import main as desktop


def session(root, binary):
    with private_controls(root, "sent-copies-window.log") as (env, stack, launch, ui, evidence, log):
        server, ports, _ = stack.enter_context(local_server(False))
        stack.enter_context(accounts.keyring(secrets.token_hex(20)))
        cfg = dict(env, GDS_MAIL_PYTHON=sys.executable)
        if ld := os.environ.get("GDS_TEST_SENT_LD"):
            cfg["LD_LIBRARY_PATH"] = ld
        renderer = Path(__file__).resolve().parents[3] / "target/servo-view/debug/gds-mail-servo-view"
        if renderer.is_file():
            cfg["GDS_MAIL_SERVO_VIEW"] = str(renderer)

        def cli(*args, data=None):
            response = subprocess.run([binary, *map(str, args)], env=cfg,
                                      input=json.dumps(data) if data else None, text=True,
                                      capture_output=True, check=True, timeout=30)
            return json.loads(response.stdout)

        name, mailbox, password = "Private Sent copy account", server["GDS_MAIL_USER"], server["GDS_MAIL_PASSWORD"]
        settings = {"name": name, "from": mailbox}
        for protocol in ["imap", "smtp"]:
            settings[protocol] = {"host": "127.0.0.1", "port": ports[protocol], "security": "plain-local", "user": mailbox}
        file = root / "config.json"
        file.write_text(json.dumps(settings))
        who = cli("accounts", "add", "--settings", file, data={"imap": password, "smtp": password})["id"]
        prefix = ("--account", who)
        def stored():
            return next(p["settings"] for p in cli("accounts", "list")["accounts"] if p["id"] == who)

        folders = ("Provider-Sent", "Manual-Sent")
        observer = stack.enter_context(imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=10))
        observer.login(mailbox, password)
        for folder in folders:
            assert observer.create(folder)[0] == "OK"
        cli(*prefix, "folders")
        cli(*prefix, "actions", "map", "sent", folders[0])

        def uids(folder, mid):
            assert observer.select(folder, readonly=True)[0] == "OK"
            status, matches = observer.uid("SEARCH", None, "HEADER", "Message-ID", f'"{mid}"')
            assert status == "OK"
            return matches[0].split()

        def edit():
            ui.click("Accounts · " + name)
            ui.click("Edit account")
            ui.click("Outgoing · SMTP", roles=(None, "page tab", "tab", "push button"))

        def choose(label):
            ui.click("Sent copies", roles=(None, "combo box", "push button", "button"))
            ui.click(label, roles=(None, "list item", "menu item", "option", "push button"))

        def save(mode, folder):
            ui.click("Save account")
            wait(lambda: stored().get("sent_mode") == mode and stored().get("sent_folder") == folder,
                 "saved settings after reopening the account store")

        def capture(name):
            subprocess.run(["grim", evidence / name], env=env, check=True, timeout=8)

        app = launch([binary, *prefix], cfg)
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), "native mail window")
        wait(lambda: any("Folder synced" in label for _,label,_ in ui.widgets()), "initial sync")
        edit()
        choose("Verify the server’s copy")
        capture("sent-server-setting.png")
        save("server", None)
        body = root / "body.txt"
        body.write_text("The same immutable message is verified at both destinations.")

        def send(subject):
            item = cli(*prefix, "send", "--to", mailbox, "--subject", subject, "--body-file", body)
            assert item["delivery"] == "accepted" and len(uids("INBOX", item["message_id"])) == 1
            return item

        server_copy = send("Provider files its own Sent copy")
        mid = server_copy["message_id"]
        assert server_copy["policy"] == "server" and server_copy["archive"] == "pending"
        assert not uids(folders[0], mid) and not uids(folders[1], mid)
        # Simulate delayed server-side filing independently of the mail client.
        uid, = uids("INBOX", mid)
        assert observer.uid("COPY", uid, folders[0])[0] == "OK"
        for _ in range(2):
            checked = cli(*prefix, "outbox", "archive", server_copy["id"])
            assert checked["archive"] == "complete" and checked["folder"] == folders[0]
        assert len(uids("INBOX", mid)) == len(uids(folders[0], mid)) == 1
        assert not uids(folders[1], mid)

        edit()
        choose("Save a copy using IMAP")
        ui.click("Override Sent folder", field=True)
        subprocess.run(["wtype", "-"], input=folders[1], env=env, text=True, check=True)
        capture("sent-manual-setting.png")
        save("append", folders[1])
        local_copy = send("The client files a copy using IMAP")
        assert local_copy["policy"] == "append" and local_copy["archive"] == "complete"
        assert local_copy["folder"] == folders[1]
        for _ in range(2):
            cli(*prefix, "outbox", "flush")
        assert len(uids("INBOX", local_copy["message_id"])) == len(uids(folders[1], local_copy["message_id"])) == 1
        assert not uids(folders[0], local_copy["message_id"])
        historic = cli(*prefix, "outbox", "archive", server_copy["id"])
        assert historic["folder"] == folders[0] and len(uids(folders[0], mid)) == 1
        edit()
        capture("sent-reopened.png")
        print("PASS saved and reopened both native Sent-copy policies; mapped server filing waited without APPEND; explicit IMAP folder beat mapping; both messages and their Sent copies counted exactly once; repeated checks preserved the original destination.")


if __name__ == "__main__":
    if ld := os.environ.pop("LD_LIBRARY_PATH", None):
        os.environ["GDS_TEST_SENT_LD"] = ld
    desktop(__file__, session)
