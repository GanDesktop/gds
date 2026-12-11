"""Run with sieve-shell.nix and pass the path to the compiled gds-mail binary."""

import argparse
from email import policy
from email.message import EmailMessage
import imaplib
import io
import json
from pathlib import Path
import runpy
import smtplib
import socket
import threading
import ssl
import subprocess

from sieve_server import dovecot


def cli(binary, env, *args, failure=False):
    result = subprocess.run(
        [binary, "sieve", *map(str, args)],
        env=env,
        capture_output=True,
        text=True,
        timeout=90,
    )
    assert (result.returncode != 0) == failure, (args, result.stderr, result.stdout)
    return result.stderr if failure else json.loads(result.stdout)


def imap(env, ports):
    client = imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=6)
    client.starttls(ssl.create_default_context(cafile=env["SSL_CERT_FILE"]))
    client.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
    return client


def deliver(env, ports, subject, tag):
    msg = EmailMessage()
    msg["From"] = "fixture@local.test"
    msg["To"] = env["GDS_MAIL_USER"]
    msg["Subject"] = subject
    msg["Message-ID"] = f"<{tag}@local.test>"
    msg.set_content("Private delivery through the Pigeonhole Sieve plugin.")
    with smtplib.LMTP("127.0.0.1", ports["lmtp"], timeout=8) as delivery:
        assert not delivery.sendmail(
            msg["From"], [msg["To"]], msg.as_bytes(policy=policy.SMTP)
        )


def assert_filed(env, ports, tag, found, missing):
    with imap(env, ports) as peer:
        for folder, expected in ((found, True), (missing, False)):
            assert peer.select(folder, readonly=True)[0] == "OK"
            state, uids = peer.uid(
                "SEARCH", None, "HEADER", "Message-ID", f'"<{tag}@local.test>"'
            )
            assert state == "OK" and bool(uids[0]) == expected, (tag, folder, uids)


def filing(folder):
    return f'require ["fileinto"];\nif header :contains "Subject" "Lab order" {{ fileinto "{folder}"; stop; }}\nkeep;\n'


def missing_starttls(binary, env):
    received = []
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(8)

        def server():
            stream, _ = listener.accept()
            with stream:
                stream.settimeout(5)
                stream.sendall(b'"SASL" "PLAIN"\r\n"VERSION" "1.0"\r\nOK "ready"\r\n')
                received.append(stream.recv(256))

        peer = threading.Thread(target=server)
        peer.start()
        try:
            cli(
                binary,
                env,
                "configure",
                "localhost",
                "--port",
                listener.getsockname()[1],
                "--security",
                "starttls",
            )
            why = cli(binary, env, "list", failure=True)
            assert "STARTTLS" in why
        finally:
            peer.join(8)
        assert received == [b""], (
            "The client sent data before the requested TLS upgrade"
        )


def quoted_names_and_warning_literal():
    worker = Path(__file__).resolve().parents[1] / "src" / "features" / "transport"
    common = runpy.run_path(str(worker / "mail_worker.py"))
    session_type = runpy.run_path(str(worker / "sieve_worker.py"), init_globals=common)[
        "Sieve"
    ]
    server = object.__new__(session_type)
    server.stream = io.BytesIO(
        b'"OK" ACTIVE\r\n{2}\r\nNO\r\nOK (WARNINGS) {9}\r\nattention\r\n'
    )
    assert server.response() == [[b"OK", b"ACTIVE"], [b"NO"]]
    assert server.warning == "attention"


