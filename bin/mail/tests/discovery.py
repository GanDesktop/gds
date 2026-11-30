#!/usr/bin/env python3
"""Run real private DNS, provider HTTPS, IMAPS and SMTP STARTTLS services in Linux namespaces.

Run with the built gds-mail binary. Requires unshare, mount, ip, OpenSSL and Python 3.
--serve DIRECTORY leaves the fixture running for a private GUI session; stop it with SIGTERM.
"""
import argparse
import base64
import hashlib
import http.server
import json
import os
from pathlib import Path
import signal
import socket
import socketserver
import ssl
import struct
import subprocess
import sys
import tempfile
import threading

DOMAIN = "team.example.test"
MAIL = "mx.team.example.test"
WELL_KNOWN = "hosted.example.test"
USER = "reader@team.example.test"
PASSWORD = "fixture-mail-secret"
IMAP = 2993
SMTP = 2587


def label(name):
    return b"".join(bytes([len(s)]) + s.encode() for s in name.split(".")) + b"\0"


def fixture(directory):
    wire = directory / "wire.jsonl"

    def record(*event):
        with wire.open("a") as output:
            print(json.dumps(event), file=output)

    class DNS(socketserver.BaseRequestHandler):
        def handle(self):
            data, sock = self.request
            pos, labels = 12, []
            while data[pos]:
                length = data[pos]
                labels.append(data[pos+1:pos+1+length].decode())
                pos += length + 1
            name = ".".join(labels).lower()
            kind = struct.unpack_from("!H", data, pos + 1)[0]
            record("dns", name, kind)
            payloads = []
            if kind == 1 and name in {MAIL, "wrong.team.example.test", DOMAIN, "autoconfig." + DOMAIN, WELL_KNOWN}:
                payloads.append(socket.inet_aton("127.0.0.1"))
            if kind == 33:
                for service, port in [("imaps", IMAP), ("submission", SMTP)]:
                    if name == "_" + service + "._tcp.srv.example.test":
                        payloads.append(struct.pack("!HHH", 0, 0, port) + label(MAIL))
            # Authoritative NODATA for all other records; there is no external resolver.
            out = data[:2] + struct.pack("!HHHHH", 0x8400, 1, len(payloads), 0, 0) + data[12:pos+5]
            for payload in payloads:
                out += b"\xc0\x0c" + struct.pack("!HHIH", kind, 1, 10, len(payload)) + payload
            sock.sendto(out, self.client_address)

    cert = directory / "provider.crt"
    key = directory / "provider.key"
    subprocess.run(["openssl", "req", "-newkey", "rsa:2048", "-x509", "-nodes", "-days", "2",
                    "-subj", "/CN=Private Mail QA", "-addext",
                    "subjectAltName=DNS:" + ",DNS:".join([MAIL, DOMAIN, "autoconfig." + DOMAIN, WELL_KNOWN]),
                    "-keyout", key, "-out", cert], check=True, capture_output=True)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)

    def server(tag, kind, host, port, mode, login):
        return (f'<{tag} type="{kind}"><hostname>{host}</hostname><port>{port}</port>'
                f'<socketType>{mode}</socketType><authentication>password-cleartext</authentication>'
                f'<username>{login}</username></{tag}>')

    class Config(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            record("https", self.headers["Host"], self.path, self.headers.get("Authorization"),
                   self.headers.get("Cookie"))
            domain = WELL_KNOWN if self.headers["Host"] == WELL_KNOWN else DOMAIN
            xml = '<clientConfig version="1.1"><emailProvider id="qa"><domain>' + domain + "</domain>"
            xml += server("incomingServer", "imap", MAIL, IMAP, "SSL", "%EMAILADDRESS%")
            xml += server("incomingServer", "imap", MAIL, IMAP + 1, "SSL", "%EMAILLOCALPART%")
            xml += server("outgoingServer", "smtp", MAIL, SMTP, "STARTTLS", "%EMAILADDRESS%")
            xml += server("outgoingServer", "smtp", MAIL, 25, "plain", "%EMAILADDRESS%")
            xml += server("outgoingServer", "smtp", MAIL, 465, "SSL", "%EMAILADDRESS%").replace("password-cleartext","OAuth2")
            data = (xml + "</emailProvider></clientConfig>").encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, *args):
            pass

    class IMAPS(socketserver.BaseRequestHandler):
        def handle(self):
            with ctx.wrap_socket(self.request, server_side=True) as conn, conn.makefile("rb") as inp:
                conn.sendall(b"* OK Ready\r\n")
                while line := inp.readline(8192):
                    tag, cmd, *rest = line.rstrip().split(None, 2)
                    cmd = cmd.upper()
                    record("imap", cmd.decode())
                    if cmd == b"CAPABILITY":
                        conn.sendall(b"* CAPABILITY IMAP4REV1\r\n")
                    if cmd == b"LOGIN":
                        import shlex
                        accepted = shlex.split(rest[0].decode()) == [USER, PASSWORD]
                        record("login", "imap", accepted)
                        if not accepted:
                            conn.sendall(tag + b" NO invalid credentials\r\n")
                            continue
                    if cmd == b"LOGOUT":
                        conn.sendall(b"* BYE\r\n")
                    conn.sendall(tag + b" OK complete\r\n")
                    if cmd == b"LOGOUT":
                        return

    class Submission(socketserver.BaseRequestHandler):
        def handle(self):
            conn = self.request
            conn.sendall(b"220 submission ready\r\n")
            inp = conn.makefile("rb")
            try:
                while line := inp.readline(8192):
                    cmd, *rest = line.rstrip().split()
                    cmd = cmd.upper()
                    record("smtp", cmd.decode())
                    if cmd == b"EHLO":
                        conn.sendall(b"250-mail.test\r\n" + (b"250 AUTH PLAIN\r\n" if isinstance(conn,ssl.SSLSocket)
                                                            else b"250 STARTTLS\r\n"))
                    elif cmd == b"STARTTLS":
                        conn.sendall(b"220 begin TLS\r\n")
                        inp.close()
                        conn = ctx.wrap_socket(conn, server_side=True)
                        inp = conn.makefile("rb")
                    elif cmd == b"AUTH":
                        accepted = (isinstance(conn, ssl.SSLSocket) and rest[0] == b"PLAIN" and
                                    base64.b64decode(rest[1]).split(b"\0") == [b"", USER.encode(), PASSWORD.encode()])
                        record("login", "smtp", accepted)
                        conn.sendall(b"235 authenticated\r\n" if accepted else b"535 invalid\r\n")
                    elif cmd == b"NOOP":
                        conn.sendall(b"250 ok\r\n")
                    elif cmd == b"QUIT":
                        conn.sendall(b"221 bye\r\n")
                        return
                    else:
                        conn.sendall(b"502 unsupported\r\n")
            finally:
                inp.close()
                conn.close()

    class Tcp(socketserver.ThreadingTCPServer):
        daemon_threads = True
        allow_reuse_address = True

        def handle_error(self, request, addr):
            if not isinstance(sys.exception(), (ssl.SSLError, ConnectionResetError)):
                super().handle_error(request, addr)

    https = http.server.ThreadingHTTPServer(("127.0.0.1", 443), Config)
    https.socket = ctx.wrap_socket(https.socket, server_side=True)
    for instance in [socketserver.ThreadingUDPServer(("127.0.0.1", 53), DNS), https,
                     Tcp(("127.0.0.1", IMAP), IMAPS), Tcp(("127.0.0.1", SMTP), Submission)]:
        threading.Thread(target=instance.serve_forever, daemon=True).start()
    return cert, wire


