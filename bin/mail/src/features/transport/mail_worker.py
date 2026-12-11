"""One IMAP read or SMTP submission. stdout is a binary pipe to the Rust UI."""
import base64
import contextlib
import html
import imaplib
import mimetypes
import ipaddress
import json
import os
import re
import signal
import smtplib
import socket
import ssl
import struct
import sys
from urllib.parse import urlsplit
from email.errors import HeaderParseError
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


class QuotaFailure(MailError):
    pass


class AuthenticationFailure(MailError):
    pass


def canonical_message_id(value):
    """Return the case-preserving RFC identifier without surrounding comments or whitespace."""
    if not isinstance(value, str) or not value:
        return None
    try:
        field = SMTP.header_fetch_parse("Message-ID", value)
        if field.defects:
            return None
        identifier = str(field).strip()
        if identifier.startswith("<") and identifier.endswith(">"):
            return identifier
        # Parse outer comments structurally so angle brackets inside them cannot match.
        address = SMTP.header_factory("To", identifier)
        if address.defects or len(address.addresses) != 1:
            return None
        return "<" + address.addresses[0].addr_spec + ">"
    except (HeaderParseError, ValueError, IndexError, UnboundLocalError, RecursionError):
        # The stdlib also raises on some malformed headers, e.g. "<local@[ ]>".
        return None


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
        raise AuthenticationFailure(f"Set the {protocol} mailbox username and password.")
    if any(char in user + password for char in "\r\n\x00\x01"):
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
        if any(isinstance(value,bytes) and value.upper().startswith(b"[OVERQUOTA]") for value in data or []):
            raise QuotaFailure("The server quota was exceeded.")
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


def fetch_section(parts, requested_uid, section):
    # The UID can appear before the literal or in the same FETCH response's
    # trailing attributes. Ignore unsolicited flag updates for other messages.
    for index, part in enumerate(parts):
        if not isinstance(part, tuple):
            continue
        prefix, payload = part
        if not re.search(rb"\b" + section + rb"(?:<0>)?\s*\{\d+\}$", prefix, re.I):
            continue
        suffix = parts[index + 1] if index + 1 < len(parts) else None
        attributes = prefix
        if isinstance(suffix, bytes) and not re.match(rb"^\d+\s+\(", suffix):
            attributes += b" " + suffix
        uid = re.search(rb"\bUID\s+(\d+)", attributes, re.I)
        if uid and uid_number(uid[1]) == requested_uid:
            return payload, attributes
    return None


def fetch_literal(parts, requested_uid, section=rb"BODY\[\]"):
    found = fetch_section(parts, requested_uid, section)
    return found[0] if found is not None else None


def identify_client(client):
    """RFC 2971. NetEase's IMAP guidance sends ID after successful authentication."""
    try:
        # IMAP capabilities may change across STARTTLS or authentication. A tagged
        # [CAPABILITY ...] on LOGIN/AUTHENTICATE saves one server round trip.
        _, capabilities = client.response("CAPABILITY")
        if not capabilities or capabilities == [None]:
            status, capabilities = client.capability()
            if status != "OK":
                return
        advertised = {token for row in capabilities if isinstance(row, bytes) for token in row.upper().split()}
        client.gmail_extensions = b"X-GM-EXT-1" in advertised
        if b"ID" not in advertised:
            return
        fields = '"name" "GDS Mail"'
        version = os.environ.get("GDS_MAIL_BUILD_VERSION", "")
        if re.fullmatch(r"[0-9A-Za-z.+-]{1,128}", version):
            fields += f' "version" "{version}"'
        # xatom returns tagged NO and raises IMAP4.error on tagged BAD.
        client.xatom("ID", "(" + fields + ")")
        client.response("ID")
    except imaplib.IMAP4.abort:
        raise
    except imaplib.IMAP4.error:
        # A server can refuse this optional command and still serve the mailbox.
        pass


