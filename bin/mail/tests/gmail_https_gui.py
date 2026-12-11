"""Send one queued snapshot from the native window to a private Gmail API stand-in."""
import base64
from contextlib import contextmanager
from email import policy
from email.parser import BytesParser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import imaplib
import json
import os
from pathlib import Path
import secrets
import shlex
import socket
import ssl
import subprocess
import sys
import threading

import accounts
from desktop_open import local_server, wait, windows
from oauth_binding import Lab, USER, bindings
from private_controls import private_controls
from settings_controls import activate, has, named, shot
from workspace_settings import main as desktop


@contextmanager
def gmail_api(lab, mail, ports, *, deliver=None):
    posts = []
    sent = "Fixture-Sent"
    with imaplib.IMAP4("127.0.0.1", ports["imap"]) as box:
        box.login(mail["GDS_MAIL_USER"], mail["GDS_MAIL_PASSWORD"])
        assert box.create(sent)[0] == "OK"

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            assert self.path.partition("?")[0] == "/gmail/v1/users/me/messages/send"
            token = self.headers["Authorization"].removeprefix("Bearer ")
            assert lab.grants[token] == ("google", USER)
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            raw = base64.urlsafe_b64decode(request["raw"] + "===")
            msg = BytesParser(policy=policy.default).parsebytes(raw)
            assert msg["From"].addresses[0].addr_spec == USER
            assert msg["Cc"] is None and msg["Bcc"] is None
            posts.append(str(msg["Message-ID"]))
            if deliver is not None:
                resource_id = deliver(msg, sent)
            else:
                resource_id = "18fa001"
                assert msg["To"].addresses[0].addr_spec == USER
                with imaplib.IMAP4("127.0.0.1", ports["imap"]) as box:
                    box.login(mail["GDS_MAIL_USER"], mail["GDS_MAIL_PASSWORD"])
                    for folder in ("INBOX", sent):
                        assert box.append(folder, None, None, raw)[0] == "OK"
            lost_reply = msg["Subject"] == "Confirmation interrupted"
            self.send_response(503 if lost_reply else 200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"id": resource_id, "labelIds": ["SENT"]}).encode())

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as svc:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(lab.cert, lab.key)
        svc.socket = ctx.wrap_socket(svc.socket, server_side=True)
        thread = threading.Thread(target=svc.serve_forever, daemon=True)
        thread.start()
        try:
            yield svc.server_port, posts, sent
        finally:
            svc.shutdown()
            thread.join()


