"""Exercise read-only outbox observation against a scripted loopback IMAP server."""

import json
import os
from pathlib import Path
import socketserver
import sqlite3
import subprocess
import sys
import tempfile
import threading
from uuid import uuid4


GMAIL_ID = "ffdcba9876543210"
DECIMAL_ID = str(int(GMAIL_ID, 16)).encode("ascii")


class Peer(socketserver.StreamRequestHandler):
    def gmail_reply(self, folder, arg):
        fixture = self.server
        if arg.startswith(b"SEARCH "):
            if arg == b'SEARCH HEADER Message-ID "' + fixture.mid + b'"':
                result = b"4" if fixture.mode == "overlap" else b""
            elif arg == b'SEARCH X-GM-RAW "rfc822msgid:' + fixture.mid[1:-1] + b'"':
                result = b"4 4 7" if fixture.mode in ("exact", "commented-exact") else b"7"
                if fixture.mode == "overlap":
                    result = b"4 8"
            else:
                assert arg == b"SEARCH X-GM-MSGID " + DECIMAL_ID
                fixture.provider_queries.append(folder)
                result = b"4" if fixture.mode == "exact" else b"8"
            return b"* SEARCH " + result + b"\r\n"
        verb, uid, shape = arg.split(b" ", 2)
        assert verb == b"FETCH"
        attributes = (b" X-GM-MSGID " + DECIMAL_ID) if b"X-GM-MSGID" in shape else b""
        assert shape == (
            b"(UID "
            + (b"X-GM-MSGID " if attributes else b"")
            + b"BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])"
        )
        fixture.fetches.append((folder, uid))
        mid = fixture.mid if uid == b"4" else b"<other@example.test>"
        if fixture.mode == "commented-exact" and uid == b"4":
            mid = b"(before) " + mid + b" (after)"
        literal = b"Message-ID: " + mid + b"\r\n\r\n"
        if attributes and fixture.mode == "commented":
            literal = b"Message-ID: (comment <false@example.test>) <actual@[IPv6:a::b]> (after)\r\n\r\n"
        if attributes and fixture.mode == "ambiguous":
            literal = b"Message-ID: <one@example.test>\r\nMessage-ID: <two@example.test>\r\n\r\n"
        if attributes and fixture.mode == "missing-header":
            literal = b"\r\n"
        if attributes and fixture.mode == "invalid-header":
            literal = b"Message-ID: bad\r\n\r\n"
        if attributes and fixture.mode == "wrong-id":
            attributes = b" X-GM-MSGID 1"
        # Gmail may put the resource ID after the header literal. An unsolicited
        # FETCH for a different UID must never supply an attribute for this UID.
        out = b"* 1 FETCH (UID " + uid + b" BODY[HEADER.FIELDS (MESSAGE-ID)] {"
        out += str(len(literal)).encode() + b"}\r\n" + literal
        if attributes and fixture.mode == "other-uid":
            return out + b")\r\n* 2 FETCH (UID 99" + attributes + b")\r\n"
        return out + attributes + b")\r\n"

    def handle(self):
        fixture = self.server
        fixture.connections += 1
        folder = None
        authenticated = False
        self.wfile.write(b"* OK local IMAP fixture\r\n")
        while request := self.rfile.readline():
            tag, verb, *args = request.rstrip(b"\r\n").split(b" ", 2)
            arg = args[0] if args else b""
            status = b"OK"
            rows = b""
            if verb == b"CAPABILITY":
                extensions = b" X-GM-EXT-1" if fixture.gmail and authenticated else b""
                rows = b"* CAPABILITY IMAP4rev1" + extensions + b"\r\n"
            elif verb == b"LOGIN":
                authenticated = True
            elif verb == b"LOGOUT":
                self.wfile.write(b"* BYE\r\n" + tag + b" OK logout\r\n")
                return
            elif verb == b"LIST":
                rows = b'* LIST () "/" "Explicit"\r\n'
                for sent in fixture.roles:
                    rows += b'* LIST (\\Sent) "/" "' + sent + b'"\r\n'
            elif verb == b"EXAMINE":
                folder = arg.strip(b'"')
                fixture.selected.append(folder)
                if folder not in (b"INBOX", b"Provider Sent", b"Explicit"):
                    status = b"NO"
                else:
                    rows = b"* 8 EXISTS\r\n"
            elif verb == b"UID" and fixture.gmail:
                rows = self.gmail_reply(folder, arg)
            elif verb == b"UID" and arg.startswith(b"SEARCH "):
                assert arg == b'SEARCH HEADER Message-ID "' + fixture.mid + b'"'
                ids = b"1 1 2 3" if folder == b"INBOX" else b"3"
                if fixture.mode == "two-copies":
                    ids = b"1 3 3"
                if fixture.mode == "denied":
                    status = b"NO"
                elif fixture.mode != "missing-search":
                    rows = (
                        b"* SEARCH"
                        + (b"" if fixture.mode == "empty" else b" " + ids)
                        + b"\r\n"
                    )
            elif verb == b"UID" and arg.startswith(b"FETCH "):
                _, uid, shape = arg.split(b" ", 2)
                assert shape == b"(UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])"
                # The second field contains the search term but is not an exact match.
                value = (
                    (b"<other@example.test> (" + fixture.mid + b")")
                    if uid == b"2"
                    else fixture.mid
                )
                if fixture.mode == "commented-exact" and uid != b"2":
                    value = b"(before) " + value + b" (after)"
                literal = b"Message-ID: " + value + b"\r\n\r\n"
                if fixture.mode == "ambiguous" and uid != b"2":
                    literal = (
                        b"Message-ID: "
                        + fixture.mid
                        + b"\r\nMessage-ID: <extra@example.test>\r\n\r\n"
                    )
                if fixture.mode == "missing-field":
                    literal = b"\r\n"
                if fixture.mode == "wrong-uid":
                    uid = b"99"
                rows = (
                    b"* 1 FETCH (UID "
                    + uid
                    + b" BODY[HEADER.FIELDS (MESSAGE-ID)] {"
                    + str(len(literal)).encode()
                    + b"}\r\n"
                    + literal
                    + b")\r\n"
                )
            else:
                raise AssertionError((verb, arg))
            self.wfile.write(rows + tag + b" " + status + b" done\r\n")


