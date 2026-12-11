"""J27 with a TLS Gmail API peer and two independently authenticated GreenMail mailboxes."""
from contextlib import ExitStack
from email import policy
from email.message import EmailMessage
from email.parser import BytesHeaderParser, BytesParser
import imaplib
import json
import os
from pathlib import Path
import secrets
import shlex
import subprocess
import sys

import accounts
from gmail_https_gui import gmail_api, worker as google_worker
from oauth_binding import Lab, USER, bindings

RECIPIENT = "recipient@localhost"
REMOTE_ID = "<rewritten-j27@example.invalid>"
RECEIVED_HEADER = f"(recipient annotation) {REMOTE_ID} (inbox)"
SENT_HEADER = f"(sender annotation) {REMOTE_ID} (sent)"
GMAIL_ID = "1cfa11be"
SUBJECT = "Private J27 interoperability receipt"
BODY = "A private controlled message for the recipient."
FIXTURE_FIELD = "X-Fixture-Mailbox-Resource"


def greenmail_gmail_extensions(audit):
    """Back Gmail's mailbox-local extension with actual UID SEARCH and BODY.PEEK on GreenMail."""
    capability = imaplib.IMAP4.capability
    uid = imaplib.IMAP4.uid

    def capabilities(client):
        status, data = capability(client)
        return status, [row + b" X-GM-EXT-1" for row in data]

    def command(client, operation, *args):
        if operation == "SEARCH" and args[1] == "X-GM-RAW":
            mid = args[2].strip('"').removeprefix("rfc822msgid:")
            return uid(client, "SEARCH", None, "HEADER", "Message-ID", '"<' + mid + '>"')
        if operation == "SEARCH" and args[1] == "X-GM-MSGID":
            with open(audit, "a") as f:
                print("sender resource search", file=f)
            return uid(client, "SEARCH", None, "HEADER", FIXTURE_FIELD, args[2])
        if operation == "FETCH" and "X-GM-MSGID " in args[1]:
            code, rows = uid(client, operation, args[0], "(UID BODY.PEEK[HEADER.FIELDS (" + FIXTURE_FIELD + ")])")
            assert code == "OK"
            metadata = BytesHeaderParser().parsebytes(next(row[1] for row in rows if isinstance(row, tuple)))
            number = int(metadata[FIXTURE_FIELD])
            code, rows = uid(client, operation, args[0], args[1].replace("X-GM-MSGID ", ""))
            return code, [(row[0].replace(b"(", b"(X-GM-MSGID " + str(number).encode() + b" ", 1), row[1])
                          if isinstance(row, tuple) else row for row in rows]
        return uid(client, operation, *args)

    imaplib.IMAP4.capability = capabilities
    imaplib.IMAP4.uid = command


def forbid_sender_resource():
    uid = imaplib.IMAP4.uid

    def command(client, operation, *args):
        if operation == "SEARCH":
            query = " ".join(str(a) for a in args)
            assert str(int(GMAIL_ID, 16)) not in query and GMAIL_ID not in query
        return uid(client, operation, *args)
    imaplib.IMAP4.uid = command


def worker(home, argv):
    host = os.environ.get("GDS_MAIL_IMAP_HOST")
    audit = home / "protocol.log"
    if host == "127.0.0.1":
        assert os.environ["GDS_MAIL_IMAP_USER"] == RECIPIENT
        with audit.open("a") as f:
            print("recipient", argv[-1], file=f)
        assert argv[-1] not in ("observe", "observe-sent", "archive")
        argv[2] = (f"import sys\nsys.path.insert(0, {str(Path(__file__).resolve().parent)!r})\n"
                   "from provider_gmail_delivery_fixture import forbid_sender_resource\nforbid_sender_resource()\n") + argv[2]
        os.execv(sys.executable, [sys.executable, *argv])
    if host == "imap.gmail.com" and argv[-1] in ("observe-sent", "archive"):
        argv[2] = (f"import sys\nsys.path.insert(0, {str(Path(__file__).resolve().parent)!r})\n"
                   f"from provider_gmail_delivery_fixture import greenmail_gmail_extensions\n"
                   f"greenmail_gmail_extensions({str(audit)!r})\n") + argv[2]
    google_worker(home, argv)


