"""Exercise durable snoozes and follow-ups against an independent IMAP client."""
import imaplib
import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
from email import policy
from email.message import EmailMessage
from pathlib import Path
from time import sleep

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


def check(binary):
    with local_server(False) as (env, ports, _), imaplib.IMAP4("127.0.0.1", ports["imap"]) as other:
        def run(*args, ok=True):
            p = subprocess.run([binary, *map(str, args)], env=env, capture_output=True, timeout=45)
            if ok:
                assert p.returncode == 0, (args, p.stderr)
                return json.loads(p.stdout)
            assert p.returncode != 0, args

        def append(key, parent=None):
            msg = EmailMessage()
            msg["From"] = "Robin <robin@example.test>"
            msg["Subject"] = "实地记录"
            msg["Message-ID"] = f"<{key}@example.test>"
            if parent:
                msg["In-Reply-To"] = f"<{parent}@example.test>"
            msg.set_content(key)
            assert other.append("INBOX", None, None, msg.as_bytes(policy=policy.SMTP))[0] == "OK"

        def at(delta):
            return (datetime.now(timezone.utc) + timedelta(seconds=delta)).isoformat(timespec="seconds")

        def schedule(uid, kind, deadline, folder="INBOX", epoch=None, revision=None, ok=True):
            args = ("reminders", "set", kind, "--uid", uid, "--folder", folder, "--epoch",
                    generation if epoch is None else epoch, "--at", deadline)
            result = run(*args, *(("--if-revision", revision) if revision else ()), ok=ok)
            return result["revision"] if ok else None

        def unified():
            return {r["uid"] for r in run("unified")["messages"]}

        other.login(env["GDS_MAIL_IMAP_USER"], env["GDS_MAIL_IMAP_PASSWORD"])
        for msg_id in ("read", "follow", "discard", "move"):
            append(msg_id)
        append("existing", "follow")
        generation = run("headers")["uid_validity"]
        assert unified() == {1, 2, 3, 4, 5}
        deadline = at(4)
        rev = schedule(1, "later", deadline)
        assert 1 not in unified()
        assert [v["uid"] for v in run("search", "read")] == [1]
        assert run("reminders", "due") == []
        assert other.select("INBOX", readonly=True)[0] == "OK"
        assert other.uid("SEARCH", None, "ALL")[1] == [b"1 2 3 4 5"]
        sleep(max(0, datetime.fromisoformat(deadline).timestamp() - datetime.now().timestamp()) + 0.12)
        # Reading the list can clear replies but cannot win the notification claim.
        assert not next(r for r in run("reminders", "list") if r["revision"] == rev)["notified"]
        with ThreadPoolExecutor(2) as pool:
            claims = list(pool.map(lambda _: run("reminders", "due"), range(2)))
        assert sorted(len(c) for c in claims) == [0, 1]
        assert next(r for batch in claims for r in batch)["revision"] == rev
        assert 1 in unified() and run("reminders", "due") == []

        old = schedule(2, "follow-up", at(600))
        new = schedule(2, "follow-up", at(700), revision=old)
        schedule(2, "follow-up", at(800), revision=old, ok=False)
        run("reminders", "dismiss", old, ok=False)
        assert run("reminders", "due") == []
        assert any(r["revision"] == new for r in run("reminders", "list"))
        append("unrelated")
        run("headers")
        run("reminders", "due")
        assert any(r["revision"] == new for r in run("reminders", "list"))
        append("newreply", "follow")
        run("headers")
        # The list alone clears a follow-up, even if the notification worker is asleep.
        assert all(r["revision"] != new for r in run("reminders", "list"))

        schedule(2, "follow-up", at(800), revision=new, ok=False)

        lost = schedule(3, "later", at(600))
        assert other.select("INBOX")[0] == "OK"
        assert other.uid("STORE", "3", "+FLAGS.SILENT", r"(\Deleted)")[0] == "OK"
        assert other.expunge()[0] == "OK"
        run("headers")
        assert all(r["revision"] != lost for r in run("reminders", "list"))
        assert other.create("Work")[0] == "OK"
        run("folders")
        moved = schedule(4, "follow-up", at(600))
        run("actions", "apply", "move", "--folder", "INBOX", "--epoch", generation, "--uid", 4, "--to", "Work")
        item = next(r for r in run("reminders", "list") if r["revision"] == moved)
        assert item["folder"] == "Work" and item["original_folder"] == "INBOX"
        run("reminders", "dismiss", moved)
        run("reminders", "dismiss", rev)
        assert run("reminders", "list") == []
    print("PASS: original membership preserved, wake once across two processes, exact reply clears follow-up, stale edit rejected, remote deletion and confirmed move reconciled")


if __name__ == "__main__":
    check(str(Path(sys.argv[1]).resolve()))
