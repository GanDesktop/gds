"""UID-scoped operations. The shared mail worker supplies TLS, login and mailbox encoding."""


class Refusal(Exception):
    def __init__(self, state, detail):
        self.state, self.detail = state, detail


def status_identity(client, name, missing="conflict"):
    kind, rows = client.status(quoted_folder(name), "(UIDVALIDITY MESSAGES)")
    if kind != "OK":
        raise Refusal(missing, "The destination mailbox is unavailable.")
    attrs = (rows[0] or b"").rsplit(b"(", 1)[-1]
    epoch = re.search(rb"\bUIDVALIDITY (\d+)", attrs, re.I)
    count = re.search(rb"\bMESSAGES (\d+)", attrs, re.I)
    if not epoch or not count:
        raise Refusal("failed", "The destination mailbox did not report its generation and size.")
    return uid_number(epoch[1]), int(count[1])


def gmail_archive(req, client, capabilities):
    """Remove only the Inbox membership, addressing the persistent object in All Mail."""
    if b"X-GM-EXT-1" not in capabilities:
        raise Refusal("conflict", "The server no longer advertises Gmail extensions.")
    msgid = req.get("msgid") or ""
    if not re.fullmatch(r"[1-9][0-9]{0,19}", msgid) or int(msgid) >= 2**64:
        raise Refusal("conflict", "Refresh the folder to obtain a Gmail message identity.")
    catalog = list_entries(checked(client.list('""', '"*"')))
    all_mail = [name for name, folder in catalog.items() if folder["selectable"]
                and any(f.lower() == r"\all" for f in folder["flags"])]
    if all_mail != [req["target"]]:
        raise Refusal("conflict", "The selected destination is no longer the unique All Mail folder.")
    source_epoch, _ = select_mailbox(client, req["folder"])
    if source_epoch != req["epoch"]:
        raise Refusal("conflict", "The source mailbox generation changed.")
    source = gmail_metadata(client, [req["uid"]]).get(req["uid"])
    if source is not None and source["msgid"] != msgid:
        raise Refusal("conflict", "The source UID no longer identifies this Gmail message.")

    count = int(checked(client.select(quoted_folder(req["target"]), readonly=False))[0])
    epoch = uid_number(client.response("UIDVALIDITY")[1][0])
    if req.get("target_epoch") not in (None, epoch):
        raise Refusal("conflict", "The All Mail generation changed.")
    uids = uid_list(client, "X-GM-MSGID", msgid)
    if len(uids) != 1:
        raise Refusal("conflict", "The original Gmail message was not uniquely found in All Mail.")
    uid, = uids

    def read_labels():
        data = gmail_metadata(client, [uid]).get(uid)
        if data is None or data["msgid"] != msgid:
            raise Refusal("conflict", "The message identity changed during archive.")
        return data, any(label.lower() == r"\inbox" for label in data["labels"])

    data, in_inbox = read_labels()
    if in_inbox:
        if req.get("verify_only"):
            raise Refusal("failed", "The message is still in Inbox. Retry to archive it.")
        if source is None:
            raise Refusal("conflict", "The selected source UID is no longer present.")
        # LOGOUT may itself fail after the peer drops the STORE reply. Keep the
        # read-only recovery requirement even if context-manager cleanup raises.
        req["verify_only"] = True
        try:
            status, _ = client.uid("STORE", str(uid), "-X-GM-LABELS", r"(\Inbox)")
            if status != "OK":
                raise Refusal("failed", "Gmail declined to remove the Inbox label.")
            data, in_inbox = read_labels()
            if in_inbox:
                raise Refusal("failed", "Gmail still reports the Inbox label. Retry to archive it.")
        except (OSError, imaplib.IMAP4.error, MailError):
            return dict(state="pending", gmail_verify_only=True,
                        detail="Checking the Gmail message in All Mail before any further change.")
    return dict(state="applied", target_epoch=epoch, target_uid=uid, target_count=count, gmail=data)


