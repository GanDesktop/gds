#!/usr/bin/env python3
"""Exercise the installed client's RFC 2971 announcement against private loopback IMAP peers.

Run from the mail development shell: python3 -B bin/mail/tests/imap_id.py /path/to/gds-mail
NetEase's example authenticates before sending ID. This fixture exercises that ordering;
it does not contact or establish compatibility with a live NetEase account.
https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2eda07326646e6eb0
https://www.rfc-editor.org/rfc/rfc2971.txt
"""
import base64
import json
import os
from pathlib import Path
import socketserver
import ssl
import subprocess
import sys
import tempfile
import threading
import tomllib


class Peer(socketserver.StreamRequestHandler):
    def encrypt(self):
        self.rfile.close()
        self.wfile.close()
        self.request = self.server.tls.wrap_socket(self.request, server_side=True)
        self.setup()

    def handle(self):
        case = self.server.case
        encrypted = case["mode"] == "tls"
        if encrypted:
            self.encrypt()
        self.wfile.write(b"* OK private test peer ready\r\n")
        authenticated = False
        identified = False
        while line := self.rfile.readline(8192):
            tag, command, *rest = line.rstrip(b"\r\n").split(b" ", 2)
            arg = rest[0] if rest else b""
            self.server.events.append((command, encrypted, authenticated))
            status = b"OK complete"
            if command == b"CAPABILITY":
                current = case["after"] if authenticated else case["before"]
                caps = b"IMAP4rev1 AUTH=XOAUTH2" + (b" ID" if current else b"")
                if not encrypted and case["mode"] == "starttls":
                    caps += b" STARTTLS"
                self.wfile.write(b"* CAPABILITY " + caps + b"\r\n")
            elif command == b"STARTTLS":
                self.wfile.write(tag + b" OK upgrade\r\n")
                self.encrypt()
                encrypted = True
                continue
            elif command in (b"LOGIN", b"AUTHENTICATE"):
                if command == b"AUTHENTICATE":
                    assert arg == b"XOAUTH2"
                    self.wfile.write(b"+ \r\n")
                    value = base64.b64decode(self.rfile.readline(1024))
                    assert value == b"user=local-user\x01auth=Bearer local-secret\x01\x01"
                if case["reject_auth"]:
                    status = b"NO [AUTHENTICATIONFAILED] test refusal"
                else:
                    authenticated = True
                    if case["tagged"]:
                        caps = b"IMAP4rev1" + (b" ID" if case["after"] else b"")
                        status = b"OK [CAPABILITY " + caps + b"] signed in"
            elif command == b"ID":
                self.server.fields.append(arg)
                assert authenticated and (encrypted or case["mode"] == "plain-local")
                if case["reply"] == "drop":
                    self.wfile.write(b"* BYE closing private session\r\n")
                    return
                if case["reply"] == "OK":
                    self.wfile.write(b'* ID ("name" "Private test peer")\r\n')
                    identified = True
                status = case["reply"].encode() + b" test ID response"
            elif command in (b"SELECT", b"EXAMINE"):
                if case["require_id"] and not identified:
                    status = b"NO identification required by this test mailbox"
                else:
                    self.wfile.write(b"* FLAGS (\\Seen)\r\n* 0 EXISTS\r\n"
                                     b"* OK [UIDVALIDITY 77] epoch\r\n")
            elif command == b"LOGOUT":
                self.wfile.write(b"* BYE done\r\n" + tag + b" OK logout\r\n")
                return
            else:
                raise AssertionError(f"Unexpected command: {command!r}")
            self.wfile.write(tag + b" " + status + b"\r\n")


