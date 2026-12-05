"""Submission and sent-copy protocol. The Rust parent must persist and acknowledge
each boundary before this worker sends DATA bytes or an IMAP APPEND literal."""
from email.parser import BytesHeaderParser


def emit(event, **fields):
    print(json.dumps({"event": event, **fields}, separators=(",", ":")), flush=True)


def gate(event, **fields):
    emit(event, **fields)
    if sys.stdin.buffer.readline() != b"continue\n":
        raise MailError("The outbox closed before the operation was authorized.")


def freeze_outgoing(request):
    message, sender, recipients = compose(request["draft"], request["sender"])
    authors = [address.addr_spec for key in ("From", "Reply-To") if key in message
               for address in message[key].addresses]
    utf8 = any(not value.isascii() for value in [sender, *recipients, *authors])
    wire = message.as_bytes(policy=SMTP.clone(utf8=utf8, cte_type="7bit"))
    emit("frozen", sender=sender, recipients=recipients, message_id=str(message["Message-ID"]),
         mime=base64.b64encode(wire).decode("ascii"))


def response_text(code, value):
    # Final DATA acknowledgements commonly contain a server queue ID.
    text = " ".join(value.decode("utf-8", "replace").split())[:400]
    return f"{code} {text}"


def smtp_snapshot(request):
    host, port, mode, user, password = settings("SMTP")
    connection = None
    after_data = False
    try:
        if mode == "tls":
            connection = smtplib.SMTP_SSL(host, port, timeout=TIMEOUT, context=ssl.create_default_context())
        else:
            connection = smtplib.SMTP(host, port, timeout=TIMEOUT)
        if mode == "starttls":
            connection.starttls(context=ssl.create_default_context())
        smtp_login(connection, user, password)
        wire = base64.b64decode(request["mime"], validate=True)
        addresses = request["recipients"]
        options = [f"SIZE={len(wire)}"] if connection.has_extn("size") else []
        if not wire.partition(b"\r\n\r\n")[0].isascii() or any(not value.isascii() for value in [request["sender"], *addresses]):
            if not connection.has_extn("smtputf8"):
                emit("result", state="rejected", code=553, detail="The server does not support SMTPUTF8")
                return
            options.extend(["SMTPUTF8", "BODY=8BITMIME"])
        code, value = connection.mail(request["sender"], options)
        if not 200 <= code < 300:
            emit("result", state="deferred" if code < 500 else "rejected", code=code, detail=response_text(code, value))
            return
        receipts = []
        for address in addresses:
            code, value = connection.rcpt(address)
            state = "ready" if 200 <= code < 300 else "deferred" if code < 500 else "rejected"
            receipts.append(dict(address=address, state=state, code=code))
        if not any(r["state"] == "ready" for r in receipts):
            gate("envelope", recipients=receipts, will_send=False)
            emit("result", state="no_recipients", code=0, detail="No recipients accepted at RCPT")
            return
        code, value = connection.docmd("DATA")
        if code != 354:
            gate("envelope", recipients=receipts, will_send=False)
            emit("result", state="deferred" if code < 500 else "rejected", code=code, detail=response_text(code, value))
            return
        gate("envelope", recipients=receipts, will_send=True)
        after_data = True
        body = re.sub(rb"(?m)^\.", b"..", wire)
        connection.send(body + (b"" if body.endswith(b"\r\n") else b"\r\n") + b".\r\n")
        code, value = connection.getreply()
        state = "accepted" if 200 <= code < 300 else "deferred" if 400 <= code < 500 else "rejected" if 500 <= code < 600 else "unknown"
        emit("result", state=state, code=code, detail=response_text(code, value))
    except AuthenticationFailure as error:
        emit("result", state="rejected", code=535, detail=str(error))
    except smtplib.SMTPAuthenticationError as error:
        exit_code, detail = smtp_auth_failure(error)
        emit("result", state="deferred" if 400 <= error.smtp_code < 500 else "rejected",
             code=error.smtp_code, detail=detail, smtp_auth_disabled=exit_code == 82)
    except (OSError, smtplib.SMTPException) as error:
        if after_data:
            emit("result", state="unknown", code=0, detail="SMTP DATA confirmation missing; check the sent mailbox")
        elif isinstance(error, ssl.SSLError):
            code, detail = tls_failure(error)
            emit("result", state="postponed", code=0, detail="SMTP stopped before DATA. " + detail,
                 tls_failed=code == 77)
        elif isinstance(error, smtplib.SMTPServerDisconnected):
            emit("result", state="postponed", code=0, detail="The SMTP server disconnected before DATA.")
        else:
            emit("result", state="postponed", code=0, detail=f"SMTP connection unavailable before DATA ({type(error).__name__})")
    finally:
        if connection:
            # DATA's explicit reply, not the QUIT response, determines acceptance.
            connection.close()


