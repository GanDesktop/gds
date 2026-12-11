"""Run an isolated Stalwart 0.15.x JMAP server. No public SMTP listener or DNS relay."""

import base64
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import time
from urllib.parse import urljoin, urlsplit


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Stalwart:
    def __init__(self, root):
        self.root = Path(root)
        self.port = port()
        self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.url = f"http://127.0.0.1:{self.port}"
        self.admin = secrets.token_urlsafe(20)
        self.password = secrets.token_urlsafe(20)
        self.mails = ["alice@jmap.example.org", "bob@jmap.example.org"]

    def request(self, path, user, password, data=None, mime="application/json"):
        auth = base64.b64encode((user + ":" + password).encode()).decode()
        con = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            con.request(
                "POST" if data is not None else "GET",
                path,
                data,
                {"Authorization": "Basic " + auth, "Content-Type": mime},
            )
            response = con.getresponse()
            if response.status in (301, 302, 307, 308) and data is None:
                target = urlsplit(
                    urljoin(self.url + path, response.getheader("Location"))
                )
                assert target.netloc == urlsplit(self.url).netloc
                return self.request(target.path, user, password)
            raw = response.read()
            assert response.status in (200, 201), (response.status, raw[:500])
            return json.loads(raw)
        finally:
            con.close()

    def start(self):
        conf = self.root / "config.toml"
        conf.write_text(f"""
[server]
hostname = "127.0.0.1"
[server.listener.http]
protocol = "http"
bind = "127.0.0.1:{self.port}"
[server.listener.smtp]
protocol = "smtp"
bind = "127.0.0.1:{port()}"
[server.http]
url = "'{self.url}'"
[storage]
data = "sqlite"
fts = "sqlite"
blob = "sqlite"
lookup = "sqlite"
directory = "internal"
[store.sqlite]
type = "sqlite"
path = "{self.root}/server.sqlite3"
[directory.internal]
type = "internal"
store = "sqlite"
[authentication.fallback-admin]
user = "admin"
secret = "{self.admin}"
[tracer.console]
type = "console"
level = "info"
enable = true
""")
        conf.chmod(0o600)
        self.log = open(self.root / "server.log", "w")
        self.proc = subprocess.Popen(
            [os.environ.get("STALWART_BIN", "stalwart"), "-c", str(conf)],
            stdout=self.log,
            stderr=self.log,
        )
        try:
            for _ in range(120):
                if self.proc.poll() is not None:
                    raise RuntimeError("Stalwart exited, inspect " + str(self.log.name))
                try:
                    self.request("/api/principal", "admin", self.admin)
                    break
                except (ConnectionError, OSError):
                    time.sleep(0.1)
            else:
                raise TimeoutError("Stalwart startup")

            def add(obj):
                result = self.request(
                    "/api/principal", "admin", self.admin, json.dumps(obj).encode()
                )
                assert "data" in result, result

            add({"type": "domain", "name": "jmap.example.org"})
            for addr in self.mails:
                add(
                    {
                        "type": "individual",
                        "name": addr,
                        "emails": [addr],
                        "roles": ["user"],
                        "secrets": [self.password],
                    }
                )
                session = self.request("/.well-known/jmap", addr, self.password)
                account = session["primaryAccounts"]["urn:ietf:params:jmap:mail"]
                cap = ["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:submission"]
                calls = [
                    [
                        "Identity/set",
                        {
                            "accountId": account,
                            "create": {"main": {"name": addr, "email": addr}},
                        },
                        "a",
                    ]
                ]
                created = self.request(
                    "/jmap/",
                    addr,
                    self.password,
                    json.dumps(dict(using=cap, methodCalls=calls)).encode(),
                )
                assert "main" in (
                    created["methodResponses"][0][1].get("created") or {}
                ), created
        except BaseException:
            self.close()
            raise
        return self

    def close(self):
        self.proc.terminate()
        try:
            self.proc.wait(8)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self.log.close()

    def __enter__(self):
        return self.start()

    def __exit__(self, *_):
        self.close()

    def env(self, addr, base):
        return dict(
            base,
            GDS_MAIL_JMAP_URL=self.url + "/.well-known/jmap",
            GDS_MAIL_JMAP_USER=addr,
            GDS_MAIL_JMAP_PASSWORD=self.password,
            GDS_MAIL_FROM=addr,
        )
