"""Read one MIME section with partial IMAP FETCH, independently of full-message caching."""

import email.header
import email.message
import quopri

BLOCK = 64 * 1024


def imap_tree(rows):
    """imaplib splits literals out of a FETCH response. Keep each as a single atom."""
    tokens = []
    stack = [tokens]

    def token(value):
        if value == b"(":
            if len(stack) > 48:
                raise MailError("The MIME structure is too deeply nested.")
            child = []
            stack[-1].append(child)
            stack.append(child)
        elif value == b")":
            if len(stack) == 1:
                raise MailError("Invalid IMAP structure.")
            stack.pop()
        elif value.startswith(b'"'):
            stack[-1].append(
                re.sub(rb"\\(.)", rb"\1", value[1:-1]).decode("utf8", "replace")
            )
        else:
            stack[-1].append(value.decode("ascii") if value.upper() != b"NIL" else None)

    length = 0
    for row in rows:
        if row is None:
            continue
        line = row[0] if isinstance(row, tuple) else row
        length += len(line) + (len(row[1]) if isinstance(row, tuple) else 0)
        if length > 1024 * 1024:
            raise MailError("The attachment list exceeds the metadata limit.")
        if isinstance(row, tuple):
            line = re.sub(rb"\{\d+\}$", b"", line)
        for match in re.finditer(rb'"(?:\\.|[^"\\])*"|[()]|[^()"\s]+', line):
            token(match[0])
        if isinstance(row, tuple):
            stack[-1].append(row[1].decode("utf8", "replace"))
    if len(stack) != 1:
        raise MailError("Invalid IMAP structure.")
    return tokens


def parameters(value):
    if not isinstance(value, list):
        return []
    return [
        (k, v)
        for k, v in zip(value[::2], value[1::2])
        if isinstance(k, str) and isinstance(v, str)
    ]


def structure(parts, prefix="", resource=False):
    """BODYSTRUCTURE section numbers are independent of visible filenames."""
    if isinstance(parts[0], list):
        index = next(i for i in range(len(parts)) if not isinstance(parts[i], list))
        related = str(parts[index]).lower() == "related"
        for i, child in enumerate(parts[:index], 1):
            section = f"{prefix}.{i}" if prefix else str(i)
            yield from structure(child, section, resource or (related and i > 1))
        return
    mime = f"{parts[0]}/{parts[1]}".lower()
    ext = (
        10
        if mime in ("message/rfc822", "message/global")
        else 8
        if mime.startswith("text/")
        else 7
    )
    disp = parts[ext + 1] if len(parts) > ext + 1 else None
    message = email.message.Message()
    message["Content-Type"] = mime
    for k, v in parameters(parts[2]):
        message.set_param(k, v)
    disposition = ""
    if isinstance(disp, list) and disp:
        disposition = str(disp[0]).lower()
        message["Content-Disposition"] = disposition
        for k, v in parameters(disp[1] if len(disp) > 1 else None):
            message.set_param(k, v, header="Content-Disposition")
    name = message.get_filename() or ""
    if "=?" in name:
        try:
            name = str(email.header.make_header(email.header.decode_header(name)))
        except (ValueError, LookupError, UnicodeError):
            pass
    if (
        mime in ("text/plain", "text/html")
        and not name
        and not resource
        and disposition != "attachment"
    ):
        return
    section = prefix or "1"
    size = int(parts[6])
    if size < 0:
        raise MailError("Invalid MIME section size.")
    yield dict(
        section=section,
        name=name,
        mime=mime,
        wire_bytes=size,
        encoding=str(parts[5] or "7bit").lower(),
        inline=disposition != "attachment"
        and (resource or disposition == "inline" or bool(parts[3])),
    )


def inventory(client, req):
    epoch, _ = select_mailbox(client, req["folder"])
    uid = uid_number(str(req["uid"]))
    if epoch != req["epoch"]:
        raise MailError("The mailbox was replaced; reopen the message.")
    tree = imap_tree(checked(client.uid("FETCH", str(uid), "(UID BODYSTRUCTURE)")))
    for record in (o for o in tree if isinstance(o, list)):
        fields = {str(k).upper(): v for k, v in zip(record[::2], record[1::2])}
        if fields.get("UID") == str(uid) and isinstance(
            fields.get("BODYSTRUCTURE"), list
        ):
            from itertools import islice

            parts = list(islice(structure(fields["BODYSTRUCTURE"]), 257))
            if len(parts) > 256:
                raise MailError("Too many MIME sections to display.")
            return parts
    raise MailError("Message or attachment list unavailable.")