@contextlib.contextmanager
def mailbox_connection():
    host, port, mode, user, password = settings("IMAP")
    if mode == "tls":
        client = Imaps(host, port, ssl_context=ssl.create_default_context(), timeout=TIMEOUT)
    else:
        client = Imap(host, port, timeout=TIMEOUT)
    if mode == "starttls":
        try:
            if "STARTTLS" not in client.capabilities:
                raise MailError("The IMAP server does not support STARTTLS.")
            client.starttls(ssl.create_default_context())
        except Exception:
            # The IMAP context manager sends LOGOUT on exit. A rejected TLS handshake
            # leaves no usable IMAP stream; preserve its cause for the user.
            with contextlib.suppress(OSError):
                client.shutdown()
            raise
    with client:
        quoted_user = '"' + user.replace("\\", "\\\\").replace('"', '\\"') + '"'
        try:
            if os.environ.get("GDS_MAIL_IMAP_AUTH") == "xoauth2":
                credentials = iter([f"user={user}\x01auth=Bearer {password}\x01\x01".encode("utf-8")])
                client.authenticate("XOAUTH2", lambda challenge: next(credentials, b"") if not challenge else b"")
            else:
                client.login(quoted_user, password)
        except imaplib.IMAP4.abort:
            raise
        except imaplib.IMAP4.error:
            raise AuthenticationFailure("IMAP sign-in failed. Check the mailbox credentials.") from None
        identify_client(client)
        yield client


def wire_name(token):
    def decode(match):
        value = match[1].replace(",", "/").encode("ascii")
        return base64.b64decode(value + b"=" * (-len(value) % 4), validate=True).decode("utf-16-be") if value else "&"
    return re.sub(r"&([A-Za-z0-9+,]*)-", decode, token.decode("ascii"))


def label_mailbox(client, folder):
    """Read the write policy (RFC 9051 §§6.3.2, 7.1). EXAMINE alone can hide writability."""

    capabilities = set(checked(client.capability())[0].upper().split())
    writable = True
    try:
        count = int(checked(client.select(quoted_folder(folder), readonly=False))[0])
    except imaplib.IMAP4.readonly:
        writable = False
        count = int(checked(client.select(quoted_folder(folder), readonly=True))[0])
    epoch = uid_number(client.response("UIDVALIDITY")[1][0])
    permanent = client.response("PERMANENTFLAGS")[1][0]
    if permanent is None:
        # RFC 3501 SELECT: absent PERMANENTFLAGS implies the announced FLAGS.
        permanent = client.response("FLAGS")[1][0] or b"()"
    permanent = permanent.strip().removeprefix(b"(").removesuffix(b")").decode("ascii").split()
    return epoch, count, dict(gmail=b"X-GM-EXT-1" in capabilities, writable=writable, permanent=permanent)


def gmail_attributes(rows):
    """Parse Google's X-GM-MSGID and X-GM-LABELS, including quoted and literal astrings.
    https://developers.google.com/workspace/gmail/imap/imap-extensions
    """
    result = {}
    prefix = b""
    for row in rows:
        if isinstance(row, tuple):
            head, literal = row
            head = re.sub(rb"\{[0-9]+\}$", b"", head)
            prefix += head + b'"' + literal.replace(b"\\", b"\\\\").replace(b'"', b'\\"') + b'"'
            continue
        if not isinstance(row, bytes):
            continue
        response, prefix = prefix + row, b""
        tokens = re.findall(rb'"(?:\\.|[^"\\])*"|[()]|[^\s()"]+', response)
        if len(tokens) < 4 or tokens[1] != b"(" or tokens[-1] != b")":
            continue
        i = 2
        fields = {}
        while i + 1 < len(tokens):
            key, value = tokens[i].upper(), tokens[i + 1]
            i += 2
            if value == b"(":
                end = tokens.index(b")", i)
                value = tokens[i:end]
                i = end + 1
            fields[key] = value
        if not {b"UID", b"X-GM-MSGID", b"X-GM-LABELS"} <= fields.keys():
            continue # unsolicited flags from another session
        uid = uid_number(fields[b"UID"])
        ident = fields[b"X-GM-MSGID"]
        if not ident.isdigit() or not 0 < int(ident) < (1 << 64):
            raise MailError("Invalid Gmail message ID.")
        values = fields[b"X-GM-LABELS"]
        if not isinstance(values, list):
            raise MailError("Invalid Gmail label list.")
        labels = [wire_name(re.sub(rb'\\(.)', rb'\1', t[1:-1]) if t.startswith(b'"') else t) for t in values]
        result[uid] = dict(msgid=ident.decode("ascii"), labels=labels)
    if prefix:
        raise MailError("Incomplete Gmail label response.")
    return result


def gmail_metadata(client, uids):
    result = {}
    for start in range(0, len(uids), 200):
        chunk = uids[start:start+200]
        rows = checked(client.uid("FETCH", ",".join(map(str,chunk)), "(UID X-GM-MSGID X-GM-LABELS)"))
        result.update({uid:value for uid,value in gmail_attributes(rows).items() if uid in chunk})
    return result


