"""Exercise production scheduled sending against an isolated GreenMail and SMTP relay."""
import email
import json
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
from email import policy
from pathlib import Path

from receipts import observe_submission, received
from local_demo import MAILBOX, local_server


def timestamp_after(delta):
    return (datetime.now(timezone.utc) + delta).isoformat()


def check(binary):
    with (
        tempfile.TemporaryDirectory(prefix="gds-scheduled-send-") as scratch,
        local_server(False) as (env, ports, _),
        observe_submission(ports["smtp"]) as smtp,
    ):
        root = Path(scratch)
        env.update(
            XDG_DATA_HOME=str(root),
            GDS_MAIL_SENT_MODE="server",
            GDS_MAIL_SMTP_PORT=str(smtp.server_address[1]),
            GDS_MAIL_PYTHON=sys.executable,
        )
        source = root / "body"
        original = "Frozen content before scheduling."
        source.write_text(original)

        def cli(*args):
            done = subprocess.run(
                [binary, *args], capture_output=True, env=env, timeout=20, check=True
            )
            return json.loads(done.stdout)

        def queue(name, *options):
            return cli(
                "send", "--to", MAILBOX, "--subject", name,
                "--body-file", str(source), *options,
            )

        def show(item):
            return cli("outbox", "show", item["id"])

        def concurrent(*args):
            with ThreadPoolExecutor(max_workers=2) as pool:
                tasks = [pool.submit(cli, *args) for _ in range(2)]
                for task in tasks:
                    task.result()

        manual = queue("Manual release", "--send-at", timestamp_after(timedelta(days=120)))
        undo = queue("Retracted", "--undo")
        assert undo["delivery"] == "grace" and manual["delivery"] == "scheduled"
        assert not smtp.connections and not received(env, MAILBOX)
        cli("outbox", "flush")
        cli("outbox", "submit", manual["id"])
        assert not smtp.connections and show(manual)["attempts"] == []
        cancelled = cli("outbox", "cancel", undo["id"])
        assert cancelled["delivery"] == "cancelled"
        assert all(r["state"] == "cancelled" for r in cancelled["recipients"])

        source.write_text("Different source file now.")
        concurrent("outbox", "send-now", manual["id"])
        assert len(smtp.connections) == 1
        assert show(manual)["message"]["schedule"]["release_reason"] == "manual"

        overdue = queue("Overdue", "--send-at", timestamp_after(timedelta(seconds=3)))
        assert len(smtp.connections) == 1
        time.sleep(max(0, overdue["schedule"]["due"] - time.time()) + 1)
        assert len(smtp.connections) == 1
        concurrent("outbox", "flush")
        cli("outbox", "flush")
        assert len(smtp.connections) == 2 and len(smtp.senders) == 2

        mails = [
            email.message_from_bytes(raw, policy=policy.default)
            for raw in received(env, MAILBOX)
        ]
        assert [str(m["Subject"]) for m in mails] == ["Manual release", "Overdue"]
        assert mails[0].get_body(preferencelist=("plain",)).get_content().strip() == original
        assert mails[1].get_body(preferencelist=("plain",)).get_content().strip() == source.read_text()
        assert len({str(m["Message-ID"]) for m in mails}) == 2
        assert show(undo)["attempts"] == []
        record = show(overdue)["message"]
        assert record["delivery"] == "accepted" and record["schedule"]["release_reason"] == "due"
        print(
            "PASS: no pre-deadline SMTP, undo without a connection, two concurrent releases "
            "produce one delivery, missed time survives restart, immutable MIME and two "
            "independent IMAP records."
        )


if __name__ == "__main__":
    check(str(Path(sys.argv[1]).resolve()))
