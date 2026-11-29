#!/usr/bin/env python3
"""Verify the official POP3 CLI against GreenMail and a private desktop credential vault."""

import contextlib
import imaplib
import json
import os
from pathlib import Path
import poplib
import re
import secrets
import select
import socket
import socketserver
import sqlite3
import ssl
import subprocess
import sys
import threading
import time

from accounts import isolated, keyring, bus_call, SERVICE, local_demo


@contextlib.contextmanager
def observe(upstream):
    commands = []
    quit_fault = threading.Event()
    no_uidl = threading.Event()

    class Handler(socketserver.BaseRequestHandler):
        def handle(self):
            with socket.create_connection(("127.0.0.1", upstream), timeout=5) as target:
                while True:
                    for src in select.select([self.request, target], [], [], 35)[0]:
                        buf = src.recv(65536)
                        if not buf:
                            return
                        if src is self.request:
                            # Record only transaction command names; never retain credentials.
                            verb = buf.split(None, 1)[0].strip().upper()
                            if verb in (
                                b"UIDL",
                                b"RETR",
                                b"DELE",
                                b"QUIT",
                                b"STLS",
                                b"USER",
                            ):
                                commands.append(verb.decode())
                            if verb == b"UIDL" and no_uidl.is_set():
                                self.request.sendall(b"-ERR UIDL unavailable\r\n")
                                continue
                            target.sendall(buf)
                            if verb == b"QUIT" and quit_fault.is_set():
                                # The server committed the deletions. Drop its final +OK.
                                assert target.recv(1024).startswith(b"+OK")
                                quit_fault.clear()
                                return
                        else:
                            self.request.sendall(buf)

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads = True

    with Server(("127.0.0.1", 0), Handler) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            yield server.server_address[1], commands, quit_fault, no_uidl
        finally:
            server.shutdown()
            worker.join()


@contextlib.contextmanager
def stls_bridge(upstream, cert):
    """GreenMail's POP3 listener lacks STLS. Upgrade using TLS, then relay to GreenMail."""
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, cert.parent / "test.key")
    handshake = []

    class Bridge(socketserver.StreamRequestHandler):
        def handle(self):
            self.wfile.write(b"+OK Private STLS fixture\r\n")
            for _ in range(2):
                cmd = self.rfile.readline(128).strip()
                handshake.append(cmd.split(None, 1)[0])
                if cmd == b"CAPA":
                    self.wfile.write(b"+OK capabilities\r\nSTLS\r\nUIDL\r\n.\r\n")
                elif cmd == b"STLS":
                    self.wfile.write(b"+OK START TLS now\r\n")
                    break
                else:
                    return
            with (
                context.wrap_socket(self.connection, server_side=True) as secured,
                socket.create_connection(("127.0.0.1", upstream), 5) as target,
            ):
                if not target.recv(4096).startswith(b"+OK"):
                    return
                while True:
                    for src in select.select([secured, target], [], [], 35)[0]:
                        data = src.recv(65536)
                        if not data:
                            return
                        (target if src is secured else secured).sendall(data)

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads = True

    with Server(("127.0.0.1", 0), Bridge) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_address[1], handshake
        finally:
            server.shutdown()
            thread.join()


def raw(subject):
    return f"From: archive@example.test\r\nSubject: {subject}\r\n\r\n.{subject}\r\n..End\r\n".encode()


