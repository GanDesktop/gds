"""Reconcile the account-wide JMAP Email state and its mailbox memberships."""


class Mirror(ObjectMirror):
    props = ["id", "mailboxIds", "keywords", "blobId", "size", "headers", "receivedAt"]

    @property
    def path(self):
        return os.environ["GDS_MAIL_JMAP_MIRROR"]

    def forget(self, ids):
        self.db.executemany(
            "DELETE FROM members WHERE uid=(SELECT uid FROM emails WHERE id=?)",
            [(i,) for i in ids],
        )
        self.db.executemany(
            "UPDATE emails SET item=NULL WHERE id=?", [(i,) for i in ids]
        )

    def rebuild(self):
        # Bracket the query with the Email state. /changes afterwards catches modifications
        # during the snapshot, including expunges between a query and its following get.
        initial = self.session.call("Email/get", ids=[], properties=["id"])["state"]
        self.db.execute("DELETE FROM members")
        self.db.execute("UPDATE emails SET item=NULL")
        position, query_state = 0, None
        while True:
            page = self.session.call(
                "Email/query",
                sort=[{"property": "receivedAt", "isAscending": True}],
                position=position,
                limit=self.session.limit,
            )
            if query_state is not None and page["queryState"] != query_state:
                raise JmapError(
                    "stateMismatch",
                    "Mailbox changed during full rebuild. Retry synchronization",
                )
            query_state = page["queryState"]
            ids = page["ids"]
            self.store(self.session.get(ids, self.props))
            if not ids:
                break
            position += len(ids)
        return initial

    def sync(self):
        state = self.meta("state")
        rebuilt = False
        while True:
            if state is None:
                state = self.rebuild()
                rebuilt = True
            try:
                part = self.session.call(
                    "Email/changes", sinceState=state, maxChanges=self.session.limit
                )
            except JmapError as error:
                if (
                    error.kind
                    in ("cannotCalculateChanges", "invalidArguments", "HTTP 400")
                    and not rebuilt
                ):
                    state = None
                    continue
                raise
            ids = part["created"] + part["updated"]
            items = self.session.get(ids, self.props)
            self.forget(
                set(ids).difference(item["id"] for item in items)
                | set(part["destroyed"])
            )
            self.store(items)
            after = part["newState"]
            if part["hasMoreChanges"] and state == after:
                raise JmapError("invalidResponse", "Email/changes did not advance")
            state = after
            if not part["hasMoreChanges"]:
                break
        self.put("state", state)
        self.put("syncMode", "rebuild" if rebuilt else "changes")
        self.db.commit()

    def selected(self, req):
        box, epoch = self.box(req["folder"])
        row = self.db.execute(
            "SELECT id FROM emails WHERE uid=?", (req["uid"],)
        ).fetchone()
        if epoch != req["epoch"] or not row:
            raise JmapError("notFound", "The cached mailbox or email identity changed")
        result = self.session.call(
            "Email/get",
            ids=[row[0]],
            properties=["id", "mailboxIds", "keywords", "blobId"],
        )
        if not result["list"] or box not in result["list"][0]["mailboxIds"]:
            raise JmapError("notFound", "The email left this mailbox")
        return box, result["list"][0], result["state"]
