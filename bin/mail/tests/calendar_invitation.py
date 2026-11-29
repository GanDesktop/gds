"""Create real RFC 5322 calendar fixtures and verify byte-for-byte exports from the reader."""
import argparse
import hashlib
from email.message import EmailMessage
from email.policy import SMTP
from pathlib import Path

ZONE = """BEGIN:VTIMEZONE
TZID:Office/Eastern
BEGIN:DAYLIGHT
DTSTART:20070311T020000
TZOFFSETFROM:-0500
TZOFFSETTO:-0400
RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU
END:DAYLIGHT
BEGIN:STANDARD
DTSTART:20071104T020000
TZOFFSETFROM:-0400
TZOFFSETTO:-0500
RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU
END:STANDARD
END:VTIMEZONE"""
EVENTS = """BEGIN:VEVENT
UID:sprint@example.test
DTSTAMP:20260201T120000Z
DTSTART;TZID=Office/Eastern:20260307T090000
DURATION:P1D
SUMMARY:Spring planning
LOCATION:North Hall
ORGANIZER;CN="Project lead":mailto:lead@example.test
END:VEVENT
BEGIN:VEVENT
UID:holiday@example.test
DTSTAMP:20260201T120000Z
DTSTART;VALUE=DATE:20260309
DTEND;VALUE=DATE:20260312
SUMMARY:All-hands workshop
END:VEVENT
BEGIN:VEVENT
UID:local@example.test
DTSTAMP:20260201T120000Z
DTSTART:20260312T110000
SUMMARY:Local break
END:VEVENT"""
VALID = f"BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//Example//Invitations//EN\nMETHOD:REQUEST\n{ZONE}\n{EVENTS}\nEND:VCALENDAR\n".replace("\n", "\r\n").encode()
DAMAGED = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Missing END\r\n"


def generate(folder):
    folder.mkdir(parents=True, exist_ok=True)
    msg = EmailMessage(policy=SMTP)
    msg["From"] = "Project lead <lead@example.test>"
    msg["To"] = "Calendar tester <tester@example.test>"
    msg["Subject"] = "Quarterly planning invitations"
    msg.set_content("Calendar details and the workshop schedule are attached.")
    msg.add_attachment(VALID, maintype="text", subtype="calendar", params={"method": "REQUEST"}, filename="planning.ics")
    msg.add_attachment(DAMAGED, maintype="application", subtype="octet-stream", filename="damaged.ICS")
    (folder / "planning.eml").write_bytes(msg.as_bytes())
    (folder / "planning.ics").write_bytes(VALID)
    (folder / "damaged.ICS").write_bytes(DAMAGED)


def verify(root):
    for name, original in [("planning", VALID), ("damaged", DAMAGED)]:
        for purpose in ["saved", "opened"]:
            path = root / f"{purpose}-{name}.ics"
            assert path.read_bytes() == original, path
            print(path.name, hashlib.sha256(original).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("generate", "verify"))
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    (generate if args.action == "generate" else verify)(args.folder)