def main(binary):
    with (
        tempfile.TemporaryDirectory() as directory,
        socketserver.TCPServer(("127.0.0.1", 0), Peer) as server,
    ):
        server.gmail = False
        server.connections = 0
        threading.Thread(target=server.serve_forever, daemon=True).start()
        root = Path(directory)
        env = {k: v for k, v in os.environ.items() if not k.startswith("GDS_MAIL_")}
        env.update(
            HOME=directory,
            XDG_DATA_HOME=directory,
            XDG_CONFIG_HOME=directory,
            GDS_MAIL_FROM="me@example.test",
            GDS_MAIL_USER="fixture",
            GDS_MAIL_PASSWORD="fixture",
            GDS_MAIL_IMAP_HOST="127.0.0.1",
            GDS_MAIL_IMAP_PORT=str(server.server_address[1]),
            GDS_MAIL_IMAP_SECURITY="plain-local",
            GDS_MAIL_SMTP_HOST="127.0.0.1",
            GDS_MAIL_SMTP_PORT="1",
            GDS_MAIL_SMTP_SECURITY="plain-local",
            GDS_MAIL_SENT_MODE="server",
        )
        body = root / "body"
        body.write_text("Unsubmitted local fixture.")

        def queue(config):
            return json.loads(
                subprocess.check_output(
                    [
                        binary,
                        "send",
                        "--queue",
                        "--to",
                        "recipient@example.test",
                        "--subject",
                        "Unsubmitted",
                        "--body-file",
                        body,
                    ],
                    env=config,
                )
            )

        def run_observer(command, item, config, expected):
            server.selected = []
            server.provider_queries = []
            server.fetches = []
            server.mid = item["message_id"].encode("ascii")
            result = subprocess.run(
                [binary, "outbox", command, item["id"]], env=config, capture_output=True
            )
            if expected is None:
                assert result.returncode != 0 and not result.stdout and result.stderr, (
                    result
                )
            else:
                assert result.returncode == 0, result.stderr
                assert json.loads(result.stdout) == expected, result.stdout
                assert len(server.fetches) == len(set(server.fetches))

        def observe(item, *, expected=None, config=env, rewritten=False):
            counts = None
            if expected is not None:
                counts = {"inbox_count": expected[0], "sent_count": expected[1]}
                if rewritten:
                    counts["provider_rewrote_message_id"] = True
            run_observer("observe", item, config, counts)

        def observe_sent(item, folder=None, count=0, ids=(), config=env):
            expected = (
                None
                if folder is None
                else {
                    "folder": folder,
                    "sent_count": count,
                    "message_ids": sorted(ids),
                }
            )
            run_observer("observe-sent", item, config, expected)
            assert b"INBOX" not in server.selected
            if folder is not None:
                assert server.selected == [folder.encode("ascii")]

        def state():
            with sqlite3.connect(root / "gds-mail/outbox/queue.sqlite3") as conn:
                return list(conn.iterdump())

        item = queue(env | {"GDS_MAIL_SENT_FOLDER": "Explicit"})
        no_fallback = queue(env)
        inbox_fallback = queue(env | {"GDS_MAIL_SENT_FOLDER": "INBOX"})
        initial = state()
        # Observation must keep using the active profile until a regular launch
        # or explicit backup command activates a prepared restore.
        pending = root / "gds-mail-recovery/pending"
        pending.write_text("pending test generation")
        server.roles = [b"Provider Sent"]
        server.mode = "normal"
        observe(item, expected=(2, 1))
        assert server.selected == [b"INBOX", b"Provider Sent"]
        observe_sent(item, "Provider Sent", 1, [item["message_id"]])
        server.mode = "commented-exact"
        observe(item, expected=(2, 1))
        observe_sent(item, "Provider Sent", 1, [item["message_id"]])
        server.mode = "two-copies"
        observe_sent(item, "Provider Sent", 2, [item["message_id"]])
        server.mode = "ambiguous"
        observe(item, expected=(2, 1))
        observe_sent(item)
        for mode in ("denied", "missing-search", "wrong-uid", "missing-field"):
            server.mode = mode
            observe(item)
            observe_sent(item)
        server.mode = "empty"
        server.roles = []
        observe(item, expected=(0, 0))
        assert server.selected == [b"INBOX", b"Explicit"]
        observe(no_fallback)
        observe(inbox_fallback)
        observe_sent(item, "Explicit")
        observe_sent(no_fallback)
        observe_sent(inbox_fallback)
        server.roles = [b"Provider Sent", b"Duplicate role"]
        observe(no_fallback)
        before = server.connections
        observe(item | {"id": str(uuid4())})
        observe(item, config=env | {"GDS_MAIL_SMTP_USER": "other-sender"})
        observe(item, config=env | {"GDS_MAIL_IMAP_USER": "other-inbox"})
        observe_sent(item, config=env | {"GDS_MAIL_IMAP_USER": "other-inbox"})
        assert server.connections == before
        assert state() == initial
        assert pending.read_text() == "pending test generation"
        # Local accepted receipt for the exact SMTP/IMAP profile. No delivery is performed.
        with sqlite3.connect(root / "gds-mail/outbox/queue.sqlite3") as db:
            attempt = db.execute(
                "INSERT INTO attempts(item,operation,result,detail) VALUES(?,'gmail_api','accepted','HTTP 200')",
                (item["id"],),
            ).lastrowid
            db.execute("INSERT INTO gmail_receipts VALUES (?,?)", (attempt, GMAIL_ID))
        initial = state()
        server.gmail = True
        server.roles = [b"Provider Sent"]
        server.mode = "exact"
        observe(no_fallback, expected=(1, 1))
        assert not server.provider_queries
        server.mode = "commented-exact"
        observe(no_fallback, expected=(1, 1))
        observe_sent(no_fallback, "Provider Sent", 1, [no_fallback["message_id"]])
        assert not server.provider_queries
        server.mode = "exact"
        observe(item, expected=(1, 1))
        assert server.provider_queries == [b"INBOX", b"Provider Sent"]
        server.mode = "rewritten"
        observe(no_fallback, expected=(0, 0))
        observe(item, expected=(1, 1), rewritten=True)
        observe_sent(no_fallback, "Provider Sent")
        observe_sent(item, "Provider Sent", 1, ["<other@example.test>"])
        server.roles = []
        observe_sent(item)
        server.roles = [b"Provider Sent"]
        server.mode = "commented"
        observe_sent(item, "Provider Sent", 1, ["<actual@[IPv6:a::b]>"])
        server.mode = "overlap"
        observe(item, expected=(2, 2), rewritten=True)
        observe_sent(
            item, "Provider Sent", 2, [item["message_id"], "<other@example.test>"]
        )
        server.mode = "ambiguous"
        observe_sent(item)
        for mode in ("wrong-id", "other-uid", "missing-header", "invalid-header"):
            server.mode = mode
            observe(item)
            observe_sent(item)
        assert state() == initial
        assert pending.read_text() == "pending test generation"

        # The existing archive check uses the same evidence and retains an accurate reason.
        pending.unlink()
        server.mode = "rewritten"
        archived = json.loads(
            subprocess.check_output([binary, "outbox", "archive", item["id"]], env=env)
        )
        assert archived["archive"] == "complete", archived["archive_detail"]
        assert (
            "Gmail message ID" in archived["archive_detail"]
            and "RFC Message-ID changed" in archived["archive_detail"]
        )
        server.shutdown()
        print(
            "PASS read-only inbox/sent counts, sender-only RFC ID evidence, Gmail rewrite and unchanged outbox."
        )


if __name__ == "__main__":
    main(sys.argv[1])
