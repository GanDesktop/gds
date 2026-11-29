"""Standard editable MIME plus an optional lossless GDS editor description."""
from email import policy
from email.parser import BytesParser
import hashlib
import uuid

META = "application/vnd.gds.draft+json"


def fingerprint(message):
    # Ignore transfer encoding, header folding, transport-added Date and Received.
    digest = hashlib.sha256()
    def add(data):
        digest.update(len(data).to_bytes(8, "big"))
        digest.update(data)
    for key in ("Subject", "From", "To", "Cc", "Bcc", "In-Reply-To", "References"):
        add(str(message.get(key, "")).encode())
    for part in message.walk():
        if part.is_multipart() or part.get_content_type() == META:
            continue
        for value in (part.get_content_type(), part.get_filename(), part.get("Content-ID")):
            add(str(value or "").encode())
        add(part.get_payload(decode=True) or b"")
    return digest.hexdigest()


def safe_header(value):
    return " ".join(str(value).splitlines()).replace("\x00", "")


def compose_draft(draft_id, version, parents, bundle, sender):
    fields = dict(bundle["fields"])
    identity = fields.pop("identity", None) or {}
    msg = EmailMessage(policy=SMTP)
    for header, key in (("To","to"),("Cc","cc"),("Bcc","bcc"),("Subject","subject")):
        if fields.get(key):
            msg[header] = safe_header(fields[key])
    sender = identity.get("from") or fields.get("sender_hint") or sender
    if sender:
        msg["From"] = safe_header(sender)
    thread = fields.get("thread") or {}
    if thread.get("in_reply_to"):
        msg["In-Reply-To"] = safe_header(thread["in_reply_to"])
    if thread.get("references"):
        msg["References"] = safe_header(" ".join(thread["references"]))
    msg["Message-ID"] = f"<{draft_id}@drafts.gds-mail.local>"
    msg["X-GDS-Draft-ID"] = draft_id
    msg["X-GDS-Draft-Version"] = version
    if parents:
        msg["X-GDS-Draft-Parents"] = " ".join(sorted(parents))
    msg.set_content(bundle.get("plain", fields.get("body", "")))
    if bundle.get("html") is not None:
        msg.add_alternative(bundle["html"], subtype="html")
    root_html = msg.get_body(("html",))
    for a in fields.get("attachments", []):
        data = base64.b64decode(bundle["blobs"][a["id"]], validate=True)
        mime = a.get("mime") or mimetypes.guess_type(a["name"])[0] or "application/octet-stream"
        if not re.fullmatch(r"[A-Za-z0-9!#$&^_.+~-]+/[A-Za-z0-9!#$&^_.+~-]+", mime):
            mime = "application/octet-stream"
        main, sub = mime.split("/", 1)
        if main == "message":
            # Keep a byte-exact .eml attachment, including noncanonical line endings.
            main, sub = "application", "octet-stream"
        opts = dict(maintype=main, subtype=sub, filename=safe_header(a["name"]), cte="base64")
        if a.get("inline") and root_html is not None:
            root_html.add_related(data, cid=f'<{a["inline"]}@inline.gds-mail.local>', disposition="inline", **opts)
            root_html.set_param("type", "text/html")
            part = root_html.get_payload()[-1]
        else:
            msg.add_attachment(data, **opts)
            part = msg.get_payload()[-1]
        part["X-GDS-Draft-File"] = str(uuid.UUID(a["id"]))
    # Compute the fingerprint from the on-wire representation after it has undergone
    # the email package's newline and transfer-encoding transformations.
    normalized = BytesParser(policy=policy.default).parsebytes(msg.as_bytes())
    meta = json.dumps({"schema":1, "sha256":fingerprint(normalized), "fields":fields},
                      ensure_ascii=False, separators=(",", ":")).encode()
    msg.add_attachment(meta, maintype="application", subtype="vnd.gds.draft+json", disposition="inline")
    raw = msg.as_bytes()
    return raw


def mime_bytes(part):
    payload = part.get_payload(decode=True)
    if payload is not None:
        return payload
    if part.get_content_maintype() == "message" and part.is_multipart():
        return part.get_payload(0).as_bytes(policy=SMTP)
    return b""


def decode_draft(draft_id, raw):
    message = BytesParser(policy=policy.default).parsebytes(raw)
    sender_header=message.get("From")
    senders=getattr(sender_header,"addresses",())
    sender_hint=senders[0].addr_spec if len(senders)==1 else None
    for part in message.walk():
        if part.get_content_type() != META:
            continue
        try:
            meta = json.loads(mime_bytes(part))
            if meta.get("schema") != 1 or meta["sha256"] != fingerprint(message):
                continue
            fields = meta["fields"]
            fields.pop("identity", None)
            fields["sender_hint"]=sender_hint
            blobs = {str(uuid.UUID(str(p["X-GDS-Draft-File"]))): base64.b64encode(mime_bytes(p)).decode()
                     for p in message.walk() if p["X-GDS-Draft-File"]}
            if set(blobs) != {a["id"] for a in fields.get("attachments", [])}:
                continue
            return {"fields": fields, "blobs": blobs}, True
        except (ValueError, TypeError, KeyError, AttributeError):
            continue
    # Drafts from other editors have no GDS metadata. Preserve their envelope, their
    # text alternative and file bytes. HTML-only bodies are reduced by the Rust paste parser.
    fields = {key:str(message.get(name,"")) for name,key in
              (("To","to"),("Cc","cc"),("Bcc","bcc"),("Subject","subject"))}
    parent = str(message.get("In-Reply-To",""))
    refs = re.findall(r"<[^<>\s]+@[^<>\s]+>",str(message.get("References","")))
    fields["sender_hint"] = sender_hint
    fields["thread"] = {"in_reply_to":parent if re.fullmatch(r"<[^<>\s]+@[^<>\s]+>",parent) else None,
                        "references":refs}
    plain = message.get_body(("plain",))
    html_part = message.get_body(("html",))
    def content(part):
        return mime_bytes(part).decode(part.get_content_charset() or "utf-8", errors="replace").replace("\r\n","\n")
    try:
        fields["body"] = content(plain).removesuffix("\n") if plain else ""
        markup = content(html_part) if html_part else None
    except LookupError as exc:
        raise MailError("The draft has an unknown text encoding; its server copy was preserved.") from exc
    files, blobs, related, seen_cids = [], {}, {}, set()
    def visit(p):
        kind = p.get_content_type()
        if kind == META:
            return
        if p.get_content_disposition()=="attachment" or p.get_filename() or kind.startswith("message/") or p.get("Content-ID") and p not in (plain,html_part):
            data = mime_bytes(p)
            key = str(uuid.uuid5(uuid.UUID(draft_id),f"{len(files)}:{hashlib.sha256(data).hexdigest()}"))
            name = safe_header(p.get_filename() or ("message.eml" if kind.startswith("message/") else "attachment"))
            files.append(dict(id=key,name=name,size=len(data),mime=kind))
            blobs[key] = base64.b64encode(data).decode()
            cid = str(p.get("Content-ID","")).strip().strip("<>")
            if cid and kind.startswith("image/") and p.get_content_disposition() != "attachment":
                if cid in seen_cids:
                    related.pop(cid,None)
                else:
                    seen_cids.add(cid)
                    related[cid]=key
        elif p.is_multipart():
            for child in p.iter_parts():
                visit(child)
    visit(message)
    fields["attachments"] = files
    return {"fields":fields,"blobs":blobs,"related":related,"html":markup}, False
