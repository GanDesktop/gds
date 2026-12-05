from email.message import EmailMessage
from email import policy

FIELDS = "id,parentFolderId,subject,from,toRecipients,ccRecipients,internetMessageId,receivedDateTime,sentDateTime,isRead,flag,changeKey"


def mailbox_address(value):
    from email.headerregistry import Address

    addr = (value or {}).get("emailAddress") or {}
    if not addr.get("address"):
        return ""
    return str(Address(display_name=addr.get("name", ""), addr_spec=addr["address"]))


class Delta(ObjectMirror):
    def __init__(self, session, folder):
        self.path = session.store
        super().__init__(session)
        self.folder = folder

    def original(self, box, blob, limit, revision=None):
        return self.session.original(box, blob, limit, revision)

    def drop_member(self, box, id):
        self.db.execute(
            "DELETE FROM members WHERE box=? AND uid=(SELECT uid FROM emails WHERE id=?)",
            (box, id),
        )

    def summary(self, obj, box):
        id = obj["id"]
        if "@removed" in obj:
            self.drop_member(box, id)
            return
        if not all(
            prop in obj
            for prop in (
                "parentFolderId",
                "receivedDateTime",
                "subject",
                "isRead",
                "changeKey",
            )
        ):
            try:
                obj = self.session.http(
                    self.session.message(box, id, "?$select=" + FIELDS)
                )
            except GraphError as e:
                if e.status != 404:
                    raise
                self.drop_member(box, id)
                return
        if obj["parentFolderId"] != box:
            self.drop_member(box, id)
            return
        msg = EmailMessage(policy=policy.SMTP)
        msg["Subject"] = obj.get("subject") or ""
        if author := mailbox_address(obj.get("from")):
            msg["From"] = author
        for name, key in [("To", "toRecipients"), ("Cc", "ccRecipients")]:
            values = [s for x in obj.get(key, []) if (s := mailbox_address(x))]
            if values:
                msg[name] = ", ".join(values)
        if mid := obj.get("internetMessageId"):
            msg["Message-ID"] = mid
        date = obj.get("sentDateTime") or obj["receivedDateTime"]
        msg["Date"] = email.utils.format_datetime(datetime.datetime.fromisoformat(date))
        flags = {}
        if obj["isRead"]:
            flags["$seen"] = True
        if obj.get("flag", {}).get("flagStatus") == "flagged":
            flags["$flagged"] = True
        self.store(
            [
                dict(
                    id=id,
                    mailboxIds={box: True},
                    keywords=flags,
                    blobId=id,
                    objectRevision=obj["changeKey"],
                    size=0,
                    headers=[dict(name=k, value=str(v)) for k, v in msg.items()],
                    receivedAt=obj["receivedDateTime"],
                )
            ]
        )

    def sync(self):
        self.session.permitted("read")
        box, _ = self.box(self.folder)
        # An old delta link retains its original $select, which omitted changeKey.
        slot = "delta:v2:" + box
        link = self.meta(slot)
        while True:
            rebuild = not link
            if rebuild:
                self.db.execute("DELETE FROM members WHERE box=?", (box,))
                link = (
                    self.session.path
                    + "/mailFolders/"
                    + quote(box, safe="")
                    + "/messages/delta?$select="
                    + FIELDS
                )
            try:
                for page in self.session.pages(link):
                    for item in page["value"]:
                        self.summary(item, box)
                final = page.get("@odata.deltaLink")
                if not final:
                    raise GraphError(
                        500,
                        "missingDeltaLink",
                        "The server did not finish this folder snapshot",
                    )
                self.put(slot, final)
                self.put("syncMode:" + box, "rebuild" if rebuild else "delta")
                self.db.commit()
                return
            except GraphError as error:
                if not rebuild and (
                    error.status == 410
                    or error.kind
                    in ("syncStateNotFound", "SyncStateNotFound", "resyncRequired")
                ):
                    link = None
                    continue
                raise

    def selected(self, req):
        box, epoch = self.box(req["folder"])
        row = self.db.execute(
            "SELECT id FROM emails WHERE uid=?", (req["uid"],)
        ).fetchone()
        if epoch != req["epoch"] or not row:
            raise GraphError(404, "notFound", "The cached mailbox identity changed")
        remote = self.session.http(
            self.session.message(
                box, row[0], "?$select=id,parentFolderId,isRead,flag,changeKey"
            )
        )
        if remote["parentFolderId"] != box:
            raise GraphError(409, "moved", "The message is no longer in this mailbox")
        return remote
