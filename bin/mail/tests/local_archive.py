#!/usr/bin/env python3
"""Exercise independent local originals and portable mbox files with the mail executable."""
import imaplib
from contextlib import closing
import json
import mailbox
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


def exercise(binary):
    with TemporaryDirectory() as temp, local_server(False) as (env, ports, _):
        root = Path(temp)
        env = dict(env, XDG_DATA_HOME=str(root / "one"))

        def run(*args, raw=False, config=env):
            result = subprocess.run([binary, *map(str, args)], env=config, capture_output=True, timeout=35)
            assert result.returncode == 0, (args, result.stderr.decode())
            return result.stdout if raw else (json.loads(result.stdout) if result.stdout else None)

        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as peer:
            peer.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
            sample = (ROOT / "examples/mail-reader/assets/invoice.eml").read_bytes()
            assert peer.append("INBOX", None, None, sample)[0] == "OK"
            run("actions", "create", "SafetyTrash")
            page = run("headers")
            uid = page["messages"][0]["uid"]
            epoch = page["uid_validity"]
            folder = run("archive", "create", "本地档案")["id"]
            original = run("receive", "--uid", uid, "--uid-validity", epoch, raw=True)
            save = ["archive", "save", folder, "--uid", uid, "--uid-validity", epoch]
            first = run(*save)
            local_id = first["stored"]["id"]
            assert first["remote_action"] is None
            peer.select("INBOX", readonly=True)
            assert peer.uid("search", None, "ALL")[1][0]
            offline = dict(env)
            for name in ("GDS_MAIL_PASSWORD", "GDS_MAIL_IMAP_PASSWORD"):
                offline.pop(name, None)
            queued = run(*save, "--cached", "--trash", "SafetyTrash", config=offline)
            assert queued["stored"]["duplicate"] and queued["remote_action"]["state"] == "pending"
            moved = run(*save, "--trash", "SafetyTrash")
            assert moved["remote_action"]["state"] == "applied", moved
            assert moved["remote_action"]["id"] == queued["remote_action"]["id"]
            assert run(*save, "--trash", "SafetyTrash")["remote_action"]["id"] == moved["remote_action"]["id"]
            assert peer.uid("search", None, "ALL")[1][0] == b""
            peer.select("SafetyTrash")
            peer.store("1", "+FLAGS", r"(\Deleted)")
            peer.expunge()
            assert peer.search(None, "ALL")[1][0] == b""
            run("clear-bodies", "--folder", "INBOX")
            run("clear-bodies", "--folder", "SafetyTrash")
            assert run("archive", "read", local_id, raw=True, config=offline) == original
            archive = root / "local.sqlite3"
            run("archive", "backup", archive)
            other = dict(offline, XDG_DATA_HOME=str(root / "two"))
            assert run("archive", "restore", archive, config=other)["restored"] == 1
            assert run("archive", "read", local_id, raw=True, config=other) == original
            assert run("archive", "folders", config=other)[0]["bytes"] == len(original)
            exported = root / "送达.mbox"
            assert run("archive", "export", folder, exported, "--mbox")["completed"] == 1
            with closing(mailbox.mbox(exported, create=False)) as standard:
                message, = standard.values()
                assert message.get("Subject") and message.get_content_type() == "multipart/alternative"
            # The HTML reader's preview ceiling must not truncate a durable archive.
            large = b"From: test@localhost\r\nSubject: Large archive\r\nDate: Sat, 29 Nov 2025 00:00:00 +0000\r\n\r\n" + (b"x"*76 + b"\r\n") * 110000
            assert peer.append("INBOX", None, None, large)[0] == "OK"
            page = run("headers")
            large_uid = page["messages"][0]["uid"]
            archived = run("archive", "save", folder, "--uid", large_uid, "--uid-validity", page["uid_validity"])
            peer.select("INBOX", readonly=True)
            wire = peer.uid("FETCH", str(large_uid), "(BODY.PEEK[])")[1][0][1]
            assert len(wire) > 8*1024*1024
            assert run("archive", "read", archived["stored"]["id"], raw=True) == wire
            independent = root / "independent.mbox"
            with closing(mailbox.mbox(independent)) as standard:
                standard.add(original)
            imported = run("archive", "create", "External mbox")["id"]
            assert run("archive", "import", imported, independent)["completed"] == 1
            assert len(run("archive", "import", imported, independent)["duplicates"]) == 1
    print("PASS: server copy, offline move, remote expunge, eviction, restoration and independent mbox")


if __name__ == "__main__":
    exercise(os.path.abspath(sys.argv[1]))
