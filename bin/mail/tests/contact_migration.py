#!/usr/bin/env python3
"""Exercise the actual migration CLI and inspect its SQLite output independently."""
import csv
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile


def check(binary, directory):
    data = directory / "destination"
    env = {k: v for k, v in os.environ.items() if not k.startswith("GDS_MAIL_")}
    env.update(XDG_DATA_HOME=str(data), HOME=str(directory), DBUS_SESSION_BUS_ADDRESS="unix:path=/no-contact-import-bus")
    db = data / "gds-mail/contacts.sqlite3"

    def run(step, kind, path, *args, exit_code=0):
        result = subprocess.run([binary, "migrate", step, "--format", kind, "--source", path, *args],
                                env=env, check=False, text=True, capture_output=True, timeout=28)
        assert (result.returncode == 0) == (exit_code == 0), (result.returncode, result.stdout, result.stderr)
        return json.loads(result.stdout)

    def contents():
        with sqlite3.connect(db) as conn:
            rows = conn.execute("SELECT p.name,a.address FROM people p JOIN addresses a ON a.person=p.id "
                                "ORDER BY p.name,a.address").fetchall()
        return rows

    # RFC 2426 / RFC 6350 properties with real CRLF lines, group prefixes, escaped
    # commas, folded UTF-8, an alternative name, and an unsupported group record.
    cards = directory / "地址簿.vcf"
    first = ("BEGIN:VCARD\r\nVERSION:3.0\r\nN:Zhang;Li;;;\r\nFN:张丽\\, 工作\r\n"
             "item1.EMAIL;TYPE=WORK:li@office.example\r\nEMAIL:li@home.example\r\n"
             "TEL;TYPE=WORK:+000000000\r\nUID:urn:uuid:qa-first\r\nEND:VCARD\r\n")
    second = ("BEGIN:VCARD\r\nVERSION:4.0\r\nFN;LANGUAGE=zh:季小\r\n 雨\r\n"
              "EMAIL:rain@example.test\r\nEND:VCARD\r\n")
    group = ("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Lists\r\nKIND:group\r\nMEMBER:mailto:li@office.example\r\nEND:VCARD\r\n")
    cards.write_bytes((first + second + first + group).encode())
    cards.chmod(0o444)
    digest = hashlib.sha256(cards.read_bytes()).hexdigest()
    rows = run("preview", "vcard", cards)["rows"]
    assert [r["state"] for r in rows] == ["new", "new", "duplicate", "unsupported"], rows
    assert "TEL" in rows[0]["detail"] and not db.exists()
    report = run("apply", "vcard", cards)
    assert report["completed"] == 2 and not report["failures"]
    assert any("TEL" in why for _, why in report["skipped"])
    assert sorted(contents()) == sorted([("张丽, 工作", "li@home.example"), ("张丽, 工作", "li@office.example"), ("季小雨","rain@example.test")])
    assert run("apply", "vcard", cards)["completed"] == 0
    assert hashlib.sha256(cards.read_bytes()).hexdigest() == digest

    # Independent CSV encoder produces standard escaped quotes, BOM, comma in the
    # name, and a quoted multiline cell. Explicit mappings select two email columns.
    source = directory / "contacts.csv"
    with source.open("w", encoding="utf-8-sig", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["昵称", "公司联络", "私人联络", "说明"])
        writer.writerow(['Li, "Research"', "a@example.test", "a2@example.test", "第一行\n第二行"])
        writer.writerow(['Li, "Research"', "b@example.test", "", ""])
        writer.writerow(['Li, "Research"', "b@EXAMPLE.TEST", "", ""])
        writer.writerow(["Other", "li@HOME.example", "", ""])
        writer.writerow(["Missing", "", "", ""])
    source.chmod(0o444)
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    assert run("preview","csv", source)["rows"][0]["state"] == "unsupported"
    mapping = ["--name-column", "昵称", "--email-column", "公司联络", "--email-column", "私人联络"]
    rows = run("preview","csv",source,*mapping)["rows"]
    assert [r["state"] for r in rows] == ["new", "new", "duplicate", "conflict", "failed"], rows
    report = run("apply","csv",source,*mapping,exit_code=1)
    assert report["completed"] == 2 and len(report["failures"]) == 2
    assert ("张丽, 工作", "li@home.example") in contents() and len(contents()) == 6
    assert hashlib.sha256(source.read_bytes()).hexdigest() == digest

    outlook = directory / "outlook.csv"
    outlook.write_text('First Name,Last Name,E-mail Address,E-mail 2 Address\r\nJo,Ming,jo@x.example,work@x.example\r\n',encoding="utf-8-sig")
    assert run("apply","csv",outlook)["completed"] == 1
    assert ("Jo Ming", "work@x.example") in contents()
    office = directory / "中文.csv"
    office.write_text("姓,名,电子邮件 1 - 值\r\n王,小明,ming@x.example\r\n", encoding="utf-8-sig")
    assert run("apply","csv",office)["completed"] == 1
    assert ("王小明", "ming@x.example") in contents()
    print("Verified vCard 3/4, RFC 4180 CSV, custom/automatic mappings, multiple addresses, duplicates, conflicts, invalid records, unchanged originals and repeat import.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="gds-contact-migration-") as temp:
        check(str(Path(sys.argv[1]).resolve()), Path(temp))
