"""Build a private Outlook interop mailbox and check files saved through the app.

The Apache POI HMEF sample and its six reference files are downloaded, never
bundled. Its pinned tree carries the Apache License 2.0 in legal/LICENSE.
"""
import argparse
from datetime import datetime, timezone
from email.message import EmailMessage
from email.policy import SMTP
import hashlib
from pathlib import Path
from struct import pack
from urllib.request import urlopen
from uuid import UUID

REV = "52401ba0d834014c098a60873f24022ee401df3f"
BASE = f"https://raw.githubusercontent.com/apache/poi/{REV}/test-data/hmef/"
FILES = {
    "quick-winmail.dat": "628a17f328eeda3712175f0e6199aca69658889cd5a9f7723c078e7920799c9f",
    "quick-contents/quick.pdf": "263bea348ce44185f191b32efee29be44ef7ef7cc45ed32b9ae6753b1103d7d0",
    "quick-contents/quick.doc": "1240639edc264abf046523eed4bd0a154b0c4e487a9ec8b74be9d0c51b7de124",
    "quick-contents/quick.html": "5e7daab0b3edcfeec62bbde2371c95fc4fe7099469448abcee94cd49ffba072e",
    "quick-contents/quick.txt": "becf39adaa5a3526600ed1d443b5fd382e9879c219a08d183c0660382c59fb56",
    "quick-contents/quick.xml": "cc1704ac3bf0c4b83388c4e1912bbca08cc4dadcfc551521112b55794770a20c",
    "quick-contents/message.rtf": "81f0340e47351ec2472303af15d31381169b0d9caad489d4b24383eb727671a0",
}


def meeting():
    """Minimal MS-OXTNEF/OCAL vector with native named properties, not text/calendar."""
    group = UUID("00062002-0000-0000-c000-000000000046").bytes_le

    def prop(tag, kind, value, named=0):
        header = pack("<HH", kind, tag)
        if named:
            header += group + pack("<II", 0, named)
        if kind == 0x40:
            ticks = (int(value.timestamp()) + 11644473600) * 10_000_000
            return header + pack("<Q", ticks)
        data = (value + "\0").encode("utf-16le")
        return header + pack("<II", 1, len(data)) + data + b"\0" * (-len(data) % 4)

    def attr(tag, value):
        return pack("<BII", 1, tag, len(value)) + value + pack("<H", sum(value) % 65536)

    fields = [
        prop(0x001A, 0x1F, "IPM.Schedule.Meeting.Request"),
        prop(0x0037, 0x1F, "Engineering review"),
        prop(0x8001, 0x1F, "Building B · 开放会议室", 0x8208),
        prop(0x8002, 0x40, datetime(2026, 11, 2, 10, 30, tzinfo=timezone.utc), 0x820D),
        prop(0x8003, 0x40, datetime(2026, 11, 2, 11, 15, tzinfo=timezone.utc), 0x820E),
    ]
    return pack("<IH", 0x223E9F78, 1) + attr(0x00089006, pack("<I", 0x10000)) + attr(
        0x00069003, pack("<I", len(fields)) + b"".join(fields))


def email(path, subject, data):
    msg = EmailMessage(policy=SMTP)
    msg["Subject"] = subject
    msg["From"] = "Exchange fixture <fixture@example.test>"
    msg["To"] = "Reader <reader@example.test>"
    msg.set_content("The plain-text alternative remains readable.")
    msg.add_attachment(data, maintype="application", subtype="ms-tnef", filename="winmail.dat")
    path.write_bytes(msg.as_bytes())


def generate(root):
    root.mkdir(parents=True, exist_ok=True)
    for name, digest in FILES.items():
        dest = root / name
        if not dest.exists():
            dest.parent.mkdir(parents=True, exist_ok=True)
            with urlopen(BASE + name, timeout=30) as response:
                data = response.read()
            assert hashlib.sha256(data).hexdigest() == digest, name
            dest.write_bytes(data)
        assert hashlib.sha256(dest.read_bytes()).hexdigest() == digest, name
    original = (root / "quick-winmail.dat").read_bytes()
    bad = original[:-1]
    (root / "damaged.dat").write_bytes(bad)
    (root / "meeting.dat").write_bytes(meeting())
    email(root / "package.eml", "Outlook package with five files", original)
    email(root / "meeting.eml", "Meeting request from Outlook", meeting())
    email(root / "damaged.eml", "Incomplete Outlook package", bad)


def oracle(root):
    """Independently interpret the meeting fixture with tnefparse 1.4.0."""
    from tnefparse import TNEF
    records = TNEF((root / "meeting.dat").read_bytes()).mapiprops
    values = {p.guid_prop or p.name: p.data for p in records}
    assert values[0x1A] == "IPM.Schedule.Meeting.Request"
    assert values[0x37] == "Engineering review"
    assert values[0x8208] == "Building B · 开放会议室"
    assert values[0x820D] == datetime(2026, 11, 2, 10, 30)
    assert values[0x820E] == datetime(2026, 11, 2, 11, 15)
    assert all(p.guid == UUID("00062002-0000-0000-c000-000000000046")
               for p in records if p.guid_prop)
    print("tnefparse independently decoded the appointment class, subject, location and UTC interval")


def verify(root):
    for exported, source in {"quick.pdf": "quick-contents/quick.pdf", "message.rtf": "quick-contents/message.rtf",
                             "original.dat": "quick-winmail.dat", "damaged.dat": "damaged.dat"}.items():
        data = (root / "exports" / exported).read_bytes()
        assert data == (root / source).read_bytes(), exported
        print(exported, len(data), hashlib.sha256(data).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("generate", "verify", "oracle"))
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    {"generate": generate, "verify": verify, "oracle": oracle}[args.action](args.folder)
