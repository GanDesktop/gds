"""A single bounded RFC 2177 IDLE session. The scheduler owns reconnects."""

import threading


def changed(line):
    return re.match(rb"^\* [0-9]+ (?:EXISTS|EXPUNGE|FETCH)\b", line, re.I) is not None


def idle(client, request):
    caps = set(checked(client.capability())[0].upper().split())
    if b"IDLE" not in caps and b"IMAP4REV2" not in caps:
        return "poll"
    if request["probe"]:
        return "idle"
    epoch, count = select_mailbox(client, request["folder"])
    if epoch != request["epoch"] or count != request["count"]:
        return "changed"
    if count and max(sequence_window(client, count, count)) > request["high"]:
        return "changed"
    # Use the same IMAP framing on Python versions before and after 3.14.
    # Untagged updates are legal even before the server's continuation.
    tag = client._new_tag()
    client.send(tag + b" IDLE\r\n")
    announced = False
    try:
        while True:
            line = client.readline()
            if not line or line.upper().startswith(b"* BYE"):
                raise ConnectionError
            if line.startswith(b"+"):
                break
            if line.startswith(tag + b" "):
                return "poll"
            announced |= changed(line)
        ended = threading.Event()
        lock = threading.Lock()

        def done():
            with lock:
                if not ended.is_set():
                    ended.set()
                    client.send(b"DONE\r\n")

        seconds = max(1, min(int(request["seconds"]), 25 * 60))
        client.sock.settimeout(seconds + TIMEOUT)
        timer = threading.Timer(seconds, done)
        timer.daemon = True
        timer.start()
        try:
            if announced:
                done()
            while True:
                line = client.readline()
                if not line or line.upper().startswith(b"* BYE"):
                    raise ConnectionError
                if line.startswith(tag + b" "):
                    if not line[len(tag) + 1 :].upper().startswith(b"OK"):
                        return "poll"
                    return "changed" if announced else "renew"
                if changed(line):
                    announced = True
                    done()
        finally:
            timer.cancel()
            client.sock.settimeout(TIMEOUT)
    finally:
        client.tagged_commands.pop(tag, None)


def observe():
    request = json.load(sys.stdin.buffer)
    with mailbox_connection() as client:
        print(json.dumps(idle(client, request)))


try:
    observe()
except AuthenticationFailure as err:
    print(str(err), file=sys.stderr)
    sys.exit(76)
except (TimeoutError, OSError, imaplib.IMAP4.abort):
    print("The IMAP connection was interrupted.", file=sys.stderr)
    sys.exit(75)
except (MailError, imaplib.IMAP4.error):
    sys.exit("The IMAP server could not monitor this folder.")
