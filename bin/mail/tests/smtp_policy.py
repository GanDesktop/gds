"""Run the saved OAuth account through real loopback IMAP and policy-controlled SMTP."""
import imaplib
import json
import os
import secrets
import smtplib
import subprocess
import sys
from email.message import EmailMessage
from pathlib import Path

import accounts
from local_demo import MAILBOX, local_server
from oauth import install_browser
from oauth_fixture import Issuer, gateway


def exercise(binary):
    home = Path(os.environ["HOME"])
    assert str(home.parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    install_browser(home)
    env = dict(os.environ, GDS_MAIL_PYTHON=sys.executable)
    marker = "private-smtp-reply-" + secrets.token_hex(20)
    tenant = "535 5.7.139 Authentication unsuccessful, SmtpClientAuthentication is disabled for the Tenant."
    mailbox = tenant.replace("Tenant", "Mailbox")
    reply = tenant

    def policy():
        return (reply + " " + marker).encode() if reply else None

    def run(*args, ok=True, data=None):
        result = subprocess.run([binary, *map(str, args)], env=env, input=data, capture_output=True,
                                text=True, timeout=45)
        assert marker not in result.stdout + result.stderr
        assert (result.returncode == 0) == ok, (args, result.stdout, result.stderr)
        return result

    with accounts.keyring(secrets.token_hex(20)), Issuer().server() as issuer, \
         local_server(False) as (mail, ports, _), \
         gateway(issuer, "IMAP", ports["imap"], mail["GDS_MAIL_PASSWORD"]) as imap, \
         gateway(issuer, "SMTP", ports["smtp"], mail["GDS_MAIL_PASSWORD"], smtp_auth_reply=policy) as smtp, \
         imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=8) as observer:
        observer.login(MAILBOX, mail["GDS_MAIL_PASSWORD"])
        registration = {"provider": "custom", "issuer": issuer.url, "client_id": issuer.client,
                        "scope": "mail offline_access"}
        settings = {"name": "Private delegated account", "from": MAILBOX, "sent_mode": "server",
                    "oauth": registration}
        for protocol, port in [("imap", imap), ("smtp", smtp)]:
            settings[protocol] = {"host": "127.0.0.1", "port": port, "security": "plain-local", "user": MAILBOX}
        path = home / "account.json"
        path.write_text(json.dumps(settings))
        account = json.loads(run("accounts", "authorize", "--settings", path, "--client-secret-stdin",
                                 data=json.dumps(issuer.secret)).stdout)["id"]
        prefix = ("--account", account)
        def cli(*args):
            return json.loads(run(*prefix, *args).stdout)

        def received(mid):
            assert observer.select("INBOX", readonly=True)[0] == "OK"
            status, matches = observer.uid("SEARCH", None, "HEADER", "Message-ID", f'"{mid}"')
            assert status == "OK"
            return len(matches[0].split())

        letter = EmailMessage()
        letter["From"], letter["To"], letter["Subject"] = MAILBOX, MAILBOX, "Arrived while submission is disabled"
        letter.set_content("Delivered by the independent SMTP client")
        with smtplib.SMTP("127.0.0.1", ports["smtp"], timeout=8) as independent:
            independent.login(MAILBOX, mail["GDS_MAIL_PASSWORD"])
            independent.send_message(letter)
        assert "IMAP authenticated" in run("accounts", "test", account, "imap").stdout
        assert letter["Subject"] in str(cli("headers"))
        body = home / "body.txt"
        body.write_text("Retain these bytes across a policy repair.")
        def queue(subject):
            return cli("send", "--queue", "--to", MAILBOX, "--subject", subject, "--body-file", body)

        subject = "Held until SMTP AUTH is permitted"
        draft = cli("server-drafts", "save", "--to", MAILBOX, "--subject", subject, "--body-file", body)["id"]
        for reply in (tenant, mailbox):
            error = run("accounts", "test", account, "smtp", ok=False).stderr
            assert "SMTP AUTH is disabled" in error and "Manage email apps" in error
            results = {row["check"]: row["outcome"] for row in cli("diagnostics", "preview", "--check")["connection_checks"]}
            assert results["imap"] == "ok" and results["smtp"] == "smtp-auth-disabled", results
        rejected = cli("server-drafts", "send", draft)
        item_id, mid = rejected["id"], rejected["message_id"]
        assert rejected["delivery"] == "rejected" and rejected["recipients"][0]["code"] == 535
        assert "Manage email apps" in rejected["detail"]
        preserved = cli("server-drafts", "show", draft)["local"]
        assert preserved["subject"] == subject and preserved["body"] == body.read_text()
        cli("outbox", "flush")
        assert received(mid) == 0
        assert len(cli("outbox", "show", item_id)["attempts"]) == 1
        assert letter["Subject"] in str(cli("headers", "--cached"))
        print("PASS tenant and mailbox SMTP AUTH disabled: OAuth account saved, live and cached IMAP readable, independent diagnostic results, actionable 535, editable draft and queued snapshot retained without automatic SMTP retry.")

        reply = "535 5.7.139 Authentication unsuccessful, federated STS service was unreachable."
        assert "SMTP AUTH is disabled" not in run("accounts", "test", account, "smtp", ok=False).stderr
        results = cli("diagnostics", "preview", "--check")["connection_checks"]
        assert {"check": "smtp", "outcome": "authentication"} in results
        reply = None
        assert "SMTP authenticated" in run("accounts", "test", account, "smtp").stdout
        accepted = cli("outbox", "retry", item_id)
        assert accepted["delivery"] == "accepted" and accepted["message_id"] == mid
        cli("outbox", "flush")
        assert received(mid) == 1 and subject in str(cli("headers"))
        reconciled = cli("server-drafts", "send", draft)
        assert reconciled["id"] == item_id and received(mid) == 1
        assert draft not in [d["id"] for d in cli("server-drafts", "list")["drafts"]]
        print("PASS ambiguous 535 classified separately; explicitly retrying the original snapshot after policy repair delivered exactly once; live delegated IMAP fetched the result.")

        reply = "454 4.7.0 Temporary authentication failure"
        transient = queue("Delayed by temporary authentication outage")
        deferred = cli("outbox", "submit", transient["id"])
        assert deferred["delivery"] == "deferred" and deferred["recipients"][0]["code"] == 454
        assert "temporarily" in deferred["detail"] and received(transient["message_id"]) == 0
        assert "Try again later" in run("accounts", "test", account, "smtp", ok=False).stderr
        assert {"check": "smtp", "outcome": "server"} in cli("diagnostics", "preview", "--check")["connection_checks"]
        reply = None
        cli("outbox", "flush")
        cli("outbox", "flush")
        latest = cli("outbox", "show", transient["id"])
        assert latest["message"]["delivery"] == "accepted" and received(transient["message_id"]) == 1
        assert [a["result"] for a in latest["attempts"] if a["operation"] == "smtp"] == ["accepted", "deferred"]
        assert not any(marker.encode() in file.read_bytes()
                       for file in (Path(env["XDG_DATA_HOME"]) / "gds-mail").rglob("*") if file.is_file())
        print("PASS temporary 454 remained deferred, successful queue flush delivered once, and the server response marker remained absent from diagnostics, CLI output and persisted mail data.")


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(binary)
    else:
        accounts.isolated(binary, __file__)
