"""Archive through the normal CLI against GreenMail with a private Gmail IMAP extension peer."""
import contextlib
import imaplib
import json
import os
from pathlib import Path
import re
import socket
import socketserver
import subprocess
import sys
import threading

from labels import local_server

ALL = "Tous les messages"
LABEL = "Projects"
OFFSET = {"INBOX": 0, ALL: 2, LABEL: 1}
MAX_ID = 2**64 - 1


def original(number):
    return (f"From: Reader <reader@localhost>\r\nSubject: Item {number}\r\n"
            f"Message-ID: <archive-{number}@localhost>\r\n\r\nBody {number}.\r\n").encode()


@contextlib.contextmanager
def peer(server_env, port):
    def authenticated():
        c = imaplib.IMAP4("127.0.0.1", port, timeout=10)
        c.login(server_env["GDS_MAIL_USER"], server_env["GDS_MAIL_PASSWORD"])
        return c

    with authenticated() as c:
        for folder, padding in OFFSET.items():
            if folder != "INBOX":
                assert c.create(f'"{folder}"')[0] == "OK"
            for index in range(1-padding, 6):
                assert c.append(f'"{folder}"', None, None, original(index))[0] == "OK"
        assert c.create("Records")[0] == "OK"
    state = dict(gmail=True, standard=False, inbox=set(range(1, 6)), changes=[], drop="", commands=[], replace_epoch=False)

    class Relay(socketserver.StreamRequestHandler):
        def handle(self):
            folder = None
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=15) as upstream, upstream.makefile("rb") as remote:
                    self.wfile.write(remote.readline())
                    while line := self.rfile.readline():
                        tag, cmd = line.rstrip(b"\r\n").split(b" ", 1)
                        if cmd.startswith((b"EXAMINE ", b"SELECT ")):
                            folder = cmd.split(b" ", 1)[1].strip(b'"').decode()
                        if cmd.startswith(b"UID "):
                            state["commands"].append((folder, cmd))
                        search = re.fullmatch(rb"UID SEARCH X-GM-MSGID ([0-9]+)", cmd)
                        if search:
                            assert state["gmail"] and folder == ALL
                            number = MAX_ID - int(search[1])
                            hit = str(number + OFFSET[folder]).encode() if 1 <= number <= 5 else b""
                            self.wfile.write(b"* SEARCH " + hit + b"\r\n" + tag + b" OK found\r\n")
                            continue
                        fetch = re.fullmatch(rb"UID FETCH ([0-9,]+) \(UID X-GM-MSGID X-GM-LABELS\)", cmd)
                        if fetch:
                            assert state["gmail"]
                            for uid in map(int, fetch[1].split(b",")):
                                number = uid - OFFSET.get(folder, 0)
                                if folder == "INBOX" and number not in state["inbox"]:
                                    continue
                                msgid = MAX_ID-number if number > 0 else 90+uid
                                labels = [b"Projects", b'"second label"']
                                if number in state["inbox"]:
                                    labels.append(rb"\Inbox")
                                data = b"UID %d X-GM-MSGID %d X-GM-LABELS (%s)" % (uid, msgid, b" ".join(labels))
                                self.wfile.write(b"* %d FETCH (" % uid + data + b")\r\n")
                            self.wfile.write(tag + b" OK fetched\r\n")
                            continue
                        if b"X-GM-LABELS" in cmd:
                            assert state["gmail"] and folder == ALL
                            store = re.fullmatch(rb"UID STORE ([0-9]+) -X-GM-LABELS \(\\Inbox\)", cmd)
                            assert store, cmd
                            number = int(store[1]) - OFFSET[ALL]
                            state["changes"].append(number)
                            drop, state["drop"] = state["drop"], ""
                            if drop == "before":
                                return
                            with authenticated() as inspector:
                                assert inspector.select("INBOX")[0] == "OK"
                                assert inspector.uid("STORE", str(number), "+FLAGS", r"(\Deleted)")[0] == "OK"
                                assert inspector.expunge()[0] == "OK"
                            state["inbox"].discard(number)
                            if drop == "after":
                                return
                            self.wfile.write(tag + b" OK applied\r\n")
                            continue
                        upstream.sendall(line)
                        while reply := remote.readline():
                            if reply.startswith(b"* CAPABILITY ") and state["gmail"]:
                                reply = reply.rstrip(b"\r\n") + b" X-GM-EXT-1\r\n"
                            if folder == ALL and state["replace_epoch"] and b"UIDVALIDITY " in reply:
                                reply = re.sub(rb"UIDVALIDITY [0-9]+", b"UIDVALIDITY 4000000000", reply)
                            if reply.startswith(b"* LIST ("):
                                if ALL.encode() in reply:
                                    reply = reply.replace(b"(", b"(\\All ", 1)
                                if state["standard"] and b"Records" in reply:
                                    reply = reply.replace(b"(", b"(\\Archive ", 1)
                            self.wfile.write(reply)
                            if reply.startswith(tag + b" "):
                                break
                        if cmd == b"LOGOUT":
                            return
            except (ConnectionError, OSError):
                pass

    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Relay) as relay:
        thread = threading.Thread(target=relay.serve_forever, daemon=True)
        thread.start()
        try:
            yield relay.server_address[1], state, authenticated
        finally:
            relay.shutdown()
            thread.join()


