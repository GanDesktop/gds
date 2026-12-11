"""Real GreenMail keywords and an independent, loopback-only Gmail extension fixture."""
import contextlib
import imaplib
import json
import os
import re
import socket
import socketserver
import sqlite3
import subprocess
import sys
import threading
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


@contextlib.contextmanager
def extensions(upstream_port):
    """Forward ordinary IMAP to GreenMail; model only capability, permanence and Gmail fields."""
    state = {"gmail": False, "keyword": False, "commands": [], "labels": {1: [], 2: []}}
    lock = threading.Lock()

    class Relay(socketserver.StreamRequestHandler):
        def handle(self):
            try:
                with socket.create_connection(("127.0.0.1", upstream_port), 8) as upstream, upstream.makefile("rb") as peer:
                    self.wfile.write(peer.readline())
                    while line := self.rfile.readline():
                        tag, command = line.rstrip(b"\r\n").split(b" ", 1)
                        with lock:
                            if command.startswith(b"UID "):
                                state["commands"].append(command)
                            match = re.fullmatch(rb"UID STORE ([0-9]+) ([+-])X-GM-LABELS \((.+)\)", command)
                            if match and state["gmail"]:
                                uid, op, value = int(match[1]), match[2], match[3]
                                labels = state["labels"][uid]
                                if op == b"+" and value not in labels:
                                    labels.append(value)
                                if op == b"-" and value in labels:
                                    labels.remove(value)
                                self.wfile.write(tag + b" OK label stored\r\n")
                                continue
                            match = re.fullmatch(rb"UID FETCH ([0-9,]+) \(UID X-GM-MSGID X-GM-LABELS\)", command)
                            if match and state["gmail"]:
                                for token in match[1].split(b","):
                                    uid = int(token)
                                    labels = b" ".join(state["labels"][uid])
                                    fields = b"X-GM-LABELS (" + labels + b") UID " + token + b" X-GM-MSGID " + str(2**64-uid).encode()
                                    self.wfile.write(b"* " + token + b" FETCH (" + fields + b")\r\n")
                                self.wfile.write(tag + b" OK completed\r\n")
                                continue
                        upstream.sendall(line)
                        while reply := peer.readline():
                            if reply.startswith(b"* CAPABILITY ") and state["gmail"]:
                                reply = reply.rstrip(b"\r\n") + b" X-GM-EXT-1\r\n"
                            if b"[PERMANENTFLAGS (" in reply and not state["keyword"]:
                                reply = re.sub(rb"\[PERMANENTFLAGS \([^)]*\)\]", rb"[PERMANENTFLAGS (\\Seen Fixed)]", reply)
                            self.wfile.write(reply)
                            if reply.startswith(tag + b" "):
                                break
                        if command == b"LOGOUT":
                            return
            except (ConnectionError, OSError):
                pass

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads = True
    with Server(("127.0.0.1", 0), Relay) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_address[1], state
        finally:
            server.shutdown()
            thread.join()


def check(binary):
    with local_server(False) as (env, ports, _), TemporaryDirectory() as home:
        env.update(HOME=home, XDG_CONFIG_HOME=home, DBUS_SESSION_BUS_ADDRESS="unix:path="+home+"/no-bus")
        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as second:
            second.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
            for uid in [1, 2]:
                assert second.append("INBOX", None, None,
                    f"From: Reader <reader@localhost>\r\nSubject: Tags {uid}\r\nMessage-ID: <{uid}@localhost>\r\n\r\nOriginal {uid}.\r\n".encode())[0]=="OK"

            def cli(*args):
                r = subprocess.run([binary, *map(str,args)], env=env, capture_output=True, timeout=30)
                assert r.returncode==0,(args,r.stderr.decode())
                return json.loads(r.stdout)

            def label(scope, name, *args):
                return cli("actions","label","--scope",scope,"--name",name,"--folder","INBOX","--epoch",epoch,"--uid",1,*args)

            def tags(folder="INBOX"):
                page=cli("headers","--folder",folder,"--cached")
                return {row["uid"]:{(t["scope"],t["name"],t["color"]) for t in row["labels"]} for row in page["messages"]}

            epoch=cli("headers")["uid_validity"]
            label("local","个人","--color","green")
            assert label("keyword","Project","--color","red","--queue")[0]["state"]=="pending"
            assert ("keyword","project","red") in tags()[1]
            cli("actions","flush")
            assert tags()=={1:{("local","个人","green"),("keyword","project","red")},2:set()}
            second.select("INBOX")
            assert b"project" in second.uid("FETCH","1","(UID FLAGS)")[1][0].lower()
            assert b"project" not in second.uid("FETCH","2","(UID FLAGS)")[1][0].lower()
            unified=cli("unified")
            hits=unified["messages"] if "messages" in unified else unified["hits"]
            assert len([h for h in hits if h["uid"]==1])==1
            assert len(next(h for h in hits if h["uid"]==1)["labels"])==2
            second.uid("STORE","1","-FLAGS","(project)")
            second.uid("STORE","1","+FLAGS","(FromOtherClient)")
            cli("headers")
            assert tags()[1]=={("local","个人","green"),("keyword","fromotherclient","gray")}

        with extensions(ports["imap"]) as (port,state):
            env["GDS_MAIL_IMAP_PORT"]=str(port)
            epoch=cli("headers")["uid_validity"]
            label("keyword","Unavailable","--color","purple")
            assert ("local","unavailable","purple") in tags()[1]
            assert not any(b"STORE" in c for c in state["commands"])
            label("keyword","Fixed")
            assert any(b"STORE" in c and b"(fixed)" in c for c in state["commands"])
            label("gmail","未启用")
            assert ("local","未启用","gray") in tags()[1]
            assert not any(b"X-GM-" in c for c in state["commands"])

            state["gmail"]=True
            state["labels"][1]=[b"\\Inbox",b'"Already present (one)"']
            cli("headers")
            label("gmail","项目 & team","--color","orange")
            label("gmail","Second")
            assert {("gmail","项目 & team","orange"),("gmail","Second","gray"),("gmail","Already present (one)","gray")} <= tags()[1]
            with imaplib.IMAP4("127.0.0.1",port) as inspector:
                inspector.login(env["GDS_MAIL_USER"],env["GDS_MAIL_PASSWORD"])
                inspector.select("INBOX")
                attrs=inspector.uid("FETCH","1","(UID X-GM-MSGID X-GM-LABELS)")[1][0]
                assert b'"&mHl27g- &- team"' in attrs and b'"Second"' in attrs,attrs
            label("gmail","Second","--remove")
            assert ("gmail","Second","gray") not in tags()[1]
            state["labels"][1]=[b'"Different client"']
            cli("headers")
            assert ("gmail","Different client","gray") in tags()[1]
            assert ("gmail","项目 & team","orange") not in tags()[1]
    print("GreenMail: independent client verified keyword create/change, offline journal, local colors and one unified row. Loopback extension: PERMANENTFLAGS allowlist, local fallback, X-GM capability gating, Unicode labels, multi-label and remote removal passed.")


if __name__=="__main__":
    check(str(Path(sys.argv[1]).resolve()))