def section_data(rows, uid, section, offset):
    # UID may precede or follow the literal. Bind it to this specific FETCH record.
    for i, row in enumerate(rows):
        if not isinstance(row, tuple):
            continue
        head, data = row
        tail = (
            rows[i + 1] if i + 1 < len(rows) and isinstance(rows[i + 1], bytes) else b""
        )
        match = re.search(rb"\bUID (\d+)\b", head + b" " + tail, re.I)
        want = (
            rb"\bBODY\[" + re.escape(section.encode("ascii")) + rb"\]<(\d+)>\s*\{\d+\}$"
        )
        position = re.search(want, head, re.I)
        if match and int(match[1]) == uid and position and int(position[1]) == offset:
            return data
    raise MailError("The server did not return the requested attachment range.")


def send_line(value):
    sys.stdout.write(json.dumps(value, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def transfer_section(client, req):
    part = next(
        (p for p in inventory(client, req) if p["section"] == req["section"]), None
    )
    if part is None or any(
        part[k] != req[k] for k in ("wire_bytes", "encoding", "mime")
    ):
        raise MailError("The attachment metadata changed; reopen the message.")
    uid = uid_number(str(req["uid"]))
    encoding = part["encoding"]
    if encoding not in ("7bit", "8bit", "binary", "base64", "quoted-printable"):
        raise MailError("Unknown MIME transfer encoding.")
    pending = b""
    offset = 0
    ended = False
    while True:
        count = BLOCK
        query = f"(UID BODY.PEEK[{part['section']}]<{offset}.{count}>)"
        chunk = section_data(
            checked(client.uid("FETCH", str(uid), query)), uid, part["section"], offset
        )
        if len(chunk) > count:
            raise MailError("Incomplete or oversized attachment range.")
        offset += len(chunk)
        if offset > part["wire_bytes"]:
            raise MailError("The attachment exceeds its announced size.")
        final = len(chunk) < count
        if encoding == "base64":
            data = pending + b"".join(chunk.split())
            if ended and data:
                raise MailError("Extra data in a base64 attachment.")
            width = len(data) if final else len(data) // 4 * 4
            decoded = base64.b64decode(data[:width], validate=True)
            ended = ended or b"=" in data[:width]
            pending = data[width:]
        elif encoding == "quoted-printable":
            data = pending + chunk
            boundary = len(data)
            if not final:
                marker = data.rfind(b"=", max(0, len(data) - 2))
                if marker >= 0:
                    boundary = marker
            decoded = quopri.decodestring(data[:boundary])
            pending = data[boundary:]
        else:
            decoded = chunk
        send_line(dict(at=offset, data=base64.b64encode(decoded).decode("ascii")))
        if final:
            break
    send_line({"done": True})


def transfer_original(client, request):
    uid, size = message_size(client, request)
    if not 0 < size <= MAX_MESSAGE:
        raise MailError(
            "This message exceeds the 8 MiB full-message limit. Individual attachments can be downloaded separately."
        )
    send_line({"total": size})
    offset = 0
    while offset < size:
        count = min(BLOCK, size - offset)
        raw = section_data(
            checked(
                client.uid("FETCH", str(uid), f"(UID BODY.PEEK[]<{offset}.{count}>)")
            ),
            uid,
            "",
            offset,
        )
        if not raw or len(raw) > count:
            raise MailError("The original message is incomplete.")
        offset += len(raw)
        send_line(dict(at=offset, data=base64.b64encode(raw).decode("ascii")))
    send_line({"done": True})


def attachment_main():
    request = json.load(sys.stdin)
    with mailbox_connection() as client:
        if sys.argv[1] == "list":
            send_line(inventory(client, request))
        elif sys.argv[1] == "body":
            transfer_original(client, request)
        else:
            transfer_section(client, request)


try:
    attachment_main()
except Exception as exc:
    send_line({"error": str(exc)})
    sys.exit(1)
