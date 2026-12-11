#!/usr/bin/env python3
"""Watch two real accounts; interrupt push, authentication, and a catch-up window."""

import contextlib
import imaplib
import json
import os
from pathlib import Path
import queue
import secrets
import sqlite3
import subprocess
import sys
import threading
import time

from accounts import isolated, is_locked, keyring, local_demo
from sync_proxy import Proxy


class Watch:
    def __init__(self, binary, env, account):
        self.p = subprocess.Popen(
            [binary, "--account", account, "sync", "watch", "--all"],
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self.events = queue.Queue()
        self.latest = {}
        self.seen = []
        threading.Thread(target=self.consume, daemon=True).start()

    def consume(self):
        for line in self.p.stdout:
            self.events.put(json.loads(line))
        self.events.put(None)

    def command(self, command, account=None, folder="INBOX"):
        self.p.stdin.write(
            json.dumps(dict(command=command, account=account, folder=folder)) + "\n"
        )
        self.p.stdin.flush()

    def wait(self, label, folder="INBOX", match=lambda r: True, timeout=20):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            row = self.latest.get((label, folder))
            if row and match(row):
                return row
            try:
                rows = self.events.get(timeout=max(0.01, deadline - time.monotonic()))
            except queue.Empty:
                break
            if rows is None:
                raise AssertionError(("monitor stopped", self.p.stderr.read()))
            self.latest = {(r["account"], r["folder"]): r for r in rows}
            self.seen.extend(rows)
        diagnostic = {}
        if any(row["phase"] == "authentication" for row in self.latest.values()):
            # Only query after failure so measuring service readiness cannot hide a restart race.
            try:
                diagnostic["private_login_collection_locked"] = is_locked()
            except (OSError, subprocess.SubprocessError) as exc:
                diagnostic["private_collection_probe"] = type(exc).__name__
        raise AssertionError(("no expected state", label, folder, self.latest, diagnostic))

    def close(self):
        if self.p.poll() is None:
            self.command("stop")
            self.p.wait(timeout=8)
        assert self.p.returncode == 0, self.p.stderr.read()


def exercise(binary):
    root = Path(os.environ["HOME"])
    client = dict(os.environ)
    # A stopped read worker stays entirely in this fixture. Wait for its process
    # to disappear before allowing retry so a stale job cannot race the new one.
    stall = root / "hold"
    entered = root / "held.pid"
    wrapper = root / "fixture-python"
    wrapper.write_text(f"""#!{sys.executable}
import json,os,sys,tempfile,time
from pathlib import Path
data=sys.stdin.buffer.read()
if sys.argv[-1]=="sync":
    req=json.loads(data)
    if req.get("folder")=="Slow" and req.get("after",0)>=21 and Path({str(stall)!r}).exists():
        Path({str(entered)!r}).write_text(str(os.getpid()))
        while Path({str(stall)!r}).exists(): time.sleep(.05)
with tempfile.TemporaryFile() as f:
    f.write(data);f.seek(0);os.dup2(f.fileno(),0)
    os.execv({sys.executable!r},[{sys.executable!r},*sys.argv[1:]])
""")
    wrapper.chmod(0o700)
    client["GDS_MAIL_PYTHON"] = str(wrapper)

    def cli(*args, value=None):
        result = subprocess.run(
            [binary, *map(str, args)],
            env=client,
            input=json.dumps(value) if value is not None else None,
            capture_output=True,
            text=True,
            timeout=25,
        )
        assert result.returncode == 0, (args, result.stderr)
        return json.loads(result.stdout) if result.stdout else None

    with (
        local_demo.local_server(False, extra_users=["second"]) as (fixture, ports, _),
        contextlib.ExitStack() as credentials,
        contextlib.closing(Proxy(ports["imap"])) as proxy,
    ):
        keyring_password = secrets.token_hex(20)
        credentials.enter_context(keyring(keyring_password))
        password = fixture["GDS_MAIL_PASSWORD"]

        def profile(name, user, port):
            cfg = {"name": name, "from": user}
            for protocol, number in (("imap", port), ("smtp", ports["smtp"])):
                cfg[protocol] = dict(
                    host="127.0.0.1", port=number, security="plain-local", user=user
                )
            cfg_path = root / (name + ".json")
            cfg_path.write_text(json.dumps(cfg))
            return cli(
                "accounts",
                "add",
                "--settings",
                str(cfg_path),
                value={"imap": password, "smtp": password},
            )["id"]

        first = profile("Office", "reader@localhost", proxy.local)
        second = profile("Home", "second@localhost", ports["imap"])
        for acct in (first, second):
            cli("--account", acct, "sync", "preferences", "--poll-seconds", "2")

        def append(user, folder, subjects, create=False):
            with imaplib.IMAP4("127.0.0.1", ports["imap"]) as peer:
                peer.login(user, password)
                if create:
                    assert peer.create(folder)[0] == "OK"
                for subject in subjects:
                    raw = f"From: qa@localhost\r\nSubject: {subject}\r\nMessage-ID: <{subject}@localhost>\r\n\r\nBody {subject}\r\n".encode()
                    assert peer.append(folder, None, None, raw)[0] == "OK"

        append("reader@localhost", "INBOX", ["old"])
        append("reader@localhost", "Slow", ["old-slow"], True)
        cli("--account", first, "headers", "--folder", "Slow")

        def state(name):
            return lambda r: r["phase"] == name

        with contextlib.closing(Watch(binary, client, first)) as watch:
            office = watch.wait("Office", match=state("idle"))
            home = watch.wait("Home", match=state("idle"))
            key = office["key"]
            assert office["new_messages"] == home["new_messages"] == 0
            deadline = time.monotonic() + 4
            while proxy.idles == 0 and time.monotonic() < deadline:
                time.sleep(0.05)
            assert proxy.idles > 0
            append("reader@localhost", "INBOX", ["push"])
            pushed = watch.wait("Office", match=lambda r: r["arrivals"] == 1)
            assert pushed["completed"] > office["completed"]
            # Remove advertised IDLE and interrupt the old connection.
            proxy.mask_idle = True
            proxy.disconnect()
            polled = watch.wait("Office", match=state("polling"))
            append("reader@localhost", "INBOX", ["polled"])
            watch.wait("Office", match=lambda r: r["arrivals"] == 2)
            watch.wait(
                "Office",
                match=lambda r: r["phase"] == "polling"
                and r["completed"] > polled["completed"],
            )
            # Network failures back off; the healthy account continues to push.
            proxy.offline = True
            proxy.disconnect()
            failure = watch.wait(
                "Office", match=lambda r: r["phase"] == "offline" and r["failures"] >= 2
            )
            assert failure["next_retry"] and failure["last_success"]
            append("second@localhost", "INBOX", ["independent"])
            watch.wait("Home", match=lambda r: r["arrivals"] == 1)
            append("reader@localhost", "INBOX", ["while-away"])
            proxy.offline = False
            watch.wait("Office", match=lambda r: r["arrivals"] == 3)
            # Stop after one durable delta window, then target just that folder.
            append("reader@localhost", "Slow", [f"burst-{n}" for n in range(64)])
            stall.touch()
            watch.command("refresh", key, "Slow")
            deadline = time.monotonic() + 18
            while not entered.exists() and time.monotonic() < deadline:
                time.sleep(0.05)
            assert entered.exists()
            watch.command("cancel", key, "Slow")
            watch.wait("Office", "Slow", state("cancelled"))
            pid = int(entered.read_text())
            deadline = time.monotonic() + 4
            while Path(f"/proc/{pid}").exists() and time.monotonic() < deadline:
                time.sleep(0.05)
            assert not Path(f"/proc/{pid}").exists()
            dbpath = Path(client["XDG_DATA_HOME"]) / "gds-mail/inbox.sqlite3"
            with sqlite3.connect(dbpath) as db:
                assert db.execute(
                    "SELECT synced_through_uid FROM imap_folders WHERE account=? AND folder='Slow'",
                    [key],
                ).fetchone() == (21,)
            stall.unlink()
            proxy.reject_login = True
            watch.command("retry", key, "Slow")
            refused = watch.wait("Office", "Slow", state("authentication"))
            assert refused["next_retry"] is None
            append("second@localhost", "INBOX", ["independent-again"])
            watch.wait("Home", match=lambda r: r["arrivals"] == 2)
            # Store a wrong password, and then actually re-authenticate from the
            # corrected private keyring entry without restarting other accounts.
            cli(
                "accounts",
                "edit",
                first,
                "--passwords-stdin",
                value={"imap": "invalid-test-only"},
            )
            proxy.reject_login = False
            watch.command("reload")
            watch.wait(
                "Office",
                "Slow",
                lambda r: r["account_revision"] > refused["account_revision"]
                and r["phase"] == "authentication",
            )
            cli(
                "accounts", "edit", first, "--passwords-stdin", value={"imap": password}
            )
            watch.command("reload")
            recovered = watch.wait("Office", "Slow", state("ready"))
            assert recovered["last_success"] and recovered["pages"] >= 2
            with sqlite3.connect(dbpath) as db:
                assert db.execute(
                    "SELECT count(*),max(uid) FROM imap_headers WHERE account=? AND folder='Slow'",
                    [key],
                ).fetchone() == (65, 65)
            prior = watch.wait("Office")
            before = prior["arrivals"]
            watch.command("retry", key, "INBOX")
            resumed = watch.wait(
                "Office",
                match=lambda r: r["phase"] == "polling"
                and r["completed"] > prior["completed"]
                and r["arrivals"] == before,
            )
            watch.command("wake")
            watch.wait(
                "Office",
                match=lambda r: r["phase"] == "polling"
                and r["completed"] > resumed["completed"]
                and r["arrivals"] == before,
            )
        # Fresh sessions use the durable high-water mark. No initial alert for old mail.
        with contextlib.closing(Watch(binary, client, first)) as restarted:
            assert restarted.wait("Office", match=state("polling"))["arrivals"] == 0
            assert restarted.wait("Home", match=state("idle"))["arrivals"] == 0
        # Exercise the separately reported restart failure on a real missing service.
        # The isolated bus cannot activate a replacement daemon. The same stored
        # collection is reopened, without resetting the mailbox or its watermark.
        credentials.close()
        with contextlib.closing(Watch(binary, client, first)) as unavailable:
            for label in ("Office", "Home"):
                failure = unavailable.wait(label, match=state("authentication"))
                assert failure["next_retry"] is None
                assert "keyring" in failure["detail"].lower(), failure
            credentials.enter_context(keyring(keyring_password))
            unavailable.command("retry", key)
            unavailable.command("retry", home["key"])
            assert unavailable.wait("Office", match=state("polling"))["arrivals"] == 0
            assert unavailable.wait("Home", match=state("idle"))["arrivals"] == 0
    print(
        "PASS IDLE arrival, polling fallback, persistent no-repeat notifications, offline backoff, automatic reconnect, "
        "independent second account, folder-only network cancellation, authenticated cursor recovery 21 → 65, and two-account Secret Service restart recovery"
    )


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if sys.argv[2:] == ["--private-session"]:
        exercise(binary)
    else:
        isolated(binary, __file__)
