"""Real private Sway, Mako, GNOME Keyring and two independent GreenMail inboxes."""

import contextlib
import fcntl
from email.message import EmailMessage
import imaplib
import json
import os
from pathlib import Path
import secrets
import smtplib
import sqlite3
import subprocess as sp
import sys
import time

import accounts
from desktop_open import windows
from sync_proxy import Proxy


def wait(fn, label, timeout=35):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            value = fn()
            if value:
                return value
        except (sqlite3.OperationalError, sp.CalledProcessError):
            pass
        time.sleep(0.12)
    raise AssertionError(label)


@contextlib.contextmanager
def process(args, env, log):
    with log.open("ab") as output:
        child = sp.Popen(args, env=env, stdout=output, stderr=output)
    try:
        yield child
    except BaseException:
        print(log.name, log.read_text(errors="replace")[-1200:], file=sys.stderr)
        raise
    finally:
        if child.poll() is None:
            child.terminate()
            child.wait(timeout=10)


def screensaver(root):
    from jeepney import new_method_return
    from jeepney.bus_messages import message_bus
    from jeepney.io.blocking import open_dbus_connection
    from jeepney.low_level import HeaderFields, MessageType

    with open_dbus_connection() as bus:
        reply = bus.send_and_get_reply(
            message_bus.RequestName("org.freedesktop.ScreenSaver")
        )
        assert reply.body == (1,)
        (root / "locker-ready").touch()
        while True:
            msg = bus.receive()
            if msg.header.message_type == MessageType.method_call:
                member = msg.header.fields.get(HeaderFields.member)
                if member == "GetActive":
                    bus.send(new_method_return(msg, "b", ((root / "locked").exists(),)))


def portal_fixture(root):
    from jeepney import new_method_return, new_error
    from jeepney.bus_messages import message_bus
    from jeepney.io.blocking import open_dbus_connection
    from jeepney.low_level import HeaderFields, MessageType

    with open_dbus_connection() as bus:
        reply = bus.send_and_get_reply(
            message_bus.RequestName("org.freedesktop.portal.Desktop")
        )
        assert reply.body == (1,)
        (root / "portal-ready").touch()
        while True:
            incoming = bus.receive()
            if incoming.header.message_type != MessageType.method_call:
                continue
            member = incoming.header.fields.get(HeaderFields.member)
            if member == "Get" and incoming.body[1] == "version":
                reply = new_method_return(incoming, "v", (("u", 2),))
            elif member == "GetAll":
                reply = new_method_return(incoming, "a{sv}", ({"version": ("u", 2)},))
            elif member == "AddNotification":
                out = root / "portal-message.tmp"
                out.write_text(json.dumps(incoming.body))
                out.replace(root / "portal-message.json")
                reply = new_method_return(incoming)
            elif member == "RemoveNotification":
                reply = new_method_return(incoming)
            else:
                reply = new_error(incoming, "org.freedesktop.DBus.Error.UnknownMethod")
            bus.send(reply)


