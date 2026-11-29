#!/usr/bin/env python3
"""Exercise saved accounts on private D-Bus, GNOME Keyring and loopback GreenMail."""
import contextlib
import imaplib
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
import local_demo


def isolated(binary, script=__file__):
    with tempfile.TemporaryDirectory(prefix="gds-mail-accounts-") as tmp:
        root = Path(tmp)
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(("GDS_MAIL_", "DBUS_", "GNOME_KEYRING_", "XDG_"))
               and k not in ("WAYLAND_DISPLAY", "DISPLAY")}
        if jar := os.environ.get("GDS_MAIL_GREENMAIL_JAR"):
            env["GDS_MAIL_GREENMAIL_JAR"] = jar
        for key in ("HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"):
            directory = root / key
            directory.mkdir(mode=0o700)
            env[key] = str(directory)
        bus = root / "session.conf"
        bus.write_text(f'<busconfig><type>session</type><listen>unix:tmpdir={root}</listen><auth>EXTERNAL</auth>'
                       '<policy context="default"><allow own="*"/><allow send_destination="*"/>'
                       '<allow receive_sender="*"/></policy></busconfig>')
        subprocess.run(["dbus-run-session", f"--config-file={bus}", "--", sys.executable, "-B",
                        script, binary, "--private-session"], env=env, check=True, timeout=240)


def bus_call(path, method, *args):
    return subprocess.check_output(["gdbus", "call", "--session", "--dest", "org.freedesktop.secrets",
                                   "--object-path", path, "--method", method, *args],
                                  stderr=subprocess.PIPE, text=True, timeout=5)


SERVICE = "/org/freedesktop/secrets"
LOGIN = SERVICE + "/collection/login"


def is_locked():
    return "true" in bus_call(LOGIN, "org.freedesktop.DBus.Properties.Get",
                              "org.freedesktop.Secret.Collection", "Locked")


