"""Verify the signature covering the list commands, or submit an approved HTTPS POST."""
import http.client
import json
import signal
import ssl
import sys
from urllib.parse import urlsplit


def verified(raw):
    import dkim

    verifier = dkim.DKIM(raw, timeout=4)
    signatures = [value for name, value in verifier.headers if name.lower() == b"dkim-signature"]
    for index, value in enumerate(signatures):
        try:
            fields = dkim.parse_tag_value(value)
            if fields.get(b"a", b"").lower() not in (b"rsa-sha256", b"ed25519-sha256"):
                continue
            covered = {name.strip().lower() for name in fields[b"h"].split(b":")}
            if {b"list-unsubscribe", b"list-unsubscribe-post"} <= covered and verifier.verify(idx=index):
                return True
        except (dkim.DKIMException, KeyError, ValueError, UnicodeError):
            continue
    return False


def submit(target):
    # A fresh connection carries no cookie jar, HTTP credentials or browser referrer.
    uri = urlsplit(target)
    if uri.scheme != "https" or not uri.hostname or uri.username is not None or uri.password is not None:
        raise ValueError("Invalid HTTPS endpoint")
    path = uri.path or "/"
    if uri.query:
        path += "?" + uri.query
    client = http.client.HTTPSConnection(uri.hostname, uri.port, context=ssl.create_default_context(), timeout=10)
    try:
        client.request("POST", path, body=b"List-Unsubscribe=One-Click",
                       headers={"Content-Type": "application/x-www-form-urlencoded"})
        # http.client returns the status directly, including redirects. Never replay the request.
        return client.getresponse().status
    finally:
        client.close()


if __name__ == "__main__":
    signal.alarm(16)
    if sys.argv[1] == "verify":
        print(json.dumps(verified(sys.stdin.buffer.read())))
    elif sys.argv[1] == "submit":
        print(json.dumps(submit(sys.stdin.buffer.read().decode("ascii"))))
    else:
        sys.exit(2)
