def pointer(value):
    return value.replace("~", "~0").replace("/", "~1")


def change(mirror, req):
    dispatched = False
    try:
        session = mirror.session
        session.write_access()
        source, message, state = mirror.selected(req)
        email = message["id"]
        kind = req["kind"]
        answer = {}
        if kind in ("star", "seen", "keyword"):
            key = {"star": "$flagged", "seen": "$seen"}.get(kind, req.get("target"))
            patch = {"keywords/" + pointer(key): True if req["desired"] else None}
        elif kind in ("copy", "move", "trash", "restore"):
            destination, epoch = mirror.box(req["target"])
            if req.get("target_epoch") not in (None, epoch):
                raise JmapError("stateMismatch", "The destination mailbox was replaced")
            if destination == source:
                raise JmapError(
                    "invalidProperties", "Choose a different destination mailbox"
                )
            patch = {"mailboxIds/" + pointer(destination): True}
            if kind != "copy":
                patch["mailboxIds/" + pointer(source)] = None
            answer = dict(target_epoch=epoch, target_uid=req["uid"])
        elif kind in ("purge", "empty-trash"):
            # An email with other memberships must remain accessible there.
            patch = (
                {"mailboxIds/" + pointer(source): None}
                if len(message["mailboxIds"]) > 1
                else None
            )
        else:
            raise JmapError(
                "unsupportedAction", "This action requires another mail protocol"
            )
        dispatched = True
        if patch is None:
            result = session.call("Email/set", ifInState=state, destroy=[email])
            if email not in (result.get("destroyed") or []):
                raise JmapError(
                    (result.get("notDestroyed") or {})
                    .get(email, {})
                    .get("type", "invalidResponse")
                )
        else:
            set_result(
                session.call("Email/set", ifInState=state, update={email: patch}),
                "updated",
                email,
            )
            if kind in ("seen", "star", "keyword"):
                flags = (
                    (message["keywords"] | {key: True})
                    if req["desired"]
                    else {k: v for k, v in message["keywords"].items() if k != key}
                )
                answer["flags"] = mail_flags({"keywords": flags})
            if "target_uid" in answer:
                answer["target_count"] = session.call("Mailbox/get", ids=[destination])[
                    "list"
                ][0]["totalEmails"]
        return dict(state="applied", **answer)
    except JmapError as error:
        # A structured JMAP set error confirms the rejected change had no effect.
        if dispatched and error.kind.startswith("HTTP "):
            return dict(state="uncertain", detail=str(error))
        return dict(
            state="conflict"
            if error.kind in ("stateMismatch", "notFound")
            else "failed",
            detail=str(error),
        )


def folder_action(mirror, req):
    name = req["name"]
    session = mirror.session
    operation = req["operation"]
    if operation == "snapshot":
        mirror.sync()
        box, epoch = mirror.box(name)
        return {
            "epoch": epoch,
            "uids": [
                r[0]
                for r in mirror.db.execute(
                    "SELECT uid FROM members WHERE box=?", (box,)
                )
            ],
        }
    session.write_access()
    new = req.get("new", name)
    parent, sep, last = new.rpartition("/")
    props = {"name": last, "parentId": mirror.box(parent)[0] if sep else None}
    before = mirror.paths
    if operation == "create":
        set_result(session.call("Mailbox/set", create={"new": props}), "created", "new")
    elif operation == "rename":
        box, _ = mirror.box(name)
        set_result(session.call("Mailbox/set", update={box: props}), "updated", box)
    else:
        raise JmapError("unsupportedAction")
    after = session.boxes(refresh=True)
    paths = box_paths(after)
    renamed = [
        dict(old=old, new=paths[key], epoch=mirror.box(old)[1])
        for key, old in before.items()
        if key in paths and paths[key] != old
    ]
    return dict(folders=catalog(after), delimiter="/", renamed=renamed)
