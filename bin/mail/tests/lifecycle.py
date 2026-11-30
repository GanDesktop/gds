"""User-selected last-window behavior on a private Wayland desktop and real GreenMail."""

import contextlib
from datetime import datetime, timedelta, timezone
from email.message import EmailMessage
import hashlib
import imaplib
import json
import os
from pathlib import Path
import smtplib
import sqlite3
import subprocess as sp
import sys
import time
from urllib.parse import urlencode, quote

import accounts
from desktop_open import drafts, windows
from notifications import process, wait

PORTAL = "org.freedesktop.portal.Desktop"
INHIBIT = "org.freedesktop.portal.Inhibit"
PATH = "/org/freedesktop/portal/desktop"


def portal(root):
    from jeepney import DBusAddress, new_error, new_method_return, new_signal
    from jeepney.bus_messages import message_bus
    from jeepney.io.blocking import open_dbus_connection
    from jeepney.low_level import HeaderFields, MessageType

    with open_dbus_connection() as bus:
        assert bus.send_and_get_reply(message_bus.RequestName(PORTAL)).body == (1,)
        (root / "portal-ready").touch()
        handle = None

        def send(path, interface, name, signature, body, who):
            msg = new_signal(
                DBusAddress(path, interface=interface), name, signature, body
            )
            msg.header.fields[HeaderFields.destination] = who
            bus.send(msg)

        while True:
            if handle and (root / "end-state").exists():
                n = int((root / "end-state").read_text())
                (root / "end-state").unlink()
                send(
                    PATH,
                    INHIBIT,
                    "StateChanged",
                    "oa{sv}",
                    (handle, {"session-state": ("u", n)}),
                    owner,
                )
            try:
                msg = bus.receive(timeout=0.08)
            except TimeoutError:
                continue
            if msg.header.message_type != MessageType.method_call:
                continue
            name = msg.header.fields.get(HeaderFields.member)
            sender = msg.header.fields[HeaderFields.sender]
            if name == "Get" and msg.body[1] == "version":
                reply = new_method_return(msg, "v", (("u", 3),))
            elif name == "GetAll":
                reply = new_method_return(msg, "a{sv}", ({"version": ("u", 3)},))
            elif name == "CreateMonitor":
                owner = sender
                options = msg.body[1]
                part = owner[1:].replace(".", "_")
                req = f"{PATH}/request/{part}/{options['handle_token'][1]}"
                handle = f"{PATH}/session/{part}/{options['session_handle_token'][1]}"
                bus.send(new_method_return(msg, "o", (req,)))
                send(
                    req,
                    "org.freedesktop.portal.Request",
                    "Response",
                    "ua{sv}",
                    (0, {"session_handle": ("s", handle)}),
                    owner,
                )
                (root / "monitor").write_text(handle)
                continue
            elif name == "QueryEndResponse":
                assert msg.body == (handle,)
                (root / "query-ack").touch()
                reply = new_method_return(msg)
            elif name == "Close":
                reply = new_method_return(msg)
            else:
                reply = new_error(msg, "org.freedesktop.DBus.Error.UnknownMethod")
            bus.send(reply)


