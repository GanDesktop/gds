"""Exercise the provider evidence reader against independent local SMTP and IMAP sessions."""
import imaplib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys

from accounts import isolated, keyring, local_demo


def exercise(binary):
    root = Path(os.environ["HOME"])
    settings = root / "settings.json"
    recipient = "recipient@localhost"
    with keyring(secrets.token_urlsafe(16)), local_demo.local_server(False, extra_users=["recipient"]) as (env, ports, _):
        password = env["GDS_MAIL_PASSWORD"]

        def add(address):
            profile = {"name": address, "from": address, "sent_mode": "append", "sent_folder": "Sent"}
            for protocol in ("imap", "smtp"):
                profile[protocol] = dict(host="127.0.0.1", port=ports[protocol],
                                         security="plain-local", user=address)
            settings.write_text(json.dumps(profile))
            raw = subprocess.check_output([binary, "accounts", "add", "--settings", settings],
                                          input=json.dumps({"imap": password, "smtp": password}).encode())
            return json.loads(raw)["id"]

        sender_id, recipient_id = add(local_demo.MAILBOX), add(recipient)
        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as sender, imaplib.IMAP4("127.0.0.1", ports["imap"]) as peer:
            sender.login(local_demo.MAILBOX, password)
            peer.login(recipient, password)
            sender.create("Sent")
            body = root / "body"
            body.write_text("A controlled interoperability receipt.\n")
            item = json.loads(subprocess.check_output([binary, "--account", sender_id, "send", "--to",
                                  recipient, "--subject", "Provider receipt", "--body-file", body]))
            assert item["delivery"] == "accepted" and item["archive"] == "complete"
            # Keep the copy beyond page one and introduce unrelated messages with the same subject.
            other = b"From: other@localhost\r\nSubject: Provider receipt\r\nMessage-ID: <other@localhost>\r\n\r\nx"
            for _ in range(22):
                assert peer.append("INBOX", None, None, other)[0] == "OK"

            def observe(rc=0):
                result = subprocess.run([sys.executable, "-B", Path(__file__).with_name("provider_delivery.py"),
                    binary, "--data-home", os.environ["XDG_DATA_HOME"], "--sender", sender_id, "--recipient",
                    recipient_id, "--item", item["id"], "--sent-folder", "Sent"], capture_output=True, timeout=60)
                assert result.returncode == rc, (result.stdout, result.stderr)
                assert all(text.encode() not in result.stdout for text in [recipient, local_demo.MAILBOX,
                                                                           password, item["message_id"]])
                return json.loads(result.stdout)

            # A later account edit must not redirect verification of an already-filed submission.
            assert sender.create("NewSent")[0] == "OK"
            profiles = json.loads(subprocess.check_output([binary, "accounts", "list"]))["accounts"]
            config = next(p["settings"] for p in profiles if p["id"] == sender_id)
            config["sent_folder"] = "NewSent"
            settings.write_text(json.dumps(config))
            subprocess.check_output([binary, "accounts", "edit", sender_id, "--settings", settings])
            # The receiving account can have a separate primary From address.
            receiver = next(p["settings"] for p in profiles if p["id"] == recipient_id)
            receiver["from"] = "recipient-alias@localhost"
            settings.write_text(json.dumps(receiver))
            subprocess.check_output([binary, "accounts", "edit", recipient_id, "--settings", settings])
            first = observe()
            assert first["sent_folder_source"] == "outbox-item"
            assert (first["inbox_copies"], first["sent_copies"], first["stage"]) == (1, 1, "finished")
            sender.select("Sent")
            raw = next(row[1] for row in sender.fetch("1", "(BODY.PEEK[])")[1] if isinstance(row, tuple))
            assert sender.append("Sent", None, None, raw)[0] == "OK"
            second = observe(rc=1)
            assert (second["inbox_copies"], second["sent_copies"]) == (1, 2)
            assert sender.store("1:*", "+FLAGS", r"(\Deleted)")[0] == "OK"
            assert sender.expunge()[0] == "OK"
            empty = observe(rc=1)
            assert (empty["inbox_copies"], empty["sent_copies"]) == (1, 0)
            peer.select("INBOX", readonly=True)
            assert len(peer.uid("SEARCH", None, "ALL")[1][0].split()) == 23
    print("PASS two independent saved accounts, delivery and MIME identity across pagination, "
          "duplicate and missing Sent copies, repeat observation without additional sends, redacted JSON")


if __name__ == "__main__":
    exe = str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(exe)
    else:
        isolated(exe, __file__)
        isolated(exe, str(Path(__file__).with_name('provider_gmail_delivery_fixture.py')))
