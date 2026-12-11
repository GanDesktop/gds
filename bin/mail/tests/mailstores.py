#!/usr/bin/env python3
"""Read-only Maildir migration and a profile written by an actual Thunderbird 153.4.0esr.

Usage: python3 bin/mail/tests/mailstores.py /path/to/gds-mail /path/to/thunderbird
The fixture starts Thunderbird offline in a temporary HOME and selects an ephemeral loopback test port.
"""
import contextlib
import ctypes
import hashlib
import json
import os
from pathlib import Path
import select
import signal
import socket
import sqlite3
import stat
import struct
import subprocess
import sys
import tempfile
import time

LOCAL_ONE = "From: QA <qa@example.test>\r\nMessage-ID: <same@example.test>\r\nSubject: Native one\r\nContent-Length: 20\r\n\r\nFrom a native body\r\n"
LOCAL_TWO = LOCAL_ONE.replace("Native one", "Native two")
NESTED = "From: QA <qa@example.test>\r\nSubject: Nested mail\r\n\r\nNested body\r\n"
OFFLINE = "From: Offline <qa@example.test>\r\nSubject: Offline IMAP\r\n\r\nCached body\r\n"
EXPIRED = "X-Mozilla-Status: 0008\r\nFrom: QA <qa@example.test>\r\nSubject: Expunged\r\n\r\nTombstone\r\n"
# These are application settings in the disposable Thunderbird fixture, never executed by GDS Mail.
PREFS = {
    "mail.account.account1.server": "server1", "mail.account.account2.server": "server2",
    "mail.account.account2.identities": "id1", "mail.accountmanager.accounts": "account1,account2",
    "mail.accountmanager.defaultaccount": "account2", "mail.accountmanager.localfoldersserver": "server1",
    "mail.server.server1.type": "none", "mail.server.server1.name": "Local Folders",
    "mail.server.server1.hostname": "Local Folders", "mail.server.server1.directory-rel": "[ProfD]Mail/Local Folders",
    "mail.server.server2.type": "imap", "mail.server.server2.name": "Migration test",
    "mail.server.server2.hostname": "127.0.0.1", "mail.server.server2.port": 19993,
    "mail.server.server2.socketType": 3, "mail.server.server2.userName": "reader@example.test",
    "mail.server.server2.directory-rel": "[ProfD]ImapMail/fixture", "mail.server.server2.login_at_startup": False,
    "mail.server.server2.check_new_mail": False, "mail.identity.id1.useremail": "reader@example.test",
    "mail.identity.id1.smtpServer": "smtp1", "mail.smtpservers": "smtp1",
    "mail.smtpserver.smtp1.hostname": "127.0.0.1", "mail.smtpserver.smtp1.port": 10465,
    "mail.smtpserver.smtp1.try_ssl": 3, "mail.smtpserver.smtp1.username": "reader@example.test",
    "mailnews.start_page.enabled": False, "mail.provider.enabled": False,
    "datareporting.policy.dataSubmissionEnabled": False, "marionette.port": 0,
}


class Thunderbird:
    def __init__(self, port):
        self.socket = socket.create_connection(("127.0.0.1", port), timeout=15)
        self.pipe = self.socket.makefile("rb")
        self.serial = 0
        assert self.receive()["applicationType"] == "gecko"

    def close(self):
        self.pipe.close()
        self.socket.close()

    def receive(self):
        length = bytearray()
        while (byte := self.pipe.read(1)) != b":":
            if not byte:
                raise EOFError("Thunderbird closed the automation connection")
            length.extend(byte)
        return json.loads(self.pipe.read(int(length)))

    def command(self, name, arguments):
        self.serial += 1
        data = json.dumps([0, self.serial, name, arguments]).encode()
        self.socket.sendall(str(len(data)).encode() + b":" + data)
        while True:
            reply = self.receive()
            if isinstance(reply, list) and reply[:2] == [1, self.serial]:
                assert reply[2] is None, reply[2]
                return reply[3]