def list_entries(rows):
    names = {}
    pattern = rb'^\(([^)]*)\)\s+(NIL|"(?:[^"\\]|\\.)*")\s+(.+)$'
    def unquote(token):
        return re.sub(rb'\\(.)', rb'\1', token[1:-1]) if token.startswith(b'"') else token
    for entry in rows:
        if entry is None:
            continue
        prefix, literal = entry if isinstance(entry, tuple) else (entry, None)
        if not prefix and literal is None:
            continue
        match = re.fullmatch(pattern, prefix)
        if not match:
            raise MailError("Invalid IMAP LIST response.")
        wire = literal if literal is not None else unquote(match[3])
        name = wire_name(wire)
        if name.upper() == "INBOX":
            name = "INBOX"
        flags = match[1].decode("ascii").split()
        names[name] = dict(name=name, delimiter=None if match[2] == b"NIL" else unquote(match[2]).decode("ascii"),
                           selectable=not {"\\noselect", "\\nonexistent"}.intersection(flag.lower() for flag in flags), flags=flags)
    return names


def folder_catalog(client):
    names = list_entries(checked(client.list('""', '"*"')))
    subscribed = list_entries(checked(client.lsub('""', '"*"')))
    all_mail = [folder for folder in names.values()
                if folder["selectable"] and any(flag.lower() == r"\all" for flag in folder["flags"])]
    if len(all_mail) == 1 and b"X-GM-EXT-1" in checked(client.capability())[0].upper().split():
        all_mail[0]["gmail_all_mail"] = True
    for name, folder in names.items():
        folder["subscribed"] = name in subscribed
    return sorted(names.values(), key=lambda item: (item["name"] != "INBOX", item["name"]))


def set_subscription(client, request):
    name = request["folder"]
    desired = request["subscribed"]
    current = list_entries(checked(client.list('""', '"*"')))
    if name not in current or not isinstance(desired, bool):
        raise MailError("The requested mailbox is not listed on this server.")
    command = client.subscribe if desired else client.unsubscribe
    checked(command(quoted_folder(name)))
    return folder_catalog(client)


def select_mailbox(client, folder):
    count = int(checked(client.select(quoted_folder(folder), readonly=True))[0])
    return uid_number(client.response("UIDVALIDITY")[1][0]), count


def uid_list(client, *criteria):
    rows = checked(client.uid("SEARCH", None, *criteria))
    return [uid_number(piece) for piece in (rows[0] or b"").split()]


def cached_flags(client, uids):
    result = {}
    for start in range(0, len(uids), 300):
        chunk = uids[start:start + 300]
        rows = checked(client.uid("FETCH", ",".join(map(str, chunk)), "(UID FLAGS)"))
        for row in rows:
            if isinstance(row, bytes) and (m := re.search(rb"\bUID (\d+)", row, re.I)):
                uid = uid_number(m[1])
                if uid in chunk and (flags := re.search(rb"\bFLAGS \(([^)]*)\)", row, re.I)):
                    result[uid] = flags[1].decode("ascii").split()
                elif uid in chunk:
                    raise MailError("Missing IMAP flags for a cached message.")
    return result


def sequence_before(client, count, before):
    # Find the last sequence position with UID < before. A numeric UID gap can
    # represent an expunge; it must not turn into a range of guessed identities.
    lo, hi = 0, count + 1
    while hi - lo > 1:
        mid = (lo + hi) // 2
        found = uid_list(client, str(mid))
        if found and found[0] < before:
            lo = mid
        else:
            hi = mid
    return lo


def sequence_window(client, first, last):
    if first > last:
        return []
    uids = sorted(uid_list(client, f"{first}:{last}"), reverse=True)
    if not uids:
        raise MailError("Mailbox changed while locating messages. Refresh the folder.")
    return uids


