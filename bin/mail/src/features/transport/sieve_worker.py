"""ManageSieve commands over a verified stream. RFC 5804, including literal responses."""

import hashlib
import socket

SIEVE_LIMIT = 1024 * 1024
SIEVE_LINE = 65536


def exact(stream, size):
    data = stream.read(size)
    if len(data) != size:
        raise MailError("Incomplete ManageSieve literal.")
    return data


def quoted(data):
    if not isinstance(data, str) or any(
        ord(c) < 32 or 127 <= ord(c) <= 159 or ord(c) in (0x2028, 0x2029) for c in data
    ):
        raise MailError("Invalid ManageSieve name.")
    return (
        b'"' + data.encode("utf-8").replace(b"\\", b"\\\\").replace(b'"', b'\\"') + b'"'
    )


def content(text):
    if not isinstance(text, str) or "\x00" in text:
        raise MailError("Sieve source must be UTF-8 text.")
    data = text.encode("utf-8")
    if len(data) > SIEVE_LIMIT:
        raise MailError("The Sieve editor supports scripts up to 1 MiB.")
    return data


def fingerprint(data):
    return hashlib.sha256(data).hexdigest()


class Sieve:
    def __init__(self, target):
        host, port, mode = target["host"], target["port"], target["security"]
        if mode not in ("tls", "starttls", "plain-local"):
            raise MailError("Unsupported ManageSieve security setting.")
        if mode == "plain-local":
            if host == "localhost":
                host = "127.0.0.1"
            if not ipaddress.ip_address(host).is_loopback:
                raise MailError("Plain ManageSieve requires a loopback address.")
        self.sock = socket.create_connection((host, port), TIMEOUT)
        self.stream = None
        try:
            if mode == "tls":
                self.sock = ssl.create_default_context().wrap_socket(
                    self.sock, server_hostname=host
                )
            self.stream = self.sock.makefile("rb")
            self.caps = self.capabilities(self.response())
            if mode == "starttls":
                if "STARTTLS" not in self.caps:
                    raise MailError(
                        "The ManageSieve server did not advertise STARTTLS."
                    )
                self.command(b"STARTTLS")
                self.stream.close()
                self.sock = ssl.create_default_context().wrap_socket(
                    self.sock, server_hostname=host
                )
                self.stream = self.sock.makefile("rb")
                self.caps = self.capabilities(self.response())
            _, _, _, user, password = settings("IMAP")
            mechanism = (
                "XOAUTH2"
                if os.environ.get("GDS_MAIL_IMAP_AUTH") == "xoauth2"
                else "PLAIN"
            )
            if mechanism not in self.caps.get("SASL", "").upper().split():
                raise MailError(
                    "The server does not support this account’s ManageSieve authentication method."
                )
            auth = (
                f"user={user}\x01auth=Bearer {password}\x01\x01"
                if mechanism == "XOAUTH2"
                else f"\0{user}\0{password}"
            )
            try:
                self.command(
                    b"AUTHENTICATE "
                    + quoted(mechanism)
                    + b' "'
                    + base64.b64encode(auth.encode())
                    + b'"',
                    authenticating=True,
                )
            except Rejected:
                raise AuthenticationFailure("ManageSieve sign-in failed.") from None
            self.caps = self.capabilities(self.command(b"CAPABILITY"))
        except BaseException:
            self.close()
            raise

    def close(self):
        if self.stream is not None:
            self.stream.close()
        self.sock.close()

    def line(self):
        data = self.stream.readline(SIEVE_LINE + 1)
        if len(data) > SIEVE_LINE or not data.endswith(b"\r\n"):
            raise MailError("Invalid or incomplete ManageSieve response.")
        return data[:-2]

    def tokens(self):
        line = self.line()
        response_atom = not line.startswith((b'"', b"{"))
        values = []
        while line:
            if len(values) > 50 or sum(map(len, values)) > SIEVE_LIMIT + SIEVE_LINE:
                raise MailError("Oversized ManageSieve response.")
            if line.startswith(b'"'):
                match = re.match(rb'^"((?:\\["\\]|[^"\\])*)"', line)
                if not match:
                    raise MailError("Invalid quoted ManageSieve response.")
                values.append(re.sub(rb'\\(["\\])', rb"\1", match[1]))
                line = line[match.end() :]
            elif line.startswith(b"{"):
                literal = re.fullmatch(rb"\{([0-9]{1,8})\+?\}", line)
                if not literal or int(literal[1]) > SIEVE_LIMIT:
                    raise MailError("ManageSieve literal exceeds the editor limit.")
                values.append(exact(self.stream, int(literal[1])))
                line = self.line()
            elif line.startswith(b" "):
                line = line.lstrip(b" ")
            else:
                head, _, line = line.partition(b" ")
                values.append(head)
        return response_atom, values

    def response(self, authenticating=False):
        rows = []
        total = 0
        challenge = False
        for _ in range(4096):
            response_atom, fields = self.tokens()
            if not fields:
                raise MailError("Empty ManageSieve response.")
            total += sum(map(len, fields))
            if total > 4 * SIEVE_LIMIT:
                raise MailError("Oversized ManageSieve response.")
            status = fields[0].upper()
            if response_atom and status == b"OK":
                self.warning = None
                if len(fields) > 2 and fields[1].upper() == b"(WARNINGS)":
                    self.warning = " ".join(
                        fields[-1].decode("utf-8", "replace").split()
                    )[:1200]
                return rows
            if response_atom and status in (b"NO", b"BYE"):
                detail = fields[-1].decode("utf-8", "replace")
                raise Rejected(
                    " ".join(detail.split())[:1200]
                    or "ManageSieve refused the request."
                )
            if authenticating:
                # A failed OAuth challenge requests an empty response before the final NO.
                if challenge:
                    raise AuthenticationFailure(
                        "Unexpected ManageSieve sign-in challenge."
                    )
                challenge = True
                self.sock.sendall(b'""\r\n')
                continue
            rows.append(fields)
        raise MailError("Too many ManageSieve response lines.")

    def command(self, data, authenticating=False):
        self.sock.sendall(data + b"\r\n")
        return self.response(authenticating)

    @staticmethod
    def capabilities(rows):
        return {
            r[0].decode("ascii").upper(): r[1].decode("utf-8", "replace")
            if len(r) > 1
            else ""
            for r in rows
        }

    def scripts(self):
        result = []
        for row in self.command(b"LISTSCRIPTS"):
            if len(row) not in (1, 2) or (
                len(row) == 2 and row[1].upper() != b"ACTIVE"
            ):
                raise MailError("Invalid ManageSieve script listing.")
            result.append({"name": row[0].decode("utf-8"), "active": len(row) == 2})
        if sum(r["active"] for r in result) > 1:
            raise MailError("The server reported several active scripts.")
        return result

    def get(self, name):
        response = self.command(b"GETSCRIPT " + quoted(name))
        if len(response) != 1 or len(response[0]) != 1:
            raise MailError("Invalid GETSCRIPT response.")
        return response[0][0]

    def active(self, scripts=None):
        scripts = self.scripts() if scripts is None else scripts
        name = next((row["name"] for row in scripts if row["active"]), None)
        data = self.get(name) if name is not None else b""
        return {"name": name, "digest": fingerprint(data), "text": data.decode("utf-8")}

    def check(self, data):
        if self.caps.get("VERSION", "").split(".")[0] != "1":
            raise MailError(
                "The server does not advertise RFC 5804 VERSION 1.x with CHECKSCRIPT."
            )
        self.literal(b"CHECKSCRIPT", data)
        return self.warning

    def literal(self, command, data):
        self.command(command + b" {" + str(len(data)).encode() + b"+}\r\n" + data)

    def guard(self, expected):
        active = self.active()
        if (active["name"], active["digest"]) != (expected["name"], expected["digest"]):
            raise MailError(
                "The active server script changed. Reload before applying this edit."
            )

    def run(self, request):
        action = request["action"]
        if action == "list":
            scripts = self.scripts()
            return {
                "scripts": scripts,
                "active": self.active(scripts),
                "implementation": self.caps.get("IMPLEMENTATION", ""),
                "extensions": self.caps.get("SIEVE", "").split(),
                "version": self.caps.get("VERSION", ""),
            }
        if action == "get":
            return self.get(request["name"]).decode("utf-8")
        data = content(request.get("text", ""))
        if action == "check":
            return self.check(data)
        if action != "activate":
            raise MailError("Unknown ManageSieve operation.")
        name = request["name"]
        try:
            self.guard(request["expected"])
            if name is not None:
                self.check(data)
                if request["upload"]:
                    if any(s["name"] == name for s in self.scripts()):
                        raise MailError(
                            "This script name already exists. Reload to create another revision."
                        )
                    self.literal(b"PUTSCRIPT " + quoted(name), data)
                if self.get(name) != data:
                    raise MailError(
                        "The chosen server script changed. Reload before activation."
                    )
            self.guard(request["expected"])
        except MailError as exc:
            raise NotActivated(str(exc)) from None
        except OSError:
            raise NotActivated("ManageSieve disconnected before activation.") from None
        try:
            self.command(b"SETACTIVE " + quoted(name or ""))
        except Rejected as exc:
            raise NotActivated(str(exc)) from None
        # If the connection vanishes after SETACTIVE, keep the durable rollback copy.
        final = self.active()
        if final["name"] != name or final["digest"] != fingerprint(data):
            raise MailError(
                "Server activation could not be confirmed. Reload the server list."
            )
        return final