def native_profile(root, env, binary):
    profile = root / "profile"
    profile.mkdir()
    (profile / "user.js").write_text("".join(
        f"user_pref({json.dumps(k)}, {json.dumps(v)});\n" for k, v in PREFS.items()
    ))
    env = env.copy()
    for name in ("DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "LD_LIBRARY_PATH"):
        env.pop(name, None)
    env.update(MOZ_HEADLESS="1", MOZ_MARIONETTE="1")
    version = subprocess.check_output([binary, "--version"], env=env, text=True, stderr=subprocess.STDOUT)
    assert "153.4.0esr" in version, version
    with (root / "thunderbird.log").open("w") as log:
        proc = subprocess.Popen([binary, "-headless", "-no-remote", "--offline", "--remote-allow-system-access",
                                 "--marionette", "-profile", profile], env=env, stdout=log, stderr=log)
        try:
            port = profile / "MarionetteActivePort"
            for _ in range(300):
                if port.exists() and port.read_text().strip():
                    break
                assert proc.poll() is None
                time.sleep(.05)
            with contextlib.closing(Thunderbird(int(port.read_text()))) as app:
                app.command("WebDriver:NewSession", {"capabilities": {"alwaysMatch": {}}})
                app.command("Marionette:SetContext", {"value": "chrome"})
                # Use the client’s own local-folder and IMAP offline-store writers.
                program = """
                const {MailServices} = ChromeUtils.importESModule("resource:///modules/MailServices.sys.mjs");
                const root = MailServices.accounts.localFoldersServer.rootFolder.QueryInterface(Ci.nsIMsgLocalMailFolder);
                const folder = root.createLocalSubfolder("Native").QueryInterface(Ci.nsIMsgLocalMailFolder);
                const child = folder.createLocalSubfolder("Nested").QueryInterface(Ci.nsIMsgLocalMailFolder);
                folder.addMessage(arguments[0]); folder.addMessage(arguments[1]); child.addMessage(arguments[2]);
                const srv=MailServices.accounts.getIncomingServer("server2");
                const inbox=srv.rootFolder.getChildNamed("INBOX");
                const store=inbox.msgStore;
                for(const raw of arguments[3]) {
                    const output=store.getNewMsgOutputStream(inbox);
                    output.write(raw,raw.length); store.finishNewMessage(inbox,output);
                }
                const uid=srv.UID;
                Services.prefs.savePrefFile(null);
                return [folder.getTotalMessages(false),child.getTotalMessages(false),uid];
                """
                reply = app.command("WebDriver:ExecuteScript", {"script": program, "args": [
                    LOCAL_ONE, LOCAL_TWO, NESTED, [OFFLINE, EXPIRED]]})["value"]
                assert reply[:2] == [2, 1], reply
                app.command("Marionette:Quit", {"flags": ["eAttemptQuit"]})
            proc.wait(timeout=20)
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=10)
    return profile, reply[2]


def manifest(root):
    records = {}
    for path in sorted(root.rglob("*")):
        s = path.lstat()
        digest = None
        if stat.S_ISREG(s.st_mode) and s.st_mode & stat.S_IRUSR:
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
        records[str(path.relative_to(root))] = (s.st_size, s.st_mtime_ns, s.st_mode, digest)
    return records


@contextlib.contextmanager
def readonly(root):
    files = [p for p in root.rglob("*") if not p.is_symlink()]
    for path in files:
        if path.is_dir():
            continue
        path.chmod(0 if path.name in {"logins.db", "key4.db", "user.js", "logins.json"} else 0o400)
    dirs = [root] + [p for p in files if p.is_dir()]
    for directory in dirs:
        directory.chmod(0o500)
    try:
        before = manifest(root)
        yield
        assert manifest(root) == before, "The importer modified the source store"
    finally:
        for directory in dirs:
            directory.chmod(0o700)


@contextlib.contextmanager
def second_open(directory, filename):
    # Watch source opens, without taking a SQLite reader lock while the importer commits.
    libc = ctypes.CDLL(None, use_errno=True)
    descriptor = libc.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
    if descriptor < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1")
    try:
        if libc.inotify_add_watch(descriptor, os.fsencode(directory), 0x20) < 0:
            raise OSError(ctypes.get_errno(), "inotify_add_watch")
        def wait():
            count = 0
            while count < 2:
                assert select.select([descriptor], [], [], 20)[0], "No second open for " + filename
                events = os.read(descriptor, 65536)
                pos = 0
                while pos < len(events):
                    _, mask, _, length = struct.unpack_from("=iIII", events, pos)
                    name = events[pos + 16:pos + 16 + length].split(b"\0", 1)[0]
                    if mask & 0x20 and name == os.fsencode(filename):
                        count += 1
                    pos += 16 + length
        yield wait
    finally:
        os.close(descriptor)

