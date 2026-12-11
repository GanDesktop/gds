"""H03. Use separate SMTP and IMAP clients to observe a real organizer's invited attendee."""

from concurrent.futures import ThreadPoolExecutor
import email
import imaplib
import json
from pathlib import Path
import smtplib
import subprocess
import sys
from email.message import EmailMessage
from email.policy import SMTP, default

from sender_identities import local_server
from calendar_invitation import ZONE

LEAD = "lead@localhost"
READER = "reader@localhost"
ALIAS = "events@localhost"
UID = "team:review@example.test"


def invitation(
    subject,
    *,
    seq=1,
    stamp="20260224T120000Z",
    start="20260307T090000",
    method="REQUEST",
    recipients=(ALIAS,),
    organizer=LEAD,
    author=None,
    uid=UID,
    recurrence=None,
    recurrence_zone=None,
    mime_method=None,
):
    lines = [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "PRODID:-//Independent organizer//EN",
        "METHOD:" + method,
        ZONE,
        "BEGIN:VEVENT",
        "UID:" + uid,
        "DTSTAMP:" + stamp,
        "SEQUENCE:" + str(seq),
        "ORGANIZER:mailto:" + organizer,
    ]
    if method == "REQUEST":
        lines += [
            "DTSTART;TZID=Office/Eastern:" + start,
            "DURATION:P1D",
            "LOCATION:North Hall",
            "SUMMARY:" + subject,
        ]
    if recurrence:
        lines += [
            "RECURRENCE-ID"
            + (";TZID=" + recurrence_zone if recurrence_zone else "")
            + ":"
            + recurrence
        ]
    lines += ["ATTENDEE;RSVP=TRUE:mailto:" + r for r in recipients]
    lines += ["END:VEVENT", "END:VCALENDAR", ""]
    m = EmailMessage(policy=SMTP)
    m["From"] = author or organizer
    m["To"] = READER
    m["Subject"] = subject
    m.set_content("Please use your calendar to review this meeting.")
    m.add_attachment(
        "\r\n".join(lines).replace("\r\n", "\n").replace("\n", "\r\n").encode(),
        maintype="text",
        subtype="calendar",
        filename="meeting.ics",
        params={"method": mime_method or method},
    )
    return m


def deliver(mail, message):
    with smtplib.SMTP("127.0.0.1", int(mail["GDS_MAIL_SMTP_PORT"]), timeout=8) as smtp:
        smtp.login(LEAD, mail["GDS_MAIL_PASSWORD"])
        smtp.send_message(message, from_addr=LEAD, to_addrs=[READER])


def replies(mail):
    with imaplib.IMAP4("127.0.0.1", int(mail["GDS_MAIL_IMAP_PORT"]), timeout=8) as imap:
        imap.login(LEAD, mail["GDS_MAIL_PASSWORD"])
        imap.select("INBOX", readonly=True)
        found = []
        for uid in imap.uid("SEARCH", None, "ALL")[1][0].split():
            data = imap.uid("FETCH", uid, "(BODY.PEEK[])")[1]
            msg = email.message_from_bytes(
                next(p[1] for p in data if isinstance(p, tuple)), policy=default
            )
            assert (
                msg.get_content_type() == "text/calendar"
                and msg.get_param("method").upper() == "REPLY"
            )
            lines = (
                msg.get_payload(decode=True).decode().replace("\r\n ", "").splitlines()
            )
            assert "METHOD:REPLY" in lines and "ORGANIZER:mailto:" + LEAD in lines
            assert msg["To"].addresses[0].addr_spec == LEAD
            found.append(
                (msg["From"].addresses[0].addr_spec, str(msg["Message-ID"]), lines)
            )
        return found


def cli(binary, env, *args, fail=False):
    r = subprocess.run(
        [binary, *map(str, args)], env=env, capture_output=True, text=True, timeout=25
    )
    assert (r.returncode != 0) == fail, (args, r.stderr, r.stdout)
    return r.stderr if fail else json.loads(r.stdout)


def location(binary, mail, subject):
    index = cli(binary, mail, "headers")
    uid = next(m["uid"] for m in index["messages"] if m["subject"] == subject)
    return [
        "--folder",
        "INBOX",
        "--uid",
        str(uid),
        "--epoch",
        str(index["uid_validity"]),
    ]


