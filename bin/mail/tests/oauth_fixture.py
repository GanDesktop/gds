"""Loopback authorization issuer and a token-aware front end for the fixture GreenMail."""
import base64
import contextlib
import hashlib
import http.server
import json
import secrets
import select
import socket
import socketserver
import threading
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import urlopen
from urllib.error import HTTPError


class Issuer:
    def __init__(self):
        self.code = {}
        self.refresh = {}
        self.access = {}
        self.markers = set()
        self.events = []
        self.connections = []
        self.mode = "allow"
        self.lifetime = 3600
        self.last_refresh = None
        self.client = "gds-desktop-fixture"
        self.secret = "desktop-registration-" + secrets.token_hex()
        self.markers.add(self.secret)
        self.lock = threading.Lock()

    def authorize(self, q):
        assert q["client_id"] == self.client and q["response_type"] == "code"
        assert q["code_challenge_method"] == "S256" and len(q["code_challenge"]) == 43
        target = urlsplit(q["redirect_uri"])
        assert target.scheme == "http" and target.hostname == "127.0.0.1" and target.port and target.path == "/oauth2/" + hashlib.sha256(self.url.encode()).hexdigest()
        assert len(q["state"]) == 43 and q["scope"] == "mail offline_access"
        self.events.append(("authorize", q["login_hint"]))
        # Drive invalid callbacks on the same bound listener before the real provider response.
        for bad in [{"state": q["state"], "code": "missing-issuer"}, {"state": "unrelated", "code": "unrelated"}, {"state": q["state"], "code": "wrong", "iss": self.url + "/other"}]:
            try:
                urlopen(q["redirect_uri"] + "?" + urlencode(bad), timeout=2)
            except HTTPError as err:
                assert err.code == 400
            else:
                raise AssertionError("Callback accepted invalid state or issuer")
        if self.mode == "deny":
            reply = {"error": "access_denied"}
        else:
            code = "code-" + secrets.token_urlsafe(24)
            self.code[code] = q
            self.markers.add(code)
            reply = {"code": code}
        return q["redirect_uri"] + "?" + urlencode(reply | {"state": q["state"], "iss": self.url})

    def exchange(self, q):
        if q.get("client_id") != self.client or q.get("client_secret") != self.secret:
            return 401, {"error": "invalid_client"}
        if q.get("grant_type") == "authorization_code":
            grant = secrets.token_hex(16)
            saved = self.code.pop(q.get("code", ""), {})
            challenge = base64.urlsafe_b64encode(hashlib.sha256(q["code_verifier"].encode()).digest()).rstrip(b"=").decode()
            if saved.get("code_challenge") != challenge or saved.get("redirect_uri") != q.get("redirect_uri"):
                return 400, {"error": "invalid_grant"}
        elif q.get("grant_type") == "refresh_token" and q.get("refresh_token") in self.refresh:
            grant = self.refresh.pop(q["refresh_token"])
        else:
            return 400, {"error": "invalid_grant"}
        self.events.append((q["grant_type"], True))
        access, refresh = ("access-" + secrets.token_urlsafe(32), "refresh-" + secrets.token_urlsafe(32))
        self.access[access] = grant
        self.refresh[refresh] = grant
        self.last_refresh = refresh
        self.markers.update((access, refresh))
        return 200, {"token_type": "Bearer", "access_token": access, "refresh_token": refresh, "expires_in": self.lifetime}

    def bearer(self, data, protocol):
        try:
            fields = base64.b64decode(data, validate=True).decode().split("\x01")
            user, bearer, empty, end = fields
            ok = (not empty and not end and user == "user=reader@localhost" and
                  bearer.startswith("auth=Bearer ") and bearer[12:] in self.access)
        except (UnicodeError, ValueError):
            ok = False
        self.connections.append((protocol, ok))
        return ok

    @contextlib.contextmanager
    def server(self):
        parent = self

        class Http(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def result(self, status, value):
                body = json.dumps(value).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                path = urlsplit(self.path)
                if path.path == "/.well-known/openid-configuration":
                    self.result(200, {"issuer": parent.url, "authorization_endpoint": parent.url + "/authorize",
                                      "token_endpoint": parent.url + "/token", "revocation_endpoint": parent.url + "/revoke",
                                      "authorization_response_iss_parameter_supported": True})
                elif path.path == "/authorize":
                    q = {k: v[0] for k, v in parse_qs(path.query).items()}
                    assert "Firefox/" in self.headers["User-Agent"], "Expected a real Firefox browser"
                    location = parent.authorize(q)
                    self.send_response(302)
                    self.send_header("Location", location)
                    self.end_headers()
                else:
                    self.result(404, {})

            def do_POST(self):
                q = {k: v[0] for k, v in parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode()).items()}
                with parent.lock:
                    if self.path == "/token":
                        self.result(*parent.exchange(q))
                    elif self.path == "/revoke" and q.get("token") in parent.refresh:
                        assert q.get("client_secret") == parent.secret
                        grant = parent.refresh.pop(q["token"])
                        parent.access = {k:v for k,v in parent.access.items() if v != grant}
                        parent.events.append(("revoke", True))
                        self.result(200, {})
                    else:
                        self.result(400, {"error": "invalid_grant"})
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Http) as server:
            self.url = "http://127.0.0.1:" + str(server.server_port)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                yield self
            finally:
                server.shutdown()


