"""Verify J10 with private GreenMail; pass the gds-mail Rust unit-test executable."""
import email
import imaplib
import contextlib
import smtplib
from email import policy
from email.message import EmailMessage
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile

from sender_identities import MAILBOX, local_server, SenderPolicy
from outbox import listener
from local_demo import free_ports


@contextlib.contextmanager
def observe_submission(port):
    class Observer(SenderPolicy):
        def handle(self):
            self.server.connections.append(True)
            super().handle()
    with listener(Observer,port=port,senders=[],connections=[]) as server:
        yield server

@contextlib.contextmanager
def submission_to_greenmail(env):
    """aiosmtpd accepts RFC 5321 null senders. Deposit the unchanged DATA into GreenMail over IMAP."""
    from aiosmtpd.controller import Controller
    from aiosmtpd.smtp import AuthResult, LoginPassword

    recipients = {"first@localhost", "second@localhost"}
    class Delivery:
        async def handle_RCPT(self, server, session, envelope, address, options):
            if address not in recipients:
                return "550 5.1.1 Unknown fixture recipient"
            envelope.rcpt_tos.append(address)
            return "250 2.1.5 Accepted"

        async def handle_DATA(self, server, session, envelope):
            if envelope.mail_from != "<>":
                return "550 5.7.1 MDNs require an empty reverse-path"
            for user in envelope.rcpt_tos:
                with imaplib.IMAP4("127.0.0.1", int(env["GDS_MAIL_IMAP_PORT"]), timeout=6) as client:
                    client.login(user, env["GDS_MAIL_PASSWORD"])
                    assert client.append("INBOX", None, None, envelope.original_content)[0] == "OK"
            return "250 2.0.0 Delivered"

    def auth(server, session, envelope, mechanism, credentials):
        valid = isinstance(credentials, LoginPassword) and credentials.login == MAILBOX.encode() and credentials.password == env["GDS_MAIL_PASSWORD"].encode()
        return AuthResult(success=valid, handled=False)

    port = free_ports(["smtp"])["smtp"]
    controller = Controller(Delivery(), hostname="127.0.0.1", port=port,
                            authenticator=auth, auth_required=True, auth_require_tls=False)
    controller.start()
    try:
        yield port
    finally:
        controller.stop()



def request(subject, msgid):
    m = EmailMessage()
    m["From"] = "Sender <sender@localhost>"
    m["To"] = MAILBOX
    m["Subject"] = subject
    m["Message-ID"] = f"<{msgid}@localhost>"
    m["Return-Path"] = "<sender@localhost>"
    m["Disposition-Notification-To"] = "First <first@localhost>, second@localhost"
    m.set_content("Private contents never copied into a read receipt.")
    return m.as_bytes(policy=policy.SMTP)


def dsn():
    raw = """From: Mail Delivery Service <postmaster@localhost>
To: reader@localhost
Subject: Delivery details for two recipients
Message-ID: <dsn@localhost>
MIME-Version: 1.0
Content-Type: multipart/report; report-type=delivery-status; boundary="report"

--report
Content-Type: text/plain

The destination servers reported separate outcomes for your message.
--report
Content-Type: message/delivery-status

Reporting-MTA: dns; relay.example.test

Final-Recipient: rfc822; missing@example.test
Action: failed
Status: 5.1.1
Diagnostic-Code: smtp; 550 5.1.1 Mailbox does not exist

Final-Recipient: rfc822; backup@example.test
Action: delayed
Status: 4.2.2
Diagnostic-Code: smtp; 452 4.2.2 Recipient quota exceeded
Will-Retry-Until: Fri, 04 Dec 2026 09:30:00 +0000

--report--
"""
    return raw.replace("\n", "\r\n").encode("ascii")


def received(env, user):
    with imaplib.IMAP4("127.0.0.1", int(env["GDS_MAIL_IMAP_PORT"]), timeout=6) as client:
        client.login(user, env["GDS_MAIL_PASSWORD"])
        assert client.select(readonly=True)[0] == "OK"
        result = []
        for uid in client.uid("SEARCH", None, "ALL")[1][0].split():
            rows = client.uid("FETCH", uid, "(UID BODY.PEEK[])")[1]
            result.append(next(part[1] for part in rows if isinstance(part, tuple)))
        return result