def searched_uids(client, *criteria):
    rows = checked(client.uid("SEARCH", None, *criteria))
    if len(rows) != 1 or not isinstance(rows[0], bytes):
        raise MailError("IMAP did not return a UID SEARCH result.")
    return {uid_number(piece) for piece in rows[0].split()}


def search_string(value):
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'


def outbox_matches(client, request, *, report_ids=False):
    """Yield (provider-rewritten, remote RFC ID) for each independently verified UID."""
    mid = request["message_id"]
    if not mid or any(ord(c) < 32 or ord(c) >= 127 for c in mid):
        raise MailError("Invalid outbox Message-ID.")
    candidates = searched_uids(client, "HEADER", "Message-ID", search_string(mid))
    receipt_uids = set()
    if getattr(client, "gmail_extensions", False):
        bare = mid[1:-1] if mid.startswith("<") and mid.endswith(">") else mid
        candidates.update(searched_uids(client, "X-GM-RAW", search_string("rfc822msgid:" + bare)))
        gmail_id = request.get("gmail_id")
        if gmail_id is not None:
            if not re.fullmatch(r"[0-9a-fA-F]{1,16}", gmail_id) or not int(gmail_id, 16):
                raise MailError("Invalid accepted Gmail message ID.")
            provider_id = int(gmail_id, 16)
            receipt_uids = searched_uids(client, "X-GM-MSGID", str(provider_id))
            candidates.update(receipt_uids)

    for uid in sorted(candidates):
        attributes = "(UID X-GM-MSGID " if uid in receipt_uids else "(UID "
        parts = checked(client.uid("FETCH", str(uid), attributes + "BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])"))
        section = fetch_section(parts, uid, rb"BODY\[HEADER\.FIELDS\s+\(MESSAGE-ID\)\]")
        if section is None:
            raise MailError("IMAP did not return the requested UID's Message-ID header.")
        literal, fields = section
        values = [value for name, value in BytesHeaderParser().parsebytes(literal).raw_items()
                  if name.lower() == "message-id"]
        if not values or not any(value.strip() for value in values):
            raise MailError("Missing Message-ID field for a matching IMAP SEARCH candidate.")
        if uid in receipt_uids:
            ids = re.findall(rb"(?:^|[ (])X-GM-MSGID\s+(\d+)(?=[ )]|$)", fields, re.I)
            if len(ids) != 1 or int(ids[0]) != provider_id:
                raise MailError("Gmail's fetched message ID does not match its search result.")
        remote_ids = [canonical_message_id(value) for value in values]
        exact = mid in remote_ids
        if not exact and uid not in receipt_uids:
            continue
        if exact and not report_ids:
            yield False, mid
            continue
        # Sender-side evidence needs a single valid field even on an exact match.
        if len(remote_ids) != 1 or remote_ids[0] is None:
            if not exact:
                raise MailError("Gmail returned an invalid replacement Message-ID.")
            raise MailError("Cannot verify a single valid remote Message-ID.")
        yield not exact, remote_ids[0]