@contextlib.contextmanager
def keyring(password):
    control = Path(os.environ["XDG_RUNTIME_DIR"]) / "keyring"
    control.mkdir(exist_ok=True, mode=0o700)
    daemon = subprocess.Popen(["gnome-keyring-daemon", "--foreground", "--unlock",
                               "--components=secrets", f"--control-directory={control}"],
                              env={k: v for k, v in os.environ.items() if k != "LD_LIBRARY_PATH"},
                              stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        daemon.stdin.write(password.encode())
        daemon.stdin.close()
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            try:
                if not is_locked():
                    break
            except subprocess.CalledProcessError:
                pass
            time.sleep(0.05)
        else:
            raise RuntimeError("Could not start the isolated unlocked GNOME Keyring")
        yield
    finally:
        daemon.terminate()
        daemon.wait(timeout=6)


def unlock_fixture_collection(password):
    """Supply the disposable collection password to GNOME Keyring on the private test bus."""
    from jeepney import DBusAddress, new_method_call
    from jeepney.io.blocking import open_dbus_connection
    from jeepney.low_level import MessageType

    assert str(Path(os.environ["HOME"]).parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    with open_dbus_connection(bus="SESSION") as bus:
        def call(interface, method, signature, body):
            address = DBusAddress(SERVICE, bus_name="org.freedesktop.secrets", interface=interface)
            reply = bus.send_and_get_reply(new_method_call(address, method, signature, body), timeout=5)
            assert reply.header.message_type == MessageType.method_return, method
            return reply.body
        _, session = call("org.freedesktop.Secret.Service", "OpenSession", "sv", ("plain", ("s", "")))
        call("org.gnome.keyring.InternalUnsupportedGuiltRiddenInterface", "UnlockWithMasterPassword",
             "o(oayays)", (LOGIN, (session, b"", password.encode(), "text/plain")))


def stored(profile_id):
    attributes = "{'xdg:schema': 'io.github.GanDesktop.Mail.Account', 'profile': '" + profile_id + "'}"
    result = bus_call(SERVICE, "org.freedesktop.Secret.Service.SearchItems", attributes)
    return set(re.findall(r"/org/freedesktop/secrets/collection/[^']+/[0-9]+", result))


def exercise(binary):
    root = Path(os.environ["HOME"])
    data = Path(os.environ["XDG_DATA_HOME"]) / "gds-mail"
    profile_json = root / "settings.json"
    ring_password = secrets.token_hex(20)
    with local_demo.local_server(False) as (fixture, ports, _):
        password = fixture["GDS_MAIL_PASSWORD"]
        wrong = secrets.token_hex(20)
        client_env = dict(os.environ, GDS_MAIL_PYTHON=sys.executable)

        def cli(*args, input_data=None, ok=True):
            response = subprocess.run([binary, *args], input=(json.dumps(input_data) if input_data else None),
                                      env=client_env, capture_output=True, text=True, timeout=25)
            assert password not in (response.stdout + response.stderr) and wrong not in (response.stdout + response.stderr)
            assert (response.returncode == 0) == ok, (args, response.stderr)
            return response.stdout

        def account(*args, **kwargs):
            return cli("accounts", *args, **kwargs)

        def settings(name):
            cfg = {"name": name, "from": "reader@localhost", "sent_mode": "server"}
            for protocol in ("imap", "smtp"):
                cfg[protocol] = {"host": "127.0.0.1", "port": ports[protocol], "security": "plain-local",
                                 "user": fixture["GDS_MAIL_USER"]}
            return cfg

        def add(name):
            profile_json.write_text(json.dumps(settings(name)))
            return json.loads(account("add", "--settings", str(profile_json),
                                      input_data={"imap": password, "smtp": password}))["id"]

        def cached_senders(id_):
            return json.loads(cli("--account", id_, "headers", "--cached"))["messages"]

        with keyring(ring_password):
            assert json.loads(account("list"))["accounts"] == []
            first, second = add("Office"), add("Home")
            assert first != second
            old_item = stored(first)
            assert len(old_item) == len(stored(second)) == 1 and old_item.isdisjoint(stored(second))
            assert account("test", first) == "IMAP authenticated\nSMTP authenticated\n"
            changed = settings("Office")
            changed["imap"]["port"] += 1
            profile_json.write_text(json.dumps(changed))
            account("edit", first, "--settings", str(profile_json), ok=False)
            assert stored(first) == old_item
            account("edit", first, "--passwords-stdin", input_data={"smtp": wrong})
            assert stored(first).isdisjoint(old_item) and len(stored(first)) == 1
            account("test", first, "imap")
            account("test", first, "smtp", ok=False)
            report = json.loads(cli("--account", first, "diagnostics", "preview", "--check"))
            assert {"check": "smtp", "outcome": "authentication"} in report["connection_checks"]
            assert first not in json.dumps(report) and "reader@localhost" not in json.dumps(report)
            account("edit", first, "--passwords-stdin", input_data={"smtp": password})
            account("test", first, "smtp")
            assert len(stored(first)) == 1

            # Each fresh CLI process opens its own selected account and credential version.
            account("select", second)
            assert json.loads(account("list"))["active"] == second
            account("disable", first)
            account("select", first, ok=False)
            cli("--account", first, "headers", ok=False)
            with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=5) as imap:
                imap.login(fixture["GDS_MAIL_USER"], password)
                assert imap.append("INBOX", None, None, b"From: noreply@localhost\r\nSubject: account-fixture\r\n\r\nMessage one.")[0] == "OK"
            assert json.loads(cli("headers"))["total"] == 1
            account("enable", first)
            cli("--account", first, "headers", "--cached", ok=False)
            cli("--account", first, "headers")
            first_rows, second_rows = cached_senders(first), cached_senders(second)
            assert len(first_rows) == len(second_rows) == 1
            assert first_rows[0].pop("local_id") != second_rows[0].pop("local_id")
            assert first_rows == second_rows
            epoch = json.loads(cli("--account", first, "headers", "--cached"))["uid_validity"]
            pending = json.loads(cli("--account", first, "actions", "apply", "star", "--folder", "INBOX",
                                     "--epoch", str(epoch), "--uid", "1", "--queue"))
            assert pending[0]["state"] == "pending"
            assert json.loads(cli("--account", second, "actions", "list")) == []
            # The same login, source folder, epoch and UID must not allow the second
            # profile's refresh to replay the first profile's offline change.
            assert "\\Flagged" not in json.loads(cli("--account", second, "headers"))["messages"][0]["flags"]
            assert "\\Flagged" in cached_senders(first)[0]["flags"]
            assert json.loads(cli("--account", first, "actions", "flush"))[0]["state"] == "applied"
            assert "\\Flagged" in json.loads(cli("--account", second, "headers"))["messages"][0]["flags"]

            # A whole-folder permanent deletion also belongs to the profile that
            # approved its UID snapshot, even when another profile has the same login.
            review_folder = "Profile confirmation"
            cli("--account", first, "actions", "create", review_folder)
            with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=5) as observer:
                observer.login(fixture["GDS_MAIL_USER"], password)
                def add(subject):
                    wire = f"Subject: {subject}\r\n\r\nScoped approval.".encode()
                    assert observer.append('"Profile confirmation"', None, None, wire)[0] == "OK"
                add("first"); add("second")
                approval = json.loads(cli("--account", first, "actions", "snapshot", review_folder))
                add("new arrival")
                cli("--account", first, "actions", "apply", "empty-trash", "--folder", review_folder,
                    "--epoch", str(approval["epoch"]), "--uid", ",".join(map(str, approval["uids"])), "--queue", "--confirm")
                assert json.loads(cli("--account", second, "actions", "flush")) == []
                assert json.loads(cli("--account", second, "actions", "snapshot", review_folder))["uids"] == [1, 2, 3]
                cli("--account", first, "actions", "flush")
                assert json.loads(cli("--account", second, "actions", "snapshot", review_folder))["uids"] == [3]

            test_body = root / "body.txt"
            test_body.write_text("Only delivered to the loopback GreenMail fixture.")
            cli("--account", second, "send", "--to", "reader@localhost", "--subject", "second-profile",
                "--body-file", str(test_body))
            assert json.loads(cli("--account", second, "headers"))["total"] == 2
            assert len(cached_senders(first)) == 1

            bus_call(SERVICE, "org.freedesktop.Secret.Service.Lock", f"[objectpath '{LOGIN}']")
            assert is_locked()
            assert len(json.loads(account("list"))["accounts"]) == 2
            assert len(cached_senders(second)) == 2

            if os.environ.get("GDS_TEST_ACCOUNTS_LIVE_UNLOCK") == "1":
                owner = ["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus",
                         "--object-path", "/org/freedesktop/DBus", "--method",
                         "org.freedesktop.DBus.GetNameOwner", "org.freedesktop.secrets"]
                before = subprocess.check_output(owner)
                unlock_fixture_collection(ring_password)
                assert not is_locked() and subprocess.check_output(owner) == before
                assert account("test", second) == "IMAP authenticated\nSMTP authenticated\n"
                print("PASS: locked and unlocked the same running Secret Service; both protocols authenticated again")

        # Restart a private login session with its keyring password, like a fresh PAM unlock.
        with keyring(ring_password):
            assert account("test", second, "imap") == "IMAP authenticated\n"
            assert len(stored(first)) == len(stored(second)) == 1
            cli("--account", first, "search", "account-fixture")
            account("remove", first, "--clear-received-cache")
            assert not stored(first) and len(stored(second)) == 1
            assert sorted(p["id"] for p in json.loads(account("list"))["accounts"]) == [second]
            assert len(cached_senders(second)) == 2
            account("test", second)
            account("remove", second)
            assert not stored(second)
            with sqlite3.connect(data / "inbox.sqlite3") as inbox:
                assert inbox.execute("SELECT count(*) FROM imap_messages").fetchone()[0] == 2
                assert inbox.execute("SELECT count(*) FROM mail_search_keys WHERE account LIKE ?",
                                     (f"%{first}%",)).fetchone()[0] == 0
            account("cleanup", "--clear-received-cache", second)
            with sqlite3.connect(data / "inbox.sqlite3") as inbox:
                assert inbox.execute("SELECT count(*) FROM imap_messages").fetchone()[0] == 0
            with sqlite3.connect(data / "outbox/queue.sqlite3") as outbox:
                assert outbox.execute("SELECT count(*) FROM messages").fetchone()[0] == 1
            for file in data.rglob("*"):
                if file.is_file():
                    payload = file.read_bytes()
                    assert password.encode() not in payload and wrong.encode() not in payload, file.name
            with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=5) as imap:
                imap.login(fixture["GDS_MAIL_USER"], password)
                assert imap.select("INBOX", readonly=True)[1] == [b"2"]
    print("PASS saved multi-account isolation including independent offline actions, real keyring rotation/lock/reopen/removal, separate "
          "IMAP/SMTP authentication, SMTP delivery, selective cache/FTS purge and outbox retention")


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if sys.argv[2:] == ["--private-session"]:
        exercise(binary)
    else:
        if sys.argv[2:] == ["--live-unlock"]:
            os.environ["GDS_TEST_ACCOUNTS_LIVE_UNLOCK"] = "1"
        isolated(binary)
