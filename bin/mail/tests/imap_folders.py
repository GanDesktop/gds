"""Run gds-mail's folder, remote history and expunge/epoch flows against a private GreenMail."""
import argparse
import imaplib
import json
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
sys.path.insert(0, str(ROOT / "bin/mail/src/features/transport"))
from local_demo import local_server
from mail_worker import quoted_folder


def exercise(binary):
    with local_server(False) as (env, ports, _):
        def cli(*args, cached=False, ok=True):
            config = env.copy()
            if cached:
                config.pop("GDS_MAIL_PASSWORD", None)
                config.pop("GDS_MAIL_IMAP_PASSWORD", None)
                args = (*args, "--cached")
            result = subprocess.run([binary, *map(str, args)], env=config, capture_output=True, timeout=30)
            assert (result.returncode == 0) == ok, (args, result.stderr.decode())
            return result.stdout

        def mail(client, name, label):
            data = f"From: QA <qa@localhost>\r\nTo: reader@localhost\r\nSubject: {label}\r\n\r\nBody for {label}\r\n"
            assert client.append(quoted_folder(name), None, None, data.encode())[0] == "OK"

        def headers(folder, before=None, cached=False):
            args = ["headers", "--folder", folder]
            if before is not None:
                args.extend(["--before", before])
            return json.loads(cli(*args, cached=cached))

        def raw(folder, epoch, uid, **kwargs):
            return cli("receive", "--folder", folder, "--uid-validity", epoch, "--uid", uid, **kwargs)

        name = "Projects & 测试"
        with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=8) as server:
            server.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
            assert server.create(quoted_folder(name))[0] == "OK"
            mail(server, "INBOX", "keep inbox")
            for number in range(1, 26):
                mail(server, name, f"remote {number}")
            catalog = json.loads(cli("folders"))
            assert any(f["name"] == name and f["selectable"] and f["delimiter"] for f in catalog)
            assert json.loads(cli("folders", cached=True)) == catalog
            def subscription(cached=True):
                return next(f["subscribed"] for f in json.loads(cli("folders", cached=cached)) if f["name"] == name)
            cli("subscribe", "--folder", name)
            assert subscription() is True
            assert b"keep inbox" in cli("receive")
            head = headers(name)
            epoch = head["uid_validity"]
            assert head["total"] == 25 and head["before"] == 6
            assert [m["uid"] for m in head["messages"]] == list(range(25, 5, -1))
            assert all(m["body_cached"] for m in head["messages"])
            early = headers(name, head["before"])
            assert [m["uid"] for m in early["messages"]] == [5, 4, 3, 2, 1]
            assert all(not m["body_cached"] for m in early["messages"]) and early["before"] is None
            raw(name, epoch, 3, cached=True, ok=False)
            received = raw(name, epoch, 3)
            assert b"Body for remote 3" in received and raw(name, epoch, 3, cached=True) == received
            assert [m["uid"] for m in headers(name, 6, cached=True)["messages"] if m["body_cached"]] == [3]
            cli("unsubscribe", "--folder", name)
            assert subscription() is False and subscription(cached=False) is False
            assert raw(name, epoch, 3, cached=True) == received
            assert json.loads(cli("search", "Body for remote 3", "--folder", name))[0]["uid"] == 3
            assert int(cli("clear-bodies", "--folder", name)) == 21
            assert int(cli("clear-bodies", "--folder", name)) == 0
            raw(name, epoch, 3, cached=True, ok=False)
            assert not json.loads(cli("search", "Body for remote 3", "--folder", name))
            assert json.loads(cli("search", "remote 3", "--folder", name))[0]["uid"] == 3
            assert b"keep inbox" in cli("receive", cached=True)
            assert raw(name, epoch, 3) == received
            assert json.loads(cli("search", "Body for remote 3", "--folder", name))[0]["uid"] == 3
            server.select(quoted_folder(name))
            assert server.uid("STORE", "3,18", "+FLAGS", r"(\Deleted)")[0] == "OK"
            assert server.expunge()[0] == "OK"
            assert server.uid("STORE", "19", "+FLAGS", r"(\Flagged)")[0] == "OK"
            assert server.close()[0] == "OK"
            # A constant SELECT count can hide expunges paired with incoming mail.
            mail(server, name, "replacement arrival A")
            mail(server, name, "replacement arrival B")
            head = headers(name)
            assert head["total"] == 25 and 18 not in [m["uid"] for m in head["messages"]]
            raw(name, epoch, 3, cached=True, ok=False)
            dbpath = Path(env["XDG_DATA_HOME"]) / "gds-mail/inbox.sqlite3"
            with sqlite3.connect(dbpath) as db:
                flags, = db.execute("SELECT flags FROM imap_headers WHERE folder=? AND uid=19", [name]).fetchone()
                assert "\\Flagged" in json.loads(flags)
                assert not db.execute("SELECT 1 FROM imap_headers WHERE folder=? AND uid IN(3,18)", [name]).fetchall()
            assert b"keep inbox" in cli("receive", cached=True)

            # The app is disconnected while 45 more messages arrive. The next fetch
            # should leave every intervening header available without a network request.
            for number in range(28, 73):
                mail(server, name, f"missed arrival {number}")
            after_gap = headers(name)
            assert after_gap["total"] == 70 and after_gap["messages"][0]["uid"] == 72
            all_cached = []
            page = headers(name, cached=True)
            while True:
                all_cached.extend(page["messages"])
                if page["before"] is None:
                    break
                page = headers(name, page["before"], cached=True)
            assert [m["uid"] for m in all_cached] == [u for u in range(72,0,-1) if u not in (3,18)]
            assert all(not m["body_cached"] for m in all_cached if 28 <= m["uid"] <= 52)
            with sqlite3.connect(dbpath) as db:
                assert db.execute("SELECT synced_through_uid FROM imap_folders WHERE folder=?", [name]).fetchone() == (72,)
            # Some servers base UIDVALIDITY on seconds. Crossing a second boundary makes the
            # recreated folder's independent UID namespace unambiguous for this fixture.
            time.sleep(1.1)
            assert server.delete(quoted_folder(name))[0] == "OK"
            assert server.create(quoted_folder(name))[0] == "OK"
            assert server.subscribe(quoted_folder(name))[0] == "OK"
            mail(server, name, "replacement UID one")
            reset = headers(name)
            assert subscription(cached=False) is True and subscription() is True
            assert reset["uid_validity"] != epoch and [(m["uid"], m["subject"]) for m in reset["messages"]] == [(1, "replacement UID one")]
            raw(name, epoch, 1, cached=True, ok=False)
            assert b"replacement UID one" in raw(name, reset["uid_validity"], 1, cached=True)
            assert server.delete(quoted_folder(name))[0] == "OK"
            assert name not in [f["name"] for f in json.loads(cli("folders"))]
            cli("headers", "--folder", name, cached=True, ok=False)
            assert b"keep inbox" in cli("receive", cached=True)
    print("IMAP LIST/LSUB, subscription changes, UTF-7 folder, history headers, body eviction/search/redownload, flags/expunges with constant server count, 45 offline arrivals across three committed windows, UIDVALIDITY and offline reads passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    exercise(parser.parse_args().binary.resolve())
