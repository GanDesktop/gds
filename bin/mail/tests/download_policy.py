#!/usr/bin/env python3
"""Exercise offline download rules and quota safety against a private GreenMail."""
from datetime import datetime, timedelta, timezone
from email.message import EmailMessage
from email.policy import SMTP, default
from email import message_from_bytes
import imaplib
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


def exercise(binary):
    with local_server(False, extra_users=["second"]) as (env, ports, _), imaplib.IMAP4("127.0.0.1", ports["imap"]) as peer:
        peer.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])

        def call(*args, ok=True, cfg=env, raw=False):
            run = subprocess.run([binary, *map(str,args)], env=cfg, capture_output=True, timeout=90)
            assert (run.returncode == 0) == ok, (args, run.stderr.decode(), run.stdout[:300])
            if not ok or raw:
                return run.stdout
            return json.loads(run.stdout) if run.stdout else None

        def rule(*args, **kwargs):
            return call("download", *args, **kwargs)

        def add(folder, number, days=0, attached=False, oversize=False):
            message = EmailMessage(policy=SMTP)
            message["Subject"] = f"Message {number}"
            message["From"] = "QA <q@localhost>"
            message["To"] = env["GDS_MAIL_USER"]
            message["Date"] = "Thu, 01 Jan 1970 00:00:00 +0000"
            message.set_content(f"Body for {number}")
            if attached or oversize:
                message.add_attachment(b"a" * (6500000 if oversize else 4000), maintype="application", subtype="octet-stream", filename="proof.bin")
            assert peer.append(folder, None, datetime.now(timezone.utc)-timedelta(days=days), message.as_bytes())[0]=="OK"

        for name in ("Pinned", "Quota", "History", "Orphan"):
            assert peer.create(name)[0]=="OK"
        for num in range(25):
            add("Pinned",num, days=42)
        add("Quota",1)
        add("Quota",2,attached=True)
        add("History",1,days=50)
        add("History",2)
        add("Orphan",1)
        rule("set","--folder","Pinned","--pin")
        rule("set","--days",3)
        call("headers","--folder","INBOX")  # Regular GUI/CLI refresh downloads other pinned folders.
        pinned=rule("show","--folder","Pinned")
        assert pinned["usage"]["messages"]==25 and pinned["settings"]["overridden"], pinned
        blocked=dict(env,GDS_MAIL_IMAP_PASSWORD="fixture-invalid")
        page=call("headers","--cached","--folder","Pinned","--before",7, cfg=blocked)
        assert all(m["body_cached"] for m in page["messages"])
        assert "Body for 0" in call("receive","--cached","--folder","Pinned","--uid-validity",page["uid_validity"],"--uid",1,cfg=blocked,raw=True).decode()
        call("clear-bodies","--folder","Pinned",ok=False)
        hist=call("headers","--folder","History")
        assert {m["uid"]:m["body_cached"] for m in hist["messages"]}=={1:False,2:True},hist
        assert not rule("show","--folder","History")["settings"]["overridden"]
        rule("set","--folder","History","--headers-only")
        add("History",3)
        assert not call("headers","--folder","History")["messages"][0]["body_cached"]
        rule("inherit","--folder","History")
        assert rule("sync","--folder","History")["downloaded"]==1
        call("headers","--folder","Quota")
        usage=rule("show","--folder","Quota")["usage"]
        assert usage["attachment"]>4000 and usage["body"]>0,usage
        rule("set","--folder","Quota","--attachment-bytes",0)
        report=rule("clean"); assert report["removed"]==1,report
        quota=call("headers","--cached","--folder","Quota")
        assert {m["uid"]:m["body_cached"] for m in quota["messages"]}=={1:True,2:False},quota
        assert rule("sync","--folder","Quota")["downloaded"]==0
        # Loosening an individual rule admits previously evicted UIDs.
        rule("inherit","--folder","Quota")
        assert rule("sync","--folder","Quota")["downloaded"]==1
        call("headers","--folder","Orphan")
        rule("set","--folder","Orphan","--body-bytes",0)
        report=rule("clean",cfg=blocked)
        assert report["retained_unverified"]==1 and report["removed"]==0,report
        peer.select("Orphan")
        peer.uid("STORE","1","+FLAGS","(\\Deleted)")
        peer.expunge()
        report=rule("clean")
        assert report["retained_unverified"]==1 and report["removed"]==0,report
        assert rule("show","--folder","Orphan")["usage"]["messages"]==1
        # Draft snapshots are covered by the companion unit test; exercise real queued MIME here.
        directory=Path(env["XDG_DATA_HOME"])
        body=directory/"unsent.txt"
        body.write_text("immutable attachment contents")
        call("send","--queue","--to","reader@localhost","--subject","unsent","--body-file",body,"--attach",body,raw=True)
        import sqlite3
        queued=next(directory.glob("gds-mail/outbox/*.sqlite3"))
        def snapshot():
            with sqlite3.connect(queued) as db:
                return db.execute("SELECT mime FROM messages WHERE subject='unsent'").fetchone()[0]
        frozen=snapshot()
        assert next(message_from_bytes(frozen,policy=default).iter_attachments()).get_payload(decode=True)==body.read_bytes()
        rule("set","--body-bytes",0,"--attachment-bytes",0)
        rule("clean")
        assert snapshot()==frozen
        assert rule("show","--folder","Pinned")["usage"]["messages"]==25
        second=dict(env,GDS_MAIL_IMAP_USER="second@localhost")
        assert rule("show","--folder","Pinned",cfg=second)["settings"]["effective"]["pin"] is False
        assert rule("show",cfg=second)["settings"]["account"]["body_budget"] is None
        rule("inherit")
        add("Pinned",26,oversize=True)
        report=rule("sync","--folder","Pinned")
        assert report["too_large"]==1 and rule("show","--folder","Pinned")["usage"]["messages"]==25,report
        # Interrupt the second window of a new burst. Committed originals survive.
        # The scan cursor advances only after the entire requested range completes.
        for number in range(23):
            add("Pinned", 100+number)
        fail_second = directory/"interrupt-download"
        fail_second.write_text(f"""#!{sys.executable}
import json, subprocess, sys
data = sys.stdin.buffer.read()
req = json.loads(data) if data else {{}}
if sys.argv[-1] == "sync" and req.get("download") and req.get("before") is not None:
    sys.exit("Fixture interrupted the second download page.")
sys.exit(subprocess.run([sys.executable, *sys.argv[1:]], input=data).returncode)
""")
        fail_second.chmod(0o700)
        rule("sync","--folder","Pinned",cfg=dict(env,GDS_MAIL_PYTHON=str(fail_second)),ok=False)
        assert rule("show","--folder","Pinned")["usage"]["messages"] == 45
        assert rule("sync","--folder","Pinned")["downloaded"] == 3
        assert rule("sync","--folder","Pinned")["downloaded"] == 0
        assert rule("show","--folder","Pinned")["usage"]["messages"] == 48
        rule("set","--folder","DeletedPin","--pin")
        assert call("headers","--folder","INBOX")["unavailable_pins"] == ["DeletedPin"]
        rule("inherit","--folder","DeletedPin")
        assert rule("show","--folder","inbox") == rule("show","--folder","INBOX")
        print("PASS: regular refresh pins 25 originals, INTERNALDATE window, offline original, account isolation, independent MIME budgets, verified eviction, oversized report, interrupted 23-message incremental scan and immutable queued attachment")


if __name__ == "__main__":
    exercise(sys.argv[1])
