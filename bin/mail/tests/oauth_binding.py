"""Desktop provider presets against independent, loopback-only simulated users.

The child interpreter substitutes only the listed URLs/IMAP endpoint, prior to
executing the production HTTP/IMAP workers. No public DNS, credentials or servers.
"""

import base64
import contextlib
import hashlib
import json
import os
from pathlib import Path
import secrets
import socketserver
import ssl
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlsplit

import accounts
from oauth import install_browser

ORG = "91d1d8ea-f77b-4b50-9e19-740404a3ac9d"
MSA = "9188040d-6c67-4c5b-b112-36a304b66dad"
USER = "reader@lab.invalid"
OTHER = "different@lab.invalid"


def b64(data):
    return base64.urlsafe_b64encode(data).decode().rstrip("=")


class Lab:
    def __init__(self, home):
        self.home = home
        self.codes = {}
        self.refresh = {}
        self.rotated = 0
        self.grants = {}
        self.actor = USER
        self.selected_id = "reader-1"
        self.tenant = ORG
        self.deny = False
        self.invalid = None
        self.imap_auth = []
        self.profiles = []
        self.scope = {}
        self.profile_disabled = False
        self.profile_denied = False
        self.redir = False
        self.sink = 0
        self.untrusted = False
        self.cert = home / "loopback.pem"
        self.key = home / "private.pem"
        subprocess.run(
            [
                "openssl",
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-noenc",
                "-days",
                "1",
                "-subj",
                "/CN=Test fixture",
                "-addext",
                "subjectAltName=IP:127.0.0.1",
                "-keyout",
                self.key,
                "-out",
                self.cert,
            ],
            check=True,
            capture_output=True,
        )

    def issue(self, client, nonce):
        now = int(time.time())
        claims = dict(
            iss=f"https://login.microsoftonline.com/{self.tenant}/v2.0",
            tid=self.tenant,
            nonce=nonce,
            aud=client,
            sub=self.selected_id,
            preferred_username=self.actor,
            exp=now + 500,
            iat=now,
        )
        if self.invalid == "nonce":
            claims["nonce"] = "unrelated-request"
        if self.invalid == "aud":
            claims["aud"] = "different-application"
        if self.invalid == "email":
            claims["email"] = USER
        parts = (
            b64(json.dumps({"alg": "RS256", "typ": "JWT"}).encode())
            + "."
            + b64(json.dumps(claims).encode())
        )
        sig = subprocess.run(
            ["openssl", "dgst", "-sha256", "-sign", self.key],
            input=parts.encode(),
            capture_output=True,
            check=True,
        ).stdout
        return parts + "." + b64(sig)

    @contextlib.contextmanager
    def serve(self):
        lab = self

        class HTTP(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def result(self, status, data, location=None):
                raw = json.dumps(data).encode()
                self.send_response(status)
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Content-Type", "application/json")
                if location:
                    self.send_header("Location", location)
                self.end_headers()
                self.wfile.write(raw)

            def do_GET(self):
                url = urlsplit(self.path)
                if url.path == "/sink":
                    lab.sink += 1
                    self.result(403, {})
                    return
                if url.path == "/profile":
                    if lab.profile_disabled:
                        self.result(403, {"error": {"status": "PERMISSION_DENIED", "details": [
                            {"@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "SERVICE_DISABLED"}
                        ]}})
                        return
                    if lab.profile_denied:
                        self.result(403, {"error": {"status": "PERMISSION_DENIED",
                                                   "message": "private diagnostic details"}})
                        return
                    bearer = self.headers["Authorization"].removeprefix("Bearer ")
                    assert (
                        "fields=emailAddress" == url.query
                        and lab.grants[bearer][0] == "google"
                    )
                    owner = lab.grants[bearer][1]
                    lab.profiles.append(owner)
                    self.result(200, dict(emailAddress=owner))
                    return
                assert (
                    url.path in ("/authorize/google", "/authorize/microsoft")
                    and "Firefox/" in self.headers["User-Agent"]
                )
                service = url.path.rsplit("/", 1)[1]
                q = {k: v[0] for k, v in parse_qs(url.query).items()}
                assert (
                    q["code_challenge_method"] == "S256"
                    and q["login_hint"].lower() == USER
                )
                assert urlsplit(q["redirect_uri"]).hostname == "127.0.0.1"
                lab.scope[service] = q["scope"].split()
                if lab.deny:
                    reply = {"error": "access_denied"}
                else:
                    code = secrets.token_urlsafe(16)
                    lab.codes[code] = (service, q, lab.actor)
                    reply = {"code": code}
                self.result(
                    302,
                    {},
                    q["redirect_uri"] + "?" + urlencode(dict(reply, state=q["state"])),
                )

            def do_POST(self):
                if self.path == "/sink":
                    lab.sink += 1
                    self.result(403, {})
                    return
                if lab.redir:
                    self.result(302, {}, lab.web + "/sink")
                    return
                service = self.path.rsplit("/", 1)[1]
                q = {
                    k: v[0]
                    for k, v in parse_qs(
                        self.rfile.read(int(self.headers["Content-Length"])).decode()
                    ).items()
                }
                if q["grant_type"] == "refresh_token":
                    provider, owner = lab.refresh.pop(q["refresh_token"])
                    assert provider == service == "google"
                    lab.rotated += 1
                else:
                    provider, auth, owner = lab.codes.pop(q["code"])
                    assert (
                        provider == service
                        and auth["client_id"] == q["client_id"]
                        and auth["redirect_uri"] == q["redirect_uri"]
                    )
                    assert auth["code_challenge"] == b64(
                        hashlib.sha256(q["code_verifier"].encode()).digest()
                    )
                token = secrets.token_urlsafe(26)
                lab.grants[token] = (provider, owner)
                grant = dict(
                    access_token=token,
                    refresh_token=secrets.token_urlsafe(32),
                    expires_in=3600,
                    token_type="Bearer",
                )
                lab.refresh[grant["refresh_token"]] = (provider, owner)
                if provider == "microsoft":
                    assert "client_secret" not in q
                    grant["id_token"] = lab.issue(q["client_id"], auth["nonce"])
                self.result(200, grant)

        class Imap(socketserver.StreamRequestHandler):
            def handle(self):
                self.wfile.write(b"* OK Private delegated mailbox\r\n")
                while line := self.rfile.readline():
                    item, cmd, *_params = line.split()
                    if cmd.upper() == b"CAPABILITY":
                        self.wfile.write(b"* CAPABILITY IMAP4rev1 AUTH=XOAUTH2\r\n")
                    elif cmd.upper() == b"AUTHENTICATE":
                        self.wfile.write(b"+ \r\n")
                        auth = base64.b64decode(
                            self.rfile.readline(), validate=False
                        ).decode()
                        user, token, _, _ = auth.split("\x01")
                        actor = lab.grants[token.removeprefix("auth=Bearer ")][1]
                        # Both principals legitimately have delegated access to the same test mailbox.
                        assert user.removeprefix(
                            "user="
                        ).lower() == USER and actor.lower() in (USER, OTHER)
                        lab.imap_auth.append(actor)
                    elif cmd.upper() == b"LOGOUT":
                        self.wfile.write(
                            b"* BYE signing off\r\n" + item + b" OK logout\r\n"
                        )
                        return
                    elif cmd.upper() != b"NOOP":
                        raise AssertionError(cmd)
                    self.wfile.write(item + b" OK complete\r\n")

        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(self.cert, self.key)
        with (
            ThreadingHTTPServer(("127.0.0.1", 0), HTTP) as browser,
            ThreadingHTTPServer(("127.0.0.1", 0), HTTP) as api,
            socketserver.ThreadingTCPServer(("127.0.0.1", 0), Imap) as imap,
        ):
            api.socket = ctx.wrap_socket(api.socket, server_side=True)
            imap.socket = ctx.wrap_socket(imap.socket, server_side=True)
            self.web = f"http://127.0.0.1:{browser.server_port}"
            self.api = f"https://127.0.0.1:{api.server_port}"
            self.imap = imap.server_address[1]
            for svc in (browser, api, imap):
                threading.Thread(target=svc.serve_forever, daemon=True).start()
            try:
                yield self
            finally:
                for svc in (browser, api, imap):
                    svc.shutdown()


def bindings(lab):
    """Use existing GDS_MAIL_PYTHON and the isolated system browser handler, without application test switches."""
    home = lab.home
    install_browser(home)
    router = home / "fixture-worker"
    endpoints = {
        "https://oauth2.googleapis.com/token": lab.api + "/token/google",
        "https://gmail.googleapis.com/gmail/v1/users/me/profile?fields=emailAddress": lab.api
        + "/profile?fields=emailAddress",
    }
    for tenant in (ORG, "common", "consumers", "organizations"):
        endpoints[f"https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"] = (
            lab.api + "/token/microsoft"
        )
    router.write_text(
        "#!"
        + sys.executable
        + "\n"
        + f"""import json,os,sys,tempfile
a=sys.argv[1:]
assert a[:2]==["-I","-c"]
if len(a)==3:
    obj=json.load(sys.stdin)
    obj["url"]={endpoints!r}[obj["url"]]
    inp=tempfile.TemporaryFile()
    inp.write(json.dumps(obj).encode());inp.seek(0);os.dup2(inp.fileno(),0)
elif a[-1]=="test-imap":
    assert os.environ["GDS_MAIL_IMAP_HOST"] in ("imap.gmail.com","outlook.office365.com")
    assert os.environ["GDS_MAIL_IMAP_PORT"]=="993" and os.environ["GDS_MAIL_IMAP_SECURITY"]=="tls"
    os.environ.update(GDS_MAIL_IMAP_HOST="127.0.0.1",GDS_MAIL_IMAP_PORT="{lab.imap}")
else:raise AssertionError("Unexpected fixture worker")
os.execv(sys.executable,[sys.executable,*a])
"""
    )
    router.chmod(0o700)
    browser = home / "open-browser.py"
    script = browser.read_text()
    adapter = f"""from urllib.parse import urlsplit
u=urlsplit(sys.argv[2])
if u.hostname=="accounts.google.com" and u.path=="/o/oauth2/v2/auth": service="google"
elif u.hostname=="login.microsoftonline.com" and u.path.endswith("/oauth2/v2.0/authorize"): service="microsoft"
else:raise ValueError("Unexpected authorization endpoint")
sys.argv[2]={lab.web!r}+"/authorize/"+service+"?"+u.query
"""
    browser.write_text(
        script.replace(
            "from pathlib import Path", adapter + "\nfrom pathlib import Path", 1
        )
    )
    return router


def historical_profile(profile, field, expired=False):
    """Remove just the new version marker from the disposable account on our private bus."""
    from jeepney import DBusAddress, new_method_call
    from jeepney.io.blocking import open_dbus_connection
    from jeepney.low_level import MessageType

    assert str(Path.home().parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    [item] = accounts.stored(profile)
    with open_dbus_connection(bus="SESSION") as bus:

        def send(path, interface, method, signature, args):
            address = DBusAddress(
                path, bus_name="org.freedesktop.secrets", interface=interface
            )
            reply = bus.send_and_get_reply(
                new_method_call(address, method, signature, args), timeout=5
            )
            assert reply.header.message_type == MessageType.method_return, method
            return reply.body

        _, session = send(
            accounts.SERVICE,
            "org.freedesktop.Secret.Service",
            "OpenSession",
            "sv",
            ("plain", ("s", "")),
        )
        iface = "org.freedesktop.Secret.Item"
        (bundle,) = send(item, iface, "GetSecret", "o", (session,))
        obj = json.loads(bytes(bundle[2]))
        assert obj.pop(field)
        if expired:
            obj["expires_at"] = 0
        send(
            item,
            iface,
            "SetSecret",
            "(oayays)",
            ((session, b"", json.dumps(obj).encode(), bundle[3]),),
        )


def exercise(binary):
    home = Path(os.environ["HOME"])
    assert str(home.parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    with Lab(home).serve() as lab, accounts.keyring(secrets.token_urlsafe(18)):
        env = dict(os.environ, GDS_MAIL_PYTHON=str(bindings(lab)))

        def run(*args, ok=True):
            p = subprocess.run(
                [binary, *args], env=env, capture_output=True, text=True, timeout=35
            )
            assert (p.returncode == 0) == ok, (args, p.stderr)
            return p.stdout if ok else p.stderr

        def authorize(service, tenant=None, id=None, ok=True):
            reg = {"provider": service, "client_id": "private-desktop"}
            if tenant:
                reg["tenant"] = tenant
            cfg = {
                "name": "Private login",
                "from": USER,
                "oauth": reg,
                "network": {"mode": "direct", "ca_file": str(lab.cert)},
            }
            if lab.untrusted:
                cfg["network"].pop("ca_file")
            file = home / "public.json"
            file.write_text(json.dumps(cfg))
            return run(
                "accounts",
                "authorize",
                "--settings",
                str(file),
                *(["--id", id] if id else []),
                ok=ok,
            )

        def saved():
            return json.loads(run("accounts", "list"))["accounts"]

        # Google primary address, case tolerance and a delegated outsider/alias.
        lab.actor = USER.upper()
        google = json.loads(authorize("google"))["id"]
        gkey = accounts.stored(google)
        before = len(lab.imap_auth)
        lab.actor = OTHER
        assert "different mailbox" in authorize("google", id=google, ok=False)
        assert len(lab.imap_auth) == before and accounts.stored(google) == gkey
        assert (
            "different mailbox" in authorize("google", ok=False) and len(saved()) == 1
        )
        assert lab.scope["google"] == ["https://mail.google.com/"]
        lab.actor = USER
        lab.profile_disabled = True
        assert "Enable the Gmail API" in authorize("google", id=google, ok=False)
        assert accounts.stored(google) == gkey
        lab.profile_disabled = False
        lab.profile_denied = True
        detail = authorize("google", id=google, ok=False)
        assert "HTTP 403" in detail and "Enable the Gmail API" not in detail
        assert "private diagnostic details" not in detail and accounts.stored(google) == gkey
        lab.profile_denied = False
        # Changing the client trust store is scoped to this temporary profile.
        grants_before = len(lab.grants)
        lab.untrusted = True
        authorize("google", id=google, ok=False)
        assert accounts.stored(google) == gkey
        assert len(lab.grants) == grants_before
        lab.untrusted = False
        # Microsoft personal and organization, stable subject/tenant, correctly scoped login.
        lab.actor = USER.upper()
        ms = json.loads(authorize("microsoft", ORG))["id"]
        mkey = accounts.stored(ms)
        assert set(lab.scope["microsoft"]) == {
            "openid",
            "profile",
            "offline_access",
            "https://outlook.office.com/IMAP.AccessAsUser.All",
            "https://outlook.office.com/SMTP.Send",
        }
        lab.actor = OTHER
        lab.invalid = "email"
        before = len(lab.imap_auth)
        assert "different sign-in name" in authorize("microsoft", ORG, ms, False)
        assert accounts.stored(ms) == mkey and len(lab.imap_auth) == before
        lab.actor = USER
        lab.invalid = None
        lab.selected_id = "another-immutable-subject"
        assert "different organizational or personal account" in authorize(
            "microsoft", ORG, ms, False
        )
        lab.selected_id = "reader-1"
        for bad in ("nonce", "aud"):
            lab.invalid = bad
            authorize("microsoft", ORG, ms, False)
            assert accounts.stored(ms) == mkey
        lab.invalid = None
        lab.redir = True
        authorize("microsoft", ORG, ms, False)
        assert lab.sink == 0 and accounts.stored(ms) == mkey
        lab.redir = False
        lab.tenant = MSA
        assert "different application or tenant" in authorize(
            "microsoft", "organizations", ok=False
        )
        personal = json.loads(authorize("microsoft", "consumers"))["id"]
        assert personal != ms
        lab.tenant = ORG
        lab.deny = True
        authorize("microsoft", ORG, ms, False)
        assert accounts.stored(ms) == mkey
        lab.deny = False
        assert json.loads(authorize("microsoft", ORG, ms))["id"] == ms
        historical_profile(google, "google_mailbox", expired=True)
        lab.profile_disabled = True
        before = len(lab.imap_auth)
        assert "Enable the Gmail API" in run(
            "accounts", "test", google, "imap", ok=False
        )
        assert lab.rotated == 1 and len(lab.imap_auth) == before
        lab.profile_disabled = False
        previous_queries = len(lab.profiles)
        run("accounts", "test", google, "imap")
        run("accounts", "test", google, "imap")
        assert len(lab.profiles) == previous_queries + 1 and lab.rotated == 1
        historical_profile(ms, "principal")
        before = len(lab.imap_auth)
        assert "Sign in again" in run("accounts", "test", ms, "imap", ok=False)
        assert len(lab.imap_auth) == before and accounts.stored(ms)
        assert json.loads(authorize("microsoft", ORG, ms))["id"] == ms
        assert len(saved()) == 3 and accounts.stored(ms).isdisjoint(mkey)
        print(
            "PASS private Firefox + PKCE + TLS + keyring: Gmail primary from existing scope, mismatched owner leaves old/new profiles untouched; Entra personal and organizational principals, permitted delegates refused as owners, alias/email claim not trusted, changed stable subject/tenant/audience/nonce rejected before storing, consent denial and replacement, Gmail API enablement guidance, untrusted TLS and cross-origin token endpoint redirect refused, legacy Entra reauthorization and Gmail rotation/verification recovery"
        )


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(binary)
    else:
        accounts.isolated(binary, __file__)
