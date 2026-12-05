"""Independent, in-process Microsoft Graph contract server and delegated PKCE issuer.
All addresses are fixture identities. No Microsoft services or external SMTP are contacted.
"""

import base64
import datetime
from email.utils import format_datetime
import contextlib
import hashlib
import http.server
import json
import secrets
import threading
from email import policy
from email.message import EmailMessage
from email.parser import BytesParser
from urllib.parse import parse_qs, urlencode, unquote, urlsplit

TENANT = "f153d944-3874-4307-8c28-6a4ed86eefde"
OWNER = "reader@graph.example.org"
SHARED = "team@graph.example.org"
OTHER = "recipient@graph.example.org"
BOXES = ["inbox", "sentitems", "drafts", "deleteditems", "junkemail", "archive"]


class Fixture:
    def __init__(self):
        self.browser_mail = OWNER
        self.browser_upn = OWNER
        self.codes = {}
        self.tokens = {}
        self.refresh = {}
        self.revoked = set()
        self.records = {k: {} for k in [OWNER, SHARED, OTHER]}
        self.changes = {}
        self.requests = []
        self.submitted = []
        self.send_as = True
        self.delay_sent = False
        self.busy_status = None
        self.busy_after_delivery = False
        self.expired = False
        self.force_readonly = False
        self.shared_folders = None
        self.delta_starts = []
        self.revise_on_read = None
        self.lifetime = 120
        self.add(SHARED, "First")
        self.add(SHARED, "Second")

    def add(self, target, title=None, raw=None, folder="inbox"):
        if raw is None:
            msg = EmailMessage(policy=policy.SMTP)
            msg["From"] = OTHER
            msg["To"] = target
            msg["Subject"] = title
            msg["Message-ID"] = "<" + secrets.token_hex(8) + "@graph.example.org>"
            msg.set_content("Private Graph body " + title)
            raw = msg.as_bytes()
        msg = BytesParser(policy=policy.default).parsebytes(raw)
        id = secrets.token_urlsafe(10)

        def addr(k):
            return (
                [
                    {"emailAddress": {"name": a.display_name, "address": a.addr_spec}}
                    for a in msg[k].addresses
                ]
                if msg[k]
                else []
            )

        obj = {
            "id": id,
            "changeKey": secrets.token_urlsafe(12),
            "parentFolderId": folder,
            "subject": str(msg["Subject"]),
            "from": addr("From")[0],
            "toRecipients": addr("To"),
            "ccRecipients": addr("Cc"),
            "internetMessageId": str(msg["Message-ID"]),
            "receivedDateTime": "2026-01-01T08:00:00Z",
            "sentDateTime": "2026-01-01T08:00:00Z",
            "isRead": False,
            "flag": {"flagStatus": "notFlagged"},
        }
        self.records[target][id] = (obj, raw)
        self.changes.setdefault((target, folder), []).append(obj.copy())
        return id

    def revise(self, target, id, subject, body):
        obj, raw = self.records[target][id]
        msg = BytesParser(policy=policy.SMTP).parsebytes(raw)
        msg.replace_header("Subject", subject)
        msg.set_content(body)
        obj.update(subject=subject, changeKey=secrets.token_urlsafe(12))
        self.records[target][id] = (obj, msg.as_bytes(policy=policy.SMTP))
        # A delta page may provide only a changed field plus the immutable ID.
        self.changes[(target, obj["parentFolderId"])].append(
            {"id": id, "changeKey": obj["changeKey"]}
        )

    def remove(self, target, id):
        obj, _ = self.records[target].pop(id)
        self.changes[(target, obj["parentFolderId"])].append(
            {"id": id, "@removed": {"reason": "deleted"}}
        )

    @contextlib.contextmanager
    def running(self):
        fixture = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def reply(self, status, obj=None, **headers):
                body = (
                    (obj if isinstance(obj, bytes) else json.dumps(obj).encode())
                    if obj is not None
                    else b""
                )
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Content-Type", "application/json")
                for k, v in headers.items():
                    self.send_header(k, v)
                self.end_headers()
                self.wfile.write(body)

            def check(self, ok, code="ErrorAccessDenied"):
                if not ok:
                    raise PermissionError(code)

            def handle_request(self):
                uri = urlsplit(self.path)
                q = {k: v[0] for k, v in parse_qs(uri.query).items()}
                path = unquote(uri.path)
                method = self.command
                raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
                if path == "/authorize":
                    assert self.headers.get("Authorization") is None
                    assert (
                        q["code_challenge_method"] == "S256"
                        and q["response_type"] == "code"
                    )
                    assert q["redirect_uri"].startswith("http://127.0.0.1:") and q[
                        "redirect_uri"
                    ].endswith("/oauth2/graph/" + TENANT)
                    assert (
                        q["client_id"] == "graph-desktop" and q["login_hint"] == OWNER
                    )
                    scope = q["scope"]
                    assert (
                        "offline_access" in scope
                        and "graph.microsoft.com/" in scope
                        and "outlook.office.com/" not in scope
                    )
                    code = secrets.token_urlsafe(12)
                    fixture.codes[code] = q
                    self.reply(
                        302,
                        Location=q["redirect_uri"]
                        + "?"
                        + urlencode({"state": q["state"], "code": code}),
                    )
                    return
                if path == "/token":
                    form = {k: v[0] for k, v in parse_qs(raw.decode()).items()}
                    if form["grant_type"] == "authorization_code":
                        auth = fixture.codes.pop(form["code"])
                        challenge = (
                            base64.urlsafe_b64encode(
                                hashlib.sha256(form["code_verifier"].encode()).digest()
                            )
                            .rstrip(b"=")
                            .decode()
                        )
                        assert (
                            challenge == auth["code_challenge"]
                            and form["redirect_uri"] == auth["redirect_uri"]
                        )
                        scope = auth["scope"]
                    else:
                        scope = fixture.refresh.pop(form["refresh_token"], None)
                        if not scope:
                            return self.reply(400, {"error": "invalid_grant"})
                    if fixture.force_readonly:
                        scope = "User.Read Mail.Read.Shared"
                    token, refresh = (
                        secrets.token_urlsafe(20),
                        secrets.token_urlsafe(20),
                    )
                    fixture.tokens[token] = scope
                    fixture.refresh[refresh] = scope
                    return self.reply(
                        200,
                        dict(
                            access_token=token,
                            refresh_token=refresh,
                            expires_in=fixture.lifetime,
                            token_type="Bearer",
                            scope=scope,
                        ),
                    )
                if not path.startswith("/v1.0/"):
                    return self.reply(404)
                fixture.requests.append((method, path))
                auth = self.headers.get("Authorization", "").removeprefix("Bearer ")
                if auth not in fixture.tokens or auth in fixture.revoked:
                    return self.reply(
                        401,
                        {
                            "error": {
                                "code": "InvalidAuthenticationToken",
                                "message": "Reauthorization required",
                            }
                        },
                    )
                assert self.headers["Prefer"] == 'IdType="ImmutableId"'
                if fixture.busy_status:
                    status = fixture.busy_status
                    fixture.busy_status = None
                    return self.reply(status, **{"Retry-After": "2"})
                target = OWNER
                parts = path.removeprefix("/v1.0/").split("/")
                if parts[0] == "me":
                    parts.pop(0)
                elif parts[0] == "users":
                    target = parts[1]
                    parts = parts[2:]
                    self.check(target == SHARED)
                else:
                    return self.reply(404)
                if not parts:
                    return self.reply(
                        200,
                        {
                            "id": "private-reader-object",
                            "mail": fixture.browser_mail,
                            "userPrincipalName": fixture.browser_upn,
                        },
                    )
                records = fixture.records[target]
                shared = fixture.shared_folders if target == SHARED else None

                def folder(id):
                    return {
                        "id": id,
                        "parentFolderId": "inbox" if id == "reports" else "root",
                        "displayName": {
                            "inbox": "Inbox",
                            "sentitems": "Sent Items",
                        }.get(id, id.title()),
                        "totalItemCount": sum(
                            o["parentFolderId"] == id for o, _ in records.values()
                        ),
                        "childFolderCount": int(
                            shared is not None and id in ("inbox", "reports")
                        ),
                    }

                if parts == ["mailFolders"]:
                    if shared is not None:
                        return self.reply(403, {"error": {"code": "ErrorAccessDenied"}})
                    return self.reply(200, {"value": [folder(k) for k in BOXES]})
                if shared is not None and parts[0] == "messages":
                    return self.reply(403, {"error": {"code": "ErrorAccessDenied"}})
                if parts[0] == "mailFolders":
                    box = parts[1]
                    if shared is not None and box not in shared:
                        return self.reply(403, {"error": {"code": "ErrorAccessDenied"}})
                    if box not in BOXES and box != "reports":
                        return self.reply(
                            404, {"error": {"code": "ErrorFolderNotFound"}}
                        )
                    if len(parts) == 2:
                        return self.reply(200, folder(box))
                    if parts[-1] == "childFolders":
                        if shared is None:
                            return self.reply(200, {"value": []})
                        if box == "inbox" and "reports" in shared:
                            return self.reply(200, {"value": [folder("reports")]})
                        return self.reply(403, {"error": {"code": "ErrorAccessDenied"}})
                    if parts[-1] == "delta":
                        log = fixture.changes.get((target, box), [])
                        if "page" not in q and "state" not in q:
                            fixture.delta_starts.append(
                                (box, q.get("$select", "").split(","))
                            )
                        if "state" in q and fixture.expired:
                            fixture.expired = False
                            return self.reply(
                                410, {"error": {"code": "syncStateNotFound"}}
                            )
                        seq = int(q.get("state", 0))
                        page = int(q.get("page", 0))
                        all_changes = (
                            log[seq:]
                            if "state" in q
                            else [
                                o
                                for o, _ in records.values()
                                if o["parentFolderId"] == box
                            ]
                        )
                        values = all_changes[page : page + 1]
                        link = fixture.url + uri.path
                        if page + 1 < len(all_changes):
                            params = {"page": page + 1}
                            if "state" in q:
                                params["state"] = seq
                            return self.reply(
                                200,
                                {
                                    "value": values,
                                    "@odata.nextLink": link + "?" + urlencode(params),
                                },
                            )
                        return self.reply(
                            200,
                            {
                                "value": values,
                                "@odata.deltaLink": link + "?state=" + str(len(log)),
                            },
                        )
                    if (
                        parts[-1] == "messages"
                        and box == "sentitems"
                        and fixture.delay_sent
                    ):
                        fixture.delay_sent = False
                        return self.reply(200, {"value": []})
                    if parts[-1] == "messages":
                        expected = (
                            q["$filter"].partition(" eq '")[2][:-1].replace("''", "'")
                        )
                        return self.reply(
                            200,
                            {
                                "value": [
                                    o
                                    for o, _ in records.values()
                                    if o["parentFolderId"] == box
                                    and o["internetMessageId"] == expected
                                ]
                            },
                        )
                    if parts[2] == "messages" and len(parts) >= 4:
                        record = records.get(parts[3])
                        if record is None or record[0]["parentFolderId"] != box:
                            return self.reply(
                                404, {"error": {"code": "ErrorItemNotFound"}}
                            )
                        parts = parts[2:]
                if parts[0] == "messages" and parts[1] in records:
                    obj, mime = records[parts[1]]
                    if parts[-1] == "$value":
                        if (
                            fixture.revise_on_read
                            and fixture.revise_on_read[0] == obj["id"]
                        ):
                            fixture.revise(target, *fixture.revise_on_read)
                            fixture.revise_on_read = None
                        return self.reply(200, mime)
                    if method == "PATCH":
                        obj.update(json.loads(raw))
                        obj["changeKey"] = secrets.token_urlsafe(12)
                        fixture.changes[(target, obj["parentFolderId"])].append(
                            obj.copy()
                        )
                    if parts[-1] == "move":
                        old = obj["parentFolderId"]
                        obj["parentFolderId"] = json.loads(raw)["destinationId"]
                        obj["changeKey"] = secrets.token_urlsafe(12)
                        fixture.changes[(target, old)].append(
                            {"id": obj["id"], "@removed": {"reason": "changed"}}
                        )
                        fixture.changes.setdefault(
                            (target, obj["parentFolderId"]), []
                        ).append(obj.copy())
                    return self.reply(200, obj)
                if parts == ["sendMail"] and method == "POST":
                    self.check(target != SHARED or fixture.send_as, "ErrorSendAsDenied")
                    self.check("mail.send" in fixture.tokens[auth].lower())
                    assert self.headers["Content-Type"] == "text/plain"
                    mime = base64.b64decode(raw, validate=True)
                    msg = BytesParser(policy=policy.default).parsebytes(mime)
                    assert msg["From"].addresses[0].addr_spec == target
                    recipients = [
                        a.addr_spec
                        for k in ("To", "Cc", "Bcc")
                        if msg[k]
                        for a in msg[k].addresses
                    ]
                    self.check(all(a in fixture.records for a in recipients))
                    fixture.submitted.append((target, recipients))
                    fixture.add(target, raw=mime, folder="sentitems")
                    del msg["Bcc"]
                    for addr in recipients:
                        fixture.add(addr, raw=msg.as_bytes(policy=policy.SMTP))
                    if fixture.busy_after_delivery:
                        fixture.busy_after_delivery = False
                        deadline = datetime.datetime.now(
                            datetime.timezone.utc
                        ) + datetime.timedelta(seconds=3)
                        return self.reply(
                            503,
                            **{"Retry-After": format_datetime(deadline, usegmt=True)},
                        )
                    return self.reply(202)
                self.reply(404, {"error": {"code": "ErrorItemNotFound"}})

            def route(self):
                try:
                    self.handle_request()
                except PermissionError as error:
                    self.reply(
                        403,
                        {
                            "error": {
                                "code": str(error),
                                "message": "Mailbox delegation was denied by the fixture",
                            }
                        },
                    )

            do_GET = do_POST = do_PATCH = route

        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
            self.url = "http://127.0.0.1:" + str(server.server_port)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                yield self
            finally:
                server.shutdown()
                thread.join()