def header_page(client, request):
    epoch, count, label_policy = label_mailbox(client, request["folder"])
    same_epoch = request.get("epoch") == epoch
    known = request.get("known", []) if same_epoch else []
    before = request.get("before") if same_epoch or request.get("epoch") is None else None
    after = request.get("after") if same_epoch else None
    high = request.get("high") if same_epoch else None
    flags = cached_flags(client, known) if count else {}
    checkpoint = catch_up = None
    skip_headers = set()
    if after is not None:
        # Reconnect with more than one window of arrivals. Each worker extracts
        # only a bounded page, with the enclosing SQLite commit saving its cursor.
        target = request["target"]
        first = sequence_before(client, count, after + 1) + 1
        end = min(count, first + WINDOW - 1)
        found = sequence_window(client, first, end)
        if found and max(found) <= after:
            raise MailError("Mailbox changed while locating new messages. Refresh the folder.")
        uids = [uid for uid in found if after < uid <= target]
        # EXPUNGE can renumber positions between SEARCH commands. Verify any
        # apparent gap at the boundary by stable UID before advancing past it.
        gap_end = min(target, min(found, default=target + 1) - 1)
        if after < gap_end and uid_list(client, "UID", f"{after + 1}:{gap_end}"):
            raise MailError("Mailbox changed while locating new messages. Refresh the folder.")
        if end == count or not uids or max(found) >= target:
            last = max(found, default=after)
            if found and last < target and uid_list(client, "UID", f"{last + 1}:{target}"):
                raise MailError("Mailbox changed while locating new messages. Refresh the folder.")
            checkpoint = target
        else:
            checkpoint, catch_up = max(uids), target
        older = True  # The new-arrival scan makes no claim about the first historical UID.
        skip_headers = set(request["skip"])
    else:
        end = sequence_before(client, count, before) if before is not None else count
        uids = sequence_window(client, max(1, end - WINDOW + 1), end)
        if before is not None:
            uids = [uid for uid in uids if uid < before]
        else:
            newest = max(uids, default=0)
            if high is None or count <= WINDOW or not uids or min(uids) <= high + 1:
                checkpoint = max(high or 0, newest)
            else:
                checkpoint, catch_up = high, newest
        older = end > WINDOW
    policy_scan = request.get("download", False)
    prefetch = policy_scan or (request.get("prefetch", True) and before is None and after is None)
    through = request.get("through",0) if same_epoch else 0
    eligible = {uid for uid in uids if uid > through}
    if policy_scan and request.get("days") and eligible:
        import datetime
        today = datetime.datetime.now(datetime.timezone.utc).date()
        cutoff = today - datetime.timedelta(days=request["days"] - 1)
        # IMAP SINCE evaluates the server's INTERNALDATE, independent of sender headers.
        english_month = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split()[cutoff.month - 1]
        date = f"{cutoff.day:02d}-{english_month}-{cutoff.year:04d}"
        eligible = set(uid_list(client, "UID", ",".join(map(str,eligible)), "SINCE", date))
    blocked = []
    deferred = False
    headers = []
    bodies = []
    remaining = MAX_BATCH
    have_body = set(request.get("bodies", [])) if same_epoch else set()
    for uid in uids:
        if policy_scan and uid not in eligible:
            continue
        if uid in skip_headers or (uid in flags and (not prefetch or uid in have_body)):
            continue
        query = "(UID FLAGS RFC822.SIZE BODY.PEEK[HEADER.FIELDS (DATE FROM TO CC SUBJECT REPLY-TO MESSAGE-ID REFERENCES IN-REPLY-TO CONTENT-TYPE CONTENT-DISPOSITION)])"
        parts = checked(client.uid("FETCH", str(uid), query))
        for index, part in enumerate(parts):
            if not isinstance(part, tuple) or b"BODY[HEADER.FIELDS" not in part[0].upper():
                continue
            attributes, literal = part
            suffix = parts[index + 1] if index + 1 < len(parts) else None
            if isinstance(suffix, bytes) and not re.match(rb"^\d+\s+\(", suffix):
                attributes += b" " + suffix
            identity = re.search(rb"\bUID (\d+)", attributes, re.I)
            size = re.search(rb"\bRFC822\.SIZE (\d+)", attributes, re.I)
            fl = re.search(rb"\bFLAGS \(([^)]*)\)", attributes, re.I)
            if not identity or uid_number(identity[1]) != uid or not size or not fl:
                raise MailError("Invalid IMAP header identity or attributes.")
            size = int(size[1])
            headers.append(dict(uid=uid, header=base64.b64encode(literal).decode("ascii"), size=size,
                                flags=fl[1].decode("ascii").split()))
            if policy_scan and uid in eligible and uid not in have_body:
                if size > MAX_MESSAGE or size <= 0:
                    blocked.append(uid)
                elif size > remaining:
                    deferred = True
            if prefetch and uid in eligible and uid not in have_body and 0 < size <= min(remaining, MAX_MESSAGE):
                raw = fetch_literal(checked(client.uid("FETCH", str(uid), "(UID BODY.PEEK[])")), uid)
                if raw and len(raw) <= min(remaining, MAX_MESSAGE):
                    bodies.append(dict(uid=uid, raw=base64.b64encode(raw).decode("ascii")))
                    remaining -= len(raw)
            break
        else:
            # A server may expunge the UID between SEARCH and FETCH. Only advance
            # past an omitted header once the UID is confirmed to have disappeared.
            if uid in uid_list(client, "UID", str(uid)):
                raise MailError("Missing headers for an existing IMAP message. Refresh the folder.")
    gmail = gmail_metadata(client, sorted(set(flags) | {h["uid"] for h in headers})) if label_policy["gmail"] else {}
    return dict(epoch=epoch, count=count, label_policy=label_policy, gmail=gmail, older=older, page_uids=uids, flags=flags,
                checkpoint=checkpoint, catch_up=catch_up, blocked=blocked, deferred=deferred,
                deleted=sorted(set(known) - set(flags)), headers=headers, bodies=bodies)


