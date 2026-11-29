"""One authenticated POP3 transaction. Message numbers never leave this session."""

import ipaddress
import json
import poplib
import ssl
import sys


def emit(value):
    print(json.dumps(value, separators=(",", ":")), flush=True)


def numbered(rows, values):
    result = {}
    for row in rows:
        number, value = row.split()
        number = int(number)
        if number <= 0 or number in result:
            raise ValueError("Invalid POP3 message number")
        result[number] = values(value)
    return result


def uid(value):
    if not 1 <= len(value) <= 70 or any(not 0x21 <= b <= 0x7E for b in value):
        raise ValueError("Invalid POP3 UIDL")
    return value.decode("ascii")


def connect(settings):
    host, port = settings["host"], settings["port"]
    mode = settings["security"]
    if mode == "plain-local" and host == "localhost":
        host = "127.0.0.1"
    if mode == "tls":
        client = poplib.POP3_SSL(
            host, port, timeout=30, context=ssl.create_default_context()
        )
    elif mode == "starttls":
        client = poplib.POP3(host, port, timeout=30)
        try:
            client.stls(context=ssl.create_default_context())
        except Exception:
            client.close()
            raise
    elif mode == "plain-local" and (ipaddress.ip_address(host).is_loopback):
        client = poplib.POP3(host, port, timeout=30)
    else:
        raise ValueError("POP3 requires TLS outside a loopback test")
    return client


def retrieve(client, number, path):
    client._shortcmd(f"RETR {number}")
    size = 0
    at_start = True
    with open(path, "r+b") as dest:
        while True:
            chunk = client.file.readline(64 * 1024)
            if not chunk:
                raise EOFError("POP3 original interrupted")
            if at_start and chunk in (b".\r\n", b".\n"):
                return size
            if at_start and chunk.startswith(b".."):
                chunk = chunk[1:]
            size += len(chunk)
            if size > 2**31 - 1:
                raise ValueError("POP3 original exceeds the archive storage limit")
            dest.write(chunk)
            at_start = chunk.endswith(b"\n")


def main():
    hello = json.loads(sys.stdin.readline())
    client = connect(hello["endpoint"])
    try:
        try:
            client.user(hello["endpoint"]["user"])
            client.pass_(hello.pop("password"))
        except poplib.error_proto:
            # A server error may repeat the command. Keep credentials out of diagnostics.
            raise ValueError("POP3 authentication was rejected") from None
        try:
            listing = client.uidl()[1]
        except poplib.error_proto:
            raise ValueError("This POP3 server does not provide UIDL") from None
        ids = numbered(listing, uid)
        sizes = numbered(client.list()[1], int)
        if len(set(ids.values())) != len(ids):
            raise ValueError("Ambiguous duplicate UIDL on the server")
        if ids.keys() != sizes.keys() or any(size < 0 for size in sizes.values()):
            raise ValueError("Inconsistent POP3 UIDL and LIST inventory")
        numbers = {uidl: number for number, uidl in ids.items()}
        emit([{"uidl": ids[n], "bytes": sizes[n]} for n in sorted(ids)])
        for line in sys.stdin:
            action = json.loads(line)
            op = action["op"]
            if op == "get":
                size = retrieve(client, numbers[action["uidl"]], action["path"])
                emit({"ok": size})
            elif op == "delete":
                for uidl in action["uidls"]:
                    client.dele(numbers[uidl])
                # A failure before this point closes the connection without UPDATE.
                # Loss of the QUIT response requires a fresh server inventory.
                client.quit()
                emit({"ok": len(action["uidls"])})
                return
            elif op == "quit":
                client.quit()
                emit({"ok": 0})
                return
            else:
                raise ValueError("Unknown POP3 operation")
    finally:
        client.close()


try:
    main()
except Exception as exc:
    emit({"error": str(exc)})
    sys.exit(1)
