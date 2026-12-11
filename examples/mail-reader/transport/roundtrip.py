"""GreenMail integration checks for the same one-shot worker embedded by Rust."""
import email
import imaplib
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
from email.policy import default


WORKER = Path(__file__).resolve().parents[3] / "bin/mail/src/features/transport/mail_worker.py"


def invoke(env, operation, draft=None, failure=None):
    result = subprocess.run([sys.executable, "-I", WORKER, operation], env=env,
                            input=json.dumps(draft).encode() if draft else None,
                            capture_output=True, timeout=95)
    if failure is not None:
        assert result.returncode and failure in result.stderr.decode(), result.stderr
        assert env["GDS_MAIL_PASSWORD"].encode() not in result.stderr
    else:
        assert result.returncode == 0, result.stderr
    return result.stdout


def fetch(env):
    data = invoke(env, "fetch")
    validity, count, skipped = struct.unpack_from(">III", data)
    assert validity > 0 and skipped <= count
    messages = []
    offset = 12
    previous = 2**32
    while offset < len(data):
        uid, size = struct.unpack_from(">II", data, offset)
        assert 0 < uid < previous
        previous = uid
        offset += 8
        message = data[offset:offset + size]
        assert len(message) == size and size
        messages.append(email.message_from_bytes(message, policy=default))
        offset += size
    return skipped, messages


def verify(env, ports, cert, subjects):
    skipped, messages = fetch(env)
    assert skipped == 0 and [str(m["Subject"]) for m in messages] == subjects
    newsletter = messages[0]
    assert str(newsletter["Subject"]) == "河岸周报 · 入冬前的迁飞记录"
    assert newsletter["From"].addresses[0].display_name == "河岸观测站"
    assert all("unknown-8bit" not in raw.lower() for m in messages
               for name, raw in m.raw_items() if name.lower() in {"from", "to", "subject"})
    draft = {"to": "reader@localhost", "subject": "回执 · SMTP/IMAP",
             "plain": "本地收发成功 & <3", "html": "<p>本地<strong>收发成功</strong></p>"}
    tls = env | {"SSL_CERT_FILE": str(cert), "GDS_MAIL_SMTP_SECURITY": "tls", "GDS_MAIL_IMAP_SECURITY": "tls",
                 "GDS_MAIL_IMAP_PORT": str(ports["imaps"]), "GDS_MAIL_SMTP_PORT": str(ports["smtps"])}
    invoke(tls, "send", draft)
    skipped, messages = fetch(tls)
    assert skipped == 0 and len(messages) == len(subjects) + 1
    received = messages[0]
    assert str(received["Subject"]) == draft["subject"]
    assert str(received["From"]) == str(received["To"]) == "reader@localhost"
    assert received["Message-ID"] and received["Date"]
    assert received.get_content_type() == "multipart/alternative"
    plain, rich = tuple(received.iter_parts())
    assert plain.get_content().strip() == draft["plain"]
    assert rich.get_content().strip() == draft["html"]

    # The server's flags are an independent observation of the reader's BODY.PEEK behavior.
    with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=5) as imap:
        imap.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
        imap.select("INBOX", readonly=True)
        status, unseen = imap.search(None, "UNSEEN")
        assert status == "OK" and len(unseen[0].split()) == len(messages)

    invoke(env, "send", draft | {"to": "invalid"}, failure="address")
    invoke(env, "send", draft | {"subject": "subject\r\nCc: anyone@example.invalid"}, failure="subject")
    invoke(env | {"GDS_MAIL_IMAP_PASSWORD": "wrong"}, "fetch", failure="sign-in")
    invoke(env | {"GDS_MAIL_IMAP_HOST": "example.invalid"}, "fetch", failure="loopback")
    invoke(tls | {"SSL_CERT_FILE": str(Path(cert).with_name("absent.pem"))}, "fetch", failure="TLS")

    # GreenMail's plaintext listeners do not advertise STARTTLS. Require negotiation to fail closed.
    invoke(env | {"GDS_MAIL_SMTP_SECURITY": "starttls"}, "send", draft, failure="does not support")
    invoke(env | {"GDS_MAIL_IMAP_SECURITY": "starttls"}, "fetch", failure="does not support STARTTLS")
    invoke(env, "send", draft | {"subject": "纯文本", "html": None})
    _, messages = fetch(tls)
    assert str(messages[0]["Subject"]) == "纯文本"
    assert "&amp;" in messages[0].get_body(("html",)).get_content()
    print("SMTP and IMAP TLS roundtrip passed. Verified MIME alternatives, newest-first order, "
          "unread flags, certificate verification, address validation, authentication and refusal of unavailable STARTTLS.")

    with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=5) as imap:
        imap.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
        for i in range(21):
            status, _ = imap.append("INBOX", None, None, f"Subject: window-{i}\r\n\r\ntext\r\n".encode())
            assert status == "OK"
        status, _ = imap.append("INBOX", None, None, b"Subject: over limit\r\n\r\n" + b"a" * (8 * 1024 * 1024))
        assert status == "OK"
    skipped, messages = fetch(env)
    assert skipped == 1 and len(messages) == 19
    assert str(messages[0]["Subject"]) == "window-20" and str(messages[-1]["Subject"]) == "window-2"
    print("Newest 20-message window and 8 MiB per-message skip passed.")


def verify_client(env, command, server_name="GreenMail"):
    """Check both public Rust CLI entry points with their usual protocol worker."""
    with tempfile.TemporaryDirectory(prefix="gds-mail-compose-") as directory:
        plain = Path(directory) / "body.txt"
        rich = Path(directory) / "body.html"
        plain.write_text("实际传输 · 纯文本", encoding="utf-8")
        rich.write_text("<p>实际传输 · <b>富文本</b></p>", encoding="utf-8")
        subject = "通过 Rust CLI 的收发验证"
        subprocess.run([*command, "send", "--to", env["GDS_MAIL_FROM"], "--subject", subject,
                        "--body-file", plain, "--html-file", rich], env=env, check=True)
        raw = subprocess.check_output([*command, "receive"], env=env)
        # Reopen through the public client with network access deliberately disabled.
        offline = {k: v for k, v in env.items() if not k.endswith("_PASSWORD")}
        offline["GDS_MAIL_PYTHON"] = "/no-network-worker"
        assert subprocess.check_output([*command, "receive", "--cached"], env=offline) == raw
        failed = subprocess.run([*command, "receive"], env=offline, capture_output=True)
        assert failed.returncode != 0
        assert subprocess.check_output([*command, "receive", "--cached"], env=offline) == raw
        received = email.message_from_bytes(raw, policy=default)
        assert str(received["Subject"]) == subject
        assert received.get_body(("plain",)).get_content().strip() == plain.read_text(encoding="utf-8")
        assert received.get_body(("html",)).get_content().strip() == rich.read_text(encoding="utf-8")
        hits = json.loads(subprocess.check_output([*command, "search", "传输", "--folder", "INBOX"],
                                                  env=offline))
        assert any(hit["subject"] == subject and "实际传输" in hit["excerpt"] for hit in hits)
        match = next(hit for hit in hits if hit["subject"] == subject)
        assert subprocess.check_output([*command, "receive", "--cached", "--folder", match["folder"],
                                        "--uid", str(match["uid"]), "--uid-validity", str(match["uid_validity"])],
                                       env=offline) == raw
    print(f"Rust CLI send → SMTP → {server_name} → IMAP → receive passed; reopened exact MIME offline after failed refresh.")
