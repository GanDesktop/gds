"""Launch a private GreenMail instance, submit the sample messages and run the client."""
import argparse
import contextlib
import email
import hashlib
import os
from pathlib import Path
import secrets
import shutil
import signal
import smtplib
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from email.policy import SMTP, default


FIXTURE = Path(__file__).resolve().parent
EXAMPLE = FIXTURE.parent
MAILBOX = "reader@localhost"
JAR_NAME = "greenmail-standalone-2.1.15.jar"
JAR_SHA256 = "91d58798698cac357f015365240383b936ced2f2a1a9f7db37d9e3e1a31391b1"
JAR_URL = "https://repo.maven.apache.org/maven2/com/icegreen/greenmail-standalone/2.1.15/" + JAR_NAME


def greenmail_jar():
    cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "gds-mail-demo"
    jar = Path(os.environ.get("GDS_MAIL_GREENMAIL_JAR") or cache / JAR_NAME)
    if jar.is_file() and hashlib.sha256(jar.read_bytes()).hexdigest() == JAR_SHA256:
        return jar
    if os.environ.get("GDS_MAIL_GREENMAIL_JAR"):
        raise ValueError("GDS_MAIL_GREENMAIL_JAR does not match the pinned GreenMail digest")
    cache.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=cache, delete=False) as target:
        temporary = Path(target.name)
        try:
            with urllib.request.urlopen(JAR_URL, timeout=45) as source:
                shutil.copyfileobj(source, target)
            target.flush()
            if hashlib.sha256(temporary.read_bytes()).hexdigest() != JAR_SHA256:
                raise ValueError("GreenMail download did not match the pinned digest")
            temporary.replace(jar)
        finally:
            temporary.unlink(missing_ok=True)
    return jar


def free_ports(protocols):
    # Keep all slots allocated until each distinct candidate port has been selected.
    with contextlib.ExitStack() as stack:
        ports = {}
        for protocol in protocols:
            sock = stack.enter_context(socket.socket())
            sock.bind(("127.0.0.1", 0))
            ports[protocol] = sock.getsockname()[1]
        return ports


def fixture_certificate(directory):
    cert, key, store = (directory / name for name in ("test.crt", "test.key", "test.p12"))
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                    "-subj", "/CN=localhost", "-days", "1",
                    "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1",
                    "-addext", "basicConstraints=critical,CA:TRUE",
                    "-addext", "keyUsage=critical,keyCertSign,digitalSignature,keyEncipherment",
                    "-keyout", key, "-out", cert], check=True, capture_output=True)
    subprocess.run(["openssl", "pkcs12", "-export", "-in", cert, "-inkey", key,
                    "-out", store, "-passout", "pass:fixture"], check=True, capture_output=True)
    return cert, store


@contextlib.contextmanager
def local_server(check, *, extra_users=(), extra_protocols=()):
    jar = greenmail_jar()
    password = secrets.token_hex(18)
    protocols = ["smtp", "imap", "smtps", "imaps"] if check else ["smtp", "imap"]
    protocols.extend(extra_protocols)
    with tempfile.TemporaryDirectory(prefix="gds-mail-server-") as temporary:
        directory = Path(temporary)
        cert = None
        options = []
        if check:
            cert, store = fixture_certificate(directory)
            options.extend([f"-Dgreenmail.tls.keystore.file={store}", "-Dgreenmail.tls.keystore.password=fixture"])
        ports = free_ports(protocols)
        for protocol, port in ports.items():
            options.extend([f"-Dgreenmail.{protocol}.hostname=127.0.0.1", f"-Dgreenmail.{protocol}.port={port}"])
        users = ",".join(f"{login}:{password}@localhost" for login in ("reader", *extra_users))
        options.extend(["-Dgreenmail.users.login=email", f"-Dgreenmail.users={users}"])
        server = subprocess.Popen(["java", *options, "-jar", jar], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            deadline = time.monotonic() + 15
            for protocol in ["smtp", "imap"]:
                while server.poll() is None:
                    try:
                        if protocol == "smtp":
                            # GreenMail opens its ports before installing the fixture users.
                            with smtplib.SMTP("127.0.0.1", ports[protocol], timeout=1) as probe:
                                probe.login(MAILBOX, password)
                        else:
                            with socket.create_connection(("127.0.0.1", ports[protocol]), timeout=1) as probe:
                                if not probe.recv(128):
                                    raise ConnectionError
                        break
                    except (smtplib.SMTPException, OSError):
                        pass
                    if time.monotonic() >= deadline:
                        raise RuntimeError("GreenMail did not start within 15 seconds")
                    time.sleep(0.05)
                else:
                    raise RuntimeError("GreenMail exited before opening its mail ports")
            env = dict(os.environ, GDS_MAIL_USER=MAILBOX, GDS_MAIL_PASSWORD=password, GDS_MAIL_FROM=MAILBOX,
                       GDS_MAIL_PYTHON=sys.executable, XDG_DATA_HOME=str(directory / "client-data"))
            for protocol in ["IMAP", "SMTP"]:
                prefix = f"GDS_MAIL_{protocol}_"
                env.update({prefix + "HOST": "127.0.0.1", prefix + "PORT": str(ports[protocol.lower()]),
                            prefix + "SECURITY": "plain-local", prefix + "USER": MAILBOX,
                            prefix + "PASSWORD": password})
            yield env, ports, cert
        finally:
            server.terminate()
            try:
                server.wait(timeout=5)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()


def seed(env, port):
    samples = [EXAMPLE / "assets" / name for name in ["invoice.eml", "ticket.eml", "review.eml"]]
    samples.append(EXAMPLE / "parity" / "receipt.eml")
    samples.append(EXAMPLE / "presentation" / "newsletter.eml")
    subjects = []
    with smtplib.SMTP("127.0.0.1", port, timeout=5) as smtp:
        smtp.login(MAILBOX, env["GDS_MAIL_PASSWORD"])
        for path in samples:
            message = email.message_from_bytes(path.read_bytes(), policy=default)
            # The source fixtures have UTF-8 headers. Rebuild the decoded fields so
            # RFC 2047 serialization declares UTF-8, not "unknown-8bit".
            for field in ("From", "To", "Cc", "Reply-To", "Subject"):
                if field in message:
                    message.replace_header(field, str(message[field]))
            smtp.sendmail(MAILBOX, [MAILBOX], message.as_bytes(policy=SMTP))
            subjects.append(str(message["Subject"]))
    return list(reversed(subjects))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="run protocol roundtrip checks and exit")
    parser.add_argument("command", nargs=argparse.REMAINDER, help="client command after --")
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    with local_server(args.check) as (env, ports, cert):
        subjects = seed(env, ports["smtp"])
        print(f"GreenMail ready on loopback. {len(subjects)} samples delivered to {MAILBOX}.", file=sys.stderr, flush=True)
        if args.check:
            from roundtrip import verify, verify_client
            from certificates import verify_certificates
            from starttls import verify_starttls
            verify(env, ports, cert, subjects)
            verify_certificates(env)
            if command:
                verify_client(env, command)
            verify_starttls(env, free_ports(["smtp", "imap"]), cert, command)
            return 0
        return subprocess.run(command or [str(EXAMPLE.parents[1] / "bin/mail/run.sh"), "--new-instance"], env=env).returncode


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
