"""Check certificate rejection on both mail protocols before any authentication command."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile

from roundtrip import invoke


def issue(directory):
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=directory, check=True, capture_output=True)

    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-x509", "-days", "2",
            "-subj", "/CN=Mail QA Root", "-keyout", "ca.key", "-out", "ca.pem",
            "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=Mail QA",
            "-keyout", "leaf.key", "-out", "leaf.csr")
    (directory / "index").touch()
    (directory / "serial").write_text("01\n")
    for name, alternative in [("expired", "IP:127.0.0.1"), ("wrong-host", "DNS:mail.invalid")]:
        (directory / "ca.conf").write_text(
            "[ca]\ndefault_ca=issuer\n[issuer]\ndatabase=index\nserial=serial\nnew_certs_dir=.\n"
            "certificate=ca.pem\nprivate_key=ca.key\ndefault_md=sha256\npolicy=subject\n"
            "default_days=2\nunique_subject=no\nx509_extensions=leaf\n[subject]\ncommonName=supplied\n"
            f"[leaf]\nbasicConstraints=CA:FALSE\nsubjectAltName={alternative}\n"
            "extendedKeyUsage=serverAuth\nkeyUsage=digitalSignature,keyEncipherment\n")
        dates = ["-startdate", "010101000000Z", "-enddate", "010102000000Z"] if name == "expired" else []
        openssl("ca", "-batch", "-config", "ca.conf", "-in", "leaf.csr", "-out", name + ".pem", *dates)


def observe(listener, server, protocol, upgrade):
    # Prove that the client requested an upgrade and that the server received no login or DATA.
    with listener.accept()[0] as conn:
        conn.settimeout(5)
        if upgrade:
            with conn.makefile("rwb", buffering=0) as wire:
                if protocol == "SMTP":
                    wire.write(b"220 localhost ready\r\n")
                    assert wire.readline(1024).upper().startswith(b"EHLO ")
                    wire.write(b"250-localhost\r\n250 STARTTLS\r\n")
                    assert wire.readline(1024).upper() == b"STARTTLS\r\n"
                    wire.write(b"220 Begin TLS\r\n")
                else:
                    wire.write(b"* OK localhost ready\r\n")
                    tag, command = wire.readline(1024).split(None, 1)
                    assert command.upper().strip() == b"CAPABILITY"
                    wire.write(b"* CAPABILITY IMAP4rev1 STARTTLS\r\n" + tag + b" OK capabilities\r\n")
                    tag, command = wire.readline(1024).split(None, 1)
                    assert command.upper().strip() == b"STARTTLS"
                    wire.write(tag + b" OK Begin TLS\r\n")
        try:
            secured = server.wrap_socket(conn, server_side=True)
        except ssl.SSLError:
            return
        with secured:
            raise AssertionError("Client accepted an invalid certificate")


def verify_certificates(env):
    with tempfile.TemporaryDirectory(prefix="gds-mail-tls-qa-") as tmp:
        directory = Path(tmp)
        issue(directory)
        for certificate in ["wrong-host", "expired"]:
            server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            server.load_cert_chain(directory / (certificate + ".pem"), directory / "leaf.key")
            for protocol, operation in [("SMTP", "send"), ("IMAP", "fetch")]:
                for mode in ["tls", "starttls"]:
                    with socket.create_server(("127.0.0.1", 0)) as port, ThreadPoolExecutor(1) as executor:
                        port.settimeout(5)
                        attempt = executor.submit(observe, port, server, protocol, mode == "starttls")
                        config = env | {"SSL_CERT_FILE": str(directory / "ca.pem"),
                                        f"GDS_MAIL_{protocol}_PORT": str(port.getsockname()[1]),
                                        f"GDS_MAIL_{protocol}_HOST": "127.0.0.1",
                                        f"GDS_MAIL_{protocol}_SECURITY": mode}
                        draft = {"to": env["GDS_MAIL_FROM"], "subject": "TLS", "plain": "TLS", "html": None}
                        invoke(config, operation, draft if protocol == "SMTP" else None, failure="TLS")
                        attempt.result(timeout=7)
    print("Both IMAP and SMTP rejected wrong-host and expired certificates before authentication in implicit TLS and STARTTLS.")
