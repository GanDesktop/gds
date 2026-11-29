"""Exercise submission and IMAP upgrades against a separate local maddy server."""
import imaplib
import json
from pathlib import Path
import smtplib
import socket
import string
import subprocess
import tempfile
import time

from roundtrip import fetch, invoke, verify_client


def wait_for_listener(server, port):
    deadline = time.monotonic() + 10
    while server.poll() is None:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=1) as sock:
                if sock.recv(128):
                    return
        except OSError:
            pass
        if time.monotonic() >= deadline:
            raise RuntimeError("maddy did not open its local mail ports in time")
        time.sleep(0.05)
    raise RuntimeError("maddy exited during startup")


def verify_starttls(env, ports, cert, command):
    env = env | {"SSL_CERT_FILE": str(cert), "GDS_MAIL_SMTP_SECURITY": "starttls",
                 "GDS_MAIL_IMAP_SECURITY": "starttls", "GDS_MAIL_SMTP_PORT": str(ports["smtp"]),
                 "GDS_MAIL_IMAP_PORT": str(ports["imap"])}
    with tempfile.TemporaryDirectory(dir=cert.parent, prefix="maddy-") as state:
        template = string.Template(Path(__file__).with_name("starttls.conf.in").read_text())
        config = Path(state) / "maddy.conf"
        config.write_text(template.substitute(state=json.dumps(state), certificate=json.dumps(str(cert)),
                                              key=json.dumps(str(cert.with_suffix(".key"))),
                                              smtp_port=ports["smtp"], imap_port=ports["imap"]))
        maddy = ["maddy", "--config", str(config)]
        subprocess.run([*maddy, "creds", "create", env["GDS_MAIL_USER"]], check=True, capture_output=True,
                       input=(env["GDS_MAIL_PASSWORD"] + "\n").encode())
        subprocess.run([*maddy, "imap-acct", "create", env["GDS_MAIL_USER"]], check=True, capture_output=True)
        server = subprocess.Popen([*maddy, "run"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            for port in ports.values():
                wait_for_listener(server, port)
            with smtplib.SMTP("127.0.0.1", ports["smtp"], timeout=5) as smtp:
                smtp.ehlo()
                assert smtp.has_extn("starttls") and not smtp.has_extn("auth")
            with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=5) as imap:
                assert {"STARTTLS", "LOGINDISABLED"}.issubset(imap.capabilities)
            draft = {"to": env["GDS_MAIL_FROM"], "subject": "经 STARTTLS 投递和读取",
                     "plain": "读回同一封中文邮件", "html": "<p>读回<strong>同一封</strong>中文邮件</p>"}
            assert fetch(env) == (0, [])
            invoke(env | {"GDS_MAIL_SMTP_PASSWORD": "wrong"}, "send", draft, failure="sign-in")
            invoke(env | {"GDS_MAIL_IMAP_PASSWORD": "wrong"}, "fetch", failure="sign-in")
            invoke(env, "send", draft)
            skipped, messages = fetch(env)
            assert skipped == 0 and len(messages) == 1
            message = messages[0]
            assert str(message["Subject"]) == draft["subject"]
            assert message.get_body(("plain",)).get_content().strip() == draft["plain"]
            assert message.get_body(("html",)).get_content().strip() == draft["html"]
            print("maddy STARTTLS passed on both loopback ports: SMTP AUTH and submission, IMAP LOGIN and fetch.")
            if command:
                verify_client(env, command, "maddy STARTTLS")
        finally:
            server.terminate()
            try:
                server.wait(timeout=5)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()
