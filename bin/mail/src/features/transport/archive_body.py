# Runs in the same isolated interpreter as mail_worker.py, with stdout directed to a private spool.
def archive_body(client, request, output):
    uid, size = message_size(client, request)
    if not 0 < size <= 1_000_000_000:
        raise MailError("Invalid message size for the local archive.")
    if size <= MAX_MESSAGE:
        raw = fetch_literal(checked(client.uid("FETCH", str(uid), "(UID BODY.PEEK[])")), uid)
        if not raw or len(raw) != size:
            raise MailError("The server did not return the complete original message.")
        output.write(raw)
        return
    offset = 0
    while offset < size:
        count = min(512 * 1024, size - offset)
        rows = checked(client.uid("FETCH", str(uid), f"(UID BODY.PEEK[]<{offset}.{count}>)"))
        section = rb"BODY\[\]<" + str(offset).encode("ascii") + rb">"
        raw = fetch_literal(rows, uid, section)
        if not raw or len(raw) > count:
            raise MailError("The server did not return the requested range of the message.")
        output.write(raw)
        offset += len(raw)


try:
    with mailbox_connection() as client:
        archive_body(client, json.load(sys.stdin), sys.stdout.buffer)
except (OSError, MailError, imaplib.IMAP4.error, ValueError) as error:
    print(str(error), file=sys.stderr)
    sys.exit(1)
