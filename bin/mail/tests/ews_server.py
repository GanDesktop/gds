"""Independent loopback EWS SOAP contract. It never forwards credentials or mail."""

import base64
from contextlib import contextmanager
from email import policy
from email.message import EmailMessage
from email.parser import BytesParser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import secrets
import ssl
import subprocess
import threading
import xml.etree.ElementTree as X
from uuid import uuid4

NS = {
    "s": "http://schemas.xmlsoap.org/soap/envelope/",
    "e": "http://schemas.microsoft.com/exchange/services/2006/errors",
    "m": "http://schemas.microsoft.com/exchange/services/2006/messages",
    "t": "http://schemas.microsoft.com/exchange/services/2006/types",
}
P = "{" + NS["t"] + "}"
M = "{" + NS["m"] + "}"
S = "{" + NS["s"] + "}"
OWNER = "employee@lab.invalid"
SHARED = "service@lab.invalid"
OTHER = "peer@lab.invalid"
LOGIN = "LAB\\employee"
ROLES = {
    "inbox": "Inbox",
    "sentitems": "Sent Items",
    "drafts": "Drafts",
    "junkemail": "Junk Email",
    "deleteditems": "Deleted Items",
    "archive": "Archive",
}


def node(parent, key, val=None, **attrs):
    obj = X.SubElement(parent, key, attrs)
    if val is not None:
        obj.text = str(val)
    return obj


def soap_fault(code, message, backoff_ms=None):
    # Exchange SOAP 1.1 puts its structured error under the unqualified detail.
    env = X.Element(S + "Envelope")
    fault = node(node(env, S + "Body"), S + "Fault")
    node(fault, "faultcode", "a:" + code, **{"xmlns:a": NS["t"]})
    node(fault, "faultstring", "The EWS request failed.")
    detail = node(fault, "detail")
    error = "{" + NS["e"] + "}"
    node(detail, error + "ResponseCode", code)
    node(detail, error + "Message", message)
    if backoff_ms is not None:
        node(
            node(detail, P + "MessageXml"),
            P + "Value",
            backoff_ms,
            Name="BackOffMilliseconds",
        )
    return X.tostring(env, encoding="utf-8", xml_declaration=True)


