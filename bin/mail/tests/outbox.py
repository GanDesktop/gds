"""Run the public outbox CLI against a private GreenMail and loopback protocol faults."""
import argparse
import contextlib
import email
import imaplib
import json
import re
import socket
import socketserver
import sqlite3
import subprocess
import sys
import tempfile
import threading
from email import policy
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import MAILBOX, local_server


class SmtpFixture(socketserver.StreamRequestHandler):
    def handle(self):
        if not self.server.online:
            return
        self.wfile.write(b"220 loopback SMTP\r\n")
        recipients = []
        for line in self.rfile:
            verb = line.split(b" ", 1)[0].strip().upper()
            if verb == b"EHLO":
                reply = b"250-loopback\r\n250-AUTH PLAIN\r\n250 SIZE 90000000"
            elif verb == b"AUTH":
                reply = b"235 OK"
            elif verb == b"MAIL":
                reply = b"250 OK"
            elif verb == b"RCPT":
                address = re.search(rb"<([^>]*)>", line)[1].decode()
                code = self.server.outcomes.get(address, 250)
                if code == 250:
                    recipients.append(address)
                reply = f"{code} RCPT".encode()
            elif verb == b"DATA":
                self.wfile.write(b"354 go ahead\r\n")
                parts = []
                for part in self.rfile:
                    if part == b".\r\n":
                        break
                    parts.append(part[1:] if part.startswith(b"..") else part)
                self.server.received.append((recipients, b"".join(parts)))
                if self.server.drop_final:
                    return
                reply = b"250 2.0.0 queued as loopback-42"
            elif verb == b"QUIT":
                self.wfile.write(b"221 bye\r\n")
                return
            else:
                raise AssertionError(verb)
            self.wfile.write(reply + b"\r\n")


class ImapProxy(socketserver.StreamRequestHandler):
    """Pass real IMAP through, dropping one tagged acknowledgement after APPEND."""
    def handle(self):
        tag = None
        with socket.create_connection(("127.0.0.1", self.server.upstream), timeout=10) as backend:
            def requests():
                nonlocal tag
                try:
                    for line in self.rfile:
                        match = re.match(rb"(\w+) APPEND ", line, re.I)
                        if match:
                            tag = match[1]
                            self.server.appends += 1
                        backend.sendall(line)
                except OSError:
                    pass

            forward = threading.Thread(target=requests, daemon=True)
            forward.start()
            try:
                with backend.makefile("rb") as incoming:
                    for line in incoming:
                        if tag and line.upper().startswith(tag.upper() + b" OK") and self.server.drop_ack:
                            self.server.drop_ack = False
                            break
                        self.wfile.write(line)
            finally:
                with contextlib.suppress(OSError):
                    self.request.shutdown(socket.SHUT_RDWR)
                with contextlib.suppress(OSError):
                    backend.shutdown(socket.SHUT_RDWR)
                forward.join(2)


@contextlib.contextmanager
def listener(handler, **fields):
    class FixtureServer(socketserver.ThreadingTCPServer):
        daemon_threads = True

    with FixtureServer(("127.0.0.1", 0), handler) as server:
        for key, value in fields.items():
            setattr(server, key, value)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


