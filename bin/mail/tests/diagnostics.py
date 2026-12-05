"""Check the production diagnostic journal and report against real IMAP/SMTP and marked mail data."""
from contextlib import contextmanager
from email import policy
from email.message import EmailMessage
import imaplib
import json
import os
from pathlib import Path
import secrets
import socket
from socketserver import StreamRequestHandler, TCPServer
import subprocess
import sys
import tempfile
from threading import Thread

from accounts import local_demo


@contextmanager
def disconnecting_smtp(*, during_tls):
    class Disconnect(StreamRequestHandler):
        def handle(self):
            if during_tls:
                self.connection.settimeout(5)
                header = self.rfile.read(5)
                if len(header) == 5:
                    self.rfile.read(int.from_bytes(header[3:5], "big"))
            self.connection.shutdown(socket.SHUT_WR)

    with TCPServer(("127.0.0.1", 0), Disconnect) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_address[1]
        finally:
            server.shutdown()
            thread.join()


def exercise(binary):
    with (tempfile.TemporaryDirectory(prefix="gds-mail-diag-") as temp,
          local_demo.local_server(True) as (account, ports, _)):
        root = Path(temp)
        env = dict(account, HOME=str(root), XDG_DATA_HOME=str(root / "data"))
        def cli(*args, override=None, check=True):
            result = subprocess.run([binary, *args], env=env | (override or {}), capture_output=True,
                                    text=True, timeout=30, check=check)
            return result.stdout

        token = secrets.token_hex(16)
        markers = {key: f"private-{key}-{token}" for key in
                   ("sender", "recipient", "cc", "bcc", "subject", "body", "html", "path", "name",
                    "access-token", "refresh-token", "authentication", "folder")}
        attachment = root / markers["path"] / (markers["name"] + ".txt")
        attachment.parent.mkdir()
        attachment.write_text(markers["access-token"] + markers["refresh-token"])
        body = root / "body.txt"
        body.write_text(markers["body"])
        message = EmailMessage(policy=policy.SMTP)
        message["From"] = markers["sender"] + "@localhost"
        message["To"] = markers["recipient"] + "@localhost"
        message["Cc"] = markers["cc"] + "@localhost"
        message["Bcc"] = markers["bcc"] + "@localhost"
        message["Subject"] = markers["subject"]
        message["X-Diagnostic-Test"] = "Bearer " + markers["access-token"]
        message.set_content(markers["body"] * 1600)
        message.add_alternative("<p>" + markers["html"] + "</p>", subtype="html")
        message.add_attachment(attachment.read_bytes(), maintype="application", subtype="octet-stream",
                               filename=attachment.name)
        with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=8) as imap:
            imap.login(account["GDS_MAIL_USER"], account["GDS_MAIL_PASSWORD"])
            assert imap.append("INBOX", None, None, message.as_bytes())[0] == "OK"
            assert imap.create(markers["folder"])[0] == "OK"
            assert imap.setquota("INBOX", "(STORAGE 0)")[0] == "OK"
        assert markers["subject"] in cli("headers")
        queued = cli("send", "--queue", "--to", markers["recipient"] + "@localhost",
                     "--subject", markers["subject"], "--body-file", body, "--attach", attachment)
        assert json.loads(queued)["id"]

        def report(*options, override=None):
            wire = cli("diagnostics", "preview", *options, override=override)
            for value in [*markers.values(), token, account["GDS_MAIL_PASSWORD"], "reader@localhost",
                          str(root), "127.0.0.1"]:
                assert value not in wire
            data = json.loads(wire)
            assert set(data) == {"format_version", "application_version", "log_level",
                                 "connection_checks", "recent_events_oldest_first"}
            for event in data["connection_checks"] + data["recent_events_oldest_first"]:
                assert set(event) == {"check", "outcome"}
            return data

        assert report()["log_level"] == "errors"
        checked = report("--check")
        assert {row["check"]: row["outcome"] for row in checked["connection_checks"]} == {
            "imap": "ok", "smtp": "ok", "imap-quota": "quota"}
        failure = report("--check", override={"GDS_MAIL_SMTP_PASSWORD": markers["authentication"]})
        assert {"check": "smtp", "outcome": "authentication"} in failure["connection_checks"]
        with socket.socket() as closed:
            closed.bind(("127.0.0.1", 0))
            report("--check", override={"GDS_MAIL_IMAP_PORT": str(closed.getsockname()[1])})
        default_events = {v["outcome"] for v in report()["recent_events_oldest_first"]}
        assert {"authentication", "connection", "quota"} <= default_events and "ok" not in default_events
        with disconnecting_smtp(during_tls=True) as tls_eof, disconnecting_smtp(during_tls=False) as no_greeting:
            for port, mode, outcome, detail in [
                (tls_eof, "tls", "connection", "closed the TLS connection"),
                (no_greeting, "starttls", "connection", "disconnected before DATA"),
                (ports["smtps"], "tls", "tls", "certificate verification failed"),
            ]:
                endpoint = {"GDS_MAIL_SMTP_PORT": str(port), "GDS_MAIL_SMTP_SECURITY": mode}
                expected = {"check": "smtp", "outcome": outcome}
                assert expected in report("--check", override=endpoint)["connection_checks"]
                queued = json.loads(cli("send", "--queue", "--to", account["GDS_MAIL_FROM"],
                                        "--subject", markers["subject"], "--body-file", body, override=endpoint))
                item = json.loads(cli("outbox", "submit", queued["id"], override=endpoint))
                assert item["delivery"] == "queued" and detail in item["detail"], item
                assert report()["recent_events_oldest_first"][-1] == expected
        cli("diagnostics", "level", "activity")
        assert any(e["outcome"] == "ok" for e in report("--check")["recent_events_oldest_first"])
        cli("diagnostics", "level", "errors")
        assert all(e["outcome"] != "ok" for e in report()["recent_events_oldest_first"])
        cli("diagnostics", "level", "off")
        assert report("--check")["recent_events_oldest_first"] == []
        cli("diagnostics", "level", "activity")
        cli("diagnostics", "clear")
        assert report()["recent_events_oldest_first"] == []
        for file in (root / "data/gds-mail").glob("diagnostics.sqlite3*"):
            assert token.encode() not in file.read_bytes()
        with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=8) as imap:
            imap.login(account["GDS_MAIL_USER"], account["GDS_MAIL_PASSWORD"])
            assert imap.select("INBOX", readonly=True)[1] == [b"1"]
        print("PASS: diagnostics redact private data and distinguish authentication, quota, dropped SMTP greetings, TLS EOF and untrusted certificates in probes and queued submissions.")

if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
