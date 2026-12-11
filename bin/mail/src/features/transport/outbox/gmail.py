"""Submit an existing outbox snapshot using Gmail's authenticated messages.send endpoint."""
import base64
from email import policy
from email.errors import HeaderParseError, NonASCIILocalPartDefect
from email.headerregistry import HeaderRegistry
from email.message import EmailMessage
from email.parser import HeaderParser
import http.client
import json
import os
import re
import signal
import ssl
import sys


HOST = "gmail.googleapis.com"
PATH = "/gmail/v1/users/me/messages/send"
MAX_REPLY = 64 * 1024


class InvalidSnapshot(ValueError):
    pass


def check(condition):
    if not condition:
        raise InvalidSnapshot


def mailboxes(header):
    # The email package flags internationalized local parts even with SMTPUTF8.
    check(all(isinstance(d, NonASCIILocalPartDefect) for d in header.defects))
    # The composer accepts mailbox lists. Also recognize the conventional empty
    # group on blind-only mail without passing named groups to a second parser.
    for group in header.groups:
        if group.display_name is not None:
            check(header.name.lower() in ("to", "cc", "bcc") and not group.addresses
                  and group.display_name.lower() == "undisclosed-recipients")
    check(all(a.username and a.domain and not re.search(r"[\x00-\x1f\x7f]", a.addr_spec + a.display_name)
              for a in header.addresses))
    return header.addresses


def mailbox_key(mailbox):
    return (mailbox.username, mailbox.domain.lower())


def envelope_mailbox(value):
    check(isinstance(value, str) and value and not re.search(r"[\x00-\x1f\x7f]", value))
    values = mailboxes(HeaderRegistry()("To", value))
    check(len(values) == 1 and value == values[0].addr_spec)
    return values[0]


def gmail_wire(request, user, account_from):
    wire = base64.b64decode(request["mime"], validate=True)
    split = wire.find(b"\r\n\r\n")
    check(split > 0)
    headers = wire[:split]
    check(not re.search(rb"(?<!\r)\n|\r(?!\n)|[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]", headers))
    # Disallow ambiguous field boundaries, including whitespace before the colon.
    for line in headers.split(b"\r\n"):
        check(line.startswith((b" ", b"\t")) or re.match(rb"^[!-9;-~]+:", line))
    parsed = HeaderParser(policy=policy.SMTPUTF8).parsestr(headers.decode("utf-8") + "\r\n\r\n")
    check(not parsed.defects)
    for field in parsed.keys():
        name = field.lower()
        check(not name.startswith(("resent-", "x-envelope-")) and name not in {
            "return-path", "apparently-to", "envelope-to", "delivered-to", "x-original-to",
        })
    for field in ("From", "Sender", "To", "Cc", "Bcc", "Message-ID"):
        check(len(parsed.get_all(field, [])) <= 1)
    mid = parsed.get("Message-ID")
    check(mid is not None and not mid.defects and str(mid) == request["message_id"])
    check(re.fullmatch(r"<[^\s<>@]+@[^\s<>@]+>", str(mid)))

    identity = mailbox_key(envelope_mailbox(user))
    check(isinstance(account_from, str) and not re.search(r"[\x00-\x1f\x7f]", account_from))
    account_addresses = mailboxes(HeaderRegistry()("From", account_from))
    check(len(account_addresses) == 1 and mailbox_key(account_addresses[0]) == identity)
    check(identity == mailbox_key(envelope_mailbox(request["sender"])))
    check("From" in parsed)
    for field in ("From", "Sender"):
        if field in parsed:
            authors = mailboxes(parsed[field])
            check(len(authors) == 1 and mailbox_key(authors[0]) == identity)

    supplied = request["recipients"]
    check(isinstance(supplied, list) and supplied)
    recipients = {}
    for value in supplied:
        address = envelope_mailbox(value)
        recipients.setdefault(mailbox_key(address), address)
    present = {
        mailbox_key(a) for field in ("To", "Cc", "Bcc") if field in parsed
        for a in mailboxes(parsed[field])
    }
    check(present <= recipients.keys())
    blind = [addr for key, addr in recipients.items() if key not in present]
    if blind:
        # Normal frozen SMTP MIME omits Bcc. Add it to the API request only. An
        # existing but incomplete Bcc block cannot safely be extended verbatim.
        check("Bcc" not in parsed)
        extra = EmailMessage(policy=policy.SMTPUTF8)
        extra["Bcc"] = blind
        wire = extra.as_bytes().split(b"\r\n\r\n", 1)[0] + b"\r\n" + wire
    return wire, list(dict.fromkeys(supplied))


def emit(event, **fields):
    print(json.dumps({"event": event, **fields}, separators=(",", ":")), flush=True)


def result(state, code, detail, **fields):
    emit("result", state=state, code=code, detail=detail, **fields)