def exercise(binary):
    root = Path(os.environ["HOME"])
    data = Path(os.environ["XDG_DATA_HOME"]) / "gds-mail"
    assert str(root.parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    with (
        local_demo.local_server(
            True, extra_protocols=("pop3", "pop3s"), extra_users=("other",)
        ) as (fixture, ports, cert),
        keyring(secrets.token_hex(16)),
        observe(ports["pop3"]) as (port, commands, quit_fault, no_uidl),
    ):
        pw = fixture["GDS_MAIL_PASSWORD"]
        env = dict(os.environ, GDS_MAIL_PYTHON=sys.executable, SSL_CERT_FILE=str(cert))

        def cli(*args, input=None, success=True, override=None, binary_output=False):
            proc = subprocess.run(
                [binary, *map(str, args)],
                input=input.encode() if input else None,
                capture_output=True,
                env=override or env,
                timeout=20,
            )
            assert (proc.returncode == 0) == success, (args, proc.stdout, proc.stderr)
            assert pw.encode() not in proc.stdout + proc.stderr
            if not success:
                return proc.stderr.decode()
            return proc.stdout if binary_output else json.loads(proc.stdout)

        def add(label, user, port, mode, days=None):
            args = [
                "pop3",
                "add",
                "--name",
                label,
                "--host",
                "127.0.0.1",
                "--port",
                port,
                "--user",
                user,
                "--security",
                mode,
                "--window",
                2,
            ]
            if days is not None:
                args.extend(["--keep-days", days])
            return cli(*args, input=pw + "\n")

        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as imap:
            imap.login("reader@localhost", pw)
            for s in ("One", "Two", "Three"):
                assert imap.append("INBOX", None, None, raw(s))[0] == "OK"
            imap.select("INBOX")
            ref = poplib.POP3("127.0.0.1", ports["pop3"])
            ref.user("reader@localhost")
            ref.pass_(pw)
            originals = {b"\r\n".join(ref.retr(n)[1]) + b"\r\n" for n in (1, 2, 3)}
            ref.quit()
            p = add("Archive", "reader@localhost", port, "plain-local", 7)
            id = p["id"]
            folder = p["folder"]
            assert pw.encode() not in (data / "pop3.sqlite3").read_bytes()
            assert p["settings"]["keep_days"] == 7
            assert cli("pop3", "sync", id)["pending"] == 1
            assert commands.count("RETR") == 2
            assert cli("pop3", "sync", id)["downloaded"] == 1
            assert (
                cli("pop3", "sync", id)["downloaded"] == 0
                and commands.count("RETR") == 3
            )
            assert (
                cli("pop3", "preview", id)["rows"] == [] and commands.count("DELE") == 0
            )
            letters = cli("archive", "list", folder)
            assert {
                cli("archive", "read", e["id"], binary_output=True) for e in letters
            } == originals
            prior = commands.count("RETR")
            no_uidl.set()
            assert "does not provide UIDL" in cli("pop3", "sync", id, success=False)
            assert commands.count("RETR") == prior and "DELE" not in commands
            no_uidl.clear()
            spool = data / "pop3-transfers" / id / "retr-interrupted-fixture"
            spool.write_bytes(b"partial original")
            assert cli("pop3", "sync", id)["downloaded"] == 0 and not spool.exists()
            local = sqlite3.connect(data / "pop3.sqlite3")
            # Advance the age of two local receipts by exactly seven days using fixture data;
            # the server and application clocks and all personal data remain untouched.
            two = [
                r[0]
                for r in local.execute(
                    "SELECT uidl FROM receipts WHERE source=? ORDER BY subject LIMIT 2",
                    (id,),
                )
            ]
            local.executemany(
                "UPDATE receipts SET archived_at=? WHERE uidl=? AND source=?",
                [(int(time.time()) - 7 * 86400, uidl, id) for uidl in two],
            )
            local.commit()
            assert (
                cli("pop3", "sync", id)["downloaded"] == 0
                and commands.count("RETR") == 3
            )
            plan = cli("pop3", "preview", id)
            assert {r["uidl"] for r in plan["rows"]} == set(two) and not commands.count(
                "DELE"
            )
            assert imap.append("INBOX", None, None, raw("After preview"))[0] == "OK"
            assert cli("pop3", "apply", id, "--token", plan["token"])["deleted"] == 2
            assert commands.count("DELE") == 2
            cli("pop3", "apply", id, "--token", plan["token"], success=False)
            assert (
                commands.count("DELE") == 2 and len(cli("archive", "list", folder)) == 3
            )
            assert cli("pop3", "sync", id)["downloaded"] == 1
            assert len(cli("archive", "list", folder)) == 4
            assert cli("pop3", "preview", id)["rows"] == []
            cli("pop3", "configure", id, "--keep-days", 0)
            stale = cli("pop3", "preview", id)
            cli("pop3", "configure", id, "--keep-forever")
            cli("pop3", "apply", id, "--token", stale["token"], success=False)
            assert commands.count("DELE") == 2
            # A locally committed original survives a crash before the UIDL receipt was stored.
            local.execute(
                "DELETE FROM receipts WHERE source=? AND uidl=(SELECT uidl FROM receipts WHERE source=? ORDER BY subject LIMIT 1)",
                (id, id),
            )
            local.commit()
            prior = commands.count("RETR")
            assert (
                cli("pop3", "sync", id)["downloaded"] == 0
                and commands.count("RETR") == prior
            )
            # A lost QUIT acknowledgement consumes the one-use intent; re-inventory the server.
            cli("pop3", "configure", id, "--keep-days", 0)
            uncertain = cli("pop3", "preview", id)
            assert len(uncertain["rows"]) == 2
            quit_fault.set()
            assert "not confirmed" in cli(
                "pop3", "apply", id, "--token", uncertain["token"], success=False
            )
            after_fault = commands.count("DELE")
            cli("pop3", "apply", id, "--token", uncertain["token"], success=False)
            assert commands.count("DELE") == after_fault
            assert (
                cli("pop3", "preview", id)["rows"] == []
                and len(cli("archive", "list", folder)) == 4
            )
            # An advertised and successfully verified STLS upgrade before sending the login.
            with stls_bridge(ports["pop3"], cert) as (tls_port, handshake):
                upgraded = add("Upgrade", "other@localhost", tls_port, "starttls")
                assert cli("pop3", "sync", upgraded["id"])["downloaded"] == 0
                assert handshake == [b"CAPA", b"STLS"]
                cli("pop3", "remove", upgraded["id"], "--confirm")
            refused = add("Unsupported STLS", "reader@localhost", port, "starttls")
            auth_count = commands.count("USER")
            assert "STLS" in cli("pop3", "sync", refused["id"], success=False)
            assert commands.count("USER") == auth_count
            cli("pop3", "remove", refused["id"], "--confirm")
            # A separate TLS-only source and a distinct keyring identity.
            tls = add("Second mailbox", "other@localhost", ports["pop3s"], "tls")
            with imaplib.IMAP4("127.0.0.1", ports["imap"]) as other:
                other.login("other@localhost", pw)
                assert (
                    other.append("INBOX", None, None, raw("Second source only"))[0]
                    == "OK"
                )
            assert cli("pop3", "sync", tls["id"])["downloaded"] == 1
            assert [m["subject"] for m in cli("archive", "list", tls["folder"])] == [
                "Second source only"
            ]
            assert "Second source only" not in [
                m["subject"] for m in cli("archive", "list", folder)
            ]
            assert cli("pop3", "sync", tls["id"])["present"] == 1
            bad = dict(env)
            bad.pop("SSL_CERT_FILE")
            assert "CERTIFICATE_VERIFY_FAILED" in cli(
                "pop3", "sync", tls["id"], override=bad, success=False
            )
            cli(
                "pop3",
                "add",
                "--name",
                "invalid",
                "--host",
                "remote.example.test",
                "--user",
                "x",
                "--security",
                "plain-local",
                input="sample\n",
                success=False,
            )
            assert len(cli("pop3", "list")) == 2
            secret = bus_call(
                SERVICE,
                "org.freedesktop.Secret.Service.SearchItems",
                "{'xdg:schema': 'io.github.GanDesktop.Mail.POP3', 'profile': '"
                + id
                + "'}",
            )
            assert re.search(r"/org/freedesktop/secrets/collection/.+?/[0-9]+", secret)
            cli(
                "pop3",
                "configure",
                id,
                "--password-stdin",
                input="wrong-private-fixture\n",
            )
            cli("pop3", "sync", id, success=False)
            cli("pop3", "configure", id, "--password-stdin", input=pw + "\n")
            assert cli("pop3", "sync", id)["downloaded"] == 0
            cli("pop3", "remove", id, "--confirm")
            assert [a["id"] for a in cli("pop3", "list")] == [tls["id"]]
            assert len(cli("archive", "list", folder)) == 4
            assert not re.search(
                r"/org/freedesktop/secrets/collection/.+?/[0-9]+",
                bus_call(
                    SERVICE,
                    "org.freedesktop.Secret.Service.SearchItems",
                    "{'xdg:schema': 'io.github.GanDesktop.Mail.POP3', 'profile': '"
                    + id
                    + "'}",
                ),
            )
    print(
        "PASS GreenMail POP3/POP3S, private keyring, batch window, UIDL dedup, seven-day boundary, exact deletion preview, lost QUIT, recovered local commit, STLS upgrade/no downgrade, archive bytes, source isolation and credential rotation"
    )


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(binary)
    else:
        isolated(binary, __file__)
