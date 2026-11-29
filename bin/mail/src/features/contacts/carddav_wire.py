"""CardDAV wire operations. The caller supplies one validated collection and credentials via stdin."""

import base64
import json
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET

DAV = "{DAV:}"
CARD = "{urn:ietf:params:xml:ns:carddav}"
PROPS = b'<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getetag/></d:prop></d:propfind>'
LIMIT = 16 * 1024 * 1024


class Redirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise ValueError("The directory redirected the request. Enter its final collection URL")


def child(base, href):
    value = urllib.parse.urljoin(base, href)
    root, dest = map(urllib.parse.urlsplit, (base, value))
    if (
        (root.scheme, root.netloc) != (dest.scheme, dest.netloc)
        or dest.query
        or dest.fragment
        or not dest.path.startswith(root.path)
    ):
        raise ValueError("Address book returned a resource outside the configured collection")
    name = urllib.parse.unquote(dest.path[len(root.path) :])
    if not name or name in (".", "..") or any(c in name for c in "/\\\r\n\0"):
        raise ValueError("Invalid address book resource name")
    return value


def property_name(line):
    # A colon inside a quoted parameter belongs to the parameter.
    quoted = False
    for i, ch in enumerate(line):
        if ch == '"':
            quoted = not quoted
        if ch == ":" and not quoted:
            key = line[:i].split(";", 1)[0].rsplit(".", 1)[-1].upper()
            return key, line[i + 1 :]
    return "", ""


def unpack(value):
    return re.sub(r"\\([nN,;\\])", lambda m: "\n" if m[1].lower() == "n" else m[1], value)


def packed(value):
    return value.replace("\\", "\\\\").replace("\n", "\\n").replace(";", "\\;").replace(",", "\\,")


def lines(raw):
    return re.sub(r"\n[ \t]", "", raw.replace("\r\n", "\n").replace("\r", "\n")).strip("\n").split("\n")


def decode_card(raw, etag):
    if not etag:
        raise ValueError("An address object has no entity tag")
    props = {}
    for line in lines(raw):
        key, value = property_name(line)
        props.setdefault(key, []).append(unpack(value))
    if props.get("BEGIN") != ["VCARD"] or props.get("END") != ["VCARD"]:
        raise ValueError("The server returned an invalid vCard")
    uid = (props.get("UID") or [""])[0]
    name = (props.get("FN") or [""])[0]
    emails = [v for v in props.get("EMAIL", []) if v and not any(c in v for c in "\r\n\0")]
    return dict(
        uid=uid,
        etag=etag,
        raw=raw,
        fields=dict(name=name, emails=emails),
        editable=bool(
            uid
            and props.get("VERSION") in (["3.0"], ["4.0"])
            and props.get("KIND", ["individual"])[0].lower() in ("individual", "org")
        ),
    )


def fold(line):
    chunks, part, size = [], "", 0
    for ch in line:
        width = len(ch.encode("utf-8"))
        if size + width > 75:
            chunks.append(part)
            part, size = " ", 1
        part += ch
        size += width
    return "\r\n".join([*chunks, part])


def serialize(card, fields):
    base = card["server"] or card.get("original")
    original = (
        lines(base["raw"])
        if base
        else ["BEGIN:VCARD", "VERSION:3.0", "UID:" + packed(card["uid"]), "N:;;;;", "END:VCARD"]
    )
    names, email_lines, kept = [], {}, []
    for line in original:
        key, value = property_name(line)
        if key == "UID" and base and base["uid"] != card["uid"]:
            kept.append("UID:" + packed(card["uid"]))
        elif key == "FN":
            if names or (base and base["fields"]["name"] == fields["name"]):
                names.append(line)
            else:
                names.append("FN:" + packed(fields["name"]))
        elif key == "EMAIL":
            email_lines.setdefault(unpack(value).casefold(), line)
        elif key != "END":
            kept.append(line)
    kept.extend(names or ["FN:" + packed(fields["name"])])
    for email in fields["emails"]:
        kept.append(email_lines.get(email.casefold(), "EMAIL:" + packed(email)))
    return ("\r\n".join(map(fold, [*kept, "END:VCARD"])) + "\r\n").encode("utf-8")


