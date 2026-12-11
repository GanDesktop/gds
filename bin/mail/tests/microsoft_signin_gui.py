"""Exercise distributed and custom Microsoft public desktop registrations on a private desktop."""
import base64
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import shlex
import socketserver
import ssl
import subprocess
import sys
import threading
from urllib.parse import parse_qs, urlsplit
from uuid import uuid4

import accounts
from desktop_open import wait, windows
from oauth_binding import Lab, MSA, ORG, USER, bindings
from oauth_signin_portal import portal
from private_controls import private_controls
from settings_controls import activate, has, key, named, shot
from workspace_settings import main as desktop


BUTTON = "Sign in with Microsoft"
ADVANCED = "Advanced · Use a custom Microsoft registration"
TENANT = "Microsoft tenant · consumers, organizations, common, or tenant ID"


def microsoft_request(home, uri):
    expected = json.loads((home / "expected.json").read_text())
    url = urlsplit(uri)
    tenant = expected["tenant"]
    assert (url.scheme, url.netloc, url.path) == (
        "https", "login.microsoftonline.com", f"/{tenant}/oauth2/v2.0/authorize"
    )
    q = parse_qs(url.query)
    assert q["client_id"] == [expected["id"]] and "client_secret" not in q
    assert q["login_hint"] == [USER] and q["response_type"] == ["code"]
    assert q["nonce"] and q["state"] and q["code_challenge_method"] == ["S256"]
    assert len(q["code_challenge"][0]) == 43
    assert set(q["scope"][0].split()) == {
        "offline_access", "openid", "profile",
        "https://outlook.office.com/IMAP.AccessAsUser.All", "https://outlook.office.com/SMTP.Send",
    }
    redirect = urlsplit(q["redirect_uri"][0])
    assert (redirect.scheme, redirect.hostname, redirect.path) == (
        "http", "127.0.0.1", f"/oauth2/microsoft/{tenant}"
    ) and redirect.port


@contextmanager
def submission(lab):
    """Authenticate a real XOAUTH2 client after STARTTLS using a token issued by this fixture."""
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(lab.cert, lab.key)
    sessions = []

    class Peer(socketserver.BaseRequestHandler):
        def handle(self):
            conn = self.request
            reader = conn.makefile("rb")
            try:
                conn.sendall(b"220 Private submission\r\n")
                while line := reader.readline(8192):
                    command, *args = line.strip().split()
                    if command.upper() == b"EHLO":
                        auth = b"AUTH XOAUTH2" if isinstance(conn, ssl.SSLSocket) else b"STARTTLS"
                        conn.sendall(b"250-lab.invalid\r\n250 " + auth + b"\r\n")
                    elif command.upper() == b"STARTTLS":
                        conn.sendall(b"220 Start TLS\r\n")
                        reader.close()
                        conn = ctx.wrap_socket(conn, server_side=True)
                        reader = conn.makefile("rb")
                    elif command.upper() == b"AUTH":
                        assert isinstance(conn, ssl.SSLSocket) and args[0] == b"XOAUTH2"
                        user, auth, _, _ = base64.b64decode(args[1], validate=True).decode().split("\x01")
                        assert user == "user=" + USER and lab.grants[auth.removeprefix("auth=Bearer ")] == ("microsoft", USER)
                        sessions.append(USER)
                        conn.sendall(b"235 authenticated\r\n")
                    elif command.upper() == b"NOOP":
                        conn.sendall(b"250 ok\r\n")
                    elif command.upper() == b"QUIT":
                        conn.sendall(b"221 bye\r\n")
                        return
                    else:
                        raise AssertionError(command)
            finally:
                reader.close()
                conn.close()

    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Peer) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_address[1], sessions
        finally:
            server.shutdown()
            thread.join()


def worker(home, args):
    """Check the selected real endpoint before routing the disposable session to local services."""
    os.environ["GDS_MAIL_NETWORK"] = json.dumps({"mode": "direct", "ca_file": str(home / "loopback.pem")})
    if args[-1] == "test-smtp":
        expected = json.loads((home / "expected.json").read_text())
        assert os.environ["GDS_MAIL_SMTP_HOST"] == expected["smtp_host"]
        assert os.environ["GDS_MAIL_SMTP_PORT"] == "587" and os.environ["GDS_MAIL_SMTP_SECURITY"] == "starttls"
        os.environ.update(GDS_MAIL_SMTP_HOST="127.0.0.1", GDS_MAIL_SMTP_PORT=str(expected["smtp_port"]))
        os.execv(sys.executable, [sys.executable, *args])
    router = home / "fixture-worker"
    os.execv(router, [str(router), *args])


