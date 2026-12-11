"""Exchange Server EWS SOAP 1.1. Only the configured origin receives the account password."""

import base64
import http.client
import json
import os
import ssl
import sys
import time
import xml.etree.ElementTree as ET
from urllib.parse import urlsplit

S = "http://schemas.xmlsoap.org/soap/envelope/"
M = "http://schemas.microsoft.com/exchange/services/2006/messages"
T = "http://schemas.microsoft.com/exchange/services/2006/types"
E = "http://schemas.microsoft.com/exchange/services/2006/errors"
for prefix, namespace in [("s", S), ("m", M), ("t", T)]:
    ET.register_namespace(prefix, namespace)


def tag(ns, name):
    return "{" + ns + "}" + name


def sub(node, ns, name, content=None, **attrs):
    child = ET.SubElement(node, tag(ns, name), attrs)
    if content is not None:
        child.text = str(content)
    return child


def value(node, ns, name, default=""):
    return node.findtext(tag(ns, name), default)


class EwsError(MailServiceError):
    pass


class Exchange:
    def __init__(self):
        self.cfg = json.loads(os.environ["GDS_MAIL_EWS_CONFIG"])
        self.url = urlsplit(self.cfg["url"])
        self.store = os.environ["GDS_MAIL_EWS_STORE"]
        self.account = self.cfg.get("mailbox") or os.environ["GDS_MAIL_EWS_OWNER"]
        self.auth = base64.b64encode(
            (self.cfg["user"] + ":" + os.environ["GDS_MAIL_EWS_PASSWORD"]).encode()
        ).decode()
        self._boxes = None
        self.version = {}

    def wait(self, seconds=None):
        return retry_window(self.store + ".retry", seconds)

    def folder_ref(self, node, id, distinguished=False):
        e = sub(
            node, T, "DistinguishedFolderId" if distinguished else "FolderId", Id=id
        )
        if distinguished:
            sub(sub(e, T, "Mailbox"), T, "EmailAddress", self.account)
        return e

    @staticmethod
    def shape(node, name, fields):
        shape = sub(node, M, name)
        sub(shape, T, "BaseShape", "IdOnly")
        if fields:
            more = sub(shape, T, "AdditionalProperties")
            for path in fields:
                sub(more, T, "FieldURI", FieldURI=path)

    def request(self, name, build, attributes=None):
        delay = self.wait()
        if delay:
            raise EwsError("ErrorServerBusy", f"Retry after {int(delay) + 1} seconds")
        root = ET.Element(tag(S, "Envelope"))
        sub(
            sub(root, S, "Header"),
            T,
            "RequestServerVersion",
            Version="Exchange2013_SP1",
        )
        op = sub(sub(root, S, "Body"), M, name, **(attributes or {}))
        build(op)
        url = self.url
        socket = (
            http.client.HTTPSConnection(
                url.hostname, url.port, timeout=25, context=ssl.create_default_context()
            )
            if url.scheme == "https"
            else http.client.HTTPConnection(url.hostname, url.port, timeout=25)
        )
        try:
            socket.request(
                "POST",
                url.path,
                ET.tostring(root, encoding="utf-8", xml_declaration=True),
                {
                    "Content-Type": "text/xml; charset=utf-8",
                    "SOAPAction": '"' + M + "/" + name + '"',
                    "Authorization": "Basic " + self.auth,
                },
            )
            reply = socket.getresponse()
            if reply.status in (401, 403):
                raise EwsError(
                    "Unauthorized" if reply.status == 401 else "ErrorAccessDenied",
                    "The EWS endpoint rejected this account",
                )
            if reply.status in (429, 503):
                self.wait(retry_after_seconds(reply.getheader("Retry-After", "")))
                if reply.status == 503:
                    # A gateway can send 503 after Exchange commits a write.
                    raise EwsError("UnexpectedHTTP", "HTTP 503 Service Unavailable")
                raise EwsError("ErrorServerBusy", "HTTP 429: the EWS endpoint requested backoff")
            if reply.status not in (200, 500):
                raise EwsError("UnexpectedHTTP", f"HTTP {reply.status}")
            raw = reply.read(90 * 1024 * 1024 + 1)
            if len(raw) > 90 * 1024 * 1024:
                raise EwsError("tooLarge", "EWS response exceeds the local limit")
            doc = ET.fromstring(raw)
        finally:
            socket.close()
        info = doc.find("./" + tag(S, "Header") + "/" + tag(T, "ServerVersionInfo"))
        if info is not None:
            self.version = dict(info.attrib)
        fault = doc.find("./" + tag(S, "Body") + "/" + tag(S, "Fault"))
        if fault is not None:
            self.failure(fault)
        block = doc.find(
            "./"
            + tag(S, "Body")
            + "/"
            + tag(M, name + "Response")
            + "/"
            + tag(M, "ResponseMessages")
        )
        if block is None or not len(block):
            raise EwsError("invalidResponse", "Missing EWS " + name + " response")
        return list(block)

    def failure(self, reply):
        code = (
            reply.findtext("detail/" + tag(E, "ResponseCode"))
            or reply.findtext(".//" + tag(M, "ResponseCode"))
            or reply.findtext(".//" + tag(T, "ResponseCode"))
            or "SoapFault"
        )
        detail = (
            reply.findtext("detail/" + tag(E, "Message"))
            or reply.findtext(".//" + tag(M, "MessageText"))
            or reply.findtext("faultstring")
            or ""
        )
        if code == "ErrorServerBusy":
            after = next(
                (
                    node.text
                    for node in reply.iter()
                    if node.get("Name") == "BackOffMilliseconds"
                ),
                "30000",
            )
            try:
                wait = max(0.1, int(after) / 1000)
            except (ValueError, TypeError):
                wait = 30
            self.wait(wait)
        raise EwsError(code, detail)

    def require(self, reply):
        if (
            reply.get("ResponseClass") != "Success"
            or value(reply, M, "ResponseCode") != "NoError"
        ):
            self.failure(reply)
        return reply

    def one(self, name, build, attributes=None):
        return self.require(self.request(name, build, attributes)[0])

    def boxes(self, refresh=False):
        if self._boxes is not None and not refresh:
            return self._boxes
        roles = {
            "inbox": "inbox",
            "sentitems": "sent",
            "drafts": "drafts",
            "junkemail": "junk",
            "deleteditems": "trash",
        }
        fields = [
            "folder:DisplayName",
            "folder:ParentFolderId",
            "folder:FolderClass",
            "folder:EffectiveRights",
        ]

        def known(op):
            self.shape(op, "FolderShape", fields)
            refs = sub(op, M, "FolderIds")
            for k in roles:
                self.folder_ref(refs, k, True)

        result = {}

        def add(f, role):
            id = f.find(tag(T, "FolderId")).get("Id")
            parent = f.find(tag(T, "ParentFolderId"))
            rights = f.find(tag(T, "EffectiveRights"))

            def may(k):
                return (
                    value(rights, T, k).lower() == "true"
                    if rights is not None
                    else None
                )

            existing = result.get(id, {})
            result[id] = dict(
                id=id,
                name=value(f, T, "DisplayName"),
                parentId=parent.get("Id") if parent is not None else None,
                role=role or existing.get("role"),
                myRights={
                    "mayReadItems": may("Read") is True,
                    "mayAddItems": may("CreateContents"),
                    "mayModify": may("Modify"),
                },
            )

        replies = self.request("GetFolder", known)
        if len(replies) != len(roles):
            if len(replies) == 1:
                self.require(replies[0])
            raise EwsError("invalidResponse")
        for name, reply in zip(roles, replies):
            try:
                self.require(reply)
            except EwsError as e:
                if name == "inbox" or e.kind not in (
                    "ErrorAccessDenied",
                    "ErrorFolderNotFound",
                ):
                    raise
                continue
            for f in reply.find(tag(M, "Folders")):
                add(f, roles[name])
        offset = 0
        while True:

            def search(op):
                self.shape(op, "FolderShape", fields)
                sub(
                    op,
                    M,
                    "IndexedPageFolderView",
                    MaxEntriesReturned="100",
                    Offset=str(offset),
                    BasePoint="Beginning",
                )
                self.folder_ref(sub(op, M, "ParentFolderIds"), "msgfolderroot", True)

            try:
                reply = self.one("FindFolder", search, {"Traversal": "Deep"})
            except EwsError as e:
                if e.kind == "ErrorAccessDenied" and result:
                    break
                raise
            page = reply.find(tag(M, "RootFolder"))
            for f in page.find(tag(T, "Folders")):
                if (
                    value(f, T, "FolderClass", "IPF.Note")
                    .lower()
                    .startswith("ipf.note")
                ):
                    add(f, None)
            if page.get("IncludesLastItemInRange", "false").lower() == "true":
                break
            after = int(page.get("IndexedPagingOffset", "0"))
            if after <= offset:
                raise EwsError("invalidPagingOffset")
            offset = after
        self._boxes = result
        return result

    def get_items(self, ids, fields):
        def get(op):
            self.shape(op, "ItemShape", fields)
            refs = sub(op, M, "ItemIds")
            for id in ids:
                sub(refs, T, "ItemId", Id=id)

        replies = self.request("GetItem", get)
        if len(replies) != len(ids):
            if len(replies) == 1:
                self.require(replies[0])
            raise EwsError("invalidResponse")
        for id, reply in zip(ids, replies):
            try:
                self.require(reply)
            except EwsError as e:
                if e.kind == "ErrorItemNotFound":
                    yield id, None
                    continue
                raise
            item = next(iter(reply.find(tag(M, "Items"))))
            if item.find(tag(T, "ItemId")).get("Id") != id:
                raise EwsError("invalidResponse", "Unexpected Exchange item identity")
            yield id, item

    def original(self, id, limit=64 * 1024 * 1024, revision=None):
        _, item = next(self.get_items([id], ["item:MimeContent"]))
        if item is None:
            raise EwsError("ErrorItemNotFound")
        if revision and item.find(tag(T, "ItemId")).get("ChangeKey") != revision:
            raise EwsError("ErrorStaleObject", "The message changed; refresh its folder")
        encoded = value(item, T, "MimeContent")
        raw = base64.b64decode("".join(encoded.split()), validate=True)
        if len(raw) > limit:
            raise EwsError("tooLarge", "MIME exceeds the local download limit")
        if not raw:
            raise EwsError("invalidResponse", "Missing EWS MIME")
        return raw