def action_request(req):
    intent, uid = req["kind"], uid_number(str(req["uid"]))
    changes_flags = intent in ("seen", "star", "keyword", "gmail-label")
    dispatched = False
    try:
        with mailbox_connection() as client:
            capabilities = set(checked(client.capability())[0].upper().split())
            if intent == "gmail-archive":
                return gmail_archive(req, client, capabilities)
            label_change = intent in ("keyword", "gmail-label")
            if label_change:
                epoch, _, policy = label_mailbox(client, req["folder"])
            else:
                checked(client.select(quoted_folder(req["folder"]), readonly=False))
                epoch = uid_number(client.response("UIDVALIDITY")[1][0])
            if epoch != req["epoch"]:
                raise Refusal("conflict", "The source mailbox disappeared or its generation changed.")
            original_flags = cached_flags(client, [uid]).get(uid)
            if original_flags is None:
                raise Refusal("conflict", "Another client removed this UID.")
            if label_change:
                name = req["target"]
                if intent == "keyword":
                    safe = re.fullmatch(r'[^\x00-\x20\x7f-\xff(){"\\%*\]]+', name, re.ASCII)
                    if not name.isascii() or not safe:
                        raise Refusal("failed", "Invalid IMAP keyword.")
                    supported = any(f == r"\*" or f.lower() == name.lower() for f in policy["permanent"])
                else:
                    supported = policy["gmail"]
                if not supported or not policy["writable"]:
                    return dict(state="applied", local_only=True, detail="Saved on this device. The server does not offer this label change.")
                argument = name if intent == "keyword" else quoted_folder(name)
                field = "FLAGS.SILENT" if intent == "keyword" else "X-GM-LABELS"
                dispatched = True
                status, _ = client.uid("STORE", str(uid), ("+" if req["desired"] else "-")+field, "("+argument+")")
                if status != "OK":
                    raise Refusal("failed", "The server declined the label change.")
                if intent == "keyword":
                    after = cached_flags(client,[uid]).get(uid)
                    if after is None:
                        raise Refusal("conflict", "The selected UID disappeared.")
                    if (name.lower() in {v.lower() for v in after}) == req["desired"]:
                        return dict(state="applied", flags=after)
                else:
                    after = gmail_metadata(client,[uid]).get(uid)
                    if after is not None and (name in after["labels"]) == req["desired"]:
                        return dict(state="applied", gmail=after)
                raise Refusal("conflict", "The server did not confirm the requested label.")
            if changes_flags:
                flag = "\\Seen" if intent == "seen" else "\\Flagged"
                dispatched = True
                ok, _ = client.uid("STORE", str(uid), "+FLAGS.SILENT" if req["desired"] else "-FLAGS.SILENT", f"({flag})")
                if ok != "OK":
                    raise Refusal("failed", "The IMAP server declined this flag change.")
                actual = cached_flags(client, [uid]).get(uid)
                if actual is None or (flag.lower() in (x.lower() for x in actual)) != req["desired"]:
                    raise Refusal("conflict", "The message or flag changed on another client.")
                return dict(state="applied", flags=actual)
            if b"UIDPLUS" not in capabilities and b"IMAP4REV2" not in capabilities:
                raise Refusal("failed", "The IMAP server must support UIDPLUS for this action.")
            if intent in ("purge", "empty-trash"):
                dispatched = True
                ok, _ = client.uid("STORE", str(uid), "+FLAGS.SILENT", "(\\Deleted)")
                if ok != "OK":
                    raise Refusal("failed", "The IMAP server declined the deletion flag.")
                ok, _ = client.uid("EXPUNGE", str(uid))
                if ok != "OK":
                    raise Refusal("failed", "Per-UID expunge was declined; the message may be marked for deletion.")
                return dict(state="applied")
            if intent not in ("copy", "move", "trash", "restore"):
                raise Refusal("failed", "Unknown IMAP message action.")
            if intent != "copy" and b"MOVE" not in capabilities and b"IMAP4REV2" not in capabilities:
                raise Refusal("failed", "The IMAP server must support atomic MOVE for this action.")
            target = req["target"]
            epoch, count = status_identity(client, target, "failed" if req.get("target_epoch") is None else "conflict")
            if req.get("target_epoch") is not None and epoch != req["target_epoch"]:
                raise Refusal("conflict", "The destination was replaced by a different mailbox generation.")
            dispatched = True
            ok, lines = client.uid("COPY" if intent == "copy" else "MOVE", str(uid), quoted_folder(target))
            if ok != "OK":
                if intent == "copy":
                    raise Refusal("failed", "The IMAP server declined the copy.")
                # RFC 6851 allows a tagged NO after some transfer effects. Without
                # a confirmed mapping, a second transfer could create another copy.
                raise Refusal("uncertain", "The MOVE was not confirmed. Inspect the source and destination before taking another action.")
            # RFC 6851 allows an untagged OK with COPYUID. imaplib records it via response().
            responses = client.response("COPYUID")[1] or []
            raw = b" ".join(r for r in responses if isinstance(r, bytes))
            if not raw:
                raw = b" ".join(r for r in lines if isinstance(r, bytes))
            match = re.search(rb"(?:\[COPYUID )?(\d+) (\d+) (\d+)(?:\]|$)", raw, re.I)
            if not match or int(match[2]) != uid or uid_number(match[1]) != epoch:
                raise Refusal("uncertain", "The transfer was acknowledged without a matching destination UID. Inspect both folders.")
            return dict(state="applied", target_epoch=epoch, target_uid=uid_number(match[3]), target_count=count + 1,
                        flags=[flag for flag in original_flags if flag.lower() != "\\recent"])
    except Refusal as error:
        return dict(state=error.state, detail=error.detail)
    except imaplib.IMAP4.readonly:
        return dict(state="failed", detail="The server opened this folder read-only.")
    except (OSError, imaplib.IMAP4.error, MailError):
        if intent == "gmail-archive":
            return dict(state="pending", gmail_verify_only=bool(req.get("verify_only")),
                        detail="The Gmail archive could not be checked. Reconnect to continue.")
        if dispatched and not changes_flags:
            return dict(state="uncertain", detail="The server acknowledgement was lost. Inspect the source and destination before taking another action.")
        return dict(state="pending", detail="Could not finish the IMAP request. Check connectivity and authentication, then retry.")


