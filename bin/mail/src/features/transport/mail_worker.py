"""One IMAP read or SMTP submission. stdout is a binary pipe to the Rust UI."""
import base64
import contextlib
import html
import imaplib
import ipaddress
import json
import os
import re
import signal
import smtplib
import ssl
import struct
import sys
from email.headerregistry import HeaderRegistry
from email.message import EmailMessage
from email.policy import SMTP
from email.utils import formatdate, make_msgid


WINDOW = 20
MAX_MESSAGE = 8 * 1024 * 1024
MAX_BATCH = 16 * 1024 * 1024
TIMEOUT = 12


class MailError(Exception):
    """Only application-defined messages may leave the worker."""


def settings(protocol):
    prefix = f"GDS_MAIL_{protocol}_"
    host = os.environ.get(prefix + "HOST", "").strip()
    mode = os.environ.get(prefix + "SECURITY", "tls").strip().lower()
    defaults = {"IMAP": {"tls": 993, "starttls": 143, "plain-local": 143},
                "SMTP": {"tls": 465, "starttls": 587, "plain-local": 25}}
    if not host:
        raise MailError(f"Set {prefix}HOST to connect.")
    if mode not in defaults[protocol]:
        raise MailError(f"{prefix}SECURITY must be tls, starttls, or plain-local.")
    if mode == "plain-local":
        if host.lower() == "localhost":
            host = "127.0.0.1"
        try:
            local = ipaddress.ip_address(host).is_loopback
        except ValueError:
            local = False
        if not local:
            raise MailError("Plaintext connections require a loopback IP or localhost.")
    try:
        port = int(os.environ.get(prefix + "PORT", defaults[protocol][mode]))
        if not 1 <= port <= 65535:
            raise ValueError
    except ValueError:
        raise MailError(f"{prefix}PORT must be between 1 and 65535.") from None
    user = os.environ.get(prefix + "USER", os.environ.get("GDS_MAIL_USER", ""))
    password = os.environ.get(prefix + "PASSWORD", os.environ.get("GDS_MAIL_PASSWORD", ""))
    if not user or not password:
        raise MailError(f"Set the {protocol} mailbox username and password.")
    if any(char in user + password for char in "\r\n\x00"):
        raise MailError("Invalid mailbox credentials.")
    return host, port, mode, user, password


class BoundedReads:
    def read(self, size):
        if size > MAX_MESSAGE:
            raise MailError("The server returned an oversized IMAP literal.")
        return super().read(size)


class Imap(BoundedReads, imaplib.IMAP4):
    pass


class Imaps(BoundedReads, imaplib.IMAP4_SSL):
    pass


def checked(response):
    status, data = response
    if status != "OK":
        raise MailError("IMAP rejected the mailbox operation.")
    return data


def quoted_folder(folder):
    """IMAP4rev1 mailbox wire format (modified UTF-7), passed as a quoted astring."""
    if not isinstance(folder, str) or not folder or any(ord(c) < 32 or ord(c) == 127 for c in folder):
        raise MailError("Invalid IMAP folder name.")

    def encode_run(match):
        raw = match.group(0).encode("utf-16-be")
        return "&" + base64.b64encode(raw).decode("ascii").rstrip("=").replace("/", ",") + "-"

    encoded = re.sub(r"[^ -~]+", encode_run, folder.replace("&", "&-"))
    return '"' + encoded.replace("\\", "\\\\").replace('"', '\\"') + '"'


def uid_number(value):
    if not value or not value.isdigit() or not 0 < int(value) <= 0xffffffff:
        raise MailError("Invalid IMAP message identity.")
    return int(value)


def fetch_literal(parts, requested_uid):
    # The UID can appear before the literal or in the same FETCH response's
    # trailing attributes. Ignore unsolicited flag updates for other messages.
    for index, part in enumerate(parts):
        if not isinstance(part, tuple):
            continue
        prefix, payload = part
        if not re.search(rb"\bBODY\[\](?:<0>)?\s+\{\d+\}$", prefix, re.I):
            continue
        suffix = parts[index + 1] if index + 1 < len(parts) else None
        attributes = prefix
        if isinstance(suffix, bytes) and not re.match(rb"^\d+\s+\(", suffix):
            attributes += b" " + suffix
        uid = re.search(rb"\bUID\s+(\d+)", attributes, re.I)
        if uid and uid_number(uid[1]) == requested_uid:
            return payload
    return None