def message_size(client, request):
    epoch, _ = select_mailbox(client, request["folder"])
    if epoch != request["epoch"]:
        raise MailError("Mailbox UIDVALIDITY changed. Refresh the mailbox.")
    uid = uid_number(str(request["uid"]))
    metadata = checked(client.uid("FETCH", str(uid), "(UID RFC822.SIZE)"))
    size = next((int(match[1]) for row in metadata if isinstance(row, bytes)
                 and (identity := re.search(rb"\bUID (\d+)", row, re.I)) and uid_number(identity[1]) == uid
                 and (match := re.search(rb"\bRFC822\.SIZE (\d+)", row, re.I))), None)
    if size is None:
        raise MailError("The message is no longer on the server.")
    return uid, size


def fetch_one(client, request):
    uid, size = message_size(client, request)
    if not 0 < size <= MAX_MESSAGE:
        raise MailError("This message exceeds the 8 MiB download limit.")
    raw = fetch_literal(checked(client.uid("FETCH", str(uid), "(UID BODY.PEEK[])")), uid)
    if not raw or len(raw) > MAX_MESSAGE:
        raise MailError("The original message is unavailable.")
    return raw


def fetch(folder):
    with mailbox_connection() as client:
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


def plain_alternative(text):
    # PRE preserves spaces, tabs and blank lines even in email clients that strip CSS;
    # SPAN before the text prevents the HTML parser consuming a leading newline.
    parts = ['<pre style="white-space:pre-wrap;overflow-wrap:anywhere;font:inherit"><span>']
    end = 0
    for match in re.finditer(r"""https?://[^\s<>"'，。！？；、（）《》「」]+""", text, re.I):
        candidate = match[0].rstrip(".,!?;:")
        closing = len(candidate) - len(candidate.rstrip(")"))
        surplus = min(closing, candidate.count(")") - candidate.count("("))
        if surplus > 0:
            candidate = candidate[:-surplus]
        try:
            host = urlsplit(candidate).hostname
        except ValueError:
            host = None
        if not host:
            continue
        parts.append(html.escape(text[end:match.start()]))
        safe = html.escape(candidate, quote=True)
        parts.append(f'<a href="{safe}">{safe}</a>')
        end = match.start() + len(candidate)
    parts.extend([html.escape(text[end:]), "</span></pre>"])
    return "".join(parts)


def one_address(value, name):
    choices = addresses(value, name)
    if len(choices) != 1:
        raise MailError(f"Enter one {name} address including its domain.")
    return choices[0]