def bridge(client, upstream):
    while True:
        ready, _, _ = select.select([client, upstream], [], [], 15)
        if not ready:
            break
        for a in ready:
            data = a.recv(131072)
            if not data:
                return
            (upstream if a is client else client).sendall(data)


@contextlib.contextmanager
def gateway(issuer, protocol, port, password, *, smtp_auth_reply=None):
    class Gateway(socketserver.StreamRequestHandler):
        def handle(self):
            c = self.connection
            c.settimeout(12)
            with socket.create_connection(("127.0.0.1", port), timeout=10) as upstream:
                f = upstream.makefile("rb", buffering=0)
                if protocol == "IMAP":
                    c.sendall(f.readline())
                    while line := self.rfile.readline():
                        tag, op, *rest = line.rstrip().split()
                        if op.upper() == b"CAPABILITY":
                            c.sendall(b"* CAPABILITY IMAP4rev1 AUTH=XOAUTH2\r\n" + tag + b" OK CAPABILITY\r\n")
                        elif op.upper() == b"AUTHENTICATE" and rest == [b"XOAUTH2"]:
                            c.sendall(b"+ \r\n")
                            if not issuer.bearer(self.rfile.readline().strip(), protocol):
                                c.sendall(tag + b" NO Authentication failed\r\n")
                                continue
                            upstream.sendall(tag + b' LOGIN "reader@localhost" "' + password.encode() + b'"\r\n')
                            c.sendall(f.readline())
                            bridge(c, upstream)
                            return
                        else:
                            c.sendall(tag + b" BAD Only XOAUTH2 is supported\r\n")
                else:
                    c.sendall(f.readline())
                    if not self.rfile.readline().upper().startswith(b"EHLO "):
                        return
                    upstream.sendall(b"EHLO local-gateway\r\n")
                    while f.readline()[3:4] == b"-":
                        pass
                    c.sendall(b"250-fixture\r\n250 AUTH XOAUTH2\r\n")
                    login = self.rfile.readline().strip().split()
                    if len(login) != 3 or login[:2] != [b"AUTH", b"XOAUTH2"] or not issuer.bearer(login[2], protocol):
                        c.sendall(b"535 OAuth authentication failed\r\n")
                        return
                    if smtp_auth_reply and (reply := smtp_auth_reply()):
                        c.sendall(reply + b"\r\n")
                        return
                    plain = base64.b64encode(b"\0reader@localhost\0" + password.encode())
                    upstream.sendall(b"AUTH PLAIN " + plain + b"\r\n")
                    c.sendall(f.readline())
                    bridge(c, upstream)

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads = True
    with Server(("127.0.0.1", 0), Gateway) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_address[1]
        finally:
            server.shutdown()
