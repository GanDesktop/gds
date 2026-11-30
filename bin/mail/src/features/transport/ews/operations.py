from email.parser import BytesHeaderParser
import fcntl


def retry_window(path, seconds=None):
    with open(path, "a+") as fp:
        fcntl.flock(fp, fcntl.LOCK_EX)
        fp.seek(0)
        until = float(fp.read() or 0)
        if seconds is not None:
            until = max(until, time.time() + seconds)
            fp.seek(0)
            fp.truncate()
            fp.write(str(until))
            fp.flush()
    return max(0, until - time.time())


def header_delay(raw):
    try:
        return max(1, int(raw))
    except ValueError:
        try:
            return max(
                1,
                (
                    email.utils.parsedate_to_datetime(raw)
                    - datetime.datetime.now(datetime.timezone.utc)
                ).total_seconds(),
            )
        except (TypeError, ValueError, OverflowError):
            return 30


def event(name, **fields):
    print(json.dumps(dict(event=name, **fields)), flush=True)


def submit(exchange, req):
    crossed = False
    try:
        if not exchange.cfg["send"]:
            raise EwsError("ErrorAccessDenied", "Sending is disabled in this account")
        wire = base64.b64decode(req["mime"], validate=True)
        msg = BytesHeaderParser(policy=policy.default).parsebytes(wire)
        owner = exchange.account.casefold()
        if (
            req["sender"].casefold() != owner
            or msg["From"].addresses[0].addr_spec.casefold() != owner
        ):
            raise EwsError(
                "ErrorSendAsDenied", "Select the mailbox matching the sender"
            )
        visible = {
            a.addr_spec.casefold()
            for k in ("To", "Cc")
            if msg[k]
            for a in msg[k].addresses
        }
        hidden = [a for a in req["recipients"] if a.casefold() not in visible]
        if exchange.wait():
            raise EwsError("ErrorServerBusy", "Wait before retrying the request")

        def create(op):
            exchange.folder_ref(sub(op, M, "SavedItemFolderId"), "sentitems", True)
            m = sub(sub(op, M, "Items"), T, "Message")
            sub(m, T, "MimeContent", req["mime"], CharacterSet="UTF-8")
            if hidden:
                bcc = sub(m, T, "BccRecipients")
                for addr in hidden:
                    sub(sub(bcc, T, "Mailbox"), T, "EmailAddress", addr)
            sub(
                sub(sub(m, T, "From"), T, "Mailbox"),
                T,
                "EmailAddress",
                exchange.account,
            )

        event(
            "envelope",
            recipients=[
                dict(address=a, state="ready", code=0) for a in req["recipients"]
            ],
            will_send=True,
        )
        if sys.stdin.buffer.readline() != b"continue\n":
            return
        crossed = True
        exchange.one("CreateItem", create, {"MessageDisposition": "SendAndSaveCopy"})
        event(
            "result", state="accepted", code=200, detail="Exchange accepted the message"
        )
    except EwsError as e:
        if e.kind == "ErrorServerBusy":
            state = "deferred" if crossed else "postponed"
        elif e.kind in (
            "ErrorAccessDenied",
            "Unauthorized",
            "ErrorSendAsDenied",
            "ErrorInvalidRecipients",
            "ErrorRecipientNotFound",
            "ErrorInvalidMimeContent",
            "ErrorInvalidPropertySet",
        ):
            state = "rejected"
        else:
            state = "unknown" if crossed else "postponed"
        event("result", state=state, code=0, detail=str(e))


def archive(exchange, req):
    mid = req["message_id"]
    boxes = exchange.boxes()
    sent = next((k for k, b in boxes.items() if b["role"] == "sent"), None)
    if not sent:
        raise EwsError("ErrorFolderNotFound", "Cannot verify the Sent copy")

    def build(op):
        exchange.shape(op, "ItemShape", ["message:InternetMessageId"])
        sub(
            op,
            M,
            "IndexedPageItemView",
            MaxEntriesReturned="5",
            Offset="0",
            BasePoint="Beginning",
        )
        eq = sub(sub(op, M, "Restriction"), T, "IsEqualTo")
        sub(eq, T, "FieldURI", FieldURI="message:InternetMessageId")
        sub(sub(eq, T, "FieldURIOrConstant"), T, "Constant", Value=mid)
        exchange.folder_ref(sub(op, M, "ParentFolderIds"), sent)

    root = exchange.one("FindItem", build, {"Traversal": "Shallow"})
    exact = any(node.text == mid for node in root.iter(tag(T, "InternetMessageId")))
    event(
        "archive",
        state="complete" if exact else "waiting",
        folder=box_paths(boxes)[sent],
        detail="Sent copy confirmed" if exact else "Waiting for the EWS Sent copy",
    )


