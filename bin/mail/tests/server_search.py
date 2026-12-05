"""J35. Exercise the production search command against two independent loopback IMAP clients."""
import contextlib
import imaplib
import json
import os
from pathlib import Path
import socket
import socketserver
import subprocess
import sys
import threading

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


def message(uid, folder):
    subject = f"Archive letter {uid:02d}"
    body = "ZebraLedger private body" if uid in (1, 41) else "Ordinary message"
    return (f"From: Robin <robin@example.test>\r\nTo: Reader <reader@example.test>\r\n"
            f"Subject: {subject}\r\nMessage-ID: <{uid}-{folder}@example.test>\r\n"
            "Date: Sun, 08 Nov 2026 12:15:00 +0300\r\nContent-Type: text/plain; charset=utf-8\r\n"
            f"\r\n{body} in {folder}.\r\n").encode()


@contextlib.contextmanager
def search_proxy(port):
    """Forward plaintext only between ephemeral loopback test services. Can refuse UID SEARCH."""
    state = {"reject": False, "connections": 0, "queries": [], "bodies": []}

    class Relay(socketserver.StreamRequestHandler):
        def handle(self):
            try:
                with socket.create_connection(("127.0.0.1", port), 5) as backend, backend.makefile("rb") as reader:
                    state["connections"] += 1
                    self.wfile.write(reader.readline())
                    while command := self.rfile.readline():
                        tag, args = command.rstrip(b"\r\n").split(b" ", 1)
                        if args.startswith(b"UID SEARCH"):
                            state["queries"].append(args)
                            if state["reject"]:
                                self.wfile.write(tag + b" NO [BADCHARSET (US-ASCII)] Search is disabled\r\n")
                                continue
                        if b"BODY.PEEK[]" in args:
                            state["bodies"].append(args)
                        backend.sendall(command)
                        while line := reader.readline():
                            self.wfile.write(line)
                            if line.startswith(b"+"):
                                # Forward a synchronizing search literal plus command terminator.
                                backend.sendall(self.rfile.readline())
                            if line.startswith(tag + b" "):
                                break
                        if args == b"LOGOUT":
                            break
            except OSError:
                pass

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads = True
    with Server(("127.0.0.1", 0), Relay) as proxy:
        thread = threading.Thread(target=proxy.serve_forever, daemon=True)
        thread.start()
        try:
            yield proxy.server_address[1], state
        finally:
            proxy.shutdown()
            thread.join()


