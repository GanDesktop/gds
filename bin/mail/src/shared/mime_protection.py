"""MIME entity framing shared by the isolated secure-mail workers (RFC 2046, 3156 and 8551)."""

import re


def canonical(raw):
    return re.sub(rb"\r\n|\r|\n", b"\r\n", raw)


def split_message(raw):
    wire = canonical(raw)
    head, sep, body = wire.partition(b"\r\n\r\n")
    if not sep:
        raise ValueError("Missing MIME header boundary")
    outer, content = [], []
    for header in re.split(rb"\r\n(?![ \t])", head):
        name, colon, _ = header.partition(b":")
        if not colon:
            raise ValueError("Invalid MIME header")
        (content if name.lower().startswith(b"content-") else outer).append(header)
    if not any(h.lower().startswith(b"mime-version:") for h in outer):
        outer.append(b"MIME-Version: 1.0")
    if not content:
        content.append(b"Content-Type: text/plain")
    return b"\r\n".join(outer), b"\r\n".join(content) + sep + body


def join_message(outer, entity):
    return (outer + b"\r\n" if outer else b"") + entity


def raw_parts(entity, boundary):
    if (
        not boundary
        or len(boundary) > 70
        or any(ord(c) < 32 or ord(c) > 126 for c in boundary)
    ):
        raise ValueError("Invalid multipart boundary")
    _, sep, body = canonical(entity).partition(b"\r\n\r\n")
    if not sep:
        raise ValueError("Incomplete multipart headers")
    pattern = (
        rb"(?:^|\r\n)--"
        + re.escape(boundary.encode("ascii"))
        + rb"(--)?[ \t]*(?:\r\n|$)"
    )
    start = None
    parts = []
    for match in re.finditer(pattern, body):
        if start is not None:
            parts.append(body[start : match.start()])
        if match[1]:
            return parts
        start = match.end()
    raise ValueError("Incomplete multipart content")
