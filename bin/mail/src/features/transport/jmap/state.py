"""Persist JMAP object identities and the account-wide Email state atomically.
The native mailbox cache uses a stable positive integer per JMAP Email and an epoch per Mailbox.
"""

import secrets


def box_paths(boxes):
    paths = {}

    def path(key, parents):
        if key in paths:
            return paths[key]
        if key in parents:
            raise JmapError("invalidMailboxTree")
        box = boxes[key]
        part = box["name"].replace("%", "%25").replace("/", "%2F")
        if box.get("role") == "inbox":
            part = "INBOX"
        elif part.upper() == "INBOX":
            part = "%49" + part[1:]
        parent = box.get("parentId")
        result = path(parent, parents | {key}) + "/" + part if parent in boxes else part
        paths[key] = result
        return result

    for key in boxes:
        path(key, set())
    if len(set(paths.values())) != len(paths):
        raise JmapError("ambiguousMailboxPath")
    return paths


def catalog(boxes):
    paths = box_paths(boxes)
    roles = {
        "junk": "Junk",
        "trash": "Trash",
        "archive": "Archive",
        "sent": "Sent",
        "drafts": "Drafts",
        "all": "All",
        "important": "Important",
    }
    return [
        dict(
            name=paths[key],
            delimiter="/",
            selectable=box["myRights"]["mayReadItems"],
            subscribed=box.get("isSubscribed"),
            flags=["\\" + roles[box["role"]]] if box.get("role") in roles else [],
        )
        for key, box in boxes.items()
    ]


class Mirror:
    props = ["id", "mailboxIds", "keywords", "blobId", "size", "headers", "receivedAt"]

    def __init__(self, session):
        self.session = session
        self.db = sqlite3.connect(os.environ["GDS_MAIL_JMAP_MIRROR"], timeout=15)
        self.db.executescript("""
            CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS emails(uid INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL,
                item TEXT);
            CREATE TABLE IF NOT EXISTS members(box TEXT,uid INTEGER,PRIMARY KEY(box,uid));
            CREATE TABLE IF NOT EXISTS boxes(id TEXT PRIMARY KEY,epoch INTEGER UNIQUE NOT NULL);
        """)
        account = self.meta("account")
        if account and account != session.account:
            raise JmapError(
                "accountChanged", "Select the new JMAP account ID explicitly"
            )
        self.put("account", session.account)
        self.boxes = session.boxes()
        self.paths = box_paths(self.boxes)
        existing = {row[0] for row in self.db.execute("SELECT id FROM boxes")}
        for key in self.boxes.keys() - existing:
            while not self.db.execute(
                "INSERT OR IGNORE INTO boxes VALUES(?,?)",
                (key, secrets.randbelow(2**32 - 1) + 1),
            ).rowcount:
                pass

    def meta(self, k):
        row = self.db.execute("SELECT v FROM meta WHERE k=?", (k,)).fetchone()
        return row[0] if row else None

    def put(self, k, v):
        self.db.execute("INSERT OR REPLACE INTO meta VALUES(?,?)", (k, v))

    def box(self, name):
        key = next((k for k, path in self.paths.items() if path == name), None)
        if not key:
            raise JmapError("notFound", "Mailbox no longer exists")
        return key, self.db.execute(
            "SELECT epoch FROM boxes WHERE id=?", (key,)
        ).fetchone()[0]

    def store(self, items):
        for item in items:
            raw = json.dumps(item, separators=(",", ":"))
            old = self.db.execute(
                "UPDATE emails SET item=? WHERE id=? RETURNING uid", (raw, item["id"])
            ).fetchone()
            uid = (
                old[0]
                if old
                else self.db.execute(
                    "INSERT INTO emails(id,item) VALUES(?,?)", (item["id"], raw)
                ).lastrowid
            )
            if uid > 2**32 - 1:
                raise JmapError("identityLimit")
            self.db.execute("DELETE FROM members WHERE uid=?", (uid,))
            self.db.executemany(
                "INSERT INTO members VALUES(?,?)",
                [(box, uid) for box in item["mailboxIds"]],
            )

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

    def project(self, req):
        self.sync()
        key, epoch = self.box(req["folder"])
        known = set(req.get("known", [])) if req.get("epoch") == epoch else set()
        flags, headers, live = {}, [], set()
        blobs = {}
        for uid, encoded in self.db.execute(
            """SELECT uid,item FROM members JOIN emails USING(uid)
                 WHERE box=? ORDER BY uid""",
            (key,),
        ):
            obj = json.loads(encoded)
            live.add(uid)
            current = mail_flags(obj)
            blobs[uid] = (obj["blobId"], obj["size"], obj["receivedAt"])
            if uid in known:
                flags[uid] = current
            else:
                header = (
                    b"".join(
                        (v["name"] + ": " + v["value"].lstrip(" \t") + "\r\n").encode()
                        for v in obj["headers"]
                    )
                    + b"\r\n"
                )
                headers.append(
                    dict(
                        uid=uid,
                        object_identity=hashlib.sha256(obj["id"].encode()).hexdigest()[
                            :32
                        ],
                        header=base64.b64encode(header).decode(),
                        size=obj["size"],
                        flags=current,
                    )
                )
        latest = sorted(live, reverse=True)[:20]
        page = sorted(set(latest) | (live - known), reverse=True)
        update = dict(
            epoch=epoch,
            count=len(live),
            older=False,
            page_uids=page,
            checkpoint=max(live | {req.get("high") or 0}),
            catch_up=None,
            flags=flags,
            deleted=sorted(known - live),
            headers=headers,
            bodies=[],
        )
        if req.get("download"):
            import datetime

            through = req.get("through", 0) if req.get("epoch") == epoch else 0
            before = req.get("before")
            days = req.get("days")
            cutoff = (
                datetime.datetime.now(datetime.timezone.utc)
                - datetime.timedelta(days=days)
                if days
                else None
            )
            ids = sorted(
                (
                    uid
                    for uid in live
                    if uid > through
                    and (before is None or uid < before)
                    and (
                        not cutoff
                        or datetime.datetime.fromisoformat(blobs[uid][2]) >= cutoff
                    )
                ),
                reverse=True,
            )
            latest = ids[:20]
            update.update(
                page_uids=latest, headers=[], flags={}, deleted=[], older=len(ids) > 20
            )
        else:
            ids = latest
        blocked, deferred = [], False
        if req.get("prefetch") or req.get("download"):
            remaining = 16 * 1024 * 1024
            cached = set(req.get("bodies", [])) if req.get("epoch") == epoch else set()
            for uid in latest:
                blob, size, _ = blobs[uid]
                if uid in cached:
                    continue
                if size > 8 * 1024 * 1024:
                    blocked.append(uid)
                    continue
                if size > remaining:
                    deferred = True
                    break
                raw = self.session.original(blob)
                remaining -= len(raw)
                update["bodies"].append(
                    dict(uid=uid, raw=base64.b64encode(raw).decode())
                )
        return (
            dict(update=update, older=len(ids) > 20, blocked=blocked, deferred=deferred)
            if req.get("download")
            else update
        )


def mail_flags(obj):
    flags = {
        "$seen": "\\Seen",
        "$flagged": "\\Flagged",
        "$answered": "\\Answered",
        "$draft": "\\Draft",
    }
    return [flags.get(s, s) for s in obj["keywords"]]
