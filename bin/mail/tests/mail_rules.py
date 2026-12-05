#!/usr/bin/env python3
"""Local production-CLI rule acceptance. Both SMTP delivery and the verifying IMAP reader use loopback."""
import imaplib
import json
from email.message import EmailMessage
from email import policy
from pathlib import Path
import smtplib
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


def exercise(binary):
    with local_server(False, extra_users=("second",)) as (env, ports, _), tempfile.TemporaryDirectory() as private:
        env.update(HOME=private, XDG_CONFIG_HOME=private, DBUS_SESSION_BUS_ADDRESS=f"unix:path={private}/no-session")
        user = env["GDS_MAIL_USER"]

        def cli(*args, fail=False, other=False, offline=False):
            config = dict(env)
            if other:
                for key in ("GDS_MAIL_USER","GDS_MAIL_IMAP_USER","GDS_MAIL_SMTP_USER"):
                    config[key] = "second@localhost"
            if offline:
                for key in ("GDS_MAIL_PASSWORD","GDS_MAIL_IMAP_PASSWORD","GDS_MAIL_SMTP_PASSWORD"):
                    config.pop(key, None)
            proc = subprocess.run([binary, *map(str, args)], env=config, capture_output=True, timeout=45)
            assert bool(proc.returncode) == fail, (args, proc.stderr.decode(), proc.stdout.decode())
            return proc.stderr.decode() if fail else json.loads(proc.stdout)

        def rules(*args, **kwargs):
            return cli("rules", *args, **kwargs)

        def deliver(subject, sender="desk@localhost", cc=None):
            message = EmailMessage(policy=policy.SMTP)
            message["From"], message["To"], message["Subject"] = sender, user, subject
            if cc:
                message["Cc"] = cc
            message.set_content("Local fixture")
            with smtplib.SMTP("127.0.0.1", ports["smtp"], timeout=6) as local:
                local.login(user, env["GDS_MAIL_PASSWORD"])
                assert not local.send_message(message, from_addr=sender, to_addrs=[user])

        with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=10) as peer:
            peer.login(user, env["GDS_MAIL_PASSWORD"])

            def count(folder):
                code, response = peer.select(folder, readonly=True)
                assert code == "OK"
                return int(response[0])

            cli("actions", "create", "Processed")
            deliver("既有账单")
            tag = rules("save", "--name", "标记", "--subject", "账单", "--sender", "TEAM@", "--any", "--tag", "规则命中")
            move = rules("save", "--name", "归档", "--subject", "账单", "--recipient", "audit@", "--move-to", "Processed")
            stop = rules("save", "--name", "优先停止", "--subject", "忽略", "--tag", "保留", "--stop")
            rules("position", stop["id"], 1)
            assert [r["id"] for r in rules("list")] == [stop["id"], tag["id"], move["id"]]
            assert cli("headers")["total"] == 1 and not rules("history")
            initial = rules("preview")
            assert [h["subject"] for h in initial["hits"]] == ["既有账单"]
            assert not rules("history")
            deliver("到达账单", cc="Audit@localhost")
            deliver("忽略账单", cc="audit@localhost")
            deliver("团队通知", sender="Team@localhost")
            deliver("私人来信")
            cli("headers")
            first = rules("history")
            assert len(first) == 4 and all(r["state"] == "applied" and r["trigger"] == "arrival" for r in first), first
            assert [r["rule_name"] for r in reversed(first) if r["subject"] == "到达账单"] == ["标记", "归档"]
            assert [r["rule_name"] for r in first if r["subject"] == "忽略账单"] == ["优先停止"]
            assert count("INBOX") == 4 and count("Processed") == 1
            assert [t["name"] for t in cli("headers", "--folder", "Processed", "--cached")["messages"][0]["labels"]] == ["规则命中"]
            cli("headers")
            assert rules("history") == first
            assert rules("apply", initial["id"], "--queue", offline=True) == {"added": 1, "skipped": 0}
            assert rules("apply", initial["id"], offline=True) == {"added": 0, "skipped": 1}
            assert len(rules("history")) == 5
            assert not rules("list", other=True)
            assert rules("apply", initial["id"], fail=True, other=True)
            stale = rules("preview")
            rules("disable", tag["id"])
            assert "Rules changed" in rules("apply", stale["id"], fail=True)
            rules("enable", tag["id"])
            # After a disconnected period larger than one window, catch-up visits every UID.
            for i in range(26):
                deliver(f"批次账单 {i}")
            cli("headers")
            assert len(rules("history")) == 31
            cli("headers")
            assert len(rules("history")) == 31 and count("Processed") == 1
            # A confirmed offline manual move uses its existing durable intent on reconnect.
            manual = rules("save", "--name", "手动整理", "--subject", "私人来信", "--move-to", "Processed")
            view = rules("preview")
            pending = [h for h in view["hits"] if not h["recorded"]]
            assert [h["rule_id"] for h in pending] == [manual["id"]]
            assert rules("apply", view["id"], "--queue", offline=True)["added"] == 1
            assert rules("history")[0]["state"] == "pending" and count("Processed") == 1
            cli("headers")
            assert count("Processed") == 2 and rules("history")[0]["state"] == "applied"
            assert rules("apply", view["id"])["added"] == 0 and count("Processed") == 2
            rules("delete", manual["id"])
            assert rules("history")[0]["rule_name"] == "手动整理"
            print("GreenMail SMTP + IMAP: ordered AND/OR, terminal match, 26 catch-up arrivals, exact manual preview, offline replay, independent accounts and durable audit passed.")


if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