def worker(home, argv):
    """Route only the disposable profile to local peers. Production URLs stay fixed."""
    assert argv[:2] == ["-I", "-c"] and str(home.parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    if len(argv) == 3 or argv[-1] == "test-imap":
        router = home / "fixture-worker"
        os.execv(router, [str(router), *argv])
    cfg = json.loads((home / "test-route.json").read_text())
    if argv[-1] == "gmail-submit":
        argv[2] = f"""import http.client
original_init = http.client.HTTPSConnection.__init__
def local_gmail(self, host, *args, **kw):
    assert host == 'gmail.googleapis.com' and not args
    original_init(self, '127.0.0.1', {cfg["api"]}, **kw)
http.client.HTTPSConnection.__init__ = local_gmail
""" + argv[2]
    elif "GDS_MAIL_IMAP_HOST" in os.environ:
        assert os.environ["GDS_MAIL_IMAP_HOST"] == "imap.gmail.com"
        os.environ.update(cfg["imap"])
        # Add the Gmail special-use flag to the actual GreenMail folder in LIST.
        argv[2] = r'''import imaplib
original_list = imaplib.IMAP4.list
def list_with_roles(self, *args):
    status, rows = original_list(self, *args)
    return status, [r.replace(b"(", br"(\Sent ", 1) if isinstance(r, bytes)
                    and r.rstrip(b'"').endswith(b"Fixture-Sent") else r for r in rows]
imaplib.IMAP4.list = list_with_roles
''' + argv[2]
    elif "GDS_MAIL_SMTP_HOST" in os.environ:
        # SMTP cannot connect. The unmodified outbox then records a known pre-DATA failure.
        assert os.environ["GDS_MAIL_SMTP_HOST"] == "smtp.gmail.com"
        os.environ.update(GDS_MAIL_SMTP_HOST="127.0.0.1", GDS_MAIL_SMTP_PORT=str(cfg["smtp"]))
    os.execv(sys.executable, [sys.executable, *argv])


def session(root, binary):
    home = root / "home"
    with private_controls(root, "gmail-https.log", virtual_pointer=False) as (env, stack, launch, ui, evidence, _):
        lab = stack.enter_context(Lab(home).serve())
        stack.enter_context(accounts.keyring(secrets.token_hex(16)))
        bindings(lab)
        mail, ports, _ = stack.enter_context(local_server(False))
        port, posts, sent = stack.enter_context(gmail_api(lab, mail, ports))
        imap = {k: v for k, v in mail.items() if k.startswith("GDS_MAIL_IMAP_")}
        imap["GDS_MAIL_IMAP_AUTH"] = "password"
        closed = stack.enter_context(socket.socket())
        closed.bind(("127.0.0.1", 0))
        (home / "test-route.json").write_text(json.dumps({"api": port, "imap": imap, "smtp": closed.getsockname()[1]}))
        runner = home / "route-worker"
        invocation = [sys.executable, "-B", str(Path(__file__).resolve()), "--worker", str(home)]
        runner.write_text("#!/bin/sh\nexec " + shlex.join(invocation) + ' "$@"\n')
        runner.chmod(0o700)
        cfg = dict(env, GDS_MAIL_PYTHON=str(runner))
        def cli(*args, ok=True):
            result = subprocess.run([binary, *map(str, args)], env=cfg, text=True, capture_output=True, timeout=45)
            assert (result.returncode == 0) == ok, (args, result.stderr)
            return json.loads(result.stdout) if ok else None

        settings = home / "google.json"
        settings.write_text(json.dumps({
            "name": "Gmail HTTPS test", "from": USER, "sent_mode": "server", "sent_folder": sent,
            "oauth": {"provider": "google", "client_id": "fixture-desktop"},
            "network": {"mode": "direct", "ca_file": str(lab.cert)},
        }))
        who = cli("accounts", "authorize", "--settings", settings)["id"]
        prefix = ("--account", who)
        body = home / "body.txt"
        body.write_text("One frozen snapshot sent over HTTPS.")

        def queue(subject):
            return cli(*prefix, "send", "--queue", "--to", USER, "--subject", subject, "--body-file", body)

        def outbox(command, item, **kwargs):
            return cli(*prefix, "outbox", command, item["id"], **kwargs)

        item = queue("SMTP unavailable")
        initial = outbox("submit", item)
        assert initial["delivery"] == "queued" and "before DATA" in initial["detail"] and not posts
        app = launch([binary, "--new-instance", *prefix], cfg)
        wait(lambda: any(pid == app.pid for _, pid in windows(cfg)), "mail window")
        activate(ui, "Outbox")
        row = wait(lambda: has(ui, "SMTP unavailable · "), "queued item")
        activate(ui, row)
        wait(lambda: named(ui, "Send via Gmail HTTPS"), "Gmail HTTPS action")
        shot(env, evidence, "gmail-https-action")
        activate(ui, "Send via Gmail HTTPS")
        wait(lambda: has(ui, "SMTP unavailable · Accepted") and not named(ui, "Send via Gmail HTTPS"), "completed HTTPS submission")
        attempts = outbox("show", item)
        assert attempts["message"]["delivery"] == "accepted"
        assert attempts["message"]["archive"] == "complete"
        assert sum(a["operation"] == "gmail_api" and a["result"] == "accepted" for a in attempts["attempts"]) == 1
        assert outbox("observe", item) == {"inbox_count": 1, "sent_count": 1}
        shot(env, evidence, "gmail-https-accepted")
        app.terminate()
        app.wait(timeout=8)

        lost = queue("Confirmation interrupted")
        assert outbox("submit-gmail", lost)["delivery"] == "unknown"
        cli(*prefix, "outbox", "flush")
        assert outbox("observe", lost) == {"inbox_count": 1, "sent_count": 1}
        assert outbox("check", lost)["delivery"] == "observed"
        assert posts == [item["message_id"], lost["message_id"]]
        print("PASS native outbox HTTPS action after SMTP disconnect, one exact Inbox/Sent copy, uncertain HTTP confirmation reconciled without a repost")


if __name__ == "__main__":
    if sys.argv[1] == "--worker":
        worker(Path(sys.argv[2]), sys.argv[3:])
    else:
        desktop(__file__, session)
