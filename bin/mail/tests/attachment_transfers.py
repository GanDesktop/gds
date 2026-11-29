"""Verify partial MIME section downloads against GreenMail and two identically named attachments."""

import base64
from contextlib import contextmanager
from email.message import EmailMessage
from email.policy import SMTP
import imaplib
import json
from pathlib import Path
import re
import select
import socket
import socketserver
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server

NAME = "季度资料.bin"
FIRST = bytes(range(256)) * 4200
SECOND = (b"notes = body\r\n" * 7000) + b"\x00\xff"


def sample():
    m = EmailMessage(policy=SMTP)
    m["Subject"] = "Quarterly review files"
    m["From"] = "Robin <robin@example.test>"
    m["To"] = "reader@localhost"
    m.set_content("The two attachments have identical names but different contents.")
    for data, cte in [(FIRST, "base64"), (SECOND, "quoted-printable")]:
        m.add_attachment(
            data, maintype="application", subtype="octet-stream", cte=cte, filename=NAME
        )
    m.add_attachment(
        b"", maintype="application", subtype="octet-stream", filename="empty.bin"
    )
    return m.as_bytes()


@contextmanager
def observed_server(upstream, pause, observe):
    class Relay(socketserver.BaseRequestHandler):
        def handle(self):
            try:
                with socket.create_connection(("127.0.0.1", upstream), 6) as target:
                    while True:
                        for source in select.select([self.request, target], [], [], 20)[
                            0
                        ]:
                            data = source.recv(65536)
                            if not data:
                                return
                            if source is self.request:
                                section = re.search(
                                    rb"BODY.PEEK\[(\d*)\]<(\d+)\.", data, re.I
                                )
                                if section:
                                    offset = int(section[2])
                                    observe(("range", section[1].decode(), offset))
                                    if offset and pause():
                                        while pause():
                                            if select.select([source], [], [], 0.05)[
                                                0
                                            ] and not source.recv(1, socket.MSG_PEEK):
                                                observe(
                                                    (
                                                        "cancelled",
                                                        section[1].decode(),
                                                        offset,
                                                    )
                                                )
                                                return
                                target.sendall(data)
                            else:
                                self.request.sendall(data)
            except (ConnectionError, OSError):
                return

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads = True

    with Server(("127.0.0.1", 0), Relay) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_address[1]
        finally:
            server.shutdown()
            thread.join()


def check():
    script = (
        "__name__='gds_mail_attachments'\n"
        + (ROOT / "bin/mail/src/features/transport/mail_worker.py").read_text()
        + "\n"
        + (ROOT / "bin/mail/src/features/transport/attachments_worker.py").read_text()
    )
    with (
        local_server(False) as (env, ports, _),
        imaplib.IMAP4("127.0.0.1", ports["imap"]) as independent,
    ):
        independent.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
        assert independent.append("INBOX", None, None, sample())[0] == "OK"
        independent.select("INBOX")
        events = []
        pause = threading.Event()
        with observed_server(ports["imap"], pause.is_set, events.append) as port:
            env["GDS_MAIL_IMAP_PORT"] = str(port)
            req = {
                "folder": "INBOX",
                "epoch": int(independent.response("UIDVALIDITY")[1][0]),
                "uid": 1,
            }

            def launch(op, request):
                proc = subprocess.Popen(
                    [sys.executable, "-I", "-B", "-c", script, op],
                    env=env,
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                )
                proc.stdin.write(json.dumps(request).encode())
                proc.stdin.close()
                return proc

            def finish(op, request, success=True):
                proc = launch(op, request)
                try:
                    result = [json.loads(line) for line in proc.stdout]
                    assert (proc.wait(timeout=20) == 0) == success, result[-1:]
                    return result
                finally:
                    proc.kill()
                    proc.wait()

            parts = finish("list", req)[0]
            assert [(p["section"], p["name"]) for p in parts] == [
                ("2", NAME),
                ("3", NAME),
                ("4", "empty.bin"),
            ]
            for part, original in zip(parts, [FIRST, SECOND, b""], strict=True):
                rows = finish("download", req | part)
                assert rows[-1] == {"done": True}
                positions = [r["at"] for r in rows[:-1]]
                assert positions == sorted(positions)
                assert (
                    b"".join(base64.b64decode(r["data"]) for r in rows[:-1]) == original
                )
            assert not any(section == "" for _, section, _ in events), events
            assert (
                "error" in finish("list", req | {"epoch": req["epoch"] + 1}, False)[0]
            )
            before = len(events)
            pause.set()
            proc = launch("download", req | parts[0])
            try:
                assert json.loads(proc.stdout.readline())["at"] == 65536
                deadline = time.monotonic() + 3
                while (
                    not any(off > 0 for _, _, off in events[before:])
                    and time.monotonic() < deadline
                ):
                    time.sleep(0.02)
                proc.kill()
                proc.wait(timeout=2)
                while (
                    not any(k == "cancelled" for k, _, _ in events[before:])
                    and time.monotonic() < deadline
                ):
                    time.sleep(0.02)
                assert any(k == "cancelled" for k, _, _ in events[before:]), events[
                    before:
                ]
            finally:
                pause.clear()
                proc.kill()
                proc.wait()
            flags = independent.uid("FETCH", "1", "(FLAGS)")[1][0]
            assert b"\\Seen" not in flags, flags
    print(
        "PASS partial PEEK, duplicate Chinese filenames, base64, quoted-printable, empty file, stale mailbox, exact bytes and interrupted slow socket"
    )


if __name__ == "__main__":
    check()
