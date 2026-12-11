from email.parser import BytesHeaderParser


def event(name, **fields):
    print(json.dumps(dict(event=name, **fields)), flush=True)


def submit_graph(graph, req):
    crossed = False
    try:
        graph.permitted("send")
        wire = base64.b64decode(req["mime"], validate=True)
        msg = BytesHeaderParser(policy=policy.default).parsebytes(wire)
        visible = {
            a.addr_spec.casefold()
            for k in ("To", "Cc")
            if msg[k]
            for a in msg[k].addresses
        }
        author = msg["From"].addresses[0].addr_spec
        if (
            author.casefold() != graph.account.casefold()
            or req["sender"].casefold() != graph.account.casefold()
        ):
            raise GraphError(
                403,
                "senderMismatch",
                "Select the matching personal or delegated mailbox before sending",
            )
        hidden = [a for a in req["recipients"] if a.casefold() not in visible]
        if hidden:
            # Graph MIME sendMail takes recipients from headers, while SMTP/JMAP use
            # a separate envelope. Add blind recipients only to the Graph request.
            header = EmailMessage(policy=policy.SMTPUTF8)
            header["Bcc"] = ", ".join(hidden)
            wire = header.as_bytes().split(b"\r\n\r\n", 1)[0] + b"\r\n" + wire
        delay = graph.holdoff()
        if delay > 0:
            raise GraphError(429, "throttled", f"Retry after {int(delay) + 1} seconds")
        event(
            "envelope",
            recipients=[
                dict(address=a, code=0, state="ready") for a in req["recipients"]
            ],
            will_send=True,
        )
        if sys.stdin.buffer.readline() != b"continue\n":
            return
        crossed = True
        graph.http(
            graph.path + "/sendMail",
            method="POST",
            data=base64.b64encode(wire),
            mime="text/plain",
            expected=202,
        )
        event(
            "result",
            state="accepted",
            code=202,
            detail="Microsoft Graph accepted the submission for processing",
        )
    except GraphError as error:
        if error.status == 429:
            state = "deferred" if crossed else "postponed"
        elif 400 <= error.status < 500:
            state = "rejected"
        else:
            state = "unknown" if crossed else "postponed"
        event("result", state=state, code=error.status, detail=str(error))


def archive_graph(graph, req):
    mid = req["message_id"]
    params = urlencode(
        {
            "$filter": "internetMessageId eq '" + mid.replace("'", "''") + "'",
            "$select": "id,internetMessageId",
            "$top": "5",
        }
    )
    found = graph.http(graph.path + "/mailFolders/sentitems/messages?" + params).get(
        "value", []
    )
    exact = any(item.get("internetMessageId") == mid for item in found)
    sent = graph.http(graph.path + "/mailFolders/sentitems?$select=displayName")[
        "displayName"
    ]
    event(
        "archive",
        state="complete" if exact else "waiting",
        folder=sent,
        detail="Graph Sent copy confirmed"
        if exact
        else "Waiting for the Graph Sent copy",
    )


def action_graph(delta, req):
    graph = delta.session
    sent = False
    try:
        graph.permitted("write")
        item = delta.selected(req)
        source = item["parentFolderId"]
        kind = req["kind"]
        if kind in ("seen", "star"):
            data = (
                {"isRead": req["desired"]}
                if kind == "seen"
                else {
                    "flag": {
                        "flagStatus": "flagged" if req["desired"] else "notFlagged"
                    }
                }
            )
            sent = True
            after = graph.http(
                graph.message(source, item["id"]),
                method="PATCH",
                data=data,
                etag=item.get("@odata.etag"),
            )
            if not all(key in after for key in ("isRead", "flag")):
                after = graph.http(
                    graph.message(source, item["id"], "?$select=isRead,flag")
                )
            flags = (["\\Seen"] if after["isRead"] else []) + (
                ["\\Flagged"] if after["flag"]["flagStatus"] == "flagged" else []
            )
            return dict(state="applied", flags=flags)
        if kind in ("move", "copy", "trash", "restore"):
            box, epoch = delta.box(req["target"])
            if req.get("target_epoch") not in (None, epoch):
                raise GraphError(409, "changed", "The target folder was replaced")
            sent = True
            output = graph.http(
                graph.message(
                    source, item["id"], "/copy" if kind == "copy" else "/move"
                ),
                method="POST",
                data={"destinationId": box},
                etag=item.get("@odata.etag"),
            )
            if output["parentFolderId"] != box:
                raise GraphError(
                    500, "unknown", "The destination folder was not confirmed"
                )
            delta.summary(output, box)
            uid = delta.db.execute(
                "SELECT uid FROM emails WHERE id=?", (output["id"],)
            ).fetchone()[0]
            delta.db.commit()
            folder = graph.http(
                graph.path
                + "/mailFolders/"
                + quote(box, safe="")
                + "?$select=totalItemCount"
            )
            return dict(
                state="applied",
                target_epoch=epoch,
                target_uid=uid,
                target_count=folder["totalItemCount"],
            )
        raise GraphError(
            400, "unsupported", "This action is unavailable for Graph mailboxes"
        )
    except GraphError as e:
        state = (
            "conflict"
            if e.status in (404, 409, 412)
            else "pending"
            if e.status == 429 or (e.status == 503 and not sent)
            else "uncertain"
            if sent and e.status >= 500
            else "failed"
        )
        return dict(state=state, detail=str(e))


def graph_main():
    op = sys.argv[-1]
    req = json.loads(sys.stdin.buffer.readline() or b"{}")
    if op == "observe":
        return "poll"
    graph = Graph()
    if op in ("test-imap", "test-smtp", "session"):
        owner = graph.check_owner()
        if op == "test-smtp":
            graph.permitted("send")
        return dict(
            ownerId=owner,
            mailbox=graph.account,
            read=graph.read,
            write=graph.write,
            sendScope=graph.send,
            delegated=bool(graph.mailbox),
            deployment="Exchange Online · Graph v1.0",
        )
    if op == "submit":
        return submit_graph(graph, req)
    if op == "archive":
        return archive_graph(graph, req)
    if op == "folders":
        return catalog(graph.boxes())
    delta = Delta(graph, req.get("folder", "INBOX"))
    if op == "sync":
        return delta.project(req)
    if op == "action":
        return action_graph(delta, req)
    if op == "body":
        obj = delta.selected(req)
        revision = req.get("object_revision") or obj["changeKey"]
        sys.stdout.buffer.write(
            graph.original(obj["parentFolderId"], obj["id"], revision=revision)
        )
        return
    if op == "download-verify":
        delta.sync()
        box, epoch = delta.box(req["folder"])
        live = {
            r[0]
            for r in delta.db.execute("SELECT uid FROM members WHERE box=?", (box,))
        }
        return [i for i in req["uids"] if i in live] if epoch == req["epoch"] else []
    raise GraphError(400, "unsupported", op + " is unavailable for Graph mailboxes")


try:
    result = graph_main()
    if result is not None:
        print(json.dumps(result))
except Exception as error:
    print("Microsoft Graph: " + str(error), file=sys.stderr)
    sys.exit(76 if isinstance(error, GraphError) and error.status in (401, 403) else 1)