def check_wire(raw):
    msg = email.message_from_bytes(raw, policy=policy.default)
    assert msg.get_content_type() == "multipart/report" and len(msg.get_payload()) == 2
    assert msg.get_param("report-type") == "disposition-notification"
    assert msg["From"].addresses[0].addr_spec == MAILBOX
    assert [a.addr_spec for a in msg["To"].addresses] == ["first@localhost", "second@localhost"]
    assert not msg["Disposition-Notification-To"] and not msg["Bcc"]
    assert msg["Auto-Submitted"] == "auto-replied"
    human, report = msg.get_payload()
    assert human.get_content_type() == "text/plain"
    assert b"Private contents" not in raw
    assert report.get_content_type() == "message/disposition-notification"
    fields = report.get_payload()[0]
    assert fields["Original-Message-ID"] == "<allow@localhost>" and msg["Message-ID"] != fields["Original-Message-ID"]
    assert fields["Final-Recipient"] == "rfc822; reader@localhost"
    assert fields["Disposition"] == "manual-action/MDN-sent-manually; displayed"
    return str(msg["Message-ID"])


def exercise(test_binary):
    with (tempfile.TemporaryDirectory(prefix="gds-receipt-test-") as scratch,
          local_server(False, extra_users=["first", "second"]) as (env, ports, _),
          submission_to_greenmail(env) as mail_submission, observe_submission(mail_submission) as proxy):
        # The pinned GreenMail SMTP implementation accepts MAIL FROM:<> but then considers
        # it missing at RCPT. Confirm this independently before selecting the real local MSA.
        with smtplib.SMTP("127.0.0.1",ports["smtp"],timeout=6) as native:
            native.login(MAILBOX,env["GDS_MAIL_PASSWORD"])
            assert native.mail("")[0]==250
            assert native.rcpt("first@localhost")[0]==503
        root = Path(scratch)
        env.update(GDS_MAIL_SMTP_PORT=str(proxy.server_address[1]), GDS_MAIL_SENT_MODE="server",
                   GDS_MAIL_PYTHON=sys.executable, XDG_DATA_HOME=str(root), HOME=str(root))
        files = {}
        for name in ("allow", "decline"):
            files[name] = root / (name + ".eml")
            files[name].write_bytes(request(name, name))

        def act(name, action, **extra):
            subprocess.run([test_binary, "--ignored", "--exact", "features::receipts::tests::greenmail_receipt_driver"],
                           env=env | {"GDS_MAIL_QA_RECEIPT": str(files[name]), "GDS_MAIL_QA_CHOICE": action} | extra,
                           stdout=subprocess.PIPE, check=True, timeout=20)

        for name, choice in [("allow","open"),("decline","open"),("decline","decline"),("decline","accept")]:
            act(name,choice)
        act("decline", "prepare-alias")
        files["alias"]=root/"alias.eml"
        files["alias"].write_bytes(files["decline"].read_bytes().replace(b"To: reader@localhost",b"To: alias@localhost"))
        act("alias","expect-pending")
        act("alias","decline")
        act("decline","expect-pending",GDS_MAIL_IMAP_PORT=str(free_ports(["imap"])["imap"]))
        assert not proxy.connections and not proxy.senders and not any(received(env, user+"@localhost") for user in ("first","second"))
        act("allow","accept")
        act("allow","open")
        act("allow","accept")
        assert len(proxy.connections)==1 and proxy.senders == [""], proxy.senders
        mids=[]
        for user in ("first","second"):
            messages=received(env,user+"@localhost")
            assert len(messages)==1
            mids.append(check_wire(messages[0]))
        assert mids[0]==mids[1]
        db=sqlite3.connect(root/"gds-mail/outbox/queue.sqlite3")
        assert db.execute("SELECT delivery,sender FROM messages").fetchall()==[("accepted","")]
        assert db.execute("SELECT count(*) FROM receipt_decisions").fetchone()==(3,)
        print("Open/decline: 0 SMTP connections (isolated by account and alias). Accept/reopen/repeat: 1 null MAIL FROM, 2 delivered copies, matching RFC 8098 MIME.")


if __name__=="__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
