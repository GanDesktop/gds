"""One IMAP read or SMTP submission. stdout is a binary pipe to the Rust UI."""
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


def fetch():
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
        count = int(checked(client.select("INBOX", readonly=True))[0])
        if count == 0:
            return 0, []
        first = max(1, count - WINDOW + 1)
        metadata = checked(client.fetch(f"{first}:{count}", "(UID RFC822.SIZE)"))
        sizes = {}
        for row in metadata:
            if isinstance(row, bytes):
                uid = re.search(rb"\bUID (\d+)", row, re.I)
                size = re.search(rb"\bRFC822\.SIZE (\d+)", row, re.I)
                if uid and size:
                    sizes[int(uid[1])] = int(size[1])
        messages = []
        total = 0
        for uid in sorted(sizes, reverse=True)[:WINDOW]:
            size = sizes[uid]
            if 0 < size <= min(MAX_MESSAGE, MAX_BATCH - total):
                parts = checked(client.uid("FETCH", str(uid), "(BODY.PEEK[])"))
                body = next((part[1] for part in parts if isinstance(part, tuple)
                             and isinstance(part[1], bytes)), None)
                # Some servers count LF bytes internally but return canonical CRLF over IMAP.
                if body and len(body) <= min(MAX_MESSAGE, MAX_BATCH - total):
                    messages.append(body)
                    total += len(body)
        return min(count, WINDOW) - len(messages), messages


def address(value, name):
    if not value or any(ord(char) < 32 or ord(char) == 127 for char in value):
        raise MailError(f"Enter a valid {name} address.")
    try:
        parsed = HeaderRegistry()("To", value)
        if parsed.defects or len(parsed.addresses) != 1 or any(g.display_name for g in parsed.groups):
            raise ValueError
        mailbox = parsed.addresses[0]
        if not mailbox.username or not mailbox.domain:
            raise ValueError
    except (ValueError, IndexError):
        raise MailError(f"Enter a single {name} address including its domain.") from None
    return mailbox


def compose(draft, sender):
    recipient = address(draft["to"], "recipient")
    sender = address(sender, "sender")
    subject, plain, alternative = draft["subject"], draft["plain"], draft["html"]
    if any(ord(char) < 32 or ord(char) == 127 for char in subject):
        raise MailError("The subject must fit on one line.")
    if not plain.strip():
        raise MailError("Enter a plain-text message body.")
    if alternative is None:
        alternative = "<p>" + "<br>\n".join(html.escape(plain).splitlines()) + "</p>"
    msg = EmailMessage(policy=SMTP)
    msg["From"], msg["To"], msg["Subject"] = sender, recipient, subject
    msg["Date"] = formatdate(localtime=True)
    msg["Message-ID"] = make_msgid(domain=sender.domain)
    msg.set_content(plain)
    msg.add_alternative(alternative, subtype="html")
    return msg


def send(draft):
    host, port, mode, user, password = settings("SMTP")
    msg = compose(draft, os.environ.get("GDS_MAIL_FROM", user))
    if mode == "tls":
        smtp = smtplib.SMTP_SSL(host, port, timeout=TIMEOUT, context=ssl.create_default_context())
    else:
        smtp = smtplib.SMTP(host, port, timeout=TIMEOUT)
    try:
        if mode == "starttls":
            smtp.starttls(context=ssl.create_default_context())
        smtp.login(user, password)
        try:
            smtp.send_message(msg)
        except smtplib.SMTPServerDisconnected:
            raise MailError("Connection lost during submission. Check delivery before resending.") from None
        except smtplib.SMTPException:
            raise
        except OSError:
            raise MailError("Connection lost during submission. Check delivery before resending.") from None
    finally:
        # A missing QUIT response cannot reverse a successful SMTP DATA acknowledgement.
        with contextlib.suppress(smtplib.SMTPException, OSError):
            smtp.quit()
        smtp.close()


def timeout(_signal, _frame):
    raise TimeoutError


def run():
    if hasattr(signal, "SIGALRM"):
        signal.signal(signal.SIGALRM, timeout)
        signal.alarm(90)
    operation, = sys.argv[1:]
    if operation == "fetch":
        skipped, messages = fetch()
        stdout = sys.stdout.buffer
        stdout.write(struct.pack(">I", skipped))
        for message in messages:
            stdout.write(struct.pack(">I", len(message)))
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