def compose(draft, sender):
    to = addresses(draft.get("to", ""), "To")
    cc = addresses(draft.get("cc", ""), "Cc")
    bcc = addresses(draft.get("bcc", ""), "Bcc")
    # Keep display names in visible headers, and send addr-specs to the SMTP envelope.
    envelope = list(dict.fromkeys(mailbox.addr_spec for mailbox in (*to, *cc, *bcc)))
    if not envelope:
        raise MailError("Enter at least one recipient in To, Cc or Bcc.")
    identity = draft.get("identity") or {}
    sender = one_address(identity.get("from", sender), "sender")
    return_path = one_address(identity["envelope"], "envelope sender") if identity.get("envelope") else sender
    reply_to = one_address(identity["reply_to"], "Reply-To") if identity.get("reply_to") else None
    subject, plain, alternative = draft["subject"], draft["plain"], draft["html"]
    if any(ord(char) < 32 or ord(char) == 127 for char in subject):
        raise MailError("The subject must fit on one line.")
    if not plain.strip() and not draft.get("attachments"):
        raise MailError("Enter a plain-text message body.")
    # The email package folds Unicode line separators when encoding text/plain.
    # Normalize both parts together so they retain identical logical lines.
    plain = re.sub(r"\r\n|[\r\v\f\x1c-\x1e\x85\u2028\u2029]", "\n", plain)
    signature = identity.get("signature", "")
    if signature:
        signed = "-- \n" + signature
        plain += ("\n\n" if plain else "") + signed
        if alternative is not None:
            footer = plain_alternative("\n" + signed)
            closing = re.search(r"</body\s*>", alternative, re.I)
            pos = closing.start() if closing else len(alternative)
            alternative = alternative[:pos] + footer + alternative[pos:]
    if alternative is None:
        alternative = plain_alternative(plain)
    msg = EmailMessage(policy=SMTP)
    msg["From"], msg["Subject"] = sender, subject
    if reply_to:
        msg["Reply-To"] = reply_to
    if to:
        msg["To"] = to
    if cc:
        msg["Cc"] = cc
    msg["Date"] = formatdate(localtime=True)
    msg["Message-ID"] = make_msgid(domain=sender.domain)
    thread = draft.get("thread", {})
    parent, references = thread.get("in_reply_to"), thread.get("references", [])
    ids = ([parent] if parent else []) + references
    if any(not isinstance(mid, str) or not re.fullmatch(r"<[^<>@\s]+@[^<>@\s]+>", mid) for mid in ids):
        raise MailError("Invalid reply message identifier.")
    if parent:
        msg["In-Reply-To"] = parent
    if references:
        msg["References"] = " ".join(references)
    msg.set_content(plain)
    msg.add_alternative(alternative, subtype="html")
    html_part = msg.get_payload()[-1]
    inline_ids = set()
    for snapshot in draft.get("attachments", []):
        name = snapshot["name"]
        if not name or any(ord(c) < 32 or ord(c) == 127 for c in name):
            raise MailError("Invalid attachment filename.")
        payload = base64.b64decode(snapshot["content"], validate=True)
        mime = snapshot.get("mime") or mimetypes.guess_type(name)[0] or "application/octet-stream"
        if not re.fullmatch(r"[a-zA-Z0-9!#$&^_.+~-]+/[a-zA-Z0-9!#$&^_.+~-]+", mime):
            mime = "application/octet-stream"
        main, sub = mime.split("/", 1)
        content_id = snapshot.get("cid")
        if content_id is not None:
            if (not isinstance(content_id, str) or not re.fullmatch(r"[a-f0-9-]{36}@inline\.gds-mail\.local", content_id)
                    or mime not in {"image/png", "image/jpeg", "image/gif", "image/webp"}
                    or content_id in inline_ids or f'src="cid:{content_id}"' not in alternative):
                raise MailError("Invalid inline image reference.")
            inline_ids.add(content_id)
            html_part.add_related(payload, maintype=main, subtype=sub, cid=f"<{content_id}>",
                                  disposition="inline", filename=name)
            html_part.set_param("type", "text/html")
        elif (main, sub) == ("message", "rfc822"):
            # RFC 2046 permits 7bit encapsulation. RFC 6532 message/global also
            # permits Base64, preserving an arbitrary saved EML including its line endings.
            lines = payload.split(b"\r\n")
            canonical = all(line.isascii() and len(line) <= 998
                            and not any(c in line for c in (b"\x00", b"\r", b"\n")) for line in lines)
            msg.add_attachment(payload, maintype="message", subtype="rfc822" if canonical else "global",
                               cte="7bit" if canonical else "base64", filename=name)
        else:
            msg.add_attachment(payload, maintype=main, subtype=sub, filename=name)
    return msg, return_path.addr_spec, envelope