def sent_folder(client, fallback=None):
    listing = list_entries(checked(client.list('""', '"*"')))
    matches = [f["name"] for f in listing.values()
               if f["selectable"] and any(flag.lower() == r"\sent" for flag in f["flags"])]
    if len(matches) == 1:
        return matches[0]
    if fallback:
        return fallback
    raise MailError("Set the sent-copy folder; the server did not identify a unique Sent mailbox")


def observe_snapshot(request, *, sent_only=False):
    with mailbox_connection() as client:
        sent = sent_folder(client, request.get("folder"))
        if sent.upper() == "INBOX":
            if sent_only:
                raise MailError("Choose a Sent folder distinct from INBOX.")
            raise MailError("Choose a Sent folder distinct from INBOX to count both copies.")
        if sent_only:
            checked(client.select(quoted_folder(sent), readonly=True))
            ids = set()
            count = 0
            for _, remote_id in outbox_matches(client, request, report_ids=True):
                count += 1
                ids.add(remote_id)
            return "observed_sent", dict(folder=sent, sent_count=count, message_ids=sorted(ids))
        counts = {}
        for field, folder in (("inbox_count", "INBOX"), ("sent_count", sent)):
            checked(client.select(quoted_folder(folder), readonly=True))
            counts[field] = 0
            for rewritten, _ in outbox_matches(client, request):
                counts[field] += 1
                if rewritten:
                    counts["provider_rewrote_message_id"] = True
    return "observed", counts


def archive_snapshot(request):
    folder = request.get("folder") or ""
    starting = request["starting"]
    after_append = False
    try:
        with mailbox_connection() as client:
            if not folder:
                folder = sent_folder(client)
            wire_folder = quoted_folder(folder)
            checked(client.select(wire_folder, readonly=True))
            match = next(outbox_matches(client, request), None)
            if match is not None:
                rewritten, _ = match
                detail = ("Gmail message ID found in the sent mailbox (RFC Message-ID changed)" if rewritten
                          else "Exact Message-ID found in the sent mailbox")
                emit("archive", state="complete", folder=folder, detail=detail)
                return
            if not request["allow_append"]:
                emit("archive", state=starting, folder=folder, detail="No exact Message-ID found in the sent mailbox")
                return
            gate("append", folder=folder)
            after_append = True
            kind, _response = client.append(wire_folder, "(\\Seen)", None, base64.b64decode(request["mime"], validate=True))
            if kind == "OK":
                emit("archive", state="complete", folder=folder, detail="IMAP APPEND acknowledged")
            elif kind in ("NO", "BAD"):
                emit("archive", state="pending", folder=folder, detail=f"IMAP rejected APPEND ({kind})")
            else:
                emit("archive", state="unknown", folder=folder, detail="IMAP APPEND confirmation missing")
    except (OSError, imaplib.IMAP4.error, MailError) as error:
        reason = str(error) if isinstance(error, MailError) else type(error).__name__
        emit("archive", state="unknown" if after_append else starting, folder=folder or None, detail=f"Could not complete sent-copy check: {reason}")


def queue_worker():
    if hasattr(signal, "SIGALRM"):
        signal.signal(signal.SIGALRM, timeout)
        signal.alarm(90)
    operation = sys.argv[1]
    request = json.loads(sys.stdin.buffer.readline())
    if operation == "freeze":
        freeze_outgoing(request)
    elif operation == "submit":
        smtp_snapshot(request)
    elif operation in ("observe", "observe-sent"):
        event, fields = observe_snapshot(request, sent_only=operation == "observe-sent")
        emit(event, **fields)
    elif operation == "archive":
        archive_snapshot(request)
    else:
        raise MailError("Unknown outbox operation")


if __name__ == "gds_outbox":
    try:
        queue_worker()
    except MailError as error:
        sys.exit(str(error))
    except Exception as error:
        sys.exit(f"Outbox operation stopped ({type(error).__name__})")