def fetch(folder):
    host, port, mode, user, password = settings("IMAP")
    if mode == "tls":
        client = Imaps(host, port, ssl_context=ssl.create_default_context(), timeout=TIMEOUT)
    else:
        client = Imap(host, port, timeout=TIMEOUT)
    with client:
        if mode == "starttls":
            client.starttls(ssl.create_default_context())
        # imaplib quotes the password itself, but requires the username as an IMAP argument.
        quoted_user = '"' + user.replace("\\", "\\\\").replace('"', '\\"') + '"'
        try:
            client.login(quoted_user, password)
        except imaplib.IMAP4.error:
            raise MailError("IMAP sign-in failed. Check the mailbox credentials.") from None
        return read_page(client, folder)


def read_page(client, folder):
    count = int(checked(client.select(quoted_folder(folder), readonly=True))[0])
    validity = uid_number(client.response("UIDVALIDITY")[1][0])
    if count == 0:
        return validity, count, 0, []
    first = max(1, count - WINDOW + 1)
    # A sequence-set SEARCH criterion bounds enumeration even for a large mailbox.
    # Every later fetch is keyed by the resulting stable UID.
    matches = checked(client.uid("SEARCH", None, f"{first}:{count}"))
    uids = sorted({uid_number(raw) for raw in (matches[0] or b"").split()}, reverse=True)[:WINDOW]
    if not uids:
        return validity, count, min(count, WINDOW), []
    selection = ",".join(str(uid) for uid in uids)
    metadata = checked(client.uid("FETCH", selection, "(UID RFC822.SIZE)"))
    sizes = {}
    for row in metadata:
        if isinstance(row, bytes):
            uid = re.search(rb"\bUID (\d+)", row, re.I)
            size = re.search(rb"\bRFC822\.SIZE (\d+)", row, re.I)
            if uid and size:
                sizes[uid_number(uid[1])] = int(size[1])
    messages = []
    total = 0
    for uid in uids:
        size = sizes.get(uid, 0)
        available = min(MAX_MESSAGE, MAX_BATCH - total)
        if 0 < size <= available:
            parts = checked(client.uid("FETCH", str(uid), "(UID BODY.PEEK[])"))
            body = fetch_literal(parts, uid)
            # Some servers count LF internally and return canonical CRLF over the wire.
            if body and len(body) <= available:
                messages.append((uid, body))
                total += len(body)
    return validity, count, min(count, WINDOW) - len(messages), messages


def addresses(value, name):
    if not isinstance(value, str) or any(ord(char) < 32 or ord(char) == 127 for char in value):
        raise MailError(f"Enter valid {name} addresses.")
    if not value.strip():
        return ()
    try:
        parsed = HeaderRegistry()("To", value)
        if parsed.defects or not parsed.addresses or any(group.display_name for group in parsed.groups):
            raise ValueError
        if any(not mailbox.username or not mailbox.domain for mailbox in parsed.addresses):
            raise ValueError
        return parsed.addresses
    except (ValueError, IndexError):
        raise MailError(f"Enter valid {name} addresses including their domains.") from None


def compose(draft, sender):
    to = addresses(draft.get("to", ""), "To")
    cc = addresses(draft.get("cc", ""), "Cc")
    bcc = addresses(draft.get("bcc", ""), "Bcc")
    # Keep display names in visible headers, and send addr-specs to the SMTP envelope.
    envelope = list(dict.fromkeys(mailbox.addr_spec for mailbox in (*to, *cc, *bcc)))
    if not envelope:
        raise MailError("Enter at least one recipient in To, Cc or Bcc.")
    senders = addresses(sender, "sender")
    if len(senders) != 1:
        raise MailError("Enter one sender address including its domain.")
    sender = senders[0]
    subject, plain, alternative = draft["subject"], draft["plain"], draft["html"]
    if any(ord(char) < 32 or ord(char) == 127 for char in subject):
        raise MailError("The subject must fit on one line.")
    if not plain.strip():
        raise MailError("Enter a plain-text message body.")
    if alternative is None:
        alternative = "<p>" + "<br>\n".join(html.escape(plain).splitlines()) + "</p>"
    msg = EmailMessage(policy=SMTP)
    msg["From"], msg["Subject"] = sender, subject
    if to:
        msg["To"] = to
    if cc:
        msg["Cc"] = cc
    msg["Date"] = formatdate(localtime=True)
    msg["Message-ID"] = make_msgid(domain=sender.domain)
    msg.set_content(plain)
    msg.add_alternative(alternative, subtype="html")
    return msg, sender.addr_spec, envelope