def exercise(mail, tb):
    with tempfile.TemporaryDirectory(prefix="gds-mailstore-fixture-") as tmp:
        root = Path(tmp)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("GDS_MAIL_", "XDG_", "DBUS_"))}
        for key in ("HOME", "XDG_RUNTIME_DIR", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME"):
            directory = root / key
            directory.mkdir(mode=0o700)
            env[key] = str(directory)
        data = Path(env["XDG_DATA_HOME"]) / "gds-mail"
        def run(*args, ok=True):
            result = subprocess.run([mail, *args], capture_output=True, text=True, env=env, timeout=60)
            assert (result.returncode == 0) == ok, (args, result.stderr, result.stdout)
            return json.loads(result.stdout) if result.stdout.strip() else {}
        def migrate(mode, kind, source, *args, ok=True):
            return run("migrate", mode, "--format", kind, "--source", source, *args, ok=ok)
        profile, uid = native_profile(root, env, tb)
        (profile / "ImapMail/fixture/HeaderOnly.msf").write_text("index only")
        with (profile / "prefs.js").open("a") as prefs:
            prefs.write('\nuser_pref("mail.server.server2.name", getSecret());\n')
        with readonly(profile):
            rows = migrate("preview", "thunderbird", profile)["rows"]
            assert {"Native one","Native two","Nested mail","Offline IMAP"} <= {r["detail"] for r in rows}
            assert all(not r["detail"] for r in rows if r["source"].endswith("Native") or r["source"].endswith("Native.sbd/Nested"))
            assert any("Expunged" in r["detail"] and r["state"] == "unsupported" for r in rows)
            assert any("HeaderOnly.msf" in r["source"] and r["state"] == "unsupported" for r in rows)
            assert any(r["target"] == "Account · Migration test" and uid in r["detail"] for r in rows)
            assert not (data / "accounts.sqlite3").exists() and not (data / "local-mail.sqlite3").exists()
            first = migrate("apply", "thunderbird", profile)
            assert first["completed"] == 5 and not first["failures"], first
            assert migrate("apply", "thunderbird", profile)["completed"] == 0
            profiles = run("accounts", "list")
            stored = profiles["accounts"][0]
            assert stored["id"] == uid and not stored["enabled"] and profiles["active"] is None
            run("accounts", "enable", uid, ok=False)
            # Deliberately change an existing destination. ID and name conflicts never overwrite it.
            with sqlite3.connect(data / "accounts.sqlite3") as db:
                db.execute("update profiles set settings=json_set(settings,'$.imap.port',10993)")
            conflict = migrate("preview", "thunderbird", profile)
            assert any(r["state"] == "conflict" and r["target"] == "Account · Migration test" for r in conflict["rows"])
            assert migrate("apply", "thunderbird", profile, ok=False)["failures"]
        with sqlite3.connect(data / "local-mail.sqlite3") as db:
            rows = db.execute("select f.name,o.raw from letters l join folders f on l.folder=f.id join objects o using(hash)").fetchall()
            assert {raw for _,raw in rows} == {x.encode() for x in [LOCAL_ONE, LOCAL_TWO, NESTED, OFFLINE]}
            assert any(name.endswith("Migration test [server2]/INBOX") and raw == OFFLINE.encode() for name, raw in rows)
            assert any(name.endswith("Local Folders [server1]/Native/Nested") and raw == NESTED.encode() for name, raw in rows)

        store = root / "maildir"
        for part in ["cur", "new", "tmp", ".Work.Team/cur", ".Work.Team/new"]:
            (store / part).mkdir(parents=True)
        for path, body in [("cur/1:2,S", LOCAL_ONE), ("new/2", LOCAL_TWO), ("new/3", LOCAL_ONE),
                           (".Work.Team/new/1", NESTED), ("tmp/unfinished", "partial")]:
            (store / path).write_bytes(body.encode())
        (store / "cur/external").symlink_to(profile / "prefs.js")
        with readonly(store):
            rows = migrate("preview", "maildir", store)["rows"]
            assert len([r for r in rows if r["state"] == "duplicate"]) == 1
            assert not any("unfinished" in r["source"] for r in rows)
            assert migrate("apply", "maildir", store)["completed"] == 3
            with sqlite3.connect(data / "local-mail.sqlite3") as db:
                target, = db.execute("select id from folders where name='Maildir'").fetchone()
            assert migrate("apply", "maildir", store, "--prefix", target)["completed"] == 0

        # Interrupt a production CLI once a real SQLite transaction committed. The next process resumes by content.
        large = root / "large"
        (large / "cur").mkdir(parents=True)
        for i in range(48):
            (large / "cur" / str(i)).write_bytes(f"Subject: batch {i}\r\n\r\n".encode() + b"x" * 384_000)
        with readonly(large):
            args = [mail, "migrate", "apply", "--format", "maildir", "--source", str(large), "--prefix", "Resume"]
            # "1" opens once in preview and once after "0" commits during apply.
            with second_open(large / "cur", "1") as applying_second_message:
                proc = subprocess.Popen(args, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                try:
                    applying_second_message()
                    proc.send_signal(signal.SIGINT)
                    stdout, stderr = proc.communicate(timeout=20)
                    report = json.loads(stdout)
                    assert proc.returncode != 0 and report["cancelled"] and 0 < report["completed"] < 48, (report, stderr)
                    remaining = migrate("apply", "maildir", large, "--prefix", "Resume")
                    assert remaining["completed"] + report["completed"] == 48, remaining
                finally:
                    if proc.poll() is None:
                        proc.terminate()
                        proc.wait(timeout=10)
        print("Thunderbird 153.4.0esr native mbox/IMAP bytes, disabled account, UUID and name conflicts, read-only Maildir and SIGINT/resume passed")


if __name__ == "__main__":
    exercise(*sys.argv[1:])