def run(binary):
    root = Path(os.environ["HOME"]).parent
    assert str(root) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    data = Path(os.environ["XDG_DATA_HOME"]) / "gds-mail"
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    assert str(root) in str(runtime)
    env = dict(
        os.environ,
        DBUS_SYSTEM_BUS_ADDRESS="unix:path=" + str(root / "no-system"),
        WLR_BACKENDS="headless",
        WLR_HEADLESS_OUTPUTS="1",
        WLR_RENDERER="pixman",
        WLR_LIBINPUT_NO_DEVICES="1",
        XDG_CURRENT_DESKTOP="sway",
        LANG="C.UTF-8",
        LC_ALL="C.UTF-8",
        LANGUAGE="en",
    )
    env.pop("DISPLAY", None)
    cfg = root / "sway.conf"
    cfg.write_text("output * mode 1100x740\ndefault_border none\n")
    dest = Path(os.environ.get("J23_EVIDENCE", str(root / "evidence")))
    dest.mkdir(exist_ok=True, parents=True)
    with contextlib.ExitStack() as stack:
        cfgmail, ports, _ = stack.enter_context(accounts.local_demo.local_server(False))
        env.update({k: v for k, v in cfgmail.items() if k.startswith("GDS_MAIL_")})
        helper = accounts.ROOT / "target/servo-view/debug/gds-mail-servo-view"
        if helper.exists():
            env["GDS_MAIL_SERVO_VIEW"] = str(helper)

        def call(*args):
            return sp.check_output(
                list(map(str, args)), env=env, text=True, timeout=30
            ).strip()

        def account_cli(*args):
            return json.loads(call(binary, *args))

        def screenshot(name):
            call("grim", dest / (name + ".png"))

        def rows(file, query, params=()):
            if not file.exists():
                return []
            with contextlib.closing(
                sqlite3.connect(f"{file.as_uri()}?mode=ro", uri=True)
            ) as con:
                return con.execute(query, params).fetchall()

        def pref():
            row = rows(
                data / "workspace.sqlite3",
                "select value from workspace_preferences where kind='layout'",
            )
            return bool(row and json.loads(row[0][0]).get("background"))

        def send(label):
            m = EmailMessage()
            m["From"] = "private@localhost"
            m["To"] = env["GDS_MAIL_USER"]
            m["Subject"] = label
            m["Message-ID"] = f"<{label}@j23.localhost>"
            m.set_content(label)
            with smtplib.SMTP("127.0.0.1", ports["smtp"], timeout=5) as client:
                client.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
                client.send_message(m)

        def remote(label):
            with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=5) as peer:
                peer.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
                peer.select("INBOX", readonly=True)
                return peer.uid("SEARCH", None, "SUBJECT", '"' + label + '"')[1][
                    0
                ].split()

        def alerts():
            entries = json.loads(call("makoctl", "list", "-j"))
            if isinstance(entries, dict):
                entries = entries["data"]
            return [
                item
                for group in entries
                for item in (group if isinstance(group, list) else [group])
            ]

        def start():
            sway = stack.enter_context(
                process(["sway", "-c", cfg], env, dest / "sway.log")
            )
            env["WAYLAND_DISPLAY"] = wait(
                lambda: next(
                    (f.name for f in runtime.glob("wayland-*") if f.is_socket()), None
                ),
                "Wayland",
            )
            env["SWAYSOCK"] = str(
                wait(
                    lambda: next(runtime.glob("sway-ipc*.sock"), None),
                    "private sway IPC",
                )
            )
            return sway

        sway = start()
        config = root / "mako.conf"
        config.write_text("default-timeout=0\n")
        stack.enter_context(
            process(["mako", "--config", config], env, dest / "mako.log")
        )
        stack.enter_context(
            process(
                [sys.executable, "-B", __file__, "--portal", root],
                env,
                dest / "portal.log",
            )
        )
        wait(lambda: (root / "portal-ready").exists(), "private portal")
        ptr = sp.Popen([env["J23_POINTER"]], env=env, stdin=sp.PIPE, text=True)
        stack.callback(lambda child=ptr: child.poll() is not None or child.terminate())
        kb = stack.enter_context(
            process(["wtype", "-s", "3600000"], env, dest / "keyboard.log")
        )

        from private_controls import accessibility_controls

        env.pop("NO_AT_BRIDGE", None)
        env["GDS_MAIL_ATSPI_LAUNCHER"] = env["J23_ATSPI"]
        ui = accessibility_controls(
            stack,
            lambda args: stack.enter_context(process(args, env, dest / "a11y.log")),
            env,
            ptr,
            (1100, 740),
        )

        def click(x, y):
            for down in [1, 0]:
                ptr.stdin.write(f"{x} {y} {down}\n")
                ptr.stdin.flush()
                time.sleep(0.15)
            time.sleep(0.5)

        def launch(*args):
            (root / "monitor").unlink(missing_ok=True)
            app = stack.enter_context(process([binary, *args], env, dest / "mail.log"))
            wait(lambda: any(pid == app.pid for _, pid in windows(env)), "mail window")
            time.sleep(0.8)
            return app

        def close():
            call("swaymsg", '[app_id="io.github.GanDesktop.Mail"] kill')

        def compose(label):
            call(
                binary,
                "mailto:reader@localhost?"
                + urlencode(
                    {"subject": label, "body": "saved " + label}, quote_via=quote
                ),
            )
            wait(lambda: drafts(data).get(label), "compose field saved")

        def checkdraft(label, suffix=""):
            assert (
                drafts(data).get(label, {}).get("body") == "saved " + label + suffix
            ), drafts(data).get(label)

        def persist_queue():
            body = root / "queued-body"
            body.write_text("queued original bytes")
            return account_cli(
                "send",
                "--queue",
                "--to",
                env["GDS_MAIL_USER"],
                "--subject",
                "j23-outbox",
                "--body-file",
                body,
            )["id"]

        def snapshot(qid):
            value = rows(
                data / "outbox/queue.sqlite3",
                "select mime from messages where id=?",
                (qid,),
            )
            return hashlib.sha256(value[0][0]).hexdigest()

        # A document opened from an attachment has the same lifetime as one opened by D-Bus.
        inner = EmailMessage()
        inner["Subject"] = "Enclosed letter"
        inner.set_content("This letter stays open independently.")
        outer = EmailMessage()
        outer["Subject"] = "Envelope letter"
        outer.set_content("Open the attached message.")
        outer.add_attachment(inner, filename="enclosed.eml")
        envelope = root / "envelope.eml"
        envelope.write_bytes(outer.as_bytes())
        app = launch(envelope)
        ui.click("Attachments (1)")
        preview = wait(
            lambda: next((name for _, name, _ in ui.widgets() if name.startswith("Preview ") and "enclosed.eml" in name), None),
            "nested message preview",
        )
        ui.click(preview)
        wait(lambda: sorted(windows(env)) == [("Enclosed letter", app.pid), ("Envelope letter", app.pid)], "same-process document windows")
        call("swaymsg", '[title="^Envelope letter$"] kill')
        wait(lambda: windows(env) == [("Enclosed letter", app.pid)], "enclosed letter survives closing its parent")
        call("wtype", "-k", "F1")
        wait(lambda: any(name == "Workspace" for _, name, _ in ui.widgets()), "remaining letter accepts keyboard input")
        screenshot("independent-enclosed-letter")
        close()
        wait(lambda: app.poll() is not None, "last local document exits")
        assert app.returncode == 0

        account_cli("sync", "preferences", "--push", "false", "--poll-seconds", "2")
        send("baseline")
        app = launch()
        wait(
            lambda: (
                rows(data / "inbox.sqlite3", "select count(*) from imap_headers")[0][0]
                > 0
            ),
            "IMAP baseline",
        )
        local = root / "other-window.eml"
        local.write_text(
            "From: private@localhost\nTo: reader@localhost\nSubject: Other document\n\nA local file."
        )
        call(binary, local)
        wait(lambda: len(windows(env)) == 2, "independent document window")
        call("swaymsg", '[title="Other document"] kill')
        wait(lambda: len(windows(env)) == 1, "closing one of two windows")
        assert app.poll() is None
        compose("default-close")
        qid = persist_queue()
        digest = snapshot(qid)
        close()
        wait(lambda: app.poll() is not None, "last window exits by default")
        assert app.returncode == 0
        checkdraft("default-close")
        assert snapshot(qid) == digest
        send("closed-default")
        time.sleep(3)
        assert not alerts()
        app = launch()
        wait(lambda: len(remote("j23-outbox")) == 1, "outbox recovered and delivered")
        checkdraft("default-close")
        assert snapshot(qid) == digest
        time.sleep(3)
        call("makoctl", "dismiss", "--all")
        call("wtype", "-M", "ctrl", "-k", "comma", "-m", "ctrl")
        ui.click("Notifications")
        ui.click(
            "Keep checking mail with all windows closed",
            roles=(None, "switch", "check box", "button", "push button"),
            rightmost=True,
        )
        wait(pref, "enable zero-window checking in Notifications", timeout=3)
        screenshot("settings")
        ui.click("Back")
        compose("background-close")
        close()
        wait(lambda: not windows(env), "close last window into background")
        checkdraft("background-close")
        assert app.poll() is None
        send("while-hidden")
        item = wait(
            lambda: next(iter(alerts()), None),
            "new mail on the zero-window desktop",
            timeout=35,
        )
        assert not windows(env)
        screenshot("background-notice")
        nid = item["id"]
        nid = nid["data"] if isinstance(nid, dict) else nid
        call("makoctl", "invoke", "-n", str(nid), "default")
        wait(
            lambda: any(pid == app.pid for _, pid in windows(env)),
            "click reopens original process",
        )
        time.sleep(0.8)
        screenshot("reopened")
        close()
        wait(lambda: not windows(env), "close for scheduled delivery")
        due = (datetime.now(timezone.utc) + timedelta(seconds=5)).isoformat()
        account_cli(
            "send",
            "--to",
            env["GDS_MAIL_USER"],
            "--subject",
            "j23-hidden-schedule",
            "--body-file",
            root / "queued-body",
            "--send-at",
            due,
        )
        wait(
            lambda: len(remote("j23-hidden-schedule")) == 1,
            "scheduled SMTP delivery without any windows",
        )
        assert app.poll() is None and not windows(env)
        wait(alerts, "incoming notification for received scheduled message")
        call("makoctl", "dismiss", "--all")
        call(binary)
        wait(
            lambda: any(pid == app.pid for _, pid in windows(env)),
            "launcher reopens the background instance",
        )
        compose("explicit-quit")
        click(525, 318)
        call("wtype", "-k", "End")
        call("wtype", "--", " and final edit")
        ui.click("Mail menu")
        wait(
            lambda: any(label == "Quit GDS Mail" for _, label, _ in ui.widgets()),
            "application menu includes Quit",
        )
        call("wtype", "-k", "End")
        time.sleep(0.4)
        screenshot("quit-menu")
        call("wtype", "-k", "Return")
        wait(lambda: app.poll() is not None, "explicit quit even with background on")
        assert app.returncode == 0
        checkdraft("explicit-quit", " and final edit")
        send("after-quit")
        time.sleep(3)
        assert not alerts()
        app = launch()
        checkdraft("explicit-quit", " and final edit")
        time.sleep(3)
        call("makoctl", "dismiss", "--all")
        compose("desktop-ending")
        wait(lambda: (root / "monitor").exists(), "portal registered")
        (root / "end-state").write_text("2")
        wait(lambda: (root / "query-ack").exists(), "portal QueryEnd acknowledged")
        assert app.poll() is None
        (root / "end-state").write_text("1")
        time.sleep(0.3)
        close()
        wait(lambda: not windows(env), "background again")
        assert app.poll() is None
        (root / "end-state").write_text("3")
        wait(lambda: app.poll() is not None, "session ended with zero windows")
        assert app.returncode == 0
        checkdraft("desktop-ending")
        send("after-logout")
        time.sleep(3)
        assert not alerts()
        app = launch()
        checkdraft("desktop-ending")
        assert len(remote("j23-outbox")) == 1
        compose("sway-logout")
        # Some Sway versions close IPC before acknowledging the exit request. Check
        # the actual compositor and client processes below, independently of its reply.
        sp.run(
            ["swaymsg", "exit"],
            env=env,
            stdout=sp.DEVNULL,
            stderr=sp.DEVNULL,
            timeout=10,
            check=False,
        )
        wait(
            lambda: sway.poll() is not None and app.poll() is not None,
            "private compositor logout",
        )
        checkdraft("sway-logout")
        if app.returncode != 0:
            assert "connection to the compositor was lost" in (
                dest / "mail.log"
            ).read_text(errors="replace")
        start()
        app = launch()
        checkdraft("sway-logout")
        ptr2 = sp.Popen([env["J23_POINTER"]], env=env, stdin=sp.PIPE, text=True)
        stack.callback(lambda: ptr2.poll() is not None or ptr2.terminate())
        ptr = ptr2
        stack.enter_context(
            process(["wtype", "-s", "3600000"], env, dest / "keyboard-reopened.log")
        )

        def header():
            return sp.check_output(
                ["grim", "-g", "235,60 212x34", "-t", "ppm", "-"], env=env, timeout=5
            )

        before = header()
        click(70, 146)
        if header() == before:
            click(70, 146)
        wait(
            lambda: header() != before,
            "reopen saved drafts in the fresh desktop session",
        )
        screenshot("drafts-after-logout")
        app.terminate()
        wait(lambda: app.poll() is not None, "desktop termination signal")
        assert app.returncode == 0
        print(
            "PASS independent enclosed message window, default close, explicit quit, zero-window notification and reopening, portal query/cancel/end, private Sway logout, delivered scheduled mail with no windows, drafts and one recovered SMTP message.",
            flush=True,
        )


if __name__ == "__main__":
    if sys.argv[1] == "--portal":
        portal(Path(sys.argv[2]))
    elif "--private-session" in sys.argv:
        run(Path(sys.argv[1]).resolve())
    else:
        os.environ["J23_ATSPI"] = os.environ["GDS_MAIL_ATSPI_LAUNCHER"]
        os.environ["J23_POINTER"] = os.environ["GDS_MAIL_TEST_POINTER"]
        accounts.isolated(str(Path(sys.argv[1]).resolve()), __file__)