def operate(request):
    source, action = request["source"], request["action"]
    url = source["url"]
    opener = urllib.request.build_opener(Redirect(), urllib.request.ProxyHandler({}))

    def exchange(method, target, headers=None, data=None):
        headers = dict(headers or {})
        if source["login"]:
            value = (source["login"] + ":" + request["password"]).encode()
            headers["Authorization"] = "Basic " + base64.b64encode(value).decode()
        req = urllib.request.Request(target, data=data, headers=headers, method=method)
        with opener.open(req, timeout=20) as reply:
            body = reply.read(LIMIT + 1)
            if len(body) > LIMIT:
                raise ValueError("Address book response exceeds 16 MiB")
            return reply.status, reply.headers, body

    def get(target):
        _, headers, body = exchange("GET", target, {"Accept": "text/vcard"})
        return decode_card(body.decode("utf-8-sig"), headers.get("ETag"))

    if action == "list":
        code, _, body = exchange(
            "PROPFIND", url, {"Depth": "1", "Content-Type": "application/xml; charset=utf-8"}, PROPS
        )
        if code != 207:
            raise ValueError("Expected a WebDAV multistatus response")
        root = ET.fromstring(body)
        if root.tag != DAV + "multistatus":
            raise ValueError("Invalid WebDAV response")
        entries, collection = {}, False
        for row in root.findall(DAV + "response"):
            href = row.findtext(DAV + "href")
            if not href:
                raise ValueError("WebDAV resource without a location")
            absolute = urllib.parse.urljoin(url, href)
            props = []
            for propstat in row.findall(DAV + "propstat"):
                if (propstat.findtext(DAV + "status") or "").split()[1:2] == ["200"]:
                    props.extend(propstat.findall(DAV + "prop"))
            if absolute.rstrip("/") == url.rstrip("/"):
                collection = any(
                    p.find(DAV + "resourcetype/" + CARD + "addressbook") is not None for p in props
                )
            else:
                if any(p.find(DAV + "resourcetype/" + DAV + "collection") is not None for p in props):
                    continue
                target = child(url, href)
                etag = next(
                    (p.findtext(DAV + "getetag") for p in props if p.findtext(DAV + "getetag")), None
                )
                if not etag or target in entries:
                    raise ValueError("Incomplete address book listing. Cached contacts kept")
                entries[target] = etag
        if not collection:
            raise ValueError("Enter the URL of a CardDAV address book collection")
        return entries
    if action == "multiget":
        expected = {child(url, href) for href in request["hrefs"]}
        query = ET.Element(CARD + "addressbook-multiget")
        props = ET.SubElement(query, DAV + "prop")
        ET.SubElement(props, DAV + "getetag")
        ET.SubElement(props, CARD + "address-data")
        for target in sorted(expected):
            ET.SubElement(query, DAV + "href").text = urllib.parse.urlsplit(target).path
        code, _, body = exchange(
            "REPORT",
            url,
            {"Depth": "1", "Content-Type": "application/xml; charset=utf-8"},
            ET.tostring(query, encoding="utf-8"),
        )
        root = ET.fromstring(body)
        if code != 207 or root.tag != DAV + "multistatus":
            raise ValueError("Invalid CardDAV multiget response")
        result = {}
        for row in root.findall(DAV + "response"):
            target = child(url, row.findtext(DAV + "href") or "")
            if target not in expected or target in result:
                raise ValueError("Unexpected contact in multiget response")
            raw, etag = None, None
            for propstat in row.findall(DAV + "propstat"):
                if (propstat.findtext(DAV + "status") or "").split()[1:2] == ["200"]:
                    prop = propstat.find(DAV + "prop")
                    if prop is not None:
                        raw = prop.findtext(CARD + "address-data") or raw
                        etag = prop.findtext(DAV + "getetag") or etag
            if raw is None:
                raise ValueError("An address changed while reading. Synchronize again")
            result[target] = decode_card(raw, etag)
        if expected != set(result):
            raise ValueError("Incomplete multiget response. Cached contacts kept")
        return result
    target = child(url, request["href"])
    if action == "get":
        return get(target)
    card = request["card"]
    etag = card["server"]["etag"] if card["server"] else None
    if etag and (etag.startswith("W/") or not (etag.startswith('"') and etag.endswith('"'))):
        raise ValueError("Writing requires a strong server entity tag")
    condition = {"If-Match": etag} if etag else {"If-None-Match": "*"}
    if card["pending"] == "delete":
        if etag:
            exchange("DELETE", target, condition)
        return None
    condition["Content-Type"] = "text/vcard; charset=utf-8"
    if card["server"] and not card["server"]["editable"]:
        raise ValueError("This contact type is read-only")
    exchange("PUT", target, condition, serialize(card, card["pending"]["save"]))
    return get(target)


try:
    print(json.dumps({"ok": operate(json.load(sys.stdin))}))
except urllib.error.HTTPError as error:
    print(json.dumps({"status": error.code}))
except (ValueError, OSError, ET.ParseError) as error:
    # Errors must not contain request URLs, credentials or server-supplied bodies.
    print(
        json.dumps(
            {
                "error": str(error)
                if type(error) is ValueError
                else "Could not read the directory or verify its TLS connection"
            }
        )
    )
