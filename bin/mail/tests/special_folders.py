#!/usr/bin/env python3
"""Verify account-specific folder routing and archived body search with a second IMAP client."""
from email.message import EmailMessage
from email.policy import SMTP
import imaplib
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "examples/mail-reader/transport"), str(ROOT / "bin/mail/src/features/transport")]
from local_demo import local_server
from mail_worker import quoted_folder


def exercise(binary):
    with (local_server(False, extra_users=("other",)) as (env, ports, _),
          imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=8) as peer):
        peer.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])

        def cli(*args, user=None, ok=True):
            config = env if user is None else dict(env, GDS_MAIL_USER=user, GDS_MAIL_IMAP_USER=user)
            result = subprocess.run([binary, *map(str, args)], env=config,
                                    capture_output=True, timeout=30)
            assert (result.returncode == 0) == ok, (args, result.stdout, result.stderr)
            if ok:
                return json.loads(result.stdout)

        def configured(user=None):
            return {r["role"]: r for r in cli("actions", "roles", user=user)}

        def peer_messages(folder):
            assert peer.select(quoted_folder(folder), readonly=True)[0] == "OK"
            status, uids = peer.uid("SEARCH", None, "ALL")
            assert status == "OK"
            originals = {}
            for uid in uids[0].split():
                status, rows = peer.uid("FETCH", uid, "(BODY.PEEK[])")
                assert status == "OK"
                originals[int(uid)] = next(r[1] for r in rows if isinstance(r, tuple))
            return originals

        catalog = cli("actions", "create", "项目")
        delimiter = next(f["delimiter"] for f in catalog if f["name"] == "项目")
        previous = "项目" + delimiter + "年度"
        archived = "新项目" + delimiter + "年度"
        junk, trash = "误判待查", "回收"
        for folder in [previous, junk, trash]:
            cli("actions", "create", folder)
        cli("actions", "map", "archive", previous)
        cli("actions", "map", "junk", junk)
        cli("actions", "map", "trash", trash)
        cli("actions", "map", "junk", "INBOX", ok=False)
        cli("actions", "map", "archive", "missing-folder", ok=False)
        other = "other@localhost"
        cli("actions", "create", "项目", user=other)
        cli("actions", "create", previous, user=other)
        cli("actions", "map", "archive", previous, user=other)
        cli("actions", "rename", "项目", "新项目")
        assert configured()["archive"] == dict(role="archive", configured=archived, effective=archived)
        assert configured(other)["archive"]["effective"] == previous

        msg = EmailMessage()
        msg["From"], msg["To"] = "source@localhost", env["GDS_MAIL_USER"]
        msg["Subject"], msg["Message-ID"] = "Meeting", "<source@localhost>"
        msg.set_content("开票后核对差旅报销凭证")
        for content in (msg.as_bytes(policy=SMTP), b"Subject: Independent\r\n\r\nKeep this message.\r\n"):
            assert peer.append("INBOX", None, None, content)[0] == "OK"
        original = peer_messages("INBOX")
        uid, keep = sorted(original)
        page = cli("headers", "--folder", "INBOX")
        epoch = page["uid_validity"]
        assert cli("search", "报销")[0]["uid"] == uid

        def move(role, source, epoch, uid, target):
            entry, = cli("actions", "apply", role, "--folder", source, "--epoch", epoch, "--uid", uid)
            assert entry["state"] == "applied" and entry["target"] == target, entry
            assert uid not in peer_messages(source)
            new_uid = entry["target_uid"]
            assert peer_messages(target)[new_uid] == original[min(original)]
            hit, = cli("search", "报销")
            assert (hit["folder"], hit["uid"]) == (target, new_uid), hit
            return entry["target_epoch"], new_uid

        epoch, uid = move("archive", "INBOX", epoch, uid, archived)
        assert peer_messages("INBOX") == {keep: original[keep]}
        epoch, uid = move("junk", archived, epoch, uid, junk)
        epoch, uid = move("inbox", junk, epoch, uid, "INBOX")
        epoch, uid = move("trash", "INBOX", epoch, uid, trash)
        move("restore", trash, epoch, uid, "INBOX")
        assert peer_messages("INBOX")[keep] == original[keep]
        cli("actions", "map", "junk", "--automatic")
        assert configured()["junk"]["configured"] is None
        print("PASS mapped archive/junk/trash, independent IMAP restoration and unchanged MIME, offline Chinese body search, nested rename and account isolation")


if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
