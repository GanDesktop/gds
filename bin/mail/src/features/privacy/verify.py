"""Verify a receiving server's DKIM-signed authentication report using its pinned key."""

import base64
import json
import re
import signal
import sys

import authres
import dkim

LIMIT = 8 * 1024 * 1024
IDENTITY_HEADERS = (
    b"from", b"authentication-results", b"reply-to", b"sender",
    b"mime-version", b"content-type", b"content-transfer-encoding",
)
RESULTS = {"pass", "fail", "softfail", "neutral", "none", "temperror", "permerror", "policy"}


def report(raw_header, service):
    value = re.sub(rb"\r?\n[ \t]+", b" ", raw_header).strip().decode("ascii")
    parsed = authres.AuthenticationResultsHeader.parse("Authentication-Results: " + value)
    if parsed.authserv_id.lower() != service or parsed.version not in (None, 1):
        return None
    methods = []
    dmarc = []
    for check in parsed.results:
        method, verdict = check.method.lower(), check.result.lower()
        if method not in {"spf", "dkim", "dmarc"}:
            continue
        if verdict not in RESULTS or check.version not in (None, 1):
            if method == "dmarc":
                dmarc.append(None)
            continue
        methods.append(f"{method.upper()} {verdict}")
        if method == "dmarc":
            authors = [p.value.lower() for p in check.properties
                       if p.type.lower() == "header" and p.name.lower() == "from"]
            dmarc.append(authors[0] if verdict == "pass" and len(authors) == 1 else None)
    if not methods or len(methods) > 32:
        return None
    return {"methods": methods, "aligned_domain": dmarc[0] if len(dmarc) == 1 else None}


def result(raw, pin):
    if len(raw) > LIMIT:
        return None
    verifier = dkim.DKIM(raw, minkey=1024)
    headers = {}
    for name, value in verifier.headers:
        headers.setdefault(name.lower(), []).append(value)
    required = {b"from", b"authentication-results"}
    for field in IDENTITY_HEADERS:
        count = len(headers.get(field, ()))
        if count > 1 or (field in required and not count):
            return None
        if count:
            required.add(field)

    signatures = headers.get(b"dkim-signature", [])
    if len(signatures) > 16:
        return None
    selector, explicit_domain, domain = pin["selector"].encode("ascii").partition(b"._domainkey.")
    signer = domain if explicit_domain else pin["service"].encode("ascii")
    lookup = selector + b"._domainkey." + signer

    def pinned_key(name, **_):
        if name.lower().rstrip(b".") == lookup:
            return b"v=DKIM1; k=rsa; p=" + pin["key"].encode("ascii")
        return None

    for index, signature in enumerate(signatures):
        try:
            tags = dkim.parse_tag_value(signature)
            if (tags.get(b"d", b"").lower() != signer or tags.get(b"s", b"").lower() != selector
                    or tags.get(b"a") != b"rsa-sha256" or b"l" in tags):
                continue
            covered = {f.strip().lower() for f in tags[b"h"].split(b":")}
            if required.issubset(covered) and verifier.verify(idx=index, dnsfunc=pinned_key):
                return report(headers[b"authentication-results"][0], pin["service"])
        except (dkim.DKIMException, ValueError, UnicodeError, KeyError, authres.SyntaxError):
            continue
    return None


if __name__ == "__main__":
    signal.alarm(8)
    pin = json.loads(sys.stdin.buffer.readline(16384))
    if sys.argv[1:] == ["check-key"]:
        from dkim.crypto import parse_public_key
        public_key = parse_public_key(base64.b64decode(pin["key"], validate=True))
        sys.exit(0 if public_key["modulus"].bit_length() >= 1024 else 2)
    try:
        verdict = result(sys.stdin.buffer.read(LIMIT + 1), pin)
    except Exception:
        verdict = None
    print(json.dumps(verdict))
