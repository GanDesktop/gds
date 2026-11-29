#!/usr/bin/env python3
"""Check address completion against accepted SMTP recipients in two isolated accounts."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


def exercise(binary):
    with local_server(False, extra_users=("one", "two", "private")) as (first, _, _), local_server(False) as (second, _, _), tempfile.TemporaryDirectory() as root:
        data = dict(XDG_DATA_HOME=root)
        owner, peer = first | data, second | data

        def cmd(*args, env=owner, ok=True):
            result = subprocess.run([binary, *args], env=env, capture_output=True, timeout=30)
            assert bool(result.returncode == 0) == ok, (args, result.stderr.decode())
            return json.loads(result.stdout) if result.stdout and ok else None

        for email in ["one@localhost", "two@localhost"]:
            cmd("contacts", "person", "--name", "同名", "--email", email)
        people = cmd("contacts", "list")["people"]
        addresses = [p["addresses"][0] for p in people]
        group = cmd("contacts", "group", "--name", "设计组", "--member", addresses[0]["id"], "--member", addresses[1]["id"])
        several = cmd("contacts", "suggest", "同名")
        assert {r["mailbox"]["email"] for r in several} == {"one@localhost", "two@localhost"}
        candidate, = cmd("contacts", "suggest", "设计")
        assert candidate["id"] == group["id"] and len(candidate["members"]) == 2
        body = Path(root) / "body"
        body.write_text("会议纪要", encoding="utf-8")
        pending = cmd("send", "--queue", "--to", "one@localhost", "--cc", "two@localhost", "--bcc", "private@localhost",
                      "--subject", "Contacts QA", "--body-file", str(body))
        assert not cmd("contacts", "recent")["recent"]
        cmd("outbox", "submit", pending["id"])
        assert set(cmd("contacts", "recent")["recent"]) == {"one@localhost", "two@localhost", "private@localhost"}
        assert not cmd("contacts", "recent", env=peer)["recent"]
        recent, = cmd("contacts", "suggest", "private")
        assert recent["kind"] == "recent"
        cmd("contacts", "hide", "--email", "one@localhost")
        cmd("contacts", "hide", "--email", "private@localhost")
        cmd("contacts", "hide", "--group", group["id"])
        assert not cmd("contacts", "suggest", "private")
        assert not cmd("contacts", "suggest", "设计")
        assert len(cmd("contacts", "suggest", "同名")) == 1
        assert len(cmd("contacts", "suggest", "同名", env=peer)) == 2
        assert cmd("contacts", "suggest", "设计", env=peer)[0]["kind"] == "group"
        cmd("contacts", "unhide", "email:private@localhost")
        assert cmd("contacts", "suggest", "private") == [recent]
        print("PASS: same-name contacts, group members, accepted recipients and account-scoped suppression")


if __name__ == "__main__":
    exercise(os.path.abspath(sys.argv[1]))
