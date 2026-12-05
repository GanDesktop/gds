def emit(event, **fields):
    print(json.dumps(dict(event=event, **fields)), flush=True)


def submission_reference(account, message_id, digest=None, email=None):
    import contextlib

    with contextlib.closing(
        sqlite3.connect(os.environ["GDS_MAIL_JMAP_MIRROR"], timeout=15)
    ) as db:
        db.execute("""CREATE TABLE IF NOT EXISTS submissions(account TEXT,mid TEXT, digest TEXT NOT NULL,
                    email TEXT NOT NULL, PRIMARY KEY(account,mid))""")
        if email is not None:
            db.execute(
                "INSERT OR REPLACE INTO submissions VALUES(?,?,?,?)",
                (account, message_id, digest, email),
            )
            db.commit()
        row = db.execute(
            "SELECT email,digest FROM submissions WHERE account=? AND mid=?",
            (account, message_id),
        ).fetchone()
        return row[0] if row and (digest is None or row[1] == digest) else None


def submit(session, req):
    from email.parser import BytesHeaderParser
    from email import policy

    crossed = False
    try:
        session.submission()
        mime = base64.b64decode(req["mime"], validate=True)
        headers = BytesHeaderParser(policy=policy.default).parsebytes(mime)
        author = headers["From"].addresses[0].addr_spec
        identities = session.call("Identity/get")["list"]
        identity = next(
            (i for i in identities if i["email"].casefold() == author.casefold()), None
        )
        if identity is None:
            raise JmapError(
                "forbiddenFrom", "No JMAP submission identity matches the From address"
            )
        boxes = session.boxes()

        def role(name):
            return next(
                (
                    k
                    for k, b in boxes.items()
                    if b.get("role") == name and b["myRights"]["mayAddItems"]
                ),
                None,
            )

        drafts, sent = role("drafts"), role("sent")
        if not drafts or not sent:
            raise JmapError(
                "forbidden", "Writable Drafts and Sent mailboxes are required"
            )
        mid = str(headers["Message-ID"])
        digest = hashlib.sha256(mime).hexdigest()
        ref = submission_reference(session.account, mid, digest)
        existing = (
            [ref]
            if ref
            else session.call(
                "Email/query",
                filter={"inMailbox": drafts, "header": ["Message-ID", mid]},
            )["ids"]
        )
        mail = next(
            (
                o["id"]
                for o in session.get(existing, ["id", "blobId", "size", "mailboxIds"])
                if drafts in o["mailboxIds"]
                and o["size"] == len(mime)
                and session.original(o["blobId"]) == mime
            ),
            None,
        )
        if mail is None:
            upload = json.loads(
                session.http(session.address("uploadUrl"), mime, "message/rfc822")
            )
            if upload["accountId"] != session.account:
                raise JmapError("invalidResponse", "Wrong upload account")
            imported = session.call(
                "Email/import",
                emails={
                    "draft": dict(
                        blobId=upload["blobId"],
                        mailboxIds={drafts: True},
                        keywords={"$draft": True, "$seen": True},
                    )
                },
            )
            mail = set_result(imported, "created", "draft")["id"]
        submission_reference(session.account, mid, digest, mail)
        receipts = [dict(address=a, state="ready", code=0) for a in req["recipients"]]
        emit("envelope", recipients=receipts, will_send=True)
        if sys.stdin.buffer.readline() != b"continue\n":
            return
        crossed = True
        env = dict(
            mailFrom={"email": req["sender"]},
            rcptTo=[{"email": a} for a in req["recipients"]],
        )
        result = session.call(
            "EmailSubmission/set",
            create={
                "send": dict(identityId=identity["id"], emailId=mail, envelope=env)
            },
            onSuccessUpdateEmail={
                "#send": {
                    "mailboxIds/" + pointer(drafts): None,
                    "mailboxIds/" + pointer(sent): True,
                    "keywords/$draft": None,
                }
            },
        )
        sub = set_result(result, "created", "send")
        emit(
            "result",
            state="accepted",
            code=200,
            detail="JMAP accepted submission " + sub["id"],
        )
    except JmapError as e:
        definite = {
            "accountReadOnly",
            "submissionUnavailable",
            "forbiddenFrom",
            "forbidden",
            "invalidEmail",
            "invalidRecipients",
            "noRecipients",
            "notFound",
            "invalidProperties",
            "forbiddenMailFrom",
            "forbiddenToSend",
            "tooManyRecipients",
            "forbiddenToSend",
            "invalidArguments",
            "overQuota",
            "tooLarge",
            "emailNotFound",
            "notCreated",
        }
        state = (
            "rejected"
            if e.kind in definite
            else ("unknown" if crossed else "postponed")
        )
        emit(
            "result", state=state, code=403 if state == "rejected" else 0, detail=str(e)
        )