def run_case(binary, root, tls, name, *, mode="plain-local", before=False, after=True,
             tagged=False, reject_auth=False, reply="OK", oauth=False, require_id=False):
    case = dict(mode=mode, before=before, after=after, tagged=tagged,
                reject_auth=reject_auth, reply=reply, require_id=require_id)
    folder = root / name
    folder.mkdir(mode=0o700)
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("GDS_MAIL_", "DBUS_", "XDG_")) and k not in ("DISPLAY", "WAYLAND_DISPLAY")}
    with socketserver.TCPServer(("127.0.0.1", 0), Peer) as peer:
        peer.tls, peer.case, peer.events, peer.fields = tls, case, [], []
        env.update(HOME=str(folder), XDG_DATA_HOME=str(folder / "data"),
                   XDG_CONFIG_HOME=str(folder / "config"), XDG_RUNTIME_DIR=str(folder),
                   DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(folder / "unused"),
                   GDS_MAIL_IMAP_HOST="127.0.0.1", GDS_MAIL_IMAP_PORT=str(peer.server_address[1]),
                   GDS_MAIL_IMAP_SECURITY=mode, GDS_MAIL_IMAP_USER="local-user",
                   GDS_MAIL_IMAP_PASSWORD="local-secret", GDS_MAIL_PYTHON=sys.executable,
                   GDS_MAIL_BUILD_VERSION="1.2.3-forged-env", SSL_CERT_FILE=str(root / "cert.pem"))
        if oauth:
            env["GDS_MAIL_IMAP_AUTH"] = "xoauth2"
        thread = threading.Thread(target=peer.serve_forever, kwargs={"poll_interval": 0.02})
        thread.start()
        try:
            proc = subprocess.run([binary, "headers", "--folder", "INBOX"], env=env,
                                  capture_output=True, text=True, timeout=20)
        finally:
            peer.shutdown()
            thread.join()
    expected_success = not (reject_auth or reply == "drop" or (require_id and not after))
    assert (proc.returncode == 0) == expected_success, (name, proc.stderr, peer.events)
    if expected_success:
        assert json.loads(proc.stdout)["uid_validity"] == 77
    if reply == "drop":
        assert "sign-in failed" not in proc.stderr.lower()
    commands = [cmd for cmd, _, _ in peer.events]
    assert "local-secret" not in proc.stderr
    expected_id = after and not reject_auth
    assert len(peer.fields) == int(expected_id), (name, peer.fields, commands)
    if expected_id:
        manifest = Path(__file__).resolve().parents[3] / "Cargo.toml"
        version = tomllib.loads(manifest.read_text())["package"]["version"]
        assert peer.fields == [f'("name" "GDS Mail" "version" "{version}")'.encode()], peer.fields
        login = b"AUTHENTICATE" if oauth else b"LOGIN"
        assert commands.index(login) < commands.index(b"ID")
        if expected_success:
            assert commands.index(b"ID") < commands.index(b"SELECT")
        if mode == "starttls":
            assert commands.index(b"STARTTLS") < commands.index(login)
    print(f"PASS {name}", flush=True)


def main(binary):
    with tempfile.TemporaryDirectory(prefix="gds-imap-id-") as temporary:
        root = Path(temporary)
        cert, key = root / "cert.pem", root / "key.pem"
        subprocess.run(["openssl", "req", "-new", "-x509", "-newkey", "rsa:2048",
                        "-nodes", "-days", "1", "-subj", "/CN=127.0.0.1",
                        "-addext", "subjectAltName=IP:127.0.0.1", "-out", cert, "-keyout", key],
                       check=True, capture_output=True)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        cases = [
            ("id-required-after-login", dict(require_id=True)),
            ("tagged-capability-after-xoauth2", dict(mode="tls", tagged=True, oauth=True, require_id=True)),
            ("starttls-before-login-and-id", dict(mode="starttls", require_id=True)),
            ("plain-imap-no-extension", dict(after=False)),
            ("withdrawn-at-authentication", dict(before=True, after=False, tagged=True)),
            ("tagged-no-is-optional", dict(reply="NO")),
            ("tagged-bad-is-optional", dict(reply="BAD")),
            ("disconnect-is-an-error", dict(reply="drop")),
            ("login-refusal-sends-no-id", dict(reject_auth=True)),
            ("unadvertised-id-is-never-guessed", dict(after=False, require_id=True)),
        ]
        for name, case in cases:
            run_case(binary, root, tls, name, **case)


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))