class NotActivated(MailError):
    """The server could not have applied our SETACTIVE command."""


class Rejected(MailError):
    pass


def sieve_main():
    request = json.loads(sys.stdin.buffer.read(8 * SIEVE_LIMIT + 32769))
    try:
        session = Sieve(request["site"])
    except (MailError, OSError) as exc:
        if request.get("action") == "activate":
            raise NotActivated(
                str(exc)
                if isinstance(exc, MailError)
                else "ManageSieve connection failed before activation."
            ) from None
        raise
    try:
        result = session.run(request)
        print(json.dumps(result, ensure_ascii=False))
    finally:
        session.close()


if __name__ == "gds_sieve":
    try:
        sieve_main()
    except NotActivated as exc:
        print(str(exc), file=sys.stderr)
        sys.exit(74)
    except AuthenticationFailure as exc:
        print(str(exc), file=sys.stderr)
        sys.exit(76)
    except ssl.SSLError:
        print(
            "ManageSieve TLS certificate verification or negotiation failed.",
            file=sys.stderr,
        )
        sys.exit(77)
    except (OSError, TimeoutError):
        print("Could not reach the configured ManageSieve server.", file=sys.stderr)
        sys.exit(75)
    except (MailError, UnicodeError) as exc:
        sys.exit(
            str(exc)
            if isinstance(exc, MailError)
            else "ManageSieve returned unsupported non-UTF-8 text."
        )
