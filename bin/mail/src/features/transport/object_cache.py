"""Stable native mailbox identities and MIME summaries for object-based mail services."""

import base64
import datetime
import email.utils
import hashlib
import http.client
import json
import os
import secrets
import sqlite3
from xml.etree.ElementTree import ParseError


class MailServiceError(Exception):
    def __init__(self, kind, detail=""):
        self.kind = kind
        super().__init__(kind + (": " + str(detail)[:300] if detail else ""))


def retry_after_seconds(raw):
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


def box_paths(boxes):
    paths = {}

    def path(key, parents):
        if key in paths:
            return paths[key]
        if key in parents:
            raise MailServiceError("invalidMailboxTree")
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
        raise MailServiceError("ambiguousMailboxPath")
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


def mail_flags(obj):
    flags = {
        "$seen": "\\Seen",
        "$flagged": "\\Flagged",
        "$answered": "\\Answered",
        "$draft": "\\Draft",
    }
    return [flags.get(s, s) for s in obj["keywords"]]


class ObjectMirror:
    def __init__(self, session):
        self.session = session
        self.db = sqlite3.connect(self.path, timeout=15)
        self.db.executescript("""
            CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS emails(uid INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL,
                item TEXT);
            CREATE TABLE IF NOT EXISTS members(box TEXT,uid INTEGER,PRIMARY KEY(box,uid));
            CREATE TABLE IF NOT EXISTS boxes(id TEXT PRIMARY KEY,epoch INTEGER UNIQUE NOT NULL);
        """)
        account = self.meta("account")
        if account and account != session.account:
            raise MailServiceError(
                "accountChanged", "Configure the changed account explicitly"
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
            raise MailServiceError("notFound", "Mailbox no longer exists")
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
                raise MailServiceError("identityLimit")
            self.db.execute("DELETE FROM members WHERE uid=?", (uid,))
            self.db.executemany(
                "INSERT INTO members VALUES(?,?)",
                [(box, uid) for box in item["mailboxIds"]],
            )

    def original(self, box, blob, limit, revision=None):
        return self.session.original(blob, limit)

    def project(self, req):
        self.sync()
        key, epoch = self.box(req["folder"])
        known = set(req.get("known", [])) if req.get("epoch") == epoch else set()
        versions = req.get("object_versions", {})
        revised = set()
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
            revision = obj.get("objectRevision")
            blobs[uid] = (obj["blobId"], obj["size"], obj["receivedAt"], revision)
            if uid in known and revision and versions.get(str(uid)) != revision:
                revised.add(uid)
            if uid in known and uid not in revised:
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
                        object_revision=revision,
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
            page_ids = set(latest)
            update.update(
                page_uids=latest,
                headers=[h for h in headers if h["uid"] in page_ids],
                flags={},
                deleted=[],
                older=len(ids) > 20,
            )
        else:
            ids = latest
        blocked, deferred = [], False
        if req.get("prefetch") or req.get("download"):
            remaining = 16 * 1024 * 1024
            cached = set(req.get("bodies", [])) if req.get("epoch") == epoch else set()
            cached.difference_update(revised)
            for uid in latest:
                blob, size, _, revision = blobs[uid]
                if uid in cached:
                    continue
                if size > 8 * 1024 * 1024:
                    blocked.append(uid)
                    continue
                if size > remaining:
                    deferred = True
                    break
                try:
                    raw = self.original(key, blob, min(remaining, 8 * 1024 * 1024), revision)
                except (MailServiceError, OSError, http.client.HTTPException, ValueError, ParseError) as error:
                    if not isinstance(error, MailServiceError) or error.kind != "tooLarge":
                        # A speculative fetch must not prevent committing metadata
                        # that invalidates an old cached original. An explicit read retries.
                        if revised and req.get("prefetch"):
                            break
                        raise
                    if remaining < 8 * 1024 * 1024:
                        deferred = True
                        break
                    blocked.append(uid)
                    continue
                remaining -= len(raw)
                update["bodies"].append(
                    dict(uid=uid, raw=base64.b64encode(raw).decode())
                )
        return (
            dict(update=update, older=len(ids) > 20, blocked=blocked, deferred=deferred)
            if req.get("download")
            else update
        )
