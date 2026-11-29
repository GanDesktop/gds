#!/usr/bin/env python3
"""Exercise durable IMAP mutations against an isolated loopback GreenMail instance."""
import imaplib
import json
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "examples/mail-reader/transport"), str(ROOT / "bin/mail/src/features/transport")]
from imap_drop_ack import drop_one_copy_reply
from local_demo import local_server
from mail_worker import quoted_folder


def exercise(binary):
    with (local_server(False) as (env, ports, _),
          drop_one_copy_reply(ports["imap"]) as (proxy_port, arm_loss, did_drop),
          imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=8) as peer):
        env["GDS_MAIL_IMAP_PORT"] = str(proxy_port)
        peer.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])

        def cli(*args, ok=True, offline=False):
            config = dict(env)
            if offline:
                for key in ("GDS_MAIL_PASSWORD", "GDS_MAIL_IMAP_PASSWORD"):
                    config.pop(key, None)
            run = subprocess.run([binary, *map(str, args)], env=config, capture_output=True, timeout=30)
            assert (run.returncode == 0) == ok, (args, run.stderr.decode())
            return json.loads(run.stdout) if run.stdout and ok else None

        def actions(*args, **kwargs):
            return cli("actions", *args, **kwargs)

        def page(folder, cached=False):
            return cli("headers", "--folder", folder, *(["--cached"] if cached else []), offline=cached)

        def add(folder, label):
            mail = f"From: peer@localhost\r\nSubject: {label}\r\nMessage-ID: <{label}@localhost>\r\n\r\nBody {label}\r\n".encode()
            assert peer.append(quoted_folder(folder), None, None, mail)[0] == "OK"

        def apply(kind, folder, epoch, uids, *options, offline=False, ok=True):
            return actions("apply", kind, "--folder", folder, "--epoch", epoch, "--uid", uids,
                           *options, offline=offline, ok=ok)

        def peer_select(folder):
            ok, _ = peer.select(quoted_folder(folder))
            assert ok == "OK"
            return int(peer.response("UIDVALIDITY")[1][0])

        def peer_flags(folder, uid):
            peer_select(folder)
            _, rows = peer.uid("FETCH", str(uid), "(UID FLAGS)")
            return next((r for r in rows if isinstance(r, bytes)), None)

        work, renamed, trash = "项目 & 计划", "归档 & 历史", "Fixture Trash"
        assert any(f["name"] == work for f in actions("create", work))
        actions("create", trash)
        for number in range(1, 5):
            add("INBOX", f"inbox-{number}")
        for number in range(1, 25):
            add(trash, f"keep-{number}")
        epoch = page("INBOX")["uid_validity"]
        trash_epoch = page(trash)["uid_validity"]
        page(work)

        queued = apply("read", "INBOX", epoch, "1,3", "--queue", offline=True)
        assert len(queued) == 2 and all(e["state"] == "pending" for e in queued)
        assert [e["id"] for e in apply("read", "INBOX", epoch, "1,3", "--queue", offline=True)] == [e["id"] for e in queued]
        flags = {m["uid"]: m["flags"] for m in page("INBOX", cached=True)["messages"]}
        assert {uid for uid in flags if "\\Seen" in flags[uid]} == {1, 3}
        assert b"\\Seen" not in peer_flags("INBOX", 1)
        peer.uid("STORE", "1", "+FLAGS", "(\\Flagged)")
        # A reconnect from an ordinary read replays pending changes and retains the peer's star.
        page("INBOX")
        assert b"\\Seen" in peer_flags("INBOX", 1) and b"\\Flagged" in peer_flags("INBOX", 1)
        assert b"\\Seen" not in peer_flags("INBOX", 2)
        assert apply("unread", "INBOX", epoch, "1")[0]["state"] == "applied"
        assert b"\\Seen" not in peer_flags("INBOX", 1) and b"\\Flagged" in peer_flags("INBOX", 1)
        assert apply("unstar", "INBOX", epoch, "1")[0]["state"] == "applied"
        assert b"\\Flagged" not in peer_flags("INBOX", 1)

        mixed = apply("star", "INBOX", epoch, "2,9999")
        assert [x["state"] for x in mixed] == ["applied", "conflict"]
        assert b"\\Flagged" in peer_flags("INBOX", 2)
        refused, = apply("copy", "INBOX", epoch, "4", "--to", "Temporary destination")
        assert refused["state"] == "failed"
        actions("create", "Temporary destination")
        retried, = actions("retry", refused["id"])
        assert retried["state"] == "applied" and retried["target_uid"] == 1
        assert actions("snapshot", "Temporary destination")["uids"] == [1]
        copied, = apply("copy", "INBOX", epoch, "1", "--to", work)
        assert copied["state"] == "applied" and copied["target_uid"] and peer_flags("INBOX", 1)
        copied_uid = copied["target_uid"]
        assert page(work, cached=True)["messages"][0]["body_cached"]
        moved, = apply("move", "INBOX", epoch, "3", "--to", work)
        assert moved["state"] == "applied" and not peer_flags("INBOX", 3)
        assert sorted(m["subject"] for m in page(work, cached=True)["messages"]) == ["inbox-1", "inbox-3"]
        # Preserve raw bytes and their UIDs after an explicit generation-preserving rename.
        catalog = actions("rename", work, renamed)
        assert any(f["name"] == renamed for f in catalog) and not any(f["name"] == work for f in catalog)
        renamed_page = page(renamed, cached=True)
        assert sorted(m["subject"] for m in renamed_page["messages"]) == ["inbox-1", "inbox-3"]
        generation = renamed_page["uid_validity"]
        inbox_copy, = apply("copy", renamed, generation, copied_uid, "--to", "inBoX")
        assert inbox_copy["target"] == "INBOX"
        assert any(m["uid"] == inbox_copy["target_uid"] for m in page("INBOX", cached=True)["messages"])

        trashed, = apply("trash", renamed, generation, copied_uid, "--to", trash)
        assert trashed["state"] == "applied" and trashed["target_uid"] == 25
        assert not peer_flags(renamed, copied_uid)
        restored, = apply("restore", trash, trash_epoch, trashed["target_uid"])
        assert restored["state"] == "applied" and restored["target"] == renamed
        assert peer_flags(renamed, restored["target_uid"])
        no_origin, = apply("restore", trash, trash_epoch, 5)
        assert no_origin["state"] == "conflict"

        snapshot = actions("snapshot", trash)
        assert snapshot["epoch"] == trash_epoch and snapshot["uids"] == list(range(1, 25))
        assert all(m["uid"] != 1 for m in page(trash, cached=True)["messages"])
        apply("purge", trash, trash_epoch, 1, ok=False)
        peer_select(trash)
        assert peer.uid("STORE", "2", "+FLAGS", "(\\Deleted)")[0] == "OK"
        purged, = apply("purge", trash, trash_epoch, 1, "--confirm")
        assert purged["state"] == "applied" and not peer_flags(trash, 1)
        assert b"\\Deleted" in peer_flags(trash, 2)
        assert 2 in actions("snapshot", trash)["uids"]

        # A whole-folder confirmation binds the exact list, including after a restart
        # without credentials. A later arrival is outside that permanent-deletion scope.
        confirmed = "清空确认"
        actions("create", confirmed)
        add(confirmed, "approved-one")
        add(confirmed, "approved-two")
        selected = actions("snapshot", confirmed)
        add(confirmed, "arrived-after-confirmation")
        entries = apply("empty-trash", confirmed, selected["epoch"], ",".join(map(str, selected["uids"])),
                        "--queue", "--confirm", offline=True)
        assert [e["state"] for e in entries] == ["pending", "pending"]
        assert all(e["action"] == "empty-trash" for e in entries)
        assert actions("snapshot", confirmed)["uids"] == [1, 2, 3]
        actions("flush")
        assert actions("snapshot", confirmed)["uids"] == [3]
        assert b"\\Deleted" in peer_flags(trash, 2)

        # A competing client moves the original UID before our offline move is replayed.
        queued_move, = apply("trash", "INBOX", epoch, "2", "--to", trash, "--queue", offline=True)
        peer_select("INBOX")
        assert peer.uid("MOVE", "2", quoted_folder(renamed))[0] == "OK"
        assert next(e for e in actions("flush") if e["id"] == queued_move["id"])["state"] == "conflict"
        assert not peer_flags("INBOX", 2) and actions("snapshot", trash)["uids"] == list(range(2, 25))

        # The server copies successfully but its tagged acknowledgement never reaches
        # the application. Close and reopen the CLI repeatedly and check the real mailbox.
        actions("create", "Acknowledgements")
        arm_loss.set()
        uncertain, = apply("copy", "INBOX", epoch, "4", "--to", "Acknowledgements")
        assert did_drop.is_set() and uncertain["state"] == "uncertain"
        assert actions("snapshot", "Acknowledgements")["uids"] == [1]
        actions("retry", uncertain["id"], ok=False)
        later, = apply("unstar", "INBOX", epoch, "4", "--queue", offline=True)
        statuses = {e["id"]: e["state"] for e in actions("flush")}
        assert statuses[uncertain["id"]] == "uncertain" and statuses[later["id"]] == "pending"
        assert actions("acknowledge", uncertain["id"])["reviewed"]
        assert next(e for e in actions("flush") if e["id"] == later["id"])["state"] == "applied"
        assert actions("snapshot", "Acknowledgements")["uids"] == [1]

        # A queue item for the old mailbox must not affect a same-numbered replacement UID.
        apply("trash", renamed, generation, restored["target_uid"], "--to", trash, "--queue", offline=True)
        peer_select("INBOX")
        time.sleep(1.05)
        assert peer.delete(quoted_folder(renamed))[0] == "OK"
        assert peer.create(quoted_folder(renamed))[0] == "OK"
        for n in range(1, restored["target_uid"] + 1):
            add(renamed, f"replacement-{n}")
        assert peer_select(renamed) != generation
        pending = actions("flush")
        assert pending[-1]["state"] == "conflict"
        assert peer_flags(renamed, restored["target_uid"])
        actions("retry", pending[-1]["id"], ok=False)
        assert {m["subject"] for m in page(renamed)["messages"]} == {f"replacement-{n}" for n in range(1, restored["target_uid"] + 1)}
        print("PASS offline flags/reconnect, peer flags, per-UID partial results, Chinese create/rename, COPY/MOVE, "
              "trash provenance/restore, all-UID snapshot, scoped UID EXPUNGE, lost COPY acknowledgement without duplicate replay, and UIDVALIDITY conflict")


if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