def folder_request(req):
    with mailbox_connection() as client:
        op, name = req["operation"], req["name"]
        if op == "snapshot":
            epoch, _ = select_mailbox(client, name)
            return dict(epoch=epoch, uids=uid_list(client, "ALL"))
        if op == "create":
            checked(client.create(quoted_folder(name)))
            return dict(folders=folder_catalog(client), renamed=[])
        if op != "rename" or name.upper() == "INBOX":
            raise MailError("Select a user-created mailbox to rename.")
        old_catalog = folder_catalog(client)
        selected = next((f for f in old_catalog if f["name"] == name), None)
        if not selected:
            raise MailError("The original folder is no longer listed.")
        new = req["new"]
        if new.upper() == "INBOX" or new == name:
            raise MailError("Choose a different destination mailbox name.")
        checked(client.rename(quoted_folder(name), quoted_folder(new)))
        catalog = folder_catalog(client)
        listed = {f["name"] for f in catalog if f["selectable"]}
        separator = selected["delimiter"]
        renamed = []
        for old in req.get("cached", []):
            if old == name or (separator and old.startswith(name + separator)):
                target = new + old[len(name):]
                if target in listed:
                    epoch, _ = status_identity(client, target)
                    renamed.append(dict(old=old, new=target, epoch=epoch))
        return dict(folders=catalog, renamed=renamed, delimiter=separator)


def action_main():
    signal.signal(signal.SIGALRM, timeout)
    signal.alarm(90)
    req = json.load(sys.stdin.buffer)
    if sys.argv[1] == "action":
        reply = action_request(req)
    else:
        reply = folder_request(req)
    json.dump(reply, sys.stdout)


try:
    action_main()
except (MailError, Refusal, OSError, imaplib.IMAP4.error, ValueError):
    sys.exit("The IMAP folder request failed. Check the folder name, connection, permissions and login.")