def response_json(response):
    body = response.read(MAX_REPLY + 1)
    length = response.getheader("Content-Length")
    check(len(body) <= MAX_REPLY and (length is None or len(body) == int(length)))
    return json.loads(body)


def forbidden_reason(response):
    # The HTTP refusal already arrived. An unreadable body only removes the
    # optional explanation; neither server text nor metadata goes to the UI.
    try:
        document = response_json(response)
    except (OSError, http.client.HTTPException, ValueError, RecursionError):
        return None
    error = document.get("error") if isinstance(document, dict) else None
    if not isinstance(error, dict):
        return None
    details = error.get("details")
    if isinstance(details, list):
        for item in details:
            if (isinstance(item, dict) and item.get("@type") == "type.googleapis.com/google.rpc.ErrorInfo"
                    and item.get("reason") == "SERVICE_DISABLED"):
                metadata = item.get("metadata", {})
                if isinstance(metadata, dict) and metadata.get("service", HOST) == HOST:
                    return "disabled"
    errors = error.get("errors")
    if isinstance(errors, list) and any(
            isinstance(item, dict) and item.get("reason") in ("rateLimitExceeded", "userRateLimitExceeded")
            for item in errors):
        return "limited"
    return None


def refusal(response):
    code = response.status
    reason = forbidden_reason(response) if code == 403 else None
    if code == 429 or reason == "limited":
        return "deferred", f"Gmail rate limit (HTTP {code}). Manually retry this same outbox item later."
    if code == 401:
        return "rejected", "Google rejected authorization (HTTP 401). Sign in to Google again in Accounts."
    if reason == "disabled":
        return "rejected", ("Gmail API is disabled (HTTP 403). Ask the administrator of the desktop app's "
                            "Google Cloud project to enable the Gmail API.")
    if code == 403:
        return "rejected", ("Gmail refused permission (HTTP 403). Check the app's Gmail sending permission "
                            "and your organization's app access policy.")
    return "rejected", f"Gmail refused the submission (HTTP {code})"


def submit(request):
    token = os.environ.get("GDS_MAIL_SMTP_PASSWORD", "")
    if (os.environ.get("GDS_MAIL_SMTP_AUTH") != "xoauth2"
            or not token or not re.fullmatch(r"[!-~]+", token)):
        result("rejected", 401, "Gmail OAuth credentials are unavailable. Sign in to Google again in Accounts.")
        return
    try:
        wire, recipients = gmail_wire(request, os.environ.get("GDS_MAIL_SMTP_USER"),
                                     os.environ.get("GDS_MAIL_FROM"))
        payload = json.dumps({"raw": base64.urlsafe_b64encode(wire).decode("ascii")}).encode("ascii")
    except (ValueError, TypeError, KeyError, IndexError, HeaderParseError, RecursionError):
        result("rejected", 0, "The frozen message does not match the Gmail account or recipient envelope")
        return

    connection = None
    crossed = False
    try:
        # The shared network prelude configures socket routing, CA roots and
        # HTTPS proxy tunnelling. http.client never follows HTTP redirects.
        connection = http.client.HTTPSConnection(HOST, timeout=20, context=ssl.create_default_context())
        connection.connect()
        connection.auto_open = False
        emit("envelope", will_send=True, recipients=[
            dict(address=a, state="ready", code=0) for a in recipients
        ])
        if sys.stdin.buffer.readline() != b"continue\n":
            return
        crossed = True
        connection.request("POST", PATH, body=payload, headers={
            "Authorization": "Bearer " + token, "Content-Type": "application/json", "Accept": "application/json",
        })
        response = connection.getresponse()
        code = response.status
        if 400 <= code < 500 and code != 408:
            state, detail = refusal(response)
            result(state, code, detail)
            return
        if code != 200:
            result("unknown", code, "Gmail did not confirm submission; check the sent mailbox")
            return
        message = response_json(response)
        check(isinstance(message, dict) and "error" not in message)
        identifier = message.get("id")
        check(isinstance(identifier, str) and re.fullmatch(r"[A-Za-z0-9_-]{1,128}", identifier))
        result("accepted", code, "Gmail accepted the submission", gmail_id=identifier)
    except (OSError, http.client.HTTPException, ValueError, RecursionError):
        if crossed:
            result("unknown", 0, "Gmail submission confirmation missing; check the sent mailbox")
        else:
            result("postponed", 0, "Could not connect to Gmail before submission")
    finally:
        if connection is not None:
            connection.close()


def deadline(_signum, _frame):
    raise TimeoutError


if __name__ == "__main__":
    try:
        if sys.argv[1:] != ["gmail-submit"]:
            sys.exit("Invalid Gmail outbox operation")
        signal.signal(signal.SIGALRM, deadline)
        signal.alarm(90)
        submit(json.loads(sys.stdin.buffer.readline()))
    except Exception:
        # The parent retains its durable boundary if the worker terminates.
        sys.exit("Gmail outbox worker stopped")