def session(root, binary):
    home = root / "home"
    config = home / "public-client.json"
    with private_controls(root, "microsoft-signin.log") as (env, stack, launch, ui, evidence, _):
        lab = stack.enter_context(Lab(home).serve())
        port, smtp = stack.enter_context(submission(lab))
        stack.enter_context(accounts.keyring(secrets.token_hex(16)))
        bindings(lab)
        router = home / "ms-worker"
        router.write_text("#!/bin/sh\nexec " + shlex.join([sys.executable, "-B", __file__, "--worker", str(home)]) + ' "$@"\n')
        router.chmod(0o700)
        cfg = {k: v for k, v in env.items() if not k.startswith("GDS_MAIL_")}
        cfg.update(GDS_MAIL_MICROSOFT_OAUTH_FILE=str(config), GDS_MAIL_PYTHON=str(router))
        launch([sys.executable, "-B", __file__, "--portal", str(home)])
        wait(lambda: (home / "portal-ready").exists(), "private OpenURI portal")
        app = launch([binary, "--new-instance", "--offline"], cfg)
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), "native mail window")

        def expected(client, tenant, smtp_host):
            (home / "expected.json").write_text(json.dumps(
                dict(id=client, tenant=tenant, smtp_host=smtp_host, smtp_port=port)
            ))

        def cli(*args):
            return subprocess.run([binary, *args], env=cfg, capture_output=True, text=True, timeout=10, check=True).stdout

        def saved(client):
            return next((p for p in json.loads(cli("accounts", "list"))["accounts"]
                         if p["settings"]["oauth"]["client_id"] == client), None)

        def fill(label, value):
            ui.click(label, roles=(None, "text", "entry"), field=True)
            key(env, "-M", "ctrl", "-k", "a", "-m", "ctrl", value)

        def check(client, tenant, host):
            account = wait(lambda: saved(client), "saved Microsoft public client")
            settings = account["settings"]
            assert settings["oauth"] == {"provider": "microsoft", "tenant": tenant, "client_id": client}
            assert settings["imap"] == dict(host="outlook.office365.com", port=993, security="tls", user=USER)
            assert settings["smtp"] == dict(host=host, port=587, security="starttls", user=USER)
            assert "SMTP authenticated" in cli("accounts", "test", account["id"], "smtp")
            wait(lambda: named(ui, "Accounts · " + USER), "active Microsoft mailbox")
            return account

        activate(ui, "Add an account")
        fill("Email address", USER)
        activate(ui, BUTTON)
        wait(lambda: has(ui, "Microsoft sign-in hasn’t been configured"), "actionable missing registration")
        assert not (home / "browser-open").exists()
        assert not named(ui, "Desktop client ID") and named(ui, TENANT)
        activate(ui, ADVANCED)
        assert named(ui, "Desktop client ID") and not named(ui, "Desktop registration secret, if required")
        activate(ui, "Use standard Microsoft sign-in")
        assert not named(ui, "Desktop client ID")
        shot(env, evidence, "microsoft-standard")

        public_id = str(uuid4())
        config.write_text(json.dumps({"client_id": public_id}))
        personal = "smtp-mail.outlook.com"
        work = "smtp.office365.com"
        lab.tenant = MSA
        expected(public_id, "common", personal)
        activate(ui, BUTTON)
        initial = check(public_id, "common", personal)
        config.unlink()
        ui.click("Accounts · " + USER)
        ui.click("Edit account")
        assert not named(ui, "Desktop client ID")
        activate(ui, BUTTON)
        wait(lambda: saved(public_id)["revision"] > initial["revision"], "reconnect using originally saved ID")
        wait(lambda: named(ui, "Accounts · " + USER), "reactivated personal mailbox")
        ui.click("Accounts · " + USER)
        activate(ui, "Add account")
        fill("Email address", USER)
        activate(ui, BUTTON)
        wait(lambda: has(ui, "Microsoft sign-in hasn’t been configured"), "missing distributor registration")
        private_id = str(uuid4())
        activate(ui, ADVANCED)
        fill("Desktop client ID", private_id)
        fill(TENANT, "organizations")
        lab.tenant = ORG
        expected(private_id, "organizations", work)
        activate(ui, BUTTON)
        org = check(private_id, "organizations", work)
        assert initial["id"] != org["id"]
        config.write_text(json.dumps({"client_id": str(uuid4())}))
        ui.click("Accounts · " + USER)
        # The list uses registry insertion order. Open the second profile's own edit button.
        def second_edit():
            controls = [node for _, label, node in ui.widgets() if label == "Edit account"]
            return controls[1] if len(controls) == 2 else None
        node = wait(second_edit, "both accounts listed")
        assert ui.call(node, "org.a11y.atspi.Action", "DoAction", "i", (0,))
        wait(lambda: named(ui, ADVANCED), "editing Microsoft profile")
        activate(ui, BUTTON)
        wait(lambda: saved(private_id)["revision"] > org["revision"], "preserved custom ID over new installed ID")
        assert smtp == [USER, USER] and lab.imap_auth == [USER] * 4
        print("PASS native Microsoft sign-in, missing distribution registration, originally saved ID after removal/rotation, personal common and custom organization tenant, public PKCE without secret, mailbox binding, IMAP and SMTP STARTTLS/XOAUTH2 on both profiles.")


if __name__ == "__main__":
    if sys.argv[1] == "--portal":
        portal(Path(sys.argv[2]), microsoft_request)
    elif sys.argv[1] == "--worker":
        worker(Path(sys.argv[2]), sys.argv[3:])
    else:
        desktop(script=__file__, exercise=session)