def check(binary):
    import sqlite3
    from email.message import EmailMessage
    from email import policy
    with local_server(False) as (env, ports, _), search_proxy(ports["imap"]) as (port, state):
        home = Path(env["XDG_DATA_HOME"]).parent / "home"
        home.mkdir()
        env.update(HOME=str(home), XDG_CONFIG_HOME=str(home), DBUS_SESSION_BUS_ADDRESS=f"unix:path={home}/absent",
                   GDS_MAIL_IMAP_PORT=str(port))
        db_path = Path(env["XDG_DATA_HOME"]) / "gds-mail/inbox.sqlite3"

        def cli(*args, raw=False):
            cmd = subprocess.run([binary, *map(str, args)], env=env, capture_output=True, timeout=45)
            assert cmd.returncode == 0, (args, cmd.stderr.decode())
            return cmd.stdout if raw else json.loads(cmd.stdout)

        def search(*args):
            return cli("search", "ZebraLedger", "--server", *args)

        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as other:
            other.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
            assert other.create("Other")[0] == "OK"
            for folder, count in (("INBOX", 41), ("Other", 1)):
                for uid in range(1, count + 1):
                    assert other.append(folder, None, None, message(uid,folder))[0] == "OK"

            # A real UTF-8 synchronizing literal and MIME-encoded subject, in an
            # unsynced folder with the same UID as the English body-only match.
            assert other.create("Travel")[0]=="OK"
            travel=EmailMessage(policy=policy.SMTP)
            travel["Subject"]="旅行报销"
            travel.set_content("两张发票")
            assert other.append("Travel",None,None,travel.as_bytes())[0]=="OK"
            initial = cli("headers")
            epoch = initial["uid_validity"]
            # The recent cached match and an older body-only match share a query.
            assert [r["uid"] for r in cli("search","ZebraLedger","--folder","INBOX")] == [41]
            state["bodies"].clear()
            report = search("--folder","inbox")
            assert not report["server"]["failures"], report
            assert {r["uid"] for r in report["hits"]} == {1,41} and len(report["hits"])==2, report
            assert all(r["server_match"] for r in report["hits"])
            assert not next(r for r in report["hits"] if r["uid"]==1)["body_cached"]
            assert not state["bodies"], state["bodies"]
            assert any(b'UID SEARCH TEXT "ZebraLedger"' == q for q in state["queries"])
            with sqlite3.connect(db_path) as db:
                assert db.execute("SELECT uid FROM imap_search_sparse WHERE folder='INBOX'").fetchall()==[(1,)]
                assert db.execute("SELECT min(uid) FROM imap_headers h WHERE h.folder='INBOX' AND NOT EXISTS "
                                  "(SELECT 1 FROM imap_search_sparse s WHERE (s.account,s.folder,s.uid_validity,s.uid)="
                                  "(h.account,h.folder,h.uid_validity,h.uid))").fetchone()==(22,)

            both = search()
            assert sorted((r["folder"],r["uid"]) for r in both["hits"]) == [("INBOX",1),("INBOX",41),("Other",1)], both
            chinese = cli("search","发票","--server","--folder","Travel")
            assert [(r["uid"],r["subject"],r["body_cached"]) for r in chinese["hits"]]==[(1,"旅行报销",False)], chinese
            assert any(q.startswith(b"UID SEARCH CHARSET UTF-8 TEXT {") for q in state["queries"])
            assert not cli("search","发票","--folder","Travel")
            limited = search("--folder","INBOX","--server-limit",1)
            assert limited["server"]["truncated"]==1, limited
            date = search("--folder","INBOX","--since","2026-11-08T09:15:00Z","--before","2026-11-08T09:15:01Z")
            assert len(date["hits"])==2, date
            assert not search("--folder","INBOX","--before","2026-11-08T09:15:00Z")["hits"]
            filtered = search("--folder","INBOX","--recipient","reader","--sender","robin","--subject","letter","--unread")
            assert len(filtered["hits"])==2, filtered
            no_net = state["connections"]
            assert search("--folder","INBOX","--has-attachment")["server"]["attachments_unsupported"]
            offline = search("--folder","INBOX","--cached")
            assert offline["server"]["offline"] and [r["uid"] for r in offline["hits"]]==[41]
            assert state["connections"]==no_net
            state["reject"] = True
            rejected = search("--folder","INBOX")
            assert rejected["server"]["failures"] and [r["uid"] for r in rejected["hits"]]==[41], rejected
            state["reject"] = False
            assert len(search("--folder","INBOX")["hits"]) == 2
            original = cli("receive","--folder","INBOX","--uid-validity",epoch,"--uid",1,raw=True)
            assert b"ZebraLedger private body in INBOX" in original
            assert cli("receive","--folder","INBOX","--uid-validity",epoch,"--uid",1,"--cached",raw=True)==original
            assert len(search("--folder","INBOX","--cached")["hits"]) == 2
            other.select("INBOX")
            assert b"\\Seen" not in other.uid("FETCH","1","(UID FLAGS)")[1][0]
            assert other.delete("Other")[0]=="OK"
            assert other.create("Other")[0]=="OK"
            assert other.append("Other",None,None,b"Subject: Replacement\r\n\r\nOther body.\r\n")[0]=="OK"
            assert not search("--folder","Other")["hits"]
            assert not cli("search","Archive letter","--folder","Other")
            print("J35 GreenMail passed: remote-only body and overlap; folder-scoped identities; read-only summaries; bounded coverage; UTC, Unicode and address filters; offline, rejected SEARCH, reconnect and on-demand original; UIDVALIDITY reset.")


if __name__ == "__main__":
    check(sys.argv[1])
