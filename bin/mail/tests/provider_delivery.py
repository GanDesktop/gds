"""Observe an existing GDS Mail submission in two explicitly selected test mailboxes."""
import argparse
from collections import Counter
from datetime import datetime, timezone
from email.parser import BytesHeaderParser
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
from uuid import UUID

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src/features/transport"))
from mail_worker import canonical_message_id


class ObservationError(Exception):
    pass


def inspect_profile(profile):
    settings = profile["settings"]
    oauth = settings.get("oauth") or {}
    if ews := settings.get("ews"):
        return {"protocol": "ews", "authentication": "basic", "transport": ews["url"].split(":", 1)[0]}
    if jmap := settings.get("jmap"):
        return {"protocol": "jmap", "authentication": "bearer" if jmap.get("bearer") else "basic", "transport": jmap["session_url"].split(":", 1)[0]}
    if oauth.get("provider") == "microsoft-graph":
        return {"protocol": "graph", "authentication": "oauth2",
                "transport": "https" if not oauth.get("test_origin") else oauth["test_origin"].split(":", 1)[0]}
    return {"protocol": "imap-smtp", "authentication": oauth.get("provider", "password"),
            "incoming_transport": settings["imap"]["security"], "outgoing_transport": settings["smtp"]["security"]}


def mailbox_addresses(profile):
    settings = profile["settings"]
    for spec in (settings.get("ews"), settings.get("oauth")):
        if spec and spec.get("mailbox"):
            return {spec["mailbox"].casefold()}
    address = {settings["from"].casefold()}
    login = (settings.get("jmap") or settings.get("imap") or {}).get("user", "")
    if "@" in login:
        address.add(login.casefold())
    return address


def copies(call, account, folder, message_ids):
    def page(before=None):
        args = ["headers", "--folder", folder]
        if before is not None:
            args.extend(["--before", str(before)])
        return json.loads(call("--account", account, *args))

    first = data = page()
    epoch, total = first["uid_validity"], first["total"]
    matched = []
    scanned = 0
    last = None
    while True:
        if (data["uid_validity"], data["total"]) != (epoch, total):
            raise ObservationError("folder-changed-during-observation")
        for row in data["messages"]:
            uid = row["uid"]
            if not isinstance(uid, int) or (last is not None and uid >= last):
                raise ObservationError("inconsistent-uid-order")
            if "message_id" not in row:
                raise ObservationError("client-does-not-expose-message-id")
            field = row["message_id"]
            if field and any(value in field for value in message_ids):
                identifier = canonical_message_id(field)
                if identifier in message_ids:
                    matched.append((uid, identifier))
            scanned += 1
            last = uid
        before = data["before"]
        if before is None:
            break
        if not data["messages"] or before != last:
            raise ObservationError("inconsistent-page-cursor")
        data = page(before)
    if scanned != total:
        raise ObservationError("incomplete-folder-enumeration")
    parser = BytesHeaderParser()
    for uid, expected in matched:
        raw = call("--account", account, "receive", "--folder", folder, "--uid", str(uid),
                   "--uid-validity", str(epoch))
        ids = parser.parsebytes(raw).get_all("Message-ID", [])
        if len(ids) != 1 or canonical_message_id(ids[0]) != expected:
            raise ObservationError("original-message-id-mismatch")
    if first["before"] is not None:
        now = page()
        if (epoch, total, first["messages"][0]["uid"]) != (
                now["uid_validity"], now["total"], next((m["uid"] for m in now["messages"]), None)):
            raise ObservationError("folder-changed-during-observation")
    return Counter(message_id for _, message_id in matched)