def smtp_auth_failure(error):
    """Classify an AUTH reply without disclosing any server-supplied text."""
    if 400 <= error.smtp_code < 500:
        return 1, "The SMTP server temporarily could not authenticate this session. Try again later."
    if error.smtp_code == 535 and re.search(
        rb"\b(?:smtpclientauthentication|smtp auth) is disabled\b", error.smtp_error, re.I
    ):
        return 82, ("The server reports that SMTP AUTH is disabled. For a Microsoft 365 work mailbox, ask your "
                    "administrator to check the organization's SMTP AUTH policy and Authenticated SMTP "
                    "under Users > Active users > Mail > Manage email apps. For other mailboxes, "
                    "contact the provider. Retry sending from the outbox after submission is available.")
    if os.environ.get("GDS_MAIL_SMTP_AUTH") == "xoauth2":
        return 76, "SMTP OAuth sign-in failed. Check submission permissions or sign in again."
    return 76, "SMTP sign-in failed. Check the mailbox credentials."


def smtp_login(smtp, user, secret):
    if os.environ.get("GDS_MAIL_SMTP_AUTH") != "xoauth2":
        smtp.login(user, secret)
        return
    smtp.ehlo_or_helo_if_needed()
    if "XOAUTH2" not in smtp.esmtp_features.get("auth", "").upper().split():
        raise AuthenticationFailure("SMTP AUTH XOAUTH2 is unavailable. Check submission permissions and the provider's SMTP AUTH policy.")
    auth = f"user={user}\x01auth=Bearer {secret}\x01\x01".encode("utf-8")
    code, response = smtp.docmd("AUTH", "XOAUTH2 " + base64.b64encode(auth).decode("ascii"))
    if code == 334:
        code, response = smtp.docmd("")
    if code != 235:
        raise smtplib.SMTPAuthenticationError(code, response)


@contextlib.contextmanager
def authenticated_smtp():
    host, port, mode, user, password = settings("SMTP")
    if mode == "tls":
        smtp = smtplib.SMTP_SSL(host, port, timeout=TIMEOUT, context=ssl.create_default_context())
    else:
        smtp = smtplib.SMTP(host, port, timeout=TIMEOUT)
    try:
        if mode == "starttls":
            smtp.starttls(context=ssl.create_default_context())
        smtp_login(smtp, user, password)
        yield smtp
    finally:
        # A missing QUIT response cannot reverse a successful SMTP DATA acknowledgement.
        with contextlib.suppress(smtplib.SMTPException, OSError):
            smtp.quit()
        smtp.close()


def tls_failure(error):
    if isinstance(error, (ssl.SSLEOFError, ssl.SSLZeroReturnError)):
        return 75, "The mail server closed the TLS connection."
    if isinstance(error, ssl.SSLCertVerificationError):
        return 77, "TLS certificate verification failed. Check the hostname and certificate chain."
    return 77, "TLS negotiation failed. Check the port and security mode."


def send(draft):
    _, _, _, user, _ = settings("SMTP")
    msg, sender, recipients = compose(draft, os.environ.get("GDS_MAIL_FROM", user))
    with authenticated_smtp() as smtp:
        submit(smtp, msg, sender, recipients)


def submit(smtp, msg, sender, recipients):
    try:
        refused = smtp.send_message(msg, from_addr=sender, to_addrs=recipients)
        if refused:
            # DATA was accepted for the remaining recipients. Blind retry duplicates mail.
            raise MailError(f"SMTP accepted delivery for {len(recipients) - len(refused)} recipient(s) "
                            f"and refused {len(refused)}. Do not resend to the entire list.")
    except smtplib.SMTPResponseException as error:
        if error.smtp_code == 552:
            raise MailError("The SMTP server rejected the message because of a size or storage limit (552).") from None
        raise MailError(f"The SMTP server rejected the message ({error.smtp_code}).") from None
    except smtplib.SMTPServerDisconnected:
        raise MailError("Connection lost during submission. Check delivery before resending.") from None
    except smtplib.SMTPException:
        raise
    except OSError:
        raise MailError("Connection lost during submission. Check delivery before resending.") from None


def timeout(_signal, _frame):
    raise TimeoutError