def verify(binary):
    quoted_names_and_warning_literal()
    with dovecot() as (root, env, ports):
        with imap(env, ports) as peer:
            for folder in ("Orders", "Later"):
                assert peer.create(folder)[0] == "OK"

        def run(*args, **kwargs):
            return cli(binary, env, *args, **kwargs)

        # On a new installation, reading the endpoint performs no connection.
        assert run("endpoint")["port"] == 4190
        run(
            "configure", "localhost", "--port", ports["sieve"], "--security", "starttls"
        )
        listing = run("list")
        assert not listing["scripts"] and listing["active"]["name"] is None
        assert listing["version"] == "1.0" and "fileinto" in listing["extensions"]
        assert "Pigeonhole" in listing["implementation"]
        bad = root / "bad.sieve"
        bad.write_text("if header { ;", encoding="utf-8")
        source = root / "draft.sieve"
        source.write_text(filing("Orders"), encoding="utf-8")
        assert run("check", source)["valid"]
        assert run("list")["scripts"] == []
        a = run("publish", source, "--name", "订单", "--expected", listing["token"])
        assert a["active"]["name"].startswith("订单-") and a["rollback"]
        assert run("get", a["active"]["name"])["text"] == filing("Orders").replace(
            "\n", "\r\n"
        )
        deliver(env, ports, "Lab order 1", "file-a")
        deliver(env, ports, "Ordinary letter", "keep-a")
        assert_filed(env, ports, "file-a", "Orders", "INBOX")
        assert_filed(env, ports, "keep-a", "INBOX", "Orders")

        run("check", bad, failure=True)
        run("publish", bad, "--name", "bad", "--expected", a["token"], failure=True)
        assert run("list") == a
        deliver(env, ports, "Lab order after invalid edit", "still-a")
        assert_filed(env, ports, "still-a", "Orders", "INBOX")
        source.write_text(filing("Later"), encoding="utf-8")
        b = run("publish", source, "--name", "second", "--expected", a["token"])
        run("rollback", "--expected", a["token"], failure=True)
        assert run("list") == b
        deliver(env, ports, "Lab order 2", "file-b")
        assert_filed(env, ports, "file-b", "Later", "Orders")
        back = run("rollback", "--expected", b["token"])
        assert back["active"] == a["active"]
        deliver(env, ports, "Lab order restored", "back-a")
        assert_filed(env, ports, "back-a", "Orders", "Later")

        # Both the source of an existing script and the currently active script are guarded.
        run(
            "activate",
            b["active"]["name"],
            "--digest",
            "wrong",
            "--expected",
            back["token"],
            failure=True,
        )
        c = run(
            "activate",
            b["active"]["name"],
            "--digest",
            b["active"]["digest"],
            "--expected",
            back["token"],
        )
        assert c["active"] == b["active"]
        # A second editor changed the inactive predecessor. Rollback must keep that
        # editor's work and reactivate a byte-identical copy of the saved source.
        prior_file = root / "home" / "sieve" / (a["active"]["name"] + ".sieve")
        prior_file.write_text("keep; # external edit\n", encoding="utf-8")
        restored = run("rollback", "--expected", c["token"])
        assert restored["active"]["name"].startswith("gds-restored-")
        assert restored["active"]["text"] == a["active"]["text"]
        assert "external edit" in run("get", a["active"]["name"])["text"]
        deliver(env, ports, "Lab order restored from snapshot", "recovered")
        assert_filed(env, ports, "recovered", "Orders", "Later")
        # A second account store, using the same private Dovecot login, cannot see the journal.
        other = dict(env, XDG_DATA_HOME=str(root / "second-data"))
        cli(binary, other, "configure", "localhost", "--port", ports["sieve"])
        assert not cli(binary, other, "list")["rollback"]

        # No trusted CA, wrong password and non-loopback cleartext are rejected.
        wrong_ca = root / "other.pem"
        subprocess.run(
            [
                "openssl",
                "req",
                "-x509",
                "-nodes",
                "-newkey",
                "rsa:2048",
                "-days",
                "1",
                "-subj",
                "/CN=Wrong",
                "-out",
                wrong_ca,
                "-keyout",
                root / "other.key",
            ],
            check=True,
            capture_output=True,
        )
        cli(binary, dict(env, SSL_CERT_FILE=str(wrong_ca)), "list", failure=True)
        cli(
            binary,
            dict(env, GDS_MAIL_IMAP_PASSWORD="wrong-private-fixture"),
            "list",
            failure=True,
        )
        run(
            "configure",
            "mail.example.invalid",
            "--security",
            "plain-local",
            failure=True,
        )
        assert run("list")["token"] == restored["token"]
        run("configure", "localhost", "--port", ports["sieve_tls"], "--security", "tls")
        assert run("list")["active"] == restored["active"]
        run(
            "configure",
            "127.0.0.1",
            "--port",
            ports["sieve"],
            "--security",
            "plain-local",
        )
        assert run("list")["active"] == restored["active"]

        missing_starttls(binary, env)

    # Restoring the initial state with no active script calls SETACTIVE "".
    with dovecot() as (root, env, ports):
        cli(binary, env, "configure", "localhost", "--port", ports["sieve"])
        none = cli(binary, env, "list")
        path = root / "keep.sieve"
        path.write_text("keep;\n", encoding="utf-8")
        first = cli(
            binary, env, "publish", path, "--name", "first", "--expected", none["token"]
        )
        assert (
            cli(binary, env, "rollback", "--expected", first["token"])["active"]
            == none["active"]
        )
    print(
        "PASS Dovecot/Pigeonhole: verified STARTTLS sign-in, capabilities, invalid edit preservation, "
        "LMTP delivery after client exit, IMAP routing, stale edits, activation, restart rollback and external edits."
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    verify(parser.parse_args().binary.resolve())