def archive(session, req):
    boxes = session.boxes()
    sent = next((k for k, b in boxes.items() if b.get("role") == "sent"), None)
    if not sent:
        raise JmapError("notFound", "No JMAP Sent mailbox")
    ref = submission_reference(session.account, req["message_id"])
    found = (
        [ref]
        if ref
        else session.call(
            "Email/query",
            filter={"inMailbox": sent, "header": ["Message-ID", req["message_id"]]},
        )["ids"]
    )
    mid = req["message_id"].strip("<>")
    exact = any(
        mid in (obj.get("messageId") or []) and sent in obj["mailboxIds"]
        for obj in session.get(found, ["id", "messageId", "mailboxIds"])
    )
    emit(
        "archive",
        state="complete" if exact else "waiting",
        folder=box_paths(boxes)[sent],
        detail="JMAP Sent copy confirmed"
        if exact
        else "Waiting for the JMAP Sent copy",
    )


def main():
    operation = sys.argv[-1]
    req = json.loads(sys.stdin.buffer.readline() or b"{}")
    if operation == "observe":
        return "poll"
    session = Session()
    if operation in ("test-imap", "test-smtp", "session"):
        if operation == "test-smtp":
            session.submission()
        try:
            session.write_access()
            read_only = False
        except JmapError as error:
            if error.kind != "accountReadOnly":
                raise
            read_only = True
        return {
            "accountId": session.account,
            "name": session.profile["name"],
            "readOnly": read_only,
            "submission": not read_only
            and SUBMIT in session.profile["accountCapabilities"]
            and SUBMIT in session.info["capabilities"],
        }
    import contextlib

    with contextlib.closing(
        sqlite3.connect(os.environ["GDS_MAIL_JMAP_MIRROR"], timeout=15)
    ) as pin:
        pin.execute(
            "CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY,v TEXT NOT NULL)"
        )
        pin.execute(
            "INSERT OR IGNORE INTO meta VALUES('account',?)", (session.account,)
        )
        if (
            pin.execute("SELECT v FROM meta WHERE k='account'").fetchone()[0]
            != session.account
        ):
            raise JmapError(
                "accountChanged",
                "Configure the new JMAP account ID explicitly before continuing",
            )
        pin.commit()
    if operation == "submit":
        submit(session, req)
        return
    if operation == "archive":
        archive(session, req)
        return
    if operation == "folders":
        return catalog(session.boxes())
    mirror = Mirror(session)
    if operation == "sync":
        return mirror.project(req)
    if operation == "action":
        result = change(mirror, req)
    elif operation == "folder-action":
        result = folder_action(mirror, req)
    elif operation == "subscription":
        session.write_access()
        box, _ = mirror.box(req["folder"])
        set_result(
            session.call(
                "Mailbox/set", update={box: {"isSubscribed": req["subscribed"]}}
            ),
            "updated",
            box,
        )
        result = catalog(session.boxes(refresh=True))
    elif operation == "body":
        _, obj, _ = mirror.selected(req)
        sys.stdout.buffer.write(session.original(obj["blobId"]))
        result = None
    elif operation == "download-verify":
        mirror.sync()
        box, epoch = mirror.box(req["folder"])
        live = {
            r[0]
            for r in mirror.db.execute("SELECT uid FROM members WHERE box=?", (box,))
        }
        result = (
            [uid for uid in req["uids"] if uid in live] if epoch == req["epoch"] else []
        )
    else:
        raise JmapError(
            "unsupportedOperation", operation + " is unavailable on this JMAP account"
        )
    mirror.db.commit()
    return result


try:
    answer = main()
    if answer is not None:
        print(json.dumps(answer))
except Exception as exc:
    print("JMAP: " + str(exc), file=sys.stderr)
    sys.exit(
        76
        if isinstance(exc, JmapError)
        and exc.kind in ("HTTP 401", "authenticationRequired")
        else 1
    )