def exercise(binary, directory):
    cert, wire = fixture(directory)
    env = dict(os.environ, SSL_CERT_FILE=str(cert), GDS_MAIL_PYTHON=sys.executable,
               NO_PROXY="*", no_proxy="*",
               XDG_DATA_HOME=str(directory / "data"), GDS_MAIL_IMAP_PASSWORD=PASSWORD,
               GDS_MAIL_SMTP_PASSWORD=PASSWORD)

    def cli(*args, ok=True):
        p = subprocess.run([binary, "accounts", *args], capture_output=True, text=True, env=env, timeout=32)
        assert (p.returncode == 0) == ok, (args, p.stderr)
        return json.loads(p.stdout) if ok else p.stderr

    rows = cli("discover", USER)
    assert [c["endpoint"]["user"] for c in rows["imap"]] == [USER, "reader"]
    assert len(rows["smtp"]) == 1 and rows["smtp"][0]["endpoint"]["security"] == "starttls"
    assert rows["imap"][0]["source"].startswith("https://autoconfig.")
    hosted = cli("discover", "qa@" + WELL_KNOWN)
    assert hosted["imap"][0]["source"] == "https://" + WELL_KNOWN + "/.well-known/autoconfig/mail/config-v1.1.xml"
    srv = cli("discover", "qa@srv.example.test")
    assert srv["imap"][0]["source"] == "_imaps._tcp.srv.example.test" and srv["imap"][0]["endpoint"]["port"] == IMAP
    assert srv["smtp"][0]["source"] == "_submission._tcp.srv.example.test" and srv["smtp"][0]["endpoint"]["port"] == SMTP
    assert cli("discover", "qa@absent.example.test") == {"imap": [], "smtp": []}
    for domain in ("qq.com", "163.com", "126.com"):
        preset = cli("discover", "MailQA@" + domain.upper())
        for protocol, port in (("imap", 993), ("smtp", 465)):
            assert preset[protocol] == [{
                "endpoint": {"host": protocol + "." + domain, "port": port,
                             "security": "tls", "user": "MailQA@" + domain},
                "source": "ISPDB · https://autoconfig.thunderbird.net/v1.1/" + domain,
            }]
    assert cli("discover", "qa@qq.com.example.test") == {"imap": [], "smtp": []}
    for domain in ("gmail.com", "googlemail.com"):
        preset = cli("discover", "MailQA@" + domain.upper())
        for protocol, port in (("imap", 993), ("smtp", 465)):
            assert preset[protocol][0]["endpoint"] == {
                "host": protocol + ".gmail.com", "port": port,
                "security": "tls", "user": "MailQA@" + domain,
            }
    assert cli("discover", "qa@gmail.com.example.test") == {"imap": [], "smtp": []}
    fingerprint = hashlib.sha256(ssl.PEM_cert_to_DER_cert(cert.read_text())).hexdigest().upper()
    for proto,port,flags in [("imap",IMAP,[]),("smtp",SMTP,["--starttls"])]:
        result = cli("certificate",proto,MAIL,str(port),*flags)
        assert result["sha256"].replace(":", "") == fingerprint and result["tls"].startswith("TLSv")
        assert result["subject"] == result["issuer"] == "commonName=Private Mail QA"
        assert "mismatch" in cli("certificate",proto,"wrong.team.example.test",str(port),*flags,ok=False)
    records = [json.loads(line) for line in wire.read_text().splitlines()]
    requests = [r for r in records if r[0] == "https"]
    assert [(r[1],r[2]) for r in requests] == [("autoconfig." + DOMAIN, "/mail/config-v1.1.xml"),
                                                 (WELL_KNOWN, "/.well-known/autoconfig/mail/config-v1.1.xml")]
    assert all(r[3:] == [None,None] for r in requests)
    assert any(r[:2] == ["smtp","STARTTLS"] for r in records)
    assert not any(r[0] == "login" for r in records)
    assert all(PASSWORD not in str(r) and "reader@" not in str(r) for r in records)
    print("HTTPS XML, DNS SRV, manual fallback, verified IMAPS and SMTP STARTTLS, hostname rejection and zero logins verified.", flush=True)
    return wire


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--serve", type=Path)
    parser.add_argument("--inside", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.inside:
        directory = args.inside
        subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
        # Keep host-side nscd from answering the private namespace's DNS requests.
        if Path("/run/nscd/socket").exists():
            subprocess.run(["mount", "-t", "tmpfs", "tmpfs", "/run/nscd"], check=True)
        for path, contents in [("/etc/resolv.conf", "nameserver 127.0.0.1\n"),
                               ("/etc/nsswitch.conf", "hosts: files dns\npasswd: files\ngroup: files\n")]:
            local = directory / Path(path).name
            local.write_text(contents)
            subprocess.run(["mount", "--bind", local, path], check=True)
        exercise(args.binary, directory)
        if args.serve:
            (directory / "fixture.pid").write_text(str(os.getpid()))
            signal.pause()
        return
    with tempfile.TemporaryDirectory(prefix="gds-discovery-") as temporary:
        directory = (args.serve or Path(temporary)).resolve()
        directory.mkdir(parents=True, exist_ok=True)
        cmd = ["unshare", "--user", "--map-root-user", "--net", "--mount", "--propagation", "private",
               sys.executable, "-B", __file__, str(args.binary.resolve()), "--inside", str(directory)]
        if args.serve:
            cmd.extend(["--serve", str(directory)])
        subprocess.run(cmd, check=True)


if __name__ == "__main__":
    main()