def send(draft):
    host, port, mode, user, password = settings("SMTP")
    msg, sender, recipients = compose(draft, os.environ.get("GDS_MAIL_FROM", user))
    if mode == "tls":
        smtp = smtplib.SMTP_SSL(host, port, timeout=TIMEOUT, context=ssl.create_default_context())
    else:
        smtp = smtplib.SMTP(host, port, timeout=TIMEOUT)
    try:
        if mode == "starttls":
            smtp.starttls(context=ssl.create_default_context())
        smtp.login(user, password)
        submit(smtp, msg, sender, recipients)
    finally:
        # A missing QUIT response cannot reverse a successful SMTP DATA acknowledgement.
        with contextlib.suppress(smtplib.SMTPException, OSError):
            smtp.quit()
        smtp.close()


def submit(smtp, msg, sender, recipients):
    try:
        refused = smtp.send_message(msg, from_addr=sender, to_addrs=recipients)
        if refused:
            # DATA was accepted for the remaining recipients. Blind retry duplicates mail.
            raise MailError(f"SMTP accepted delivery for {len(recipients) - len(refused)} recipient(s) "
                            f"and refused {len(refused)}. Do not resend to the entire list.")
    except smtplib.SMTPServerDisconnected:
        raise MailError("Connection lost during submission. Check delivery before resending.") from None
    except smtplib.SMTPException:
        raise
    except OSError:
        raise MailError("Connection lost during submission. Check delivery before resending.") from None


def timeout(_signal, _frame):
    raise TimeoutError


def run():
    if hasattr(signal, "SIGALRM"):
        signal.signal(signal.SIGALRM, timeout)
        signal.alarm(90)
    operation, = sys.argv[1:]
    if operation == "fetch":
        encoded = sys.stdin.buffer.read(MAX_MESSAGE + 1)
        if len(encoded) > MAX_MESSAGE:
            raise MailError("The mailbox request is too large.")
        folder = json.loads(encoded) if encoded else "INBOX"
        validity, count, skipped, messages = fetch(folder)
        stdout = sys.stdout.buffer
        stdout.write(struct.pack(">III", validity, count, skipped))
        for uid, message in messages:
            stdout.write(struct.pack(">II", uid, len(message)))
            stdout.write(message)
    elif operation == "send":
        encoded = sys.stdin.buffer.read(MAX_MESSAGE + 1)
        if len(encoded) > MAX_MESSAGE:
            raise MailError("The compose draft exceeds 8 MiB.")
        send(json.loads(encoded))
    else:
        raise MailError("Unknown mailbox operation.")


if __name__ == "__main__":
    try:
        run()
    except MailError as error:
        sys.exit(str(error))
    except ssl.SSLError:
        sys.exit("TLS verification or negotiation failed.")
    except TimeoutError:
        sys.exit("Mailbox connection timed out.")
    except smtplib.SMTPAuthenticationError:
        sys.exit("SMTP sign-in failed. Check the mailbox credentials.")
    except smtplib.SMTPRecipientsRefused:
        sys.exit("The SMTP server rejected the recipient.")
    except smtplib.SMTPNotSupportedError:
        sys.exit("The SMTP server does not support the requested security or authentication mode.")
    except (smtplib.SMTPException, imaplib.IMAP4.error):
        sys.exit("The mail server rejected the operation. Check its security mode and settings.")
    except OSError:
        sys.exit("Could not reach the configured mail server.")
    except Exception:
        # Server replies and parser exceptions can embed raw messages or credentials.
        sys.exit("Invalid mail data or mailbox response.")
