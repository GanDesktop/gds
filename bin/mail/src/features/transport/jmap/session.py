"""JMAP Core session, account capabilities, single-origin authenticated HTTP and typed errors."""

import base64
import hashlib
import http.client
import ipaddress
import json
import os
import sqlite3
import ssl
import sys
from urllib.parse import quote, urljoin, urlsplit

CORE = "urn:ietf:params:jmap:core"
MAIL = "urn:ietf:params:jmap:mail"
SUBMIT = "urn:ietf:params:jmap:submission"
MAX_BODY = 64 * 1024 * 1024


class JmapError(Exception):
    def __init__(self, kind, detail=""):
        self.kind = kind
        super().__init__(kind + (": " + str(detail)[:300] if detail else ""))


def endpoint(value):
    url = urlsplit(value)
    local = False
    try:
        local = ipaddress.ip_address(url.hostname or "").is_loopback
    except ValueError:
        pass
    if (
        not url.hostname
        or url.username is not None
        or url.password is not None
        or url.fragment
        or not (url.scheme == "https" or url.scheme == "http" and local)
    ):
        raise JmapError("invalidEndpoint", "Use HTTPS or a numeric loopback address")
    return url


class Session:
    def __init__(self):
        self.url = endpoint(os.environ["GDS_MAIL_JMAP_URL"])
        user = os.environ.get("GDS_MAIL_JMAP_USER") or os.environ.get(
            "GDS_MAIL_USER", ""
        )
        secret = os.environ.get("GDS_MAIL_JMAP_PASSWORD") or os.environ.get(
            "GDS_MAIL_PASSWORD", ""
        )
        if not (user and secret):
            raise JmapError(
                "authenticationRequired", "Enter a JMAP username and password"
            )
        self.auth = (
            "Bearer " + secret
            if os.environ.get("GDS_MAIL_JMAP_AUTH") == "bearer"
            else "Basic " + base64.b64encode((user + ":" + secret).encode()).decode()
        )
        self.info = json.loads(self.http(self.url.geturl()))
        preferred = os.environ.get("GDS_MAIL_JMAP_ACCOUNT") or self.info[
            "primaryAccounts"
        ].get(MAIL)
        self.account = preferred
        self.profile = self.info["accounts"].get(preferred, {})
        if (
            MAIL not in self.profile.get("accountCapabilities", {})
            or MAIL not in self.info["capabilities"]
        ):
            raise JmapError(
                "accountNotFound", "The selected account does not offer JMAP Mail"
            )
        self._boxes = None
        self.limit = max(
            1, min(128, self.info["capabilities"][CORE]["maxObjectsInGet"])
        )

    def http(
        self, address, data=None, mime="application/json", cap=MAX_BODY, redirects=3
    ):
        url = endpoint(address)

        def origin(u):
            return (
                u.scheme,
                u.hostname,
                u.port or (443 if u.scheme == "https" else 80),
            )

        if origin(url) != origin(self.url):
            raise JmapError(
                "untrustedEndpoint", "Configure a same-origin JMAP API and blob service"
            )
        cls = (
            http.client.HTTPSConnection
            if url.scheme == "https"
            else http.client.HTTPConnection
        )
        opts = (
            {"context": ssl.create_default_context()} if url.scheme == "https" else {}
        )
        conn = cls(url.hostname, url.port, timeout=25, **opts)
        try:
            path = url.path or "/"
            if url.query:
                path += "?" + url.query
            conn.request(
                "POST" if data is not None else "GET",
                path,
                data,
                {"Authorization": self.auth, "Content-Type": mime, "Accept": "*/*"},
            )
            reply = conn.getresponse()
            if data is None and reply.status in (301, 302, 303, 307, 308) and redirects:
                return self.http(
                    urljoin(address, reply.getheader("Location", "")),
                    cap=cap,
                    redirects=redirects - 1,
                )
            if not 200 <= reply.status < 300:
                raise JmapError(
                    "HTTP " + str(reply.status), "JMAP service declined the request"
                )
            raw = reply.read(cap + 1)
            if len(raw) > cap:
                raise JmapError("tooLarge", "Response exceeds the local download limit")
            return raw
        finally:
            conn.close()

    def call(self, method, **params):
        using = [CORE, MAIL]
        if method.startswith(("Identity/", "EmailSubmission/")):
            using.append(SUBMIT)
        body = {
            "using": using,
            "methodCalls": [[method, dict(accountId=self.account, **params), "a"]],
        }
        results = json.loads(self.http(self.info["apiUrl"], json.dumps(body).encode()))[
            "methodResponses"
        ]
        name, result, tag = results[0]
        if tag != "a":
            raise JmapError("invalidResponse")
        if name == "error":
            raise JmapError(result["type"], result.get("description", ""))
        if name != method or result.get("accountId") != self.account:
            raise JmapError("invalidResponse", "Unexpected method or account")
        return result

    def write_access(self):
        boxes = self.boxes()
        no_item_rights = bool(boxes) and not any(
            any(
                b["myRights"].get(right)
                for right in (
                    "mayAddItems",
                    "mayRemoveItems",
                    "maySetSeen",
                    "maySetKeywords",
                )
            )
            for b in boxes.values()
        )
        if self.profile.get("isReadOnly", False) or no_item_rights:
            raise JmapError("accountReadOnly", "This JMAP account is read-only")

    def submission(self):
        self.write_access()
        if (
            SUBMIT not in self.profile["accountCapabilities"]
            or SUBMIT not in self.info["capabilities"]
        ):
            raise JmapError(
                "submissionUnavailable", "This account does not offer JMAP Submission"
            )

    def address(self, template, **values):
        address = self.info[template]
        for key, value in dict(accountId=self.account, **values).items():
            address = address.replace("{" + key + "}", quote(value, safe=""))
        return address

    def boxes(self, refresh=False):
        if self._boxes is None or refresh:
            self._boxes = {b["id"]: b for b in self.call("Mailbox/get")["list"]}
        return self._boxes

    def original(self, blob):
        return self.http(
            self.address(
                "downloadUrl", blobId=blob, name="message.eml", type="message/rfc822"
            )
        )

    def get(self, ids, props):
        result = []
        for start in range(0, len(ids), self.limit):
            result.extend(
                self.call(
                    "Email/get", ids=ids[start : start + self.limit], properties=props
                )["list"]
            )
        return result


def set_result(result, action, key):
    if key in (result.get(action) or {}):
        return result[action][key]
    error = (result.get("not" + action.capitalize()) or {}).get(key, {})
    raise JmapError(error.get("type", "invalidResponse"), error.get("description", ""))
