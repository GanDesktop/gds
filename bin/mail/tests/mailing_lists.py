#!/usr/bin/env python3
"""Exercise the production DKIM and HTTPS workers using a private DNS/TLS network.

Run in the mail Nix shell: "$GDS_MAIL_AUTH_PYTHON" bin/mail/tests/mailing_lists.py
Pass --gui /path/to/gds-mail to open the fixture in a private desktop test session.
"""
import argparse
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
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import dkim
import dns.message
import dns.rcode
import dns.rdatatype
import dns.rrset

WORKER = Path(__file__).resolve().parents[1] / "src/features/mailing_list/worker.py"
DOMAIN = "news.example.test"
OWNER = "list._domainkey." + DOMAIN + "."


def serve(server):
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def fixture(directory, tls_port, key):
    urls = (f"https://localhost:{tls_port}/leave?list=weekly&member=alice",
            f"https://localhost:{tls_port}/leave?list=monthly&member=bob")
    files = []
    for name, url in zip(("weekly", "monthly"), urls):
        raw = (f"From: GDS News <news@{DOMAIN}>\r\nTo: Reader <reader@example.org>\r\n"
               f"Subject: {name.title()} digest\r\nList-Id: GDS News <{name}.{DOMAIN}>\r\n"
               f"List-Unsubscribe: <{url}>,\r\n <mailto:leave-{name}@{DOMAIN}?subject=unsubscribe>\r\n"
               f"List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n"
               f"List-Subscribe: <mailto:join-{name}@{DOMAIN}?subject=subscribe>\r\n"
               f"Content-Type: text/plain; charset=utf-8\r\n\r\nYour {name} digest.\r\n").encode()
        def signed(fields):
            return dkim.sign(raw, b"list", DOMAIN.encode(), key,
                             include_headers=fields) + raw
        valid = signed([b"From", b"List-Unsubscribe", b"List-Unsubscribe-Post"])
        target = directory / (name + ".eml")
        target.write_bytes(valid)
        files.append(target)
        if name == "weekly":
            (directory / "unsigned.eml").write_bytes(raw)
            (directory / "uncovered.eml").write_bytes(signed([b"From"]))
            (directory / "tampered.eml").write_bytes(valid.replace(b"member=alice", b"member=other"))
    return files, urls


def exercise(directory, gui):
    key = directory / "fixture-key.pem"
    cert = directory / "fixture-cert.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                    "-keyout", key, "-out", cert, "-days", "2", "-subj", "/CN=localhost",
                    "-addext", "subjectAltName=DNS:localhost"], check=True, capture_output=True)
    public = base64.b64encode(subprocess.check_output(
        ["openssl", "pkey", "-in", key, "-pubout", "-outform", "DER"])).decode()
    rrtext = "v=DKIM1; k=rsa; p=" + public
    chunks = " ".join('"' + rrtext[i:i+240] + '"' for i in range(0, len(rrtext), 240))
    class Resolver(socketserver.BaseRequestHandler):
        def handle(self):
            data, sock = self.request
            query = dns.message.from_wire(data)
            response = dns.message.make_response(query)
            question = query.question[0]
            if str(question.name).lower() == OWNER and question.rdtype == dns.rdatatype.TXT:
                response.answer.append(dns.rrset.from_text(OWNER, 60, "IN", "TXT", chunks))
            else:
                response.set_rcode(dns.rcode.NXDOMAIN)
            sock.sendto(response.to_wire(), self.client_address)

    events = directory / "http.jsonl"
    events.write_text("")
    class Monitor(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass
        def do_GET(self):
            self.observe(405)
        def do_POST(self):
            self.observe(302 if self.path == "/redirect" else 204)
        def observe(self, code):
            body = self.rfile.read(int(self.headers.get("Content-Length", 0))).decode()
            event = dict(method=self.command, path=self.path, headers=dict(self.headers), body=body)
            with events.open("a") as stream:
                stream.write(json.dumps(event) + "\n")
            self.send_response(code)
            if code == 302:
                self.send_header("Location", "/unexpected")
            self.end_headers()

    with (socketserver.UDPServer(("127.0.0.1", 53), Resolver) as dns_server,
          ThreadingHTTPServer(("127.0.0.1", 0), Monitor) as endpoint):
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        endpoint.socket = tls.wrap_socket(endpoint.socket, server_side=True)
        serve(dns_server)
        serve(endpoint)
        files, urls = fixture(directory, endpoint.server_port, key.read_bytes())
        env = dict(os.environ, SSL_CERT_FILE=str(cert), GDS_MAIL_AUTH_PYTHON=sys.executable)
        if gui:
            # Run only on a test compositor. Record the live request log for the test driver.
            assert env.get("WLR_BACKENDS") == "headless", "Provide a private headless Wayland desktop"
            subprocess.run([gui, *files, directory / "tampered.eml"], env=env, check=True)
            return
        def worker(op, data):
            p = subprocess.run([sys.executable, "-I", "-B", WORKER, op], env=env,
                               input=data, capture_output=True, check=True, timeout=18)
            return json.loads(p.stdout)
        for f in files:
            assert worker("verify", f.read_bytes()) is True, f
        for name in ("unsigned", "uncovered", "tampered"):
            assert worker("verify", (directory / (name + ".eml")).read_bytes()) is False, name
        assert events.read_text() == ""
        assert worker("submit", urls[0].encode()) == 204
        assert worker("submit", f"https://localhost:{endpoint.server_port}/redirect".encode()) == 302
        requests = [json.loads(line) for line in events.read_text().splitlines()]
        assert [r["path"] for r in requests] == ["/leave?list=weekly&member=alice", "/redirect"]
        for r in requests:
            assert r["method"] == "POST" and r["body"] == "List-Unsubscribe=One-Click"
            assert r["headers"]["Content-Type"] == "application/x-www-form-urlencoded"
            assert not {"cookie","authorization","referer"}.intersection(k.lower() for k in r["headers"])
        print("PASS verified and altered DKIM list commands, no HTTP on inspection, consent transport, exact target and body, no redirect replay")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--gui", type=Path)
    parser.add_argument("--directory", type=Path)
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.inside:
        exercise(args.directory, args.gui)
        return
    with tempfile.TemporaryDirectory(prefix="gds-mail-list-test-") as tmp:
        directory = args.directory or Path(tmp)
        directory.mkdir(parents=True, exist_ok=True)
        resolv = directory / "resolv.conf"
        resolv.write_text("nameserver 127.0.0.1\noptions timeout:1 attempts:1\n")
        command = ["bwrap", "--unshare-user", "--unshare-net", "--unshare-pid", "--die-with-parent",
                   "--cap-add", "CAP_NET_BIND_SERVICE", "--dev-bind", "/", "/",
                   "--ro-bind", resolv, Path("/etc/resolv.conf").resolve(), sys.executable, __file__,
                   "--inside", "--directory", directory]
        if args.gui:
            command += ["--gui", args.gui.resolve()]
        subprocess.run(command, check=True)


if __name__ == "__main__":
    main()
