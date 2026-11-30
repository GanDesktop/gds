"""Provider-hosted HTTPS autoconfig, DNS SRV and credential-free TLS inspection."""
import concurrent.futures
import ctypes
import hashlib
import http.client
import imaplib
import ipaddress
import json
import random
import re
import signal
import smtplib
import ssl
import struct
import sys
import xml.etree.ElementTree as ET

TIMEOUT = 4
MAX_XML = 128 * 1024
SERVICES = [("imap", "imaps", "tls"), ("imap", "imap", "starttls"),
            ("smtp", "submissions", "tls"), ("smtp", "submission", "starttls")]


def hostname(value):
    name = value.rstrip(".").encode("idna").decode("ascii").lower()
    if len(name) > 253 or not all(re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", part)
                                  for part in name.split(".")):
        raise ValueError("Invalid DNS hostname")
    return name


def candidate(host, port, security, user, source):
    host = hostname(host)
    if not 0 < port < 65536 or not user or any(ord(c) < 32 or ord(c) == 127 for c in user):
        raise ValueError("Invalid provider endpoint")
    return {"endpoint": {"host": host, "port": port, "security": security, "user": user},
            "source": source}


def parse_xml(data, domain, local, address, source):
    if len(data) > MAX_XML or re.search(br"<!\s*(?:DOCTYPE|ENTITY)", data, re.I):
        raise ValueError("Unsupported autoconfig XML")
    if b"\x00" in data:
        raise ValueError("Expected UTF-8 autoconfig XML")
    root = ET.fromstring(data)
    if root.tag != "clientConfig" or root.get("version") != "1.1":
        raise ValueError("Unsupported autoconfig version")
    found = {"imap": [], "smtp": []}
    for provider in root.findall("emailProvider"):
        if domain not in [d.text.strip().lower() for d in provider.findall("domain") if d.text]:
            continue
        for tag, proto in [("incomingServer", "imap"), ("outgoingServer", "smtp")]:
            for s in provider.findall(tag):
                if s.get("type") != proto or len(found[proto]) >= 12:
                    continue
                mode = {"SSL": "tls", "STARTTLS": "starttls"}.get(s.findtext("socketType", "").strip())
                auth = {a.text.strip() for a in s.findall("authentication") if a.text}
                if not mode or "password-cleartext" not in auth:
                    continue
                user = s.findtext("username", "%EMAILADDRESS%").strip()
                for name, value in [("EMAILADDRESS", address), ("EMAILLOCALPART", local), ("EMAILDOMAIN", domain)]:
                    user = user.replace("%" + name + "%", value)
                if re.search(r"%[A-Z_]+%", user):
                    continue
                try:
                    host = s.findtext("hostname", "").strip().replace("%EMAILDOMAIN%", domain)
                    found[proto].append(candidate(host, int(s.findtext("port", "0")), mode, user, source))
                except (ValueError, UnicodeError):
                    continue
    return found


def provider_file(host, path):
    # http.client does not follow redirects, use netrc, add cookies or read proxy credentials.
    conn = http.client.HTTPSConnection(host, timeout=TIMEOUT, context=ssl.create_default_context())
    try:
        conn.request("GET", path, headers={"Accept": "application/xml, text/xml"})
        response = conn.getresponse()
        if response.status != 200:
            raise ValueError("Provider has no autoconfig file")
        return response.read(MAX_XML + 1)
    finally:
        conn.close()


def srv_records(name):
    # Linux resolver uses the system DNS configuration (including split DNS).
    # dn_expand bounds-checks and expands compressed DNS labels in the wire response.
    libc = ctypes.CDLL(None)
    resolver = ctypes.CDLL("libresolv.so.2")
    buf = ctypes.create_string_buffer(65535)
    query = getattr(libc, "res_query", None) or resolver.res_query
    n = query(name.encode("ascii"), 1, 33, buf, len(buf))
    if not 12 <= n <= len(buf):
        return []
    base = ctypes.addressof(buf)
    expand = resolver.dn_expand
    expand.argtypes = [ctypes.c_void_p] * 4 + [ctypes.c_int]

    def unpack_name(at):
        dest = ctypes.create_string_buffer(256)
        used = expand(base, base + n, base + at, dest, len(dest)) if at < n else -1
        if used < 1:
            raise ValueError("Invalid DNS name")
        return dest.value.decode("ascii").lower(), at + used

    data = buf.raw[:n]
    questions, answers = struct.unpack_from("!HH", data, 4)
    pos = 12
    for _ in range(questions):
        _, pos = unpack_name(pos)
        pos += 4
    result = []
    for _ in range(answers):
        owner, pos = unpack_name(pos)
        kind, cls, _, size = struct.unpack_from("!HHIH", data, pos)
        pos += 10
        end = pos + size
        if end > n:
            raise ValueError("Invalid DNS answer length")
        if owner == name and kind == 33 and cls == 1 and size >= 7:
            priority, weight, port = struct.unpack_from("!HHH", data, pos)
            host, after = unpack_name(pos + 6)
            if host and port and after == end:
                result.append((priority, weight, hostname(host), port))
        pos = end
    return result