def run(binary):
    home = Path(os.environ["HOME"])
    root = home.parent
    assert str(root) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    env = dict(
        os.environ,
        DBUS_SYSTEM_BUS_ADDRESS="unix:path=" + str(root / "no-system-bus"),
        LANG="C.UTF-8",
        LC_ALL="C.UTF-8",
        LANGUAGE="en",
        XDG_CURRENT_DESKTOP="sway",
        WLR_BACKENDS="headless",
        WLR_HEADLESS_OUTPUTS="1",
        WLR_RENDERER="pixman",
        WLR_LIBINPUT_NO_DEVICES="1",
        GDS_MAIL_PYTHON=sys.executable,
    )
    helper = accounts.ROOT / "target/servo-view/debug/gds-mail-servo-view"
    if helper.exists():
        env["GDS_MAIL_SERVO_VIEW"] = str(helper)
    env.pop("DISPLAY", None)
    cfg = root / "sway.conf"
    cfg.write_text("output * mode 1100x740\ndefault_border none\n")
    data = Path(env["XDG_DATA_HOME"]) / "gds-mail"

    def publisher_owned():
        path = data / "desktop-notifications.lock"
        if not path.exists():
            return False
        with path.open("rb") as handle:
            try:
                fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                return True
            return False

    def output(*cmd, stdin=None):
        result = sp.run(
            list(map(str, cmd)),
            text=True,
            input=stdin,
            env=env,
            capture_output=True,
            timeout=30,
        )
        result.check_returncode()
        return result.stdout

    def cli(*cmd, stdin=None):
        return json.loads(output(binary, *cmd, stdin=stdin))

    def sql(file, query, args=()):
        if not (data / file).exists():
            return []
        with sqlite3.connect(data / file, timeout=2) as db:
            return db.execute(query, args).fetchall()

    def banners():
        result = json.loads(output("makoctl", "list", "-j"))
        # Mako's JSON has an inner array per group.
        if isinstance(result, dict):
            result = result["data"]

        def flatten(items):
            for item in items:
                if isinstance(item, dict):
                    yield item
                elif isinstance(item, list):
                    yield from flatten(item)

        return list(flatten(result))

    def field(item, key):
        value = item[key]
        return value.get("data", value) if isinstance(value, dict) else value

    def inject(a, ports, label):
        mail = EmailMessage()
        mail["From"] = "private-sender@localhost"
        mail["To"] = a["GDS_MAIL_USER"]
        mail["Subject"] = label
        mail["Message-ID"] = f"<{label}@h04.localhost>"
        mail.set_content("secret-notification-body")
        with smtplib.SMTP("127.0.0.1", ports["smtp"], timeout=5) as smtp:
            smtp.login(a["GDS_MAIL_USER"], a["GDS_MAIL_PASSWORD"])
            smtp.send_message(mail)

    def seen(a, ports, label):
        with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=5) as peer:
            peer.login(a["GDS_MAIL_USER"], a["GDS_MAIL_PASSWORD"])
            peer.select("INBOX", readonly=True)
            uid = peer.uid(
                "SEARCH", None, "HEADER", "Message-ID", f'"<{label}@h04.localhost>"'
            )[1][0]
            return bool(uid and b"\\Seen" in peer.uid("FETCH", uid, "(FLAGS)")[1][0])

    with contextlib.ExitStack() as stack:
        stack.enter_context(process(["sway", "-c", cfg], env, root / "sway.log"))
        env["WAYLAND_DISPLAY"] = wait(
            lambda: next(
                (p.name for p in runtime.glob("wayland-*") if p.is_socket()), None
            ),
            "private Wayland",
        )
        env["SWAYSOCK"] = str(
            wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "private sway IPC")
        )
        gfx = {k: v for k, v in env.items() if k != "LD_LIBRARY_PATH"}
        notify_conf = root / "mako.conf"
        notify_conf.write_text("default-timeout=0\n")
        daemon = stack.enter_context(
            process(["mako", "--config", notify_conf], gfx, root / "mako.log")
        )
        wait(
            lambda: (
                "mako"
                in output(
                    "gdbus",
                    "call",
                    "--session",
                    "--dest",
                    "org.freedesktop.Notifications",
                    "--object-path",
                    "/org/freedesktop/Notifications",
                    "--method",
                    "org.freedesktop.Notifications.GetServerInformation",
                ).lower()
            ),
            "Mako service",
        )
        stack.enter_context(
            process(
                [sys.executable, "-B", __file__, "--screensaver", root],
                env,
                root / "locker.log",
            )
        )
        wait(lambda: (root / "locker-ready").exists(), "test lock state")
        stack.enter_context(accounts.keyring(secrets.token_hex(20)))
        a, p1, _ = stack.enter_context(accounts.local_demo.local_server(False))
        b, p2, _ = stack.enter_context(accounts.local_demo.local_server(False))
        gate = Proxy(p2["imap"])
        stack.callback(gate.close)

        def add(name, fixture, ports, imap_port):
            conf = {
                "name": name,
                "from": fixture["GDS_MAIL_USER"],
                "sent_mode": "server",
            }
            for proto, port in [("imap", imap_port), ("smtp", ports["smtp"])]:
                conf[proto] = {
                    "host": "127.0.0.1",
                    "port": port,
                    "security": "plain-local",
                    "user": fixture["GDS_MAIL_USER"],
                }
            path = root / (name + ".json")
            path.write_text(json.dumps(conf))
            pw = fixture["GDS_MAIL_PASSWORD"]
            profile = cli(
                "accounts",
                "add",
                "--settings",
                path,
                stdin=json.dumps({"imap": pw, "smtp": pw}),
            )["id"]
            cli(
                "--account",
                profile,
                "sync",
                "preferences",
                "--push",
                "false",
                "--poll-seconds",
                "2",
            )
            return profile

        aid = add("PrivateAccountAlpha", a, p1, p1["imap"])
        bid = add("PrivateAccountBeta", b, p2, gate.local)
        for fixture, ports in [(a, p1), (b, p2)]:
            inject(fixture, ports, "old")
        app = stack.enter_context(
            process([binary, "--account", aid], env, root / "mail.log")
        )
        wait(lambda: windows(env), "window")
        wait(
            lambda: (
                len(
                    sql(
                        "inbox.sqlite3",
                        "select * from imap_sync_receipts where folder='INBOX'",
                    )
                )
                == 2
            ),
            "initial receipts",
        )
        assert not banners()
        receipt_keys = dict(
            sql("inbox.sqlite3", "select account,high from imap_sync_receipts")
        )
        key_a = next(k for k in receipt_keys if aid in k)
        key_b = next(k for k in receipt_keys if bid in k)
        # Configure the public workspace settings store on this isolated test account.
        with sqlite3.connect(data / "workspace.sqlite3") as db:
            db.execute(
                "INSERT OR REPLACE INTO workspace_preferences VALUES(?,?,?,?)",
                ("", "", "layout", json.dumps({"timing": "immediate"})),
            )
            db.execute(
                "INSERT OR REPLACE INTO workspace_preferences VALUES(?,?,?,?)",
                (key_a, "", "notices", json.dumps({"arrivals": False})),
            )
        # A real restart restores manual account notification settings and the read-on-open preference.
        app.terminate()
        app.wait(10)
        app = stack.enter_context(
            process([binary, "--account", aid], env, root / "mail.log")
        )
        wait(lambda: windows(env), "reopened window")
        wait(publisher_owned, "primary owns desktop notifications")
        # A separate GUI process shares this profile store. It synchronizes but must
        # not publish a second banner for the same committed INBOX arrivals.
        other = stack.enter_context(
            process(
                [binary, "--new-instance", "--account", aid],
                env,
                root / "second-mail.log",
            )
        )
        wait(lambda: len(windows(env)) == 2, "second independent window")
        gate.offline = True
        gate.disconnect()
        (root / "locked").touch()
        inject(a, p1, "secret-alpha-muted")
        for index in range(1, 8):
            inject(b, p2, f"secret-beta-{index}")
        time.sleep(2)
        assert not banners()
        gate.offline = False
        items = wait(lambda: banners(), "reconnect summary", timeout=60)
        assert len(items) == 1, items
        item = items[0]
        nid = field(item, "id")
        assert field(item, "summary") == "New mail", item
        assert not any(
            secret in str(item)
            for secret in [
                "secret-beta",
                "secret-alpha",
                "PrivateAccount",
                "@localhost",
                "secret-notification-body",
            ]
        ), item
        result = sql(
            "inbox.sqlite3",
            "select account,epoch,uid from mail_desktop_targets where account=?",
            (key_b,),
        )
        assert len(result) == 1 and result[0][2] == 8, result
        assert not seen(b, p2, "secret-beta-7") and not seen(
            a, p1, "secret-alpha-muted"
        )
        other.terminate()
        other.wait(8)
        wait(lambda: len(windows(env)) == 1, "primary window remains")
        (root / "locked").unlink()
        output("makoctl", "invoke", "-n", str(nid), "default")
        wait(
            lambda: seen(b, p2, "secret-beta-7"),
            "desktop action opens newest Beta mail through the existing Alpha window",
        )
        assert not seen(b, p2, "secret-beta-6") and not seen(
            a, p1, "secret-alpha-muted"
        )
        assert {pid for _, pid in windows(env)} == {app.pid}
        inject(b, p2, "secret-beta-open")
        item = wait(
            lambda: next((i for i in banners() if "1" in field(i, "summary")), None),
            "unlocked count",
        )
        if path := os.environ.get("H04_SCREENSHOT"):
            output("grim", path)
        inject(b, p2, "secret-beta-open-latest")
        combined = wait(
            lambda: next(
                (i for i in banners() if field(i, "summary") == "New mail · 2"), None
            ),
            "live replacement count",
        )
        assert field(combined, "id") == field(item, "id") and len(banners()) == 1
        (root / "locked").touch()
        concealed = wait(
            lambda: next(
                (
                    i
                    for i in banners()
                    if field(i, "id") == field(item, "id")
                    and field(i, "summary") == "New mail"
                ),
                None,
            ),
            "redact existing Mako banner on lock",
        )
        if path := os.environ.get("H04_SCREENSHOT"):
            output("grim", Path(path).with_suffix(".locked.png"))
        (root / "locked").unlink()
        output("makoctl", "invoke", "-n", str(field(concealed, "id")), "default")
        wait(lambda: seen(b, p2, "secret-beta-open-latest"), "same account action")
        assert not seen(b, p2, "secret-beta-open")
        time.sleep(3)
        assert not banners(), ("a repeated poll issued another notification", banners())
        # A platform without a native notification daemon uses the portal. Run the
        # portal's exported app action against the already running private workspace.
        daemon.terminate()
        daemon.wait(6)
        stack.enter_context(
            process(
                [sys.executable, "-B", __file__, "--portal", root],
                env,
                root / "portal.log",
            )
        )
        wait(lambda: (root / "portal-ready").exists(), "portal fixture")
        inject(b, p2, "secret-beta-portal")
        record = wait(
            lambda: (
                json.loads((root / "portal-message.json").read_text())
                if (root / "portal-message.json").exists()
                else None
            ),
            "portal notification",
        )
        platform_id, properties = record
        assert properties["default-action"] == [
            "s",
            "app.open-arrival",
        ] and platform_id.startswith("incoming-")
        assert not any(
            secret in str(record)
            for secret in ["secret-beta", "PrivateAccount", "@localhost"]
        )
        assert properties["display-hint"][1] == ["hide-content-on-lockscreen"], (
            properties
        )
        action_token = properties["default-action-target"][1]
        output(
            "gdbus",
            "call",
            "--session",
            "--dest",
            "io.github.GanDesktop.Mail",
            "--object-path",
            "/io/github/GanDesktop/Mail",
            "--method",
            "org.freedesktop.Application.ActivateAction",
            "open-arrival",
            "[<'" + action_token + "'>]",
            "{}",
        )
        wait(
            lambda: seen(b, p2, "secret-beta-portal"),
            "portal action opens the exact cached message",
        )
        print(
            "PASS private Mako/Sway and two GreenMail accounts: default silent baseline, seven offline arrivals merged, "
            "single publisher for two clients, muted Alpha, locked banners redacted, unlock and click selected Beta UID 8, "
            "repeated polls silent, portal privacy and action verified."
        )


if __name__ == "__main__":
    if sys.argv[1] == "--portal":
        portal_fixture(Path(sys.argv[2]))
    elif sys.argv[1] == "--screensaver":
        screensaver(Path(sys.argv[2]))
    elif "--private-session" in sys.argv:
        run(Path(sys.argv[1]).resolve())
    else:
        accounts.isolated(str(Path(sys.argv[1]).resolve()), __file__)