def mailbox_quota(client, folder):
    caps = set(checked(client.capability())[0].upper().split())
    if b"QUOTA" not in caps and not any(c.startswith(b"QUOTA=RES-") for c in caps):
        return {"supported": False, "resources": []}
    _, lines = checked(client.getquotaroot(quoted_folder(folder)))
    resources = []
    it = iter(lines)
    for line in it:
        if line is None:
            continue
        if isinstance(line, tuple):
            root = line[1]
            body = next(it, b"")
        else:
            match = re.fullmatch(rb'("(?:[^"\\]|\\.)*"|[^\s()]+)\s+(\(.*\))', line)
            if not match:
                raise MailError("Invalid IMAP quota response.")
            root, body = match.groups()
            if root.startswith(b'"'):
                root = re.sub(rb'\\(.)', rb'\1', root[1:-1])
        body = body.strip()
        if not body.startswith(b"(") or not body.endswith(b")"):
            raise MailError("Invalid IMAP quota resources.")
        fields = body[1:-1].split()
        if len(fields) % 3:
            raise MailError("Invalid IMAP quota resources.")
        for name, used, limit in zip(fields[::3], fields[1::3], fields[2::3]):
            if not used.isdigit() or not limit.isdigit():
                raise MailError("Invalid IMAP quota values.")
            resources.append(dict(root=root.decode("utf-8", "replace"), resource=name.decode("ascii").upper(),
                                  used=int(used), limit=int(limit)))
    return {"supported": True, "resources": resources}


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
    elif operation in ("folders", "sync", "body", "subscription", "download-verify"):
        encoded = sys.stdin.buffer.read(MAX_MESSAGE + 1)
        if len(encoded) > MAX_MESSAGE:
            raise MailError("The mailbox request is too large.")
        request = json.loads(encoded or b"{}")
        with mailbox_connection() as client:
            if operation == "body":
                sys.stdout.buffer.write(fetch_one(client, request))
            else:
                if operation == "download-verify":
                    epoch, count = select_mailbox(client, request["folder"])
                    uids = request["uids"]
                    value = uid_list(client, "UID", ",".join(map(str, uids))) if epoch == request["epoch"] and count and uids else []
                elif operation == "folders":
                    value = folder_catalog(client)
                elif operation == "subscription":
                    value = set_subscription(client, request)
                else:
                    value = header_page(client, request)
                    if request.get("download"):
                        value = dict(older=value["older"], blocked=value.pop("blocked"), deferred=value.pop("deferred"), update=value)
                json.dump(value, sys.stdout, separators=(",", ":"))
    elif operation == "quota":
        with mailbox_connection() as client:
            json.dump(mailbox_quota(client, json.load(sys.stdin.buffer)), sys.stdout)
    elif operation == "test-imap":
        with mailbox_connection() as client:
            checked(client.noop())
    elif operation == "test-smtp":
        with authenticated_smtp() as smtp:
            if smtp.noop()[0] != 250:
                raise MailError("SMTP did not confirm the authenticated session.")
    elif operation == "send":
        send(json.load(sys.stdin.buffer))
    else:
        raise MailError("Unknown mailbox operation.")


if __name__ == "__main__":
    try:
        run()
    except AuthenticationFailure as error:
        print(str(error),file=sys.stderr)
        sys.exit(76)
    except QuotaFailure as error:
        print(str(error),file=sys.stderr)
        sys.exit(78)
    except MailError as error:
        sys.exit(str(error))
    except ssl.SSLError as error:
        code, detail = tls_failure(error)
        print(detail, file=sys.stderr)
        sys.exit(code)
    except (TimeoutError, imaplib.IMAP4.abort, smtplib.SMTPServerDisconnected):
        print("Mailbox connection interrupted or timed out.",file=sys.stderr)
        sys.exit(75)
    except smtplib.SMTPAuthenticationError as error:
        exit_code, detail = smtp_auth_failure(error)
        print(detail, file=sys.stderr)
        sys.exit(exit_code)
    except smtplib.SMTPRecipientsRefused:
        sys.exit("The SMTP server rejected the recipient.")
    except smtplib.SMTPNotSupportedError:
        sys.exit("The SMTP server does not support the requested security or authentication mode.")
    except (smtplib.SMTPException, imaplib.IMAP4.error):
        sys.exit("The mail server rejected the operation. Check its security mode and settings.")
    except socket.gaierror:
        print("The network name could not be resolved.", file=sys.stderr)
        sys.exit(79)
    except OSError as error:
        code = getattr(error, "mail_exit_code", 75)
        message = {75: "Could not reach the configured mail server.", 80: "The proxy rejected authentication.",
                   81: "The proxy could not establish the connection."}[code]
        print(message, file=sys.stderr)
        sys.exit(code)
    except Exception:
        # Server replies and parser exceptions can embed raw messages or credentials.
        sys.exit("Invalid mail data or mailbox response.")
