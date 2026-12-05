"""Exercise sender identities with two private GreenMail accounts and a local submission policy."""
import contextlib
import email
import imaplib
import json
import re
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
from email.policy import default
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import MAILBOX, local_server


class SenderPolicy(socketserver.StreamRequestHandler):
    """Relay to the fixture only, applying its delegated send-as policy at MAIL FROM."""
    def handle(self):
        with socket.create_connection(("127.0.0.1", self.server.port), timeout=8) as upstream:
            with upstream.makefile("rwb", buffering=0) as wire:
                def reply():
                    while line := wire.readline():
                        self.wfile.write(line)
                        if line[3:4] != b"-":
                            return line[:3]
                    return b""

                reply()
                for line in self.rfile:
                    if match := re.match(rb"MAIL FROM:\s*<([^>]*)>", line, re.I):
                        sender = match[1].decode()
                        self.server.senders.append(sender)
                        if sender == "forbidden@localhost":
                            self.wfile.write(b"553 5.7.1 This sender is not authorized\r\n")
                            continue
                    wire.write(line)
                    code = reply()
                    if code == b"354":
                        for data in self.rfile:
                            wire.write(data)
                            if data == b".\r\n":
                                break
                        reply()
                    if not code or code == b"221":
                        return


@contextlib.contextmanager
def submission_policy(port):
    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), SenderPolicy) as server:
        server.port = port
        server.senders = []
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


def last_message(env, folder):
    with imaplib.IMAP4("127.0.0.1", int(env["GDS_MAIL_IMAP_PORT"]), timeout=10) as client:
        client.login(MAILBOX, env["GDS_MAIL_PASSWORD"])
        assert client.select(folder, readonly=True)[0] == "OK"
        uids = client.uid("SEARCH", None, "ALL")[1][0].split()
        data = client.uid("FETCH", uids[-1], "(UID BODY.PEEK[])")[1]
        return email.message_from_bytes(next(part[1] for part in data if isinstance(part,tuple)), policy=default)


def exercise(binary):
    with (local_server(False) as (source, _, _), local_server(False) as (dest, ports, _),
          submission_policy(ports["smtp"]) as relay, tempfile.TemporaryDirectory() as temp):
        env = dict(source, GDS_MAIL_SENT_MODE="append", GDS_MAIL_SENT_FOLDER="Sent")
        env.update({k: v for k, v in dest.items() if k.startswith("GDS_MAIL_SMTP_")})
        env["GDS_MAIL_SMTP_PORT"] = str(relay.server_address[1])

        def cli(*args, env=env):
            result = subprocess.run([binary,*map(str,args)],env=env,capture_output=True,text=True,timeout=35)
            assert result.returncode == 0, result.stderr
            return json.loads(result.stdout) if result.stdout.strip() else None

        with imaplib.IMAP4("127.0.0.1",int(source["GDS_MAIL_IMAP_PORT"])) as client:
            client.login(MAILBOX,source["GDS_MAIL_PASSWORD"])
            client.create("Sent")
        signature = Path(temp, "signature.txt")
        signature.write_text("编辑部\n第二行", encoding="utf8")
        body = Path(temp,"body.txt")
        body.write_text("Identity test", encoding="utf8")
        identity = cli("identities","set","--from","编辑部 <alias@localhost>","--reply-to","replies@localhost",
                       "--envelope","bounce@localhost","--signature-file",signature)
        assert len(cli("identities","list")) == 2
        assert len(cli("identities","list",env=dict(dest, XDG_DATA_HOME=env["XDG_DATA_HOME"]))) == 1
        command = ["send","--queue","--to",MAILBOX,"--identity",identity["id"],
                   "--subject","Delegated author","--body-file",body]
        frozen = cli(*command)
        # Accepted/retried snapshots must retain the original sender even after editing the identity.
        cli("identities","set","--id",identity["id"],"--envelope","forbidden@localhost")
        outcome = cli("outbox","submit",frozen["id"])
        assert (outcome["delivery"],outcome["archive"]) == ("accepted","complete"),outcome
        original, copy = last_message(dest, "INBOX"), last_message(source,"Sent")
        for msg in (original,copy):
            assert msg["From"].addresses[0].addr_spec == "alias@localhost" and msg["From"].addresses[0].display_name == "编辑部"
            assert msg["Reply-To"].addresses[0].addr_spec == "replies@localhost"
            assert msg.get_body(("plain",)).get_content().splitlines() == ["Identity test","","-- ","编辑部","第二行"]
            assert "编辑部" in msg.get_body(("html",)).get_content()
        assert original["Message-ID"] == copy["Message-ID"] and relay.senders == ["bounce@localhost"]
        denied = cli(*command)
        outcome = cli("outbox","submit",denied["id"])
        assert outcome["delivery"] == "rejected" and "553" in outcome["detail"],outcome
        assert last_message(dest, "INBOX")["Message-ID"] == original["Message-ID"]
        cli("identities","remove",identity["id"])
        assert len(cli("identities","list")) == 1
        assert relay.senders == ["bounce@localhost","forbidden@localhost"]
    print("PASS account isolation, editable aliases/signatures, explicit From/Reply-To/MAIL FROM, frozen sends, two-server delivery and 553 refusal")


if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