def session(binary):
    home = Path(os.environ["HOME"])
    with ExitStack() as stack:
        lab = stack.enter_context(Lab(home).serve())
        stack.enter_context(accounts.keyring(secrets.token_hex(16)))
        bindings(lab)
        server, ports, _ = stack.enter_context(accounts.local_demo.local_server(False, extra_users=["recipient"]))
        password = server["GDS_MAIL_PASSWORD"]

        def login(user):
            box = stack.enter_context(imaplib.IMAP4("127.0.0.1", ports["imap"]))
            assert box.login(user, password)[0] == "OK"
            return box

        sent_box = login(server["GDS_MAIL_USER"])
        inbox = login(RECIPIENT)
        resource = str(int(GMAIL_ID, 16))

        def deliver(msg, sent):
            assert msg["To"].addresses[0].addr_spec == RECIPIENT and str(msg["Subject"]) == SUBJECT
            msg.replace_header("Message-ID", RECEIVED_HEADER)
            assert inbox.append("INBOX", None, None, msg.as_bytes(policy=policy.SMTP))[0] == "OK"
            msg.replace_header("Message-ID", SENT_HEADER)
            msg[FIXTURE_FIELD] = resource
            assert sent_box.append(sent, None, None, msg.as_bytes(policy=policy.SMTP))[0] == "OK"
            return GMAIL_ID

        port, posts, sent = stack.enter_context(gmail_api(lab, server, ports, deliver=deliver))
        imap = {k: v for k, v in server.items() if k.startswith("GDS_MAIL_IMAP_")}
        imap["GDS_MAIL_IMAP_AUTH"] = "password"
        (home / "test-route.json").write_text(json.dumps({"api": port, "imap": imap}))
        runner = home / "j27-worker"
        runner.write_text("#!/bin/sh\nexec " + shlex.join([sys.executable, "-B", __file__, "--worker", str(home)]) + ' "$@"\n')
        runner.chmod(0o700)
        cfg = dict(os.environ, GDS_MAIL_PYTHON=str(runner))

        def cli(*args, data=None):
            return json.loads(subprocess.check_output([binary, *args], input=data, env=cfg))

        def settings(name, values):
            path = home / (name + ".json")
            path.write_text(json.dumps(values))
            return path

        sender = cli("accounts", "authorize", "--settings", settings("google", {
            "name":"Gmail J27", "from":USER, "sent_mode":"server", "sent_folder":sent,
            "oauth":{"provider":"google", "client_id":"fixture-desktop"},
            "network":{"mode":"direct", "ca_file":str(lab.cert)},
        }))["id"]
        recipient_settings = {"name":"Recipient J27", "from":RECIPIENT}
        for protocol in ("imap", "smtp"):
            recipient_settings[protocol] = dict(host="127.0.0.1", port=ports[protocol], security="plain-local", user=RECIPIENT)
        receiver = cli("accounts", "add", "--settings", settings("recipient", recipient_settings),
                       data=json.dumps(dict(imap=password, smtp=password)).encode())["id"]
        # A fresh recipient downloads headers first. The evidence reader must then fetch the original UID.
        cli("--account", receiver, "download", "set", "--folder", "INBOX", "--headers-only")
        body_path = home / "body.txt"
        body_path.write_text(BODY)
        item = cli("--account", sender, "send", "--queue", "--to", RECIPIENT, "--subject", SUBJECT, "--body-file", body_path)
        sent_item = cli("--account", sender, "outbox", "submit-gmail", item["id"])
        assert sent_item["delivery"] == "accepted" and posts == [item["message_id"]]

        def originals(box, folder, mid):
            assert box.select(folder)[0] == "OK"
            status, hits = box.uid("SEARCH", None, "HEADER", "Message-ID", '"' + mid + '"')
            assert status == "OK"
            return [(uid, next(part[1] for part in box.uid("FETCH", uid, "(UID BODY.PEEK[])")[1] if isinstance(part, tuple)))
                    for uid in hits[0].split()]

        sender_copy, = originals(sent_box, sent, REMOTE_ID)
        receiver_copy, = originals(inbox, "INBOX", REMOTE_ID)
        for account, folder, (uid, raw), header in ((sender, sent, sender_copy, SENT_HEADER),
                                                     (receiver, "INBOX", receiver_copy, RECEIVED_HEADER)):
            msg = BytesParser(policy=policy.default).parsebytes(raw)
            assert str(msg["Message-ID"]) == header and REMOTE_ID != item["message_id"]
            rows = cli("--account", account, "headers", "--folder", folder)["messages"]
            assert next(row["message_id"] for row in rows if row["uid"] == int(uid)) == header
            assert msg["From"].addresses[0].addr_spec == USER and msg["To"].addresses[0].addr_spec == RECIPIENT
            assert msg.get_body(preferencelist=("plain",)).get_content().strip() == BODY
        assert not originals(inbox, "INBOX", item["message_id"])
        decoy = EmailMessage()
        decoy["From"], decoy["To"], decoy["Subject"] = USER, RECIPIENT, SUBJECT
        decoy["Message-ID"] = f"(mentions {REMOTE_ID}) <wrong-j27@example.invalid>"
        decoy[FIXTURE_FIELD] = resource  # Same provider ID in a different mailbox denotes a different message.
        decoy.set_content(BODY)
        assert inbox.append("INBOX", None, None, decoy.as_bytes(policy=policy.SMTP))[0] == "OK"
        # These originate on the wire, including the malformed domain literal that
        # raises an exception in Python's structured header parser.
        for field in ("<broken@[ ]>", f"(mentions {REMOTE_ID}) <broken@[ ]>"):
            raw = f"From: {USER}\r\nTo: {RECIPIENT}\r\nMessage-ID: {field}\r\n\r\n".encode()
            assert inbox.append("INBOX", None, None, raw)[0] == "OK"

        def observe(expected_code, counts):
            report = subprocess.run([
                sys.executable, "-B", Path(__file__).with_name("provider_delivery.py"), binary,
                "--data-home", cfg["XDG_DATA_HOME"], "--sender", sender, "--recipient", receiver,
                "--item", item["id"], "--sent-folder", sent,
            ], capture_output=True, env=cfg, timeout=90)
            assert report.returncode == expected_code, (report.stdout, report.stderr)
            for secret in (USER, RECIPIENT, password, SUBJECT, BODY, REMOTE_ID, item["message_id"],
                           GMAIL_ID, resource, str(decoy["Message-ID"]), FIXTURE_FIELD):
                assert secret.encode() not in report.stdout + report.stderr
            values = json.loads(report.stdout)
            assert values["submission_protocol"] == "gmail-https" and values["provider_rewrote_message_id"] is True
            assert values["sent_folder_source"] == "gmail-receipt"
            assert (values["inbox_copies"], values["sent_copies"]) == counts
            assert values["result"] == ("pass" if expected_code == 0 else "unverified")

        observe(0, (1, 1))
        # A second RFC-identical Sent item can have a different provider resource ID.
        assert sent_box.append(sent, None, None, receiver_copy[1])[0] == "OK"
        observe(1, (1, 2))
        copies = originals(sent_box, sent, REMOTE_ID)
        duplicate, = [uid for uid, _ in copies if uid != sender_copy[0]]
        assert sent_box.uid("STORE", duplicate, "+FLAGS", r"(\Deleted)")[0] == "OK"
        assert sent_box.expunge()[0] == "OK"
        assert inbox.append("INBOX", None, None, receiver_copy[1])[0] == "OK"
        observe(1, (2, 1))
        for uid, _ in originals(inbox, "INBOX", RECEIVED_HEADER):
            assert inbox.uid("STORE", uid, "+FLAGS", r"(\Deleted)")[0] == "OK"
        assert inbox.expunge()[0] == "OK"
        observe(1, (0, 1))
        assert len(originals(inbox, "INBOX", "<wrong-j27@example.invalid>")) == 1
        events = (home / "protocol.log").read_text().splitlines()
        assert "sender resource search" in events and "recipient body" in events, events
        assert posts == [item["message_id"]]
        print("PASS J27 Gmail HTTPS rewrite across independent IMAP mailboxes, commented Message-ID "
              "in listings and originals, 1/1, duplicate and missing copies, decoy and redacted reports")


if __name__ == "__main__":
    if sys.argv[1] == "--worker":
        worker(Path(sys.argv[2]), sys.argv[3:])
    elif "--private-session" in sys.argv:
        session(str(Path(sys.argv[1]).resolve()))
    else:
        accounts.isolated(str(Path(sys.argv[1]).resolve()), __file__)
