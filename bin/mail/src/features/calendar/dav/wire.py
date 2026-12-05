"""Only the selected collection and its direct children receive its credentials."""

import base64
import json
import resource
import signal
import sys
from typing import TYPE_CHECKING
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET

# Both modules are embedded in the same isolated Python worker by dav.rs.
if TYPE_CHECKING:
    from .events import CalendarError, edit, items, sort_key

DAV = "{DAV:}"
CAL = "{urn:ietf:params:xml:ns:caldav}"
LIMIT = 8 * 1024 * 1024
QUERY = b'<calendar-query xmlns="urn:ietf:params:xml:ns:caldav" xmlns:d="DAV:"><d:prop><d:getetag/><calendar-data/></d:prop><filter><comp-filter name="VCALENDAR"><comp-filter name="VEVENT"/></comp-filter></filter></calendar-query>'
PROPS = b'<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:current-user-privilege-set/></d:prop></d:propfind>'


class Redirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *unused):
        raise CalendarError("Enter the final URL of the calendar collection")


def child(base, href):
    dest = urllib.parse.urlsplit(urllib.parse.urljoin(base, href))
    root = urllib.parse.urlsplit(base)
    if (
        (root.scheme, root.netloc) != (dest.scheme, dest.netloc)
        or dest.query
        or dest.fragment
        or not dest.path.startswith(root.path)
    ):
        raise CalendarError(
            "Calendar returned a resource outside the configured collection"
        )
    name = urllib.parse.unquote(dest.path[len(root.path) :])
    if name in ("", ".", "..") or any(c in name for c in "/\\\r\n\0"):
        raise CalendarError("Invalid calendar resource name")
    return dest.geturl()


def props(row):
    return [
        p
        for ps in row.findall(DAV + "propstat")
        if (ps.findtext(DAV + "status") or "").split()[1:2] == ["200"]
        for p in ps.findall(DAV + "prop")
    ]


def operate(req):
    url = req["url"]
    opener = urllib.request.build_opener(Redirect(), urllib.request.ProxyHandler({}))

    def exchange(method, target, data=None, **headers):
        if req["login"]:
            headers["Authorization"] = (
                "Basic "
                + base64.b64encode(
                    (req["login"] + ":" + req["password"]).encode()
                ).decode()
            )
        request = urllib.request.Request(
            target, method=method, data=data, headers=headers
        )
        with opener.open(request, timeout=15) as response:
            raw = response.read(LIMIT + 1)
            if len(raw) > LIMIT:
                raise CalendarError("Calendar response exceeds 8 MiB")
            return raw, response.headers

    def multi(method, body, depth):
        response, _ = exchange(
            method,
            url,
            body,
            Depth=depth,
            **{"Content-Type": "application/xml; charset=utf-8"},
        )
        tree = ET.fromstring(response)
        if tree.tag != DAV + "multistatus":
            raise CalendarError("Expected a WebDAV multistatus response")
        return tree.findall(DAV + "response")

    if req["action"] == "list":
        roots = [
            r
            for r in multi("PROPFIND", PROPS, "0")
            if urllib.parse.urljoin(url, r.findtext(DAV + "href") or "").rstrip("/")
            == url.rstrip("/")
        ]
        fields = [] if len(roots) != 1 else props(roots[0])
        if not any(
            p.find(DAV + "resourcetype/" + CAL + "calendar") is not None for p in fields
        ):
            raise CalendarError("Enter a CalDAV calendar collection URL")
        priv = next(
            (
                el
                for p in fields
                for el in p.findall(DAV + "current-user-privilege-set")
            ),
            None,
        )
        writable = (
            None
            if priv is None
            else any(
                priv.find(DAV + "privilege/" + DAV + n) is not None
                for n in ("all", "write", "write-content")
            )
        )
        rows = []
        for response in multi("REPORT", QUERY, "1"):
            path = child(url, response.findtext(DAV + "href") or "")
            fields = props(response)
            etag = next(
                (
                    p.findtext(DAV + "getetag")
                    for p in fields
                    if p.findtext(DAV + "getetag")
                ),
                None,
            )
            raw = next(
                (
                    p.findtext(CAL + "calendar-data")
                    for p in fields
                    if p.findtext(CAL + "calendar-data")
                ),
                None,
            )
            if not etag or not raw:
                raise CalendarError(
                    "Calendar changed while reading; the cached calendar was kept"
                )
            rows.extend(items(raw, path, etag))
            if len(rows) > 5000:
                raise CalendarError(
                    "Calendar has more than 5000 occurrences in this window"
                )
        return {
            "rows": sorted(rows, key=sort_key),
            "writable": writable,
        }
    target = child(url, req["href"])
    etag = req["etag"]
    if (
        not etag.startswith('"')
        or not etag.endswith('"')
        or any(ord(c) < 32 for c in etag)
    ):
        raise CalendarError(
            "A strong server entity tag is required to edit an occurrence"
        )
    raw, headers = exchange("GET", target)
    if headers.get("ETag") != etag:
        return {"precondition": True}
    changed = edit(raw, req)
    exchange(
        "PUT",
        target,
        changed,
        **{"Content-Type": "text/calendar; charset=utf-8", "If-Match": etag},
    )
    return {}


try:
    # Bound expansion of unusual recurrence sets, including oversized BY* combinations.
    resource.setrlimit(resource.RLIMIT_AS, (512 * 1024 * 1024, 512 * 1024 * 1024))
    signal.alarm(45)
    print(json.dumps({"ok": operate(json.load(sys.stdin))}))
except urllib.error.HTTPError as err:
    print(json.dumps({"status": err.code}))
except CalendarError as err:
    print(json.dumps({"error": str(err)}))
except (
    ValueError,
    OSError,
    KeyError,
    TypeError,
    OverflowError,
    MemoryError,
    ET.ParseError,
):
    # Parser/network exceptions can embed arbitrary server content and credentials.
    print(
        json.dumps(
            {"error": "Could not read the calendar data or verify the connection"}
        )
    )
