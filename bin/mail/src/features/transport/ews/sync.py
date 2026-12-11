"""Per-folder SyncFolderItems cursor and rollback-safe native mailbox projection."""

from email import policy
from email.headerregistry import Address
from email.message import EmailMessage

MAIL_ITEMS = {
    tag(T, name)
    for name in (
        "Message",
        "MeetingMessage",
        "MeetingRequest",
        "MeetingResponse",
        "MeetingCancellation",
    )
}

FIELDS = [
    "item:ParentFolderId",
    "item:Subject",
    "item:Size",
    "item:DateTimeReceived",
    "item:DateTimeSent",
    "message:From",
    "message:ToRecipients",
    "message:CcRecipients",
    "message:IsRead",
    "message:InternetMessageId",
]


def email_address(mailbox):
    addr = value(mailbox, T, "EmailAddress")
    if not addr or value(mailbox, T, "RoutingType", "SMTP").upper() != "SMTP":
        return ""
    return str(Address(display_name=value(mailbox, T, "Name"), addr_spec=addr))


class EwsMirror(ObjectMirror):
    def __init__(self, session, folder):
        self.path = session.store
        super().__init__(session)
        self.folder = folder

    def remove(self, box, id):
        self.db.execute(
            "DELETE FROM members WHERE box=? AND uid=(SELECT uid FROM emails WHERE id=?)",
            (box, id),
        )

    def original(self, box, blob, limit, revision=None):
        return self.session.original(blob, limit, revision)

    def summary(self, box, id, item):
        if (
            item is None
            or item.tag not in MAIL_ITEMS
            or item.find(tag(T, "ParentFolderId")).get("Id") != box
        ):
            self.remove(box, id)
            return
        revision = item.find(tag(T, "ItemId")).get("ChangeKey")
        if not revision:
            raise EwsError("invalidResponse", "Missing Exchange item change key")
        msg = EmailMessage(policy=policy.SMTP)
        msg["Subject"] = value(item, T, "Subject")
        for name, prop in [
            ("From", "From"),
            ("To", "ToRecipients"),
            ("Cc", "CcRecipients"),
        ]:
            addresses = [
                addr
                for m in item.findall("./" + tag(T, prop) + "/" + tag(T, "Mailbox"))
                if (addr := email_address(m))
            ]
            if addresses:
                msg[name] = ", ".join(addresses)
        date = value(item, T, "DateTimeReceived")
        msg["Date"] = email.utils.format_datetime(
            datetime.datetime.fromisoformat(value(item, T, "DateTimeSent") or date)
        )
        if mid := value(item, T, "InternetMessageId"):
            msg["Message-ID"] = mid
        self.store(
            [
                dict(
                    id=id,
                    mailboxIds={box: True},
                    keywords={"$seen": True}
                    if value(item, T, "IsRead") == "true"
                    else {},
                    blobId=id,
                    objectRevision=revision,
                    size=int(value(item, T, "Size", "0")),
                    headers=[dict(name=k, value=str(v)) for k, v in msg.items()],
                    receivedAt=date,
                )
            ]
        )

    def page(self, box, cursor):
        def build(op):
            self.session.shape(op, "ItemShape", [])
            self.session.folder_ref(sub(op, M, "SyncFolderId"), box)
            if cursor:
                sub(op, M, "SyncState", cursor)
            sub(op, M, "MaxChangesReturned", "128")

        response = self.session.one("SyncFolderItems", build)
        # If the same item changes several times on a page, its last change wins.
        changed = {}
        for change in response.find(tag(M, "Changes")):
            ref = change.find(".//" + tag(T, "ItemId"))
            if ref is None:
                raise EwsError("invalidResponse", "Missing item id in change")
            if change.tag in (tag(T, "Create"), tag(T, "Update")):
                changed[ref.get("Id")] = change[0].tag in MAIL_ITEMS
            else:
                changed[ref.get("Id")] = change.tag != tag(T, "Delete")
        fetch = []
        for id, exists in changed.items():
            if exists:
                fetch.append(id)
            else:
                self.remove(box, id)
        for i in range(0, len(fetch), 40):
            for id, obj in self.session.get_items(fetch[i : i + 40], FIELDS):
                self.summary(box, id, obj)
        after = value(response, M, "SyncState")
        last = value(response, M, "IncludesLastItemInRange")
        if (
            not after
            or last not in ("true", "false")
            or last == "false"
            and after == cursor
        ):
            raise EwsError(
                "invalidResponse", "Invalid SyncFolderItems cursor or paging flag"
            )
        return after, last == "true"

    def sync(self):
        box, _ = self.box(self.folder)
        # Previous cursors advanced past meeting messages without adding them.
        key = "ews-mail-v2:" + box
        prior = self.meta(key)
        while True:
            cursor = prior
            if not cursor:
                self.db.execute("DELETE FROM members WHERE box=?", (box,))
            try:
                while True:
                    cursor, last = self.page(box, cursor)
                    if last:
                        break
                self.put(key, cursor)
                self.put("syncMode:" + box, "delta" if prior else "rebuild")
                self.db.commit()
                return
            except EwsError as e:
                if prior and e.kind == "ErrorInvalidSyncStateData":
                    prior = None
                    continue
                raise

    def selected(self, req):
        box, epoch = self.box(req["folder"])
        row = self.db.execute(
            "SELECT id FROM emails JOIN members USING(uid) WHERE uid=? AND box=?",
            (req["uid"], box),
        ).fetchone()
        if not row or req["epoch"] != epoch:
            raise EwsError("ErrorItemNotFound", "The cached mailbox identity changed")
        id, item = next(
            self.session.get_items([row[0]], ["item:ParentFolderId", "message:IsRead"])
        )
        if (
            item is None
            or item.tag not in MAIL_ITEMS
            or item.find(tag(T, "ParentFolderId")).get("Id") != box
        ):
            raise EwsError(
                "ErrorItemNotFound", "The item is no longer in the selected mailbox"
            )
        return id, item