def locate(address):
    local, sep, domain = address.strip().rpartition("@")
    if not sep or not local or "@" in local or any(c.isspace() or ord(c) < 32 for c in local):
        raise ValueError("Enter one email address")
    domain = hostname(domain)
    if "." not in domain:
        raise ValueError("Enter an email address with a fully qualified domain")
    if domain in {"gmail.com", "googlemail.com", "qq.com", "163.com", "126.com"}:
        server_domain = domain
        if domain in {"gmail.com", "googlemail.com"}:
            server_domain = "gmail.com"
            source = "Google · https://developers.google.com/workspace/gmail/imap/imap-smtp"
        else:
            source = "ISPDB · https://autoconfig.thunderbird.net/v1.1/" + domain
        return {protocol: [candidate(protocol + "." + server_domain, port, "tls", local + "@" + domain, source)]
                for protocol, port in (("imap", 993), ("smtp", 465))}
    found = {"imap": [], "smtp": []}
    for host, path in [("autoconfig." + domain, "/mail/config-v1.1.xml"),
                       (domain, "/.well-known/autoconfig/mail/config-v1.1.xml")]:
        try:
            rows = parse_xml(provider_file(host, path), domain, local, local + "@" + domain,
                             "https://" + host + path)
            for key, value in rows.items():
                if not found[key]:
                    found[key] = value
        except (OSError, ValueError, http.client.HTTPException, ET.ParseError):
            pass
        if all(found.values()):
            return found

    def lookup(item):
        proto, service, mode = item
        name = "_" + service + "._tcp." + domain
        try:
            return [(proto, priority, weight, candidate(host, port, mode, local + "@" + domain, name))
                    for priority, weight, host, port in srv_records(name)]
        except (OSError, AttributeError, ValueError, struct.error):
            return []

    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as executor:
        answers = [a for batch in executor.map(lookup, [s for s in SERVICES if not found[s[0]]]) for a in batch]
    rng = random.SystemRandom()
    for proto in found:
        remaining = [a for a in answers if a[0] == proto]
        while remaining and len(found[proto]) < 12:
            priority = min(a[1] for a in remaining)
            pool = [a for a in remaining if a[1] == priority]
            # For equal priority, RFC 8314 prefers implicit TLS over STARTTLS.
            implicit = [a for a in pool if a[3]["endpoint"]["security"] == "tls"]
            pool = implicit or pool
            weights = [a[2] for a in pool]
            chosen = rng.choices(pool, weights=weights)[0] if any(weights) else rng.choice(pool)
            if chosen[3] not in found[proto]:
                found[proto].append(chosen[3])
            remaining.remove(chosen)
    return found


def inspect(proto, host, port, mode):
    if mode not in ("tls", "starttls") or proto not in ("imap", "smtp") or not 0 < port < 65536:
        raise ValueError("Choose TLS or STARTTLS to inspect a certificate")
    try:
        ipaddress.ip_address(host)
    except ValueError:
        host = hostname(host)
    ctx = ssl.create_default_context()
    if proto == "smtp":
        client = smtplib.SMTP_SSL(host, port, local_hostname="localhost", timeout=TIMEOUT, context=ctx
                                 ) if mode == "tls" else smtplib.SMTP(host, port, local_hostname="localhost", timeout=TIMEOUT)
    else:
        client = imaplib.IMAP4_SSL(host, port, ssl_context=ctx, timeout=TIMEOUT
                                  ) if mode == "tls" else imaplib.IMAP4(host, port, timeout=TIMEOUT)
    try:
        if mode == "starttls":
            if proto == "smtp":
                client.starttls(context=ctx)
            else:
                client.starttls(ctx)
        sock = client.sock
        cert = sock.getpeercert()
        def owner(field):
            return ", ".join(f"{k}={v}" for rdn in cert.get(field, ()) for k, v in rdn)
        finger = hashlib.sha256(sock.getpeercert(binary_form=True)).hexdigest().upper()
        return {"host": host, "port": port, "tls": sock.version(), "subject": owner("subject"),
                "issuer": owner("issuer"), "expires": cert["notAfter"],
                "sha256": ":".join(finger[i:i+2] for i in range(0, len(finger), 2))}
    finally:
        if proto == "smtp":
            client.close()
        else:
            client.shutdown()


if __name__ == "__main__":
    signal.alarm(25)
    try:
        request = json.load(sys.stdin)
        result = locate(request["address"]) if "address" in request else inspect(**request)
        print(json.dumps(result))
    except Exception as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
