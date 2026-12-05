"""Microsoft Graph v1.0 transport for an explicitly selected delegated mailbox."""

import base64
import fcntl
import http.client
import os
import sqlite3
import ssl
import sys
import time
from urllib.parse import quote, urlencode, urlsplit


class GraphError(MailServiceError):
    def __init__(self, status, code, detail=""):
        self.status = status
        super().__init__(code, detail)


class Graph:
    def __init__(self):
        self.root = os.environ["GDS_MAIL_GRAPH_URL"].rstrip("/")
        self.origin = urlsplit(self.root)
        self.owner = os.environ["GDS_MAIL_GRAPH_OWNER"]
        self.mailbox = os.environ.get("GDS_MAIL_GRAPH_MAILBOX")
        self.account = self.mailbox or self.owner
        self.path = "/users/" + quote(self.mailbox, safe="") if self.mailbox else "/me"
        self.token = os.environ["GDS_MAIL_GRAPH_TOKEN"]
        self.store = os.environ["GDS_MAIL_GRAPH_STORE"]
        self._boxes = None
        roles = json.loads(os.environ["GDS_MAIL_GRAPH_CONFIG"])
        granted = {
            s.split("/")[-1].casefold()
            for s in os.environ.get("GDS_MAIL_GRAPH_SCOPES", "").split()
        }
        suffix = ".shared" if self.mailbox else ""

        def allows(permission):
            return (
                permission + suffix in granted
                or not self.mailbox
                and permission + ".shared" in granted
            )

        self.read = allows("mail.read") or allows("mail.readwrite")
        self.write = roles["write"] and allows("mail.readwrite")
        self.send = roles["send"] and allows("mail.send")

    def permitted(self, kind):
        if not getattr(self, kind):
            raise GraphError(
                403,
                "missingDelegatedScope",
                "Grant delegated mail "
                + kind
                + " permission for this mailbox in Account settings",
            )

    def holdoff(self, seconds=None):
        with open(self.store + ".retry", "a+") as handle:
            fcntl.flock(handle, fcntl.LOCK_EX)
            handle.seek(0)
            until = float(handle.read().strip() or 0)
            if seconds is not None:
                until = max(until, time.time() + seconds)
                handle.seek(0)
                handle.truncate()
                handle.write(str(until))
                handle.flush()
        return max(0, until - time.time())

    def http(
        self,
        path,
        method="GET",
        data=None,
        mime="application/json",
        binary=False,
        limit=64 * 1024 * 1024,
        expected=None,
        etag=None,
    ):
        url = urlsplit(
            path if path.startswith(("https://", "http://")) else self.root + path
        )
        if (
            (url.scheme, url.netloc) != (self.origin.scheme, self.origin.netloc)
            or not url.path.startswith(self.origin.path + "/")
            or url.fragment
        ):
            raise GraphError(
                400,
                "unsafeLink",
                "Graph returned a link outside its configured origin and API",
            )
        retry = self.holdoff()
        if retry > 0:
            raise GraphError(429, "throttled", f"Retry after {int(retry) + 1} seconds")
        con = (
            http.client.HTTPSConnection(
                url.hostname, url.port, timeout=25, context=ssl.create_default_context()
            )
            if url.scheme == "https"
            else http.client.HTTPConnection(url.hostname, url.port, timeout=25)
        )
        try:
            payload = json.dumps(data).encode() if isinstance(data, dict) else data
            con.request(
                method,
                url.path + ("?" + url.query if url.query else ""),
                payload,
                {
                    **({"If-Match": etag} if etag else {}),
                    "Authorization": "Bearer " + self.token,
                    "Prefer": 'IdType="ImmutableId"',
                    "Accept": "*/*" if binary else "application/json",
                    "Content-Type": mime,
                },
            )
            res = con.getresponse()
            if res.status in (429, 503):
                delay = retry_after_seconds(res.getheader("Retry-After", ""))
                self.holdoff(delay)
                code = "throttled" if res.status == 429 else "serviceUnavailable"
                raise GraphError(res.status, code, f"Retry after {int(delay)} seconds")
            if res.status >= 300:
                try:
                    error = json.loads(res.read(32768)).get("error", {})
                except (ValueError, UnicodeError):
                    error = {}
                raise GraphError(
                    res.status,
                    error.get("code", "HTTP " + str(res.status)),
                    error.get("message", "Microsoft Graph request declined"),
                )
            if expected is not None and res.status != expected:
                raise GraphError(
                    502, "unexpectedStatus", "Unexpected response to Graph submission"
                )
            content = res.read(limit + 1)
            if len(content) > limit:
                raise GraphError(413, "tooLarge", "Response exceeds 64 MiB")
            return content if binary else (json.loads(content) if content else {})
        finally:
            con.close()

    def pages(self, address):
        seen = set()
        while address:
            if address in seen:
                raise GraphError(500, "pagingLoop")
            seen.add(address)
            result = self.http(address)
            yield result
            address = result.get("@odata.nextLink")

    def check_owner(self):
        info = self.http("/me?$select=id,mail,userPrincipalName")
        if self.owner.casefold() not in {
            (info.get(k) or "").casefold() for k in ("mail", "userPrincipalName")
        }:
            raise GraphError(
                403, "accountMismatch", "The browser authorized a different mailbox"
            )
        self.permitted("read")
        self.http(self.path + "/mailFolders/inbox?$select=id")
        return info["id"]

    def boxes(self, refresh=False):
        if self._boxes is not None and not refresh:
            return self._boxes
        self.permitted("read")
        known = {}
        out = {}
        folders = self.path + "/mailFolders"
        fields = "?$select=id,displayName,parentFolderId,childFolderCount"
        pending = [folders]

        def remember(folder):
            key = folder["id"]
            if key in out:
                return
            out[key] = dict(
                id=key,
                name=folder["displayName"],
                role=known.get(key),
                parentId=folder.get("parentFolderId"),
                myRights={"mayReadItems": True},
            )
            if folder.get("childFolderCount", 0):
                pending.append(folders + "/" + quote(key, safe="") + "/childFolders")

        for alias, role in [
            ("inbox", "inbox"),
            ("sentitems", "sent"),
            ("drafts", "drafts"),
            ("junkemail", "junk"),
            ("deleteditems", "trash"),
            ("archive", "archive"),
        ]:
            try:
                folder = self.http(folders + "/" + alias + fields)
                known[folder["id"]] = role
                if self.mailbox:
                    # A delegate may open Inbox directly even when its parent cannot be listed.
                    remember(folder)
            except GraphError as e:
                if e.status not in (403, 404) or role == "inbox":
                    raise
        while pending:
            try:
                for page in self.pages(pending.pop() + fields + "&$top=100"):
                    for folder in page["value"]:
                        remember(folder)
            except GraphError as error:
                if not self.mailbox or error.status not in (403, 404):
                    raise
        self._boxes = out
        return out

    def message(self, box, id, tail=""):
        return (
            self.path
            + "/mailFolders/"
            + quote(box, safe="")
            + "/messages/"
            + quote(id, safe="")
            + tail
        )

    def original(self, box, id, limit=64 * 1024 * 1024, revision=None):
        self.permitted("read")
        wire = self.http(self.message(box, id, "/$value"), binary=True, limit=limit)
        # The MIME response need not include a changeKey. Confirm the version
        # after the download so a concurrent edit cannot attach the wrong body.
        if revision is not None:
            current = self.http(self.message(box, id, "?$select=changeKey"))
            if current.get("changeKey") != revision:
                raise GraphError(
                    409,
                    "messageChanged",
                    "Refresh this folder to read the updated message",
                )
        return wire
