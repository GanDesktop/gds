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
        emit("result", state="rejected", code=error.smtp_code, detail=("SMTP OAuth sign-in failed. Check submission permissions or sign in again." if os.environ.get("GDS_MAIL_SMTP_AUTH") == "xoauth2" else "SMTP sign-in failed. Check the mailbox credentials."))
    except (OSError, smtplib.SMTPException) as error:
        if after_data:
            emit("result", state="unknown", code=0, detail="SMTP DATA confirmation missing; check the sent mailbox")
        else:
            emit("result", state="postponed", code=0, detail=f"SMTP connection unavailable before DATA ({type(error).__name__})")
    finally:
        if connection:
            # DATA's explicit reply, not the QUIT response, determines acceptance.
            connection.close()


def matching_sent_copy(client, mid):
    # SEARCH HEADER can return substring matches; fetch and compare the actual field.
    candidates = uid_list(client, "HEADER", "Message-ID", '"' + mid + '"')
    for uid in candidates:
        rows = checked(client.uid("FETCH", str(uid), "(UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])"))
        literal = fetch_literal(rows, uid, rb"BODY\[HEADER\.FIELDS\s+\(MESSAGE-ID\)\]")
        if literal and any(v.strip() == mid for v in BytesHeaderParser().parsebytes(literal).get_all("Message-ID", [])):
            return True
    return False


def archive_snapshot(request):
    folder = request.get("folder") or ""
    starting = request["starting"]
    after_append = False
    try:
        with mailbox_connection() as client:
            if not folder:
                folders = folder_catalog(client)
                matches = [f["name"] for f in folders if f["selectable"] and "\\sent" in [flag.lower() for flag in f["flags"]]]
                if len(matches) != 1:
                    raise MailError("Set the sent-copy folder; the server did not identify a unique Sent mailbox")
                folder = matches[0]
            wire_folder = quoted_folder(folder)
            checked(client.select(wire_folder, readonly=True))
            if matching_sent_copy(client, request["message_id"]):
                emit("archive", state="complete", folder=folder, detail="Exact Message-ID found in the sent mailbox")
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