def verify(binary):
    with local_server(False) as (env, ports, _), peer(env, ports["imap"]) as (port, state, authenticated):
        home = Path(env["XDG_DATA_HOME"]).parent
        env.update(GDS_MAIL_IMAP_PORT=str(port), HOME=str(home), XDG_CONFIG_HOME=str(home),
                   DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(home / "absent"))

        def cli(*args):
            result = subprocess.run([binary, *map(str, args)], env=env, capture_output=True, timeout=45)
            assert result.returncode == 0, (args, result.stderr.decode())
            return json.loads(result.stdout)

        def role():
            cli("folders")
            return next(r for r in cli("actions", "roles") if r["role"] == "archive")["effective"]

        def headers(folder, cached=False):
            return cli("headers", "--folder", folder, *(["--cached"] if cached else []))

        def archive(folder, number, *args):
            return cli("actions", "apply", "archive", "--folder", folder, "--epoch", epochs[folder],
                       "--uid", number+OFFSET[folder], *args)[0]

        state["gmail"] = False
        assert role() is None
        state["standard"] = True
        assert role() == "Records"
        state.update(gmail=True, standard=False)
        assert role() == ALL
        cli("actions", "map", "archive", "Records")
        assert role() == "Records"
        cli("actions", "map", "archive", "--automatic")
        assert role() == ALL
        epochs = {folder: headers(folder)["uid_validity"] for folder in OFFSET}
        print("Passed ordinary IMAP, standard Archive, localized Gmail All Mail and explicit override.")

        item = archive(LABEL, 1)
        assert (item["state"], item["target_uid"], item["gmail_msgid"]) == ("applied", 1+OFFSET[ALL], str(MAX_ID-1)), item
        assert 1 not in {m["uid"] for m in headers("INBOX", True)["messages"]}
        for folder in (LABEL, ALL):
            msg = next(m for m in headers(folder, True)["messages"] if m["uid"] == 1+OFFSET[folder])
            assert {x["name"] for x in msg["labels"] if x["scope"]=="gmail"} == {"Projects", "second label"}
        assert archive(ALL, 1)["state"] == "applied"
        assert state["changes"] == [1]
        print("Passed label-origin archive; retained other labels and All Mail; repeating an archived item made no write.")

        for number, drop in [(2, "after"), (3, "before")]:
            state["drop"] = drop
            item = archive("INBOX", number)
            assert item["state"] == "pending", item
            result = next(x for x in cli("actions", "flush") if x["id"] == item["id"])
            assert state["changes"].count(number) == 1, (number, drop, result, state["changes"])
            if drop == "before":
                assert result["state"] == "failed", result
                assert cli("actions", "retry", item["id"])[0]["state"] == "applied"
                assert state["changes"].count(number) == 2
            else:
                assert result["state"] == "applied"
                assert result["target_uid"] == number+OFFSET[ALL]
        print("Passed dropped acknowledgement and dropped-before-write. Recovery only reads until explicit retry.")

        queued = archive("INBOX", 4, "--queue")
        state["gmail"] = False
        item = next(x for x in cli("actions", "flush") if x["id"] == queued["id"])
        assert item["state"] == "conflict" and 4 not in state["changes"]
        state["gmail"] = True
        with authenticated() as inspector:
            for folder in (ALL, LABEL, "INBOX"):
                assert inspector.select(f'"{folder}"', readonly=True)[0] == "OK"
                for number in (1, 2, 3):
                    uid = number+OFFSET[folder]
                    rows = inspector.uid("FETCH", str(uid), "(UID BODY.PEEK[])")[1]
                    data = [r[1] for r in rows if isinstance(r, tuple)]
                    assert data == ([] if folder == "INBOX" else [original(number)]), (folder, number)
        assert not any(cmd.startswith((b"UID COPY", b"UID MOVE", b"UID EXPUNGE")) or b"+FLAGS" in cmd
                       for _folder, cmd in state["commands"])
        waiting = archive(LABEL, 5, "--queue")
        state["replace_epoch"] = True
        conflict = next(x for x in cli("actions", "flush") if x["id"] == waiting["id"])
        assert conflict["state"] == "conflict" and 5 not in state["changes"]
        state["replace_epoch"] = False
        cli("actions", "map", "archive", "Records")
        moved = archive("INBOX", 5)
        assert moved["state"] == "applied" and moved["action"] == {"move": "Records"}
        assert 5 not in state["changes"]
        with authenticated() as inspector:
            inspector.select("Records", readonly=True)
            rows = inspector.uid("FETCH", str(moved["target_uid"]), "(UID BODY.PEEK[])")[1]
            assert [r[1] for r in rows if isinstance(r, tuple)] == [original(5)]
        print("Passed byte checks, UIDVALIDITY conflict, capability loss, and explicit standard MOVE.")


if __name__ == "__main__":
    verify(str(Path(sys.argv[1]).resolve()))