class Service:
    def __init__(self, root):
        self.root = root
        self.pw = secrets.token_urlsafe(18)
        self.mail = {}
        self.item_types = {}
        self.unavailable_mime = set()
        self.changes = {}
        self.calls = []
        self.sends = []
        self.generation = 1
        self.busy = False
        self.faults = {}
        self.http_failures = {}
        self.write = True
        self.delegate = True
        self.revoked = False
        for owner in (OWNER, SHARED, OTHER):
            for box in ROLES:
                self.changes[self.folder(owner, box)] = []
        self.first = self.add(SHARED, "First")
        self.second = self.add(SHARED, "Second")

    def folder(self, owner, role):
        return owner + "/" + role

    def add(self, owner, subject=None, wire=None, box="inbox", item_type="Message"):
        if wire is None:
            msg = EmailMessage(policy=policy.SMTP)
            msg["From"] = OTHER
            msg["To"] = owner
            msg["Subject"] = subject
            msg["Date"] = "Tue, 10 Mar 2026 08:00:00 +0000"
            msg["Message-ID"] = "<" + str(uuid4()) + "@lab.invalid>"
            msg.set_content("Private EWS body")
            wire = msg.as_bytes()
        key = str(uuid4())
        folder = self.folder(owner, box)
        self.mail[key] = [folder, wire, False, 1]
        self.item_types[key] = item_type
        self.changes[folder].append(("Create", key))
        return key

    def remove(self, key):
        folder = self.mail.pop(key)[0]
        self.changes[folder].append(("Delete", key))

    @contextmanager
    def running(self):
        fixture = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                if self.path != "/EWS/Exchange.asmx":
                    self.send_error(404)
                    return
                expected = (
                    "Basic "
                    + base64.b64encode((LOGIN + ":" + fixture.pw).encode()).decode()
                )
                if self.headers.get("Authorization") != expected or fixture.revoked:
                    self.send_error(401)
                    return
                doc = X.fromstring(self.rfile.read(int(self.headers["Content-Length"])))
                op = next(iter(doc.find("s:Body", NS)))
                name = op.tag.split("}")[-1]
                assert self.headers["SOAPAction"] == '"' + NS["m"] + "/" + name + '"'
                assert (
                    doc.find("s:Header/t:RequestServerVersion", NS).get("Version")
                    == "Exchange2013_SP1"
                )
                assert doc.find("s:Header/t:ExchangeImpersonation", NS) is None
                fixture.calls.append(name)
                failure = fixture.http_failures.pop(name, None)
                if failure:
                    status, retry_after, commit = failure
                    if commit:
                        assert name == "CreateItem"
                        fixture.respond(name, op)
                    self.send_response(status)
                    if retry_after is not None:
                        self.send_header("Retry-After", retry_after)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                fault = fixture.faults.pop(name, None)
                if fault:
                    xml = soap_fault(*fault)
                    self.send_response(500)
                else:
                    xml = fixture.respond(name, op)
                    self.send_response(200)
                self.send_header("Content-Type", "text/xml; charset=utf-8")
                self.send_header("Content-Length", str(len(xml)))
                self.end_headers()
                self.wfile.write(xml)

        host = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        cert = self.root / "cert.pem"
        key = self.root / "key.pem"
        subprocess.run(
            [
                "openssl",
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-noenc",
                "-subj",
                "/CN=ews.local",
                "-addext",
                "subjectAltName=IP:127.0.0.1",
                "-days",
                "2",
                "-keyout",
                str(key),
                "-out",
                str(cert),
            ],
            capture_output=True,
            check=True,
        )
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(cert, key)
        host.socket = ctx.wrap_socket(host.socket, server_side=True)
        self.cert = str(cert)
        self.url = "https://127.0.0.1:" + str(host.server_port) + "/EWS/Exchange.asmx"
        thread = threading.Thread(target=host.serve_forever, daemon=True)
        thread.start()
        try:
            yield self
        finally:
            host.shutdown()
            host.server_close()
            thread.join()

    def respond(self, name, op):
        env = X.Element(S + "Envelope")
        node(
            node(env, S + "Header"),
            P + "ServerVersionInfo",
            MajorVersion="15",
            MinorVersion="2",
            Version="V2018_01_08",
        )
        messages = node(
            node(node(env, S + "Body"), M + name + "Response"), M + "ResponseMessages"
        )

        def reply(code="NoError"):
            r = node(
                messages,
                M + name + "ResponseMessage",
                ResponseClass="Success" if code == "NoError" else "Error",
            )
            node(r, M + "ResponseCode", code)
            return r

        def folder(parent, owner, role):
            f = node(parent, P + "Folder")
            node(f, P + "FolderId", Id=self.folder(owner, role))
            node(f, P + "ParentFolderId", Id=self.folder(owner, "msgfolderroot"))
            node(f, P + "FolderClass", "IPF.Note")
            node(f, P + "DisplayName", ROLES[role])
            rights = node(f, P + "EffectiveRights")
            for k, v in [
                ("CreateContents", self.write),
                ("Modify", self.write),
                ("Read", True),
            ]:
                node(rights, P + k, str(v).lower())

        def summary(parent, key, mime=False):
            where, wire, seen, revision = self.mail[key]
            msg = BytesParser(policy=policy.default).parsebytes(wire)
            m = node(parent, P + self.item_types[key])
            node(m, P + "ItemId", Id=key, ChangeKey=str(revision))
            if mime:
                node(m, P + "MimeContent", base64.b64encode(wire).decode())
                return
            node(m, P + "ParentFolderId", Id=where)
            node(m, P + "Size", len(wire))
            node(m, P + "Subject", msg["Subject"])
            node(m, P + "InternetMessageId", msg["Message-ID"])
            node(m, P + "IsRead", str(seen).lower())
            node(m, P + "DateTimeReceived", "2026-03-10T08:00:00Z")
            for field, header in [
                ("From", "From"),
                ("ToRecipients", "To"),
                ("CcRecipients", "Cc"),
            ]:
                if msg[header]:
                    group = node(m, P + field)
                    for a in msg[header].addresses:
                        node(
                            node(group, P + "Mailbox"), P + "EmailAddress", a.addr_spec
                        )

        if self.busy:
            self.busy = False
            node(
                node(reply("ErrorServerBusy"), M + "MessageXml"),
                P + "Value",
                "1200",
                Name="BackOffMilliseconds",
            )
        elif name in ("GetFolder", "FindFolder"):
            for ref in op.findall(".//t:DistinguishedFolderId", NS):
                owner = ref.findtext("t:Mailbox/t:EmailAddress", namespaces=NS)
                assert owner in (OWNER, SHARED)
                if name == "GetFolder":
                    folder(node(reply(), M + "Folders"), owner, ref.get("Id"))
                else:
                    root = node(
                        reply(), M + "RootFolder", IncludesLastItemInRange="true"
                    )
                    folder(node(root, P + "Folders"), owner, "archive")
        elif name == "SyncFolderItems":
            box = op.find("m:SyncFolderId/t:FolderId", NS).get("Id")
            state = op.findtext("m:SyncState", namespaces=NS)
            current = len(self.changes[box])
            offset = 0
            if state:
                g, offset = map(int, state.split(":"))
                if g != self.generation:
                    reply("ErrorInvalidSyncStateData")
                    return X.tostring(env)
            # Replay a bounded, ordered delta; Create followed by Delete in the same snapshot converges.
            after = min(current, offset + 1)
            r = reply()
            node(r, M + "SyncState", f"{self.generation}:{after}")
            node(r, M + "IncludesLastItemInRange", str(after == current).lower())
            changes = node(r, M + "Changes")
            for kind, key in self.changes[box][offset:after]:
                entry = node(changes, P + kind)
                if kind in ("Create", "Update"):
                    entry = node(entry, P + self.item_types[key])
                node(entry, P + "ItemId", Id=key)
        elif name == "GetItem":
            mime = any(
                f.get("FieldURI") == "item:MimeContent"
                for f in op.findall(".//t:FieldURI", NS)
            )
            for ref in op.findall("m:ItemIds/t:ItemId", NS):
                key = ref.get("Id")
                if key not in self.mail:
                    reply("ErrorItemNotFound")
                    continue
                if mime and key in self.unavailable_mime:
                    reply("ErrorAccessDenied")
                    continue
                summary(node(reply(), M + "Items"), key, mime)
        elif name == "UpdateItem":
            ref = op.find("m:ItemChanges/t:ItemChange/t:ItemId", NS)
            key = ref.get("Id")
            if not self.write:
                reply("ErrorAccessDenied")
            elif ref.get("ChangeKey") != str(self.mail[key][3]):
                reply("ErrorIrresolvableConflict")
            else:
                assert op.get("ConflictResolution") == "NeverOverwrite"
                self.mail[key][2] = op.findtext(".//t:IsRead", namespaces=NS) == "true"
                self.mail[key][3] += 1
                self.changes[self.mail[key][0]].append(("ReadFlagChange", key))
                reply()
        elif name == "CreateItem":
            assert op.get("MessageDisposition") == "SendAndSaveCopy"
            target = op.findtext(
                "m:SavedItemFolderId/t:DistinguishedFolderId/t:Mailbox/t:EmailAddress",
                namespaces=NS,
            )
            m = op.find("m:Items/t:Message", NS)
            assert target == m.findtext(
                "t:From/t:Mailbox/t:EmailAddress", namespaces=NS
            )
            if target == SHARED and not self.delegate:
                reply("ErrorSendAsDenied")
            else:
                raw = base64.b64decode(
                    m.findtext("t:MimeContent", namespaces=NS), validate=True
                )
                msg = BytesParser(policy=policy.default).parsebytes(raw)
                assert msg["From"].addresses[0].addr_spec == target and not msg["Bcc"]
                recipients = [
                    a.addr_spec
                    for k in ("To", "Cc")
                    if msg[k]
                    for a in msg[k].addresses
                ]
                recipients.extend(
                    a.text
                    for a in m.findall("t:BccRecipients/t:Mailbox/t:EmailAddress", NS)
                )
                assert recipients and set(recipients) <= {OWNER, OTHER, SHARED}
                for address in recipients:
                    self.add(address, wire=raw)
                self.add(target, wire=raw, box="sentitems")
                self.sends.append((target, recipients, msg["Subject"]))
                reply()
        elif name == "FindItem":
            target = op.find("m:ParentFolderIds/t:FolderId", NS).get("Id")
            mid = op.find(
                "m:Restriction/t:IsEqualTo/t:FieldURIOrConstant/t:Constant", NS
            ).get("Value")
            matches = [
                k
                for k, (box, wire, _, _) in self.mail.items()
                if box == target
                and BytesParser(policy=policy.default).parsebytes(wire)["Message-ID"]
                == mid
            ]
            items = node(
                node(reply(), M + "RootFolder", IncludesLastItemInRange="true"),
                P + "Items",
            )
            for k in matches:
                summary(items, k)
        else:
            raise AssertionError(name)
        return X.tostring(env, encoding="utf-8", xml_declaration=True)
