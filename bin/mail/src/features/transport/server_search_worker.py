"""Read-only RFC 3501 UID SEARCH and bounded header fetches, combined with mail_worker.py."""
import datetime
import heapq

SEARCH_HEADERS = "(UID FLAGS RFC822.SIZE BODY.PEEK[HEADER.FIELDS (DATE FROM TO CC BCC SUBJECT REPLY-TO MESSAGE-ID REFERENCES IN-REPLY-TO CONTENT-TYPE CONTENT-DISPOSITION)])"


def searched(client, *args):
    rows = checked(client.uid("SEARCH", None, *args))
    # Empty SEARCH is b"". A tagged OK without an untagged result did not
    # confirm an empty set (e.g. a dialect only returning ESEARCH).
    if not rows or not isinstance(rows[0], bytes):
        raise MailError("The server did not confirm SEARCH results.")
    return {uid_number(piece) for piece in rows[0].split()}


def search_string(client, key, value):
    # ASCII quoted strings work on rev1 without any optional charset. Non-ASCII
    # uses a synchronizing literal, so quotes and command delimiters stay data.
    raw = value.encode("utf-8")
    if any(c < 32 or c == 127 for c in raw):
        raise MailError("The search text contains a control character.")
    if raw.isascii():
        safe = b'"' + raw.replace(b"\\", b"\\\\").replace(b'"', b'\\"') + b'"'
        return searched(client, key, safe)
    client.literal = raw
    return searched(client, "CHARSET", "UTF-8", key)


def sent_day(timestamp, padding):
    day = datetime.datetime.fromtimestamp(timestamp, datetime.timezone.utc).date() + datetime.timedelta(days=padding)
    month = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split()[day.month - 1]
    return f"{day.day:02d}-{month}-{day.year:04d}"


def matching_uids(client, phrase, filters):
    # Sending each string separately also works with multiple UTF-8 literals in
    # an AND/OR expression on servers without LITERAL+. No query text is logged.
    conditions = [((key,), value) for key, value in (("TEXT", phrase), ("HEADER FROM", filters["sender"]),
                                                       ("SUBJECT", filters["subject"])) if value]
    if filters["recipient"]:
        conditions.append((("HEADER TO", "HEADER CC", "HEADER BCC"), filters["recipient"]))
    matches = None
    for keys, value in conditions:
        group = set().union(*(search_string(client, key, value) for key in keys))
        matches = group if matches is None else matches & group
        if not matches:
            return []
    # SEARCH sent dates ignore timezones. Widen by a day, then the local query
    # applies the exact UTC timestamps from the acquired Date headers.
    args = []
    if filters["since"] is not None:
        args += ["SENTSINCE", sent_day(filters["since"], -1)]
    if filters["before"] is not None:
        args += ["SENTBEFORE", sent_day(filters["before"], 2)]
    if filters["unread"]:
        args.append("UNSEEN")
    if args or matches is None:
        dates = searched(client, *(args or ["ALL"]))
        matches = dates if matches is None else matches & dates
    return matches


def search_headers(client, uids, byte_budget):
    if not uids:
        return [], byte_budget
    parts = checked(client.uid("FETCH", ",".join(map(str, uids)), SEARCH_HEADERS))
    found = {}
    for i, part in enumerate(parts):
        if not isinstance(part, tuple):
            continue
        prefix, literal = part
        if b"BODY[HEADER.FIELDS" not in prefix.upper():
            continue
        suffix = parts[i + 1] if i + 1 < len(parts) else None
        if isinstance(suffix, bytes) and not re.match(rb"^\d+\s+\(", suffix):
            prefix += b" " + suffix
        uid = re.search(rb"\bUID\s+(\d+)", prefix, re.I)
        size = re.search(rb"\bRFC822\.SIZE\s+(\d+)", prefix, re.I)
        flags = re.search(rb"\bFLAGS\s+\(([^)]*)\)", prefix, re.I)
        if not (uid and size and flags):
            raise MailError("The server returned an incomplete search header.")
        key = uid_number(uid[1])
        if key in uids:
            found[key] = (literal, int(size[1]), flags[1].decode("ascii").split())
    headers = []
    for key in uids:
        if key not in found:
            continue  # EXPUNGE between SEARCH and FETCH is legal.
        literal, size, flags = found[key]
        if len(literal) > byte_budget:
            raise MailError("Search headers exceed the transfer budget. Narrow the search.")
        byte_budget -= len(literal)
        headers.append(dict(uid=key, header=base64.b64encode(literal).decode("ascii"), size=size, flags=flags))
    return headers, byte_budget


def server_search(client, req):
    epoch, count = select_mailbox(client, req["folder"])
    limit = req["limit"]
    if not 1 <= limit <= 2000:
        raise MailError("Invalid server search window.")
    matches = matching_uids(client, req["phrase"], req["filters"]) if count else []
    uids = heapq.nlargest(limit, matches)
    headers, remaining = [], MAX_BATCH
    for start in range(0, len(uids), 24):
        batch, remaining = search_headers(client, uids[start:start + 24], remaining)
        headers.extend(batch)
    return dict(epoch=epoch, count=count, matched=len(matches), truncated=len(matches)-len(uids), headers=headers)


def search_main():
    signal.signal(signal.SIGALRM, timeout)
    signal.alarm(90)
    req = json.load(sys.stdin.buffer)
    with mailbox_connection() as client:
        json.dump(server_search(client, req), sys.stdout, separators=(",", ":"))


if __name__ == "gds_server_search":
    try:
        search_main()
    except AuthenticationFailure as error:
        print(str(error), file=sys.stderr)
        sys.exit(76)
    except ssl.SSLError as error:
        code, detail = tls_failure(error)
        print(detail, file=sys.stderr)
        sys.exit(code)
    except (OSError, TimeoutError, imaplib.IMAP4.abort):
        sys.exit("The IMAP server is unreachable or interrupted the search.")
    except (MailError, imaplib.IMAP4.error):
        sys.exit("The server rejected the search, charset, or header request.")
    except (ValueError, OverflowError, KeyError):
        sys.exit("Invalid search parameters or IMAP response.")