def exercise(binary):
    with tempfile.TemporaryDirectory(prefix="gds-outbox-") as scratch, local_server(False) as (env, ports, _):
        body = Path(scratch) / "body.txt"
        body.write_text("A frozen body.\n.Dot at the start of a line.\n雪\n")
        env.update(GDS_MAIL_SENT_MODE="append", GDS_MAIL_SENT_FOLDER="Sent")
        def cli(config, *args, ok=True):
            result = subprocess.run([binary, *map(str, args)], capture_output=True, env=config, timeout=30)
            assert (result.returncode == 0) == ok, (args, result.stderr.decode(), result.stdout.decode())
            return json.loads(result.stdout) if result.stdout else None

        def queue(config, title, *args, to=MAILBOX):
            item = cli(config, "send", "--queue", "--to", to, "--subject", title, "--body-file", body, *args)
            assert item["delivery"] == "queued" and item["archive"] == "waiting", item
            return item["id"]

        def snapshot(item_id):
            path = Path(env["XDG_DATA_HOME"]) / "gds-mail/outbox/queue.sqlite3"
            with sqlite3.connect(path) as database:
                return database.execute("SELECT mime FROM messages WHERE id=?", (item_id,)).fetchone()[0]

        with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=8) as client:
            client.login(MAILBOX, env["GDS_MAIL_PASSWORD"])
            assert client.create("Sent")[0] == "OK"

            def matches(folder, mid):
                assert client.select(folder, readonly=True)[0] == "OK"
                status, ids = client.uid("SEARCH", None, "HEADER", "Message-ID", f'"{mid}"')
                assert status == "OK"
                return ids[0].split()

            payload = bytes(range(256)) * 13
            file = Path(scratch) / "report.bin"
            file.write_bytes(payload)
            entry = queue(env, "Snapshot after restart", "--bcc", "blind@localhost", "--attach", file)
            file.unlink()
            item = cli(env, "outbox", "submit", entry)
            assert (item["delivery"], item["archive"]) == ("accepted", "complete"), item
            assert [r["address"] for r in item["recipients"]] == [MAILBOX, "blind@localhost"]
            mid = item["message_id"]
            raw = snapshot(entry)
            original = email.message_from_bytes(raw, policy=policy.default)
            assert original["Bcc"] is None and str(original["Message-ID"]) == mid
            assert "雪" in original.get_body().get_content()
            assert next(original.iter_attachments()).get_payload(decode=True) == payload
            assert len(matches("INBOX", mid)) == 1
            sent_uids = matches("Sent", mid)
            assert len(sent_uids) == 1
            literal = next(r[1] for r in client.uid("FETCH", sent_uids[0], "(BODY.PEEK[])")[1] if isinstance(r, tuple))
            assert literal == raw, "IMAP archived a different MIME snapshot"
            cli(env, "outbox", "flush")
            cli(env, "outbox", "archive", entry)
            assert len(matches("INBOX", mid)) == len(matches("Sent", mid)) == 1

            missing = dict(env, GDS_MAIL_SENT_FOLDER="DelayedArchive")
            delayed = queue(missing, "Delivery before archive")
            item = cli(missing, "outbox", "submit", delayed)
            assert (item["delivery"], item["archive"]) == ("accepted", "pending"), item
            assert client.create("DelayedArchive")[0] == "OK"
            item = cli(missing, "outbox", "archive", delayed)
            assert item["archive"] == "complete"
            assert len(matches("INBOX", item["message_id"])) == len(matches("DelayedArchive", item["message_id"])) == 1
            print("Passed real SMTP + byte-exact IMAP APPEND, offline snapshot, Bcc, reopen, independent archive retry.")

            entry = queue(env, "Already present with a commented Message-ID")
            copy = email.message_from_bytes(snapshot(entry), policy=policy.default)
            mid = str(copy["Message-ID"])
            copy.replace_header("Message-ID", f"(provider) {mid} (sent)")
            assert client.append("Sent", None, None, copy.as_bytes(policy=policy.SMTP))[0] == "OK"
            item = cli(env, "outbox", "submit", entry)
            assert (item["delivery"], item["archive"]) == ("accepted", "complete"), item
            uids = matches("Sent", mid)
            assert len(uids) == 1, (uids, item["archive_detail"])
            assert item["archive_detail"] == "Exact Message-ID found in the sent mailbox"

            with listener(ImapProxy, upstream=ports["imap"], appends=0, drop_ack=True) as proxy:
                proxied = dict(env, GDS_MAIL_IMAP_PORT=str(proxy.server_address[1]))
                entry = queue(proxied, "Lost IMAP APPEND acknowledgement")
                item = cli(proxied, "outbox", "submit", entry)
                assert (item["delivery"], item["archive"]) == ("accepted", "unknown"), item
                assert len(matches("Sent", item["message_id"])) == 1 and proxy.appends == 1
                cli(proxied, "outbox", "flush")
                item = cli(proxied, "outbox", "check", entry)
                assert item["archive"] == "complete" and proxy.appends == 1, item
                assert len(matches("INBOX", item["message_id"])) == len(matches("Sent", item["message_id"])) == 1
                print("Passed real IMAP server commit + lost APPEND response, then lookup without a duplicate.")

            with listener(SmtpFixture, online=False, drop_final=False, outcomes={}, received=[]) as smtp:
                config = dict(env, GDS_MAIL_SMTP_PORT=str(smtp.server_address[1]), GDS_MAIL_SENT_MODE="server")
                entry = queue(config, "Offline then reconnect")
                item = cli(config, "outbox", "submit", entry)
                assert item["delivery"] == "queued" and not smtp.received
                smtp.online = True
                rows = cli(config, "outbox", "flush")
                item = next(i for i in rows if i["id"] == entry)
                assert (item["delivery"], item["archive"]) == ("accepted", "pending"), item
                assert smtp.received == [([MAILBOX], snapshot(entry))]
                assert not matches("Sent", item["message_id"])
                assert client.append("Sent", None, None, snapshot(entry))[0] == "OK"
                assert cli(config, "outbox", "archive", entry)["archive"] == "complete"
                assert len(matches("Sent", item["message_id"])) == 1

                smtp.drop_final = True
                entry = queue(config, "Lost SMTP acknowledgement")
                item = cli(config, "outbox", "submit", entry)
                assert item["delivery"] == "unknown" and smtp.received[-1][1] == snapshot(entry), item
                count = len(smtp.received)
                cli(config, "outbox", "flush")
                cli(config, "outbox", "submit", entry)
                cli(config, "outbox", "retry", entry, ok=False)
                item = cli(config, "outbox", "check", entry)
                assert item["delivery"] == "unknown" and not matches("Sent", item["message_id"])
                assert client.append("Sent", None, None, snapshot(entry))[0] == "OK"
                item = cli(config, "outbox", "check", entry)
                assert item["delivery"] == "observed" and item["recipients"][0]["state"] == "observed", item
                assert len(smtp.received) == count

                smtp.drop_final = False
                smtp.outcomes = {"refused@localhost": 550, "later@localhost": 450}
                entry = queue(config, "Partial RCPT", "--cc", "refused@localhost,later@localhost")
                item = cli(config, "outbox", "submit", entry)
                assert item["delivery"] == "partial" and smtp.received[-1][0] == [MAILBOX], item
                assert [(r["state"], r["code"]) for r in item["recipients"]] == [("accepted",250),("rejected",550),("deferred",450)]
                smtp.outcomes.clear()
                cli(config, "outbox", "flush")
                assert smtp.received[-1][0] == ["later@localhost"]
                item = cli(config, "outbox", "retry", entry)
                assert item["delivery"] == "accepted" and smtp.received[-1][0] == ["refused@localhost"]
                assert [wire for _, wire in smtp.received[-3:]] == [snapshot(entry)] * 3
                audit = cli(config, "outbox", "show", entry)
                attempts = [a for a in audit["attempts"] if a["operation"] == "smtp"]
                assert len(attempts) == 3 and "loopback-42" in attempts[0]["detail"]
                assert [r["code"] for r in attempts[-1]["envelope"]] == [250,550,450]
                assert not any(i["id"] == entry for i in cli(env, "outbox", "list"))
                smtp.outcomes = {MAILBOX: 450}
                entry = queue(config, "All RCPT temporarily refused")
                before = len(smtp.received)
                deferred = cli(config, "outbox", "submit", entry)
                assert deferred["delivery"] == "deferred" and len(smtp.received) == before
                attempts = cli(config, "outbox", "show", entry)["attempts"]
                assert attempts[0]["result"] == "no_recipients" and attempts[0]["envelope"][0]["code"] == 450
                print("Passed disconnect/reconnect, server-copy mode, SMTP lost reply without resend, per-recipient retry, immutable MIME and account isolation.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    exercise(parser.parse_args().binary.resolve())