def action(mirror, req):
    svc = mirror.session
    crossed = False
    try:
        if not svc.cfg["write"]:
            raise EwsError(
                "ErrorAccessDenied", "This account is configured for reading"
            )
        box, _ = mirror.box(req["folder"])
        if mirror.boxes[box]["myRights"]["mayModify"] is False:
            raise EwsError(
                "ErrorAccessDenied", "This folder does not permit modification"
            )
        id, item = mirror.selected(req)
        if req["kind"] != "seen":
            raise EwsError(
                "unsupported", "This EWS adapter supports changing read status"
            )

        def update(op):
            ch = sub(sub(op, M, "ItemChanges"), T, "ItemChange")
            sub(ch, T, "ItemId", **item.find(tag(T, "ItemId")).attrib)
            field = sub(sub(ch, T, "Updates"), T, "SetItemField")
            sub(field, T, "FieldURI", FieldURI="message:IsRead")
            sub(sub(field, T, "Message"), T, "IsRead", str(req["desired"]).lower())

        crossed = True
        svc.one(
            "UpdateItem",
            update,
            {"ConflictResolution": "NeverOverwrite", "MessageDisposition": "SaveOnly"},
        )
        return dict(state="applied", flags=["\\Seen"] if req["desired"] else [])
    except EwsError as e:
        return dict(
            state="pending"
            if e.kind == "ErrorServerBusy"
            else "conflict"
            if e.kind
            in (
                "ErrorItemNotFound",
                "ErrorIrresolvableConflict",
                "ErrorChangeKeyRequired",
                "ErrorStaleObject",
            )
            else "uncertain"
            if crossed and e.kind in ("invalidResponse", "UnexpectedHTTP")
            else "failed",
            detail=str(e),
        )


def ews_main():
    op = sys.argv[-1]
    req = json.loads(sys.stdin.buffer.readline() or b"{}")
    if op == "observe":
        return "poll"
    svc = Exchange()
    if op in ("test-imap", "test-smtp", "session"):
        boxes = svc.boxes()
        inbox = next((v for v in boxes.values() if v["role"] == "inbox"), None)
        if not inbox or not inbox["myRights"]["mayReadItems"]:
            raise EwsError("ErrorAccessDenied", "Inbox cannot be read")
        if op == "test-smtp" and not svc.cfg["send"]:
            raise EwsError("ErrorAccessDenied", "Sending is disabled in this profile")
        return dict(
            deployment="On-premises Exchange EWS",
            mailbox=svc.account,
            login=svc.cfg["user"],
            serverVersion=svc.version,
            read=True,
            write=svc.cfg["write"] and inbox["myRights"]["mayModify"] is True,
            sendRequested=svc.cfg["send"],
            delegated=bool(svc.cfg.get("mailbox")),
        )
    if op == "submit":
        return submit(svc, req)
    if op == "archive":
        return archive(svc, req)
    if op == "folders":
        return catalog(svc.boxes())
    if op not in ("sync", "body", "action", "download-verify"):
        raise EwsError("unsupported", op + " is unavailable for EWS mailboxes")
    mirror = EwsMirror(svc, req.get("folder", "INBOX"))
    if op == "sync":
        return mirror.project(req)
    if op == "action":
        return action(mirror, req)
    if op == "body":
        id, _ = mirror.selected(req)
        sys.stdout.buffer.write(svc.original(id))
        return
    mirror.sync()
    box, epoch = mirror.box(req["folder"])
    live = {
        r[0] for r in mirror.db.execute("SELECT uid FROM members WHERE box=?", (box,))
    }
    return [i for i in req["uids"] if i in live] if epoch == req["epoch"] else []


try:
    output = ews_main()
    if output is not None:
        print(json.dumps(output))
except Exception as e:
    print("Exchange EWS: " + str(e), file=sys.stderr)
    sys.exit(
        76
        if isinstance(e, EwsError) and e.kind in ("ErrorAccessDenied", "Unauthorized")
        else 1
    )