def exercise(binary):
    with (
        local_server(False, extra_users=("lead", "other")) as (incoming, _, _),
        local_server(False, extra_users=("lead",)) as (outgoing, _, _),
    ):
        env = dict(incoming, GDS_MAIL_SENT_MODE="server", TZ="Europe/Berlin")
        env.update(
            {k: v for k, v in outgoing.items() if k.startswith("GDS_MAIL_SMTP_")}
        )
        cli(binary, env, "identities", "set", "--from", ALIAS)

        def put(subject, **kwargs):
            deliver(incoming, invitation(subject, **kwargs))
            return location(binary, env, subject)

        def respond(loc, answer, mail=None, extra=(), fail=False):
            return cli(
                binary,
                mail or env,
                "meetings",
                "respond",
                *loc,
                answer,
                *extra,
                fail=fail,
            )

        first = put("Team planning")
        shown = cli(binary, env, "meetings", "show", *first)
        assert (
            shown["identities"] == [ALIAS]
            and shown["event"]["start"] == "20260307T140000Z"
            and shown["event"]["end"] == "20260308T130000Z"
        )
        assert replies(outgoing) == [] and cli(binary, env, "meetings", "list") == []
        one = respond(first, "accept", extra=("--calendar", "Work"))
        assert one["target"] == "Work" and one["delivery"] == "accepted"
        again = put("Team planning")
        assert respond(again, "accept")["outbox"] == one["outbox"]
        received = replies(outgoing)
        assert (
            len(received) == 1
            and received[0][0] == ALIAS
            and "ATTENDEE;PARTSTAT=ACCEPTED:mailto:" + ALIAS in received[0][2]
        )
        newer = put("New start", seq=2, start="20260309T100000")
        staged = respond(newer, "tentative", extra=("--queue-only",))
        assert (
            staged["target"] == "Work"
            and staged["event"]["start"] == "20260309T140000Z"
            and len(replies(outgoing)) == 1
        )
        unavailable = dict(env, GDS_MAIL_SMTP_PASSWORD="incorrect-test-only")
        cli(binary, unavailable, "meetings", "retry", *newer)
        assert len(replies(outgoing)) == 1
        retry = cli(binary, env, "meetings", "retry", *newer)
        assert retry["outbox"] == staged["outbox"] and retry["delivery"] == "accepted"
        assert (
            respond(newer, "tentative")["outbox"] == staged["outbox"]
            and len(replies(outgoing)) == 2
        )
        assert "superseded" in respond(first, "decline", fail=True)
        decline = respond(newer, "decline")
        assert (
            decline["delivery"] == "accepted"
            and "ATTENDEE;PARTSTAT=DECLINED:mailto:" + ALIAS in replies(outgoing)[-1][2]
        )
        pending = put(
            "Revised details", seq=2, stamp="20260225T120000Z", start="20260309T110000"
        )
        assert (
            respond(pending, "accept", extra=("--queue-only",))["delivery"] == "queued"
        )
        cancel = put("Cancelled", seq=3, method="CANCEL", recipients=())
        c = respond(cancel, "cancel")
        assert (
            c["response"] == "cancelled"
            and c["outbox"] is None
            and c["event"]["start"] == "20260309T150000Z"
        )
        assert (
            respond(cancel, "cancel")["response"] == "cancelled"
            and len(replies(outgoing)) == 3
        )
        assert len(cli(binary, env, "meetings", "list")) == 1
        assert any(
            i["delivery"] == "cancelled" for i in cli(binary, env, "outbox", "list")
        )
        assert "superseded" in respond(pending, "accept", fail=True)
        spoof = put("Wrong organizer", seq=5, organizer="bad@localhost", author=LEAD)
        assert (
            "organizer"
            in cli(binary, env, "meetings", "show", *spoof, fail=True).lower()
        )
        foreign = put("Other invitee", uid="other", recipients=("someone@localhost",))
        assert "identity" in cli(binary, env, "meetings", "show", *foreign, fail=True)
        mismatch = put("Wrong MIME method", uid="other", mime_method="PUBLISH")
        assert "conflict" in cli(binary, env, "meetings", "show", *mismatch, fail=True)
        other = dict(
            env,
            GDS_MAIL_IMAP_USER="other@localhost",
            GDS_MAIL_SMTP_USER="other@localhost",
            GDS_MAIL_FROM="other@localhost",
        )
        assert cli(binary, other, "meetings", "list") == []
        occurrence = put(
            "Weekly exception",
            uid="weekly",
            recurrence="20260309T090000",
            recurrence_zone="Office/Eastern",
        )
        with ThreadPoolExecutor(max_workers=2) as jobs:
            commits = list(
                jobs.map(
                    lambda _: respond(occurrence, "accept", extra=("--queue-only",)),
                    range(2),
                )
            )
        assert commits[0]["outbox"] == commits[1]["outbox"]
        cli(binary, env, "meetings", "retry", *occurrence)
        wire = replies(outgoing)[-1][2]
        assert (
            'RECURRENCE-ID;TZID="Office/Eastern":20260309T090000' in wire
            and "BEGIN:VTIMEZONE" in wire
        )
        clash = put(
            "Conflicting edit",
            uid="weekly",
            recurrence="20260309T090000",
            recurrence_zone="Office/Eastern",
        )
        assert "Conflicting" in respond(clash, "decline", fail=True)
        imposter = put(
            "Different organizer", uid="weekly", seq=8, organizer="intruder@localhost"
        )
        assert "Organizer differs" in respond(imposter, "accept", fail=True)
        mixed = put("Shared invitation", uid="team-aliases", recipients=(ALIAS, READER))
        assert "Choose one" in respond(mixed, "accept", fail=True)
        assert (
            respond(mixed, "accept", extra=("--identity", ALIAS, "--queue-only"))[
                "attendee"
            ]
            == ALIAS
        )
        whole = put("Series cancelled", uid="weekly", seq=9, method="CANCEL")
        respond(whole, "cancel")
        series = [
            r
            for r in cli(binary, env, "meetings", "list")
            if r["event"]["uid"] == "weekly"
        ]
        assert len(series) == 2 and all(
            r["response"] == "cancelled" and r["event"]["sequence"] == 9 for r in series
        )
        assert len(replies(outgoing)) == 4
        print(
            "Two independent GreenMail servers confirmed attendee identity, DST, same-version conflicts, concurrent deduplication, RSVP retry, single occurrences and series cancellation without email."
        )


if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