def observe(args, report):
    env = dict(os.environ, XDG_DATA_HOME=str(args.data_home.resolve()))
    def call(*command):
        p = subprocess.run([args.binary, *map(str, command)], env=env, stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=120)
        if p.returncode:
            raise ObservationError("client-command-failed")
        return p.stdout

    if not (args.data_home / "gds-mail" / "accounts.sqlite3").is_file():
        raise ObservationError("test-profile-registry-missing")
    report["client"] = call("--version").decode().strip()
    profiles = {p["id"]: p for p in json.loads(call("accounts", "list"))["accounts"] if p["enabled"]}
    sender, recipient = (profiles.get(str(profile)) for profile in (args.sender, args.recipient))
    if not sender or not recipient or not mailbox_addresses(sender).isdisjoint(mailbox_addresses(recipient)):
        raise ObservationError("select-two-distinct-enabled-test-mailboxes")
    if args.sent_folder.casefold() == "inbox":
        raise ObservationError("choose-the-senders-sent-folder")
    report["sender"], report["recipient"] = map(inspect_profile, (sender, recipient))
    report["stage"] = "outbox"
    item = json.loads(call("--account", args.sender, "outbox", "show", args.item))["message"]
    if mailbox_addresses(recipient).isdisjoint(r["address"].casefold() for r in item["recipients"]):
        raise ObservationError("recipient-does-not-match-the-submission")
    expected = item["message_id"]
    report.update(message_id_sha256=sha256(expected.encode()).hexdigest(), delivery=item["delivery"],
                  sent_policy=item["policy"], archive=item["archive"])
    report["stage"] = "sent-folder-selection"
    expected_ids = {expected}
    receipt_count = None
    receipt_ids = set()
    if item.get("gmail_submission") and item["delivery"] == "accepted":
        # The receipt's Gmail resource ID only identifies a message in the sender's
        # mailbox. Recipients on other services can match the RFC header in that copy.
        report["submission_protocol"] = "gmail-https"
        report["sender"]["outgoing_transport"] = "https"
        witness = json.loads(call("--account", args.sender, "outbox", "observe-sent", args.item))
        if witness["folder"] != args.sent_folder:
            raise ObservationError("sent-folder-disagrees-with-server-role")
        ids, receipt_count = witness["message_ids"], witness["sent_count"]
        if (not isinstance(ids, list) or type(receipt_count) is not int or receipt_count < 0
                or not all(isinstance(value, str) and value for value in ids)
                or len(set(ids)) != len(ids) or len(ids) > receipt_count or bool(receipt_count) != bool(ids)):
            raise ObservationError("incomplete-sent-identity-evidence")
        receipt_ids.update(ids)
        expected_ids.update(receipt_ids)
        report["sent_folder_source"] = "gmail-receipt"
        report["provider_rewrote_message_id"] = any(value != expected for value in ids)
    else:
        report["sent_folder_source"] = sent_folder_source(call, args, sender, item)
    report["stage"] = "recipient-inbox"
    inbox = copies(call, args.recipient, "INBOX", expected_ids)
    report["inbox_copies"] = inbox.total()
    report["stage"] = "sender-sent"
    sent = copies(call, args.sender, args.sent_folder, expected_ids)
    report["sent_copies"] = sent.total()
    if item["delivery"] != "accepted" or report["inbox_copies"] != 1 or report["sent_copies"] != 1:
        raise ObservationError("delivery-or-copy-count-not-confirmed")
    if receipt_count is not None and (receipt_count != 1 or set(sent) != receipt_ids):
        raise ObservationError("gmail-sent-identity-not-confirmed")
    if inbox != sent:
        raise ObservationError("inbox-and-sent-message-ids-differ")
    report.update(stage="finished", result="pass")


def sent_folder_source(call, args, sender, item):
    catalog = json.loads(call("--account", args.sender, "folders"))
    selectable = [f for f in catalog if f["selectable"]]
    if not any(f["name"] == args.sent_folder for f in selectable):
        raise ObservationError("sent-folder-not-selectable")
    mapping = item.get("folder")
    source = "outbox-item"
    if not mapping:
        mapping = sender["settings"].get("sent_folder")
        source = "account-settings"
    if not mapping:
        roles = json.loads(call("--account", args.sender, "actions", "roles"))
        mapping = next((r["configured"] for r in roles if r["role"] == "sent"), None)
        source = "account-role"
    flagged = {f["name"] for f in selectable if any(v.casefold() == r"\sent" for v in f["flags"])}
    if mapping and args.sent_folder != mapping:
        raise ObservationError("sent-folder-disagrees-with-saved-destination")
    if not mapping and flagged and args.sent_folder not in flagged:
        raise ObservationError("sent-folder-disagrees-with-server-role")
    return source if mapping else ("special-use" if len(flagged) == 1 else "operator")


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("binary", type=Path)
    ap.add_argument("--data-home", type=Path, required=True, help="XDG data directory for the authorized test accounts")
    ap.add_argument("--sender", type=UUID, required=True, help="Saved sender profile UUID")
    ap.add_argument("--recipient", type=UUID, required=True, help="Saved recipient profile UUID")
    ap.add_argument("--item", type=UUID, required=True, help="Existing sender outbox item UUID")
    ap.add_argument("--sent-folder", required=True, help="Exact server name of the sender's Sent folder")
    args = ap.parse_args()
    args.binary = args.binary.resolve()
    report = {"observed_utc": datetime.now(timezone.utc).isoformat(), "stage": "profiles", "result": "unverified"}
    try:
        observe(args, report)
    except ObservationError as error:
        report["reason"] = str(error)
    except (OSError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
        report["reason"] = type(error).__name__
    print(json.dumps(report, indent=2))
    return int(report["result"] != "pass")


if __name__ == "__main__":
    sys.exit(main())
