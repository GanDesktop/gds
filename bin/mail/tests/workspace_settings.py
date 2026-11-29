#!/usr/bin/env python3
"""Exercise the production workspace and IMAP read policy on a private Sway and D-Bus."""
import imaplib
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
from email.message import EmailMessage
from email.policy import SMTP
from pathlib import Path

from desktop_open import local_server, wait, windows


def session(root, binary):
    env = dict(os.environ)
    runtime = root / "runtime"
    assert env["XDG_RUNTIME_DIR"] == str(runtime) and str(runtime) in env["DBUS_SESSION_BUS_ADDRESS"]
    conf = root / "sway.conf"
    conf.write_text("output * mode 1100x740\ndefault_border none\n")
    with (root / "window.log").open("w") as log:
        compositor = subprocess.Popen(["sway", "-c", conf], env=env, stdout=log, stderr=log)
        pointer = keyboard = app = None
        try:
            env["WAYLAND_DISPLAY"] = wait(lambda: next((s.name for s in runtime.glob("wayland-*")
                                                        if s.is_socket()), None), "private display failed")
            env["SWAYSOCK"] = str(wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "private IPC failed"))
            pointer = subprocess.Popen([env["GDS_MAIL_TEST_POINTER"]], env=env, stdin=subprocess.PIPE, text=True)
            keyboard = subprocess.Popen(["wtype", "-s", "3600000"], env=env)

            def click(x, y):
                pointer.stdin.write(f"{x} {y} 1\n{x} {y} 0\n")
                pointer.stdin.flush()
                time.sleep(.45)

            with local_server(False) as (config, ports, _), imaplib.IMAP4("127.0.0.1", ports["imap"]) as peer:
                for key in ("WAYLAND_DISPLAY", "SWAYSOCK", "XDG_DATA_HOME"):
                    config[key] = env[key]
                helper = Path(__file__).resolve().parents[3] / "target/servo-view/debug/gds-mail-servo-view"
                if helper.is_file():
                    config.setdefault("GDS_MAIL_SERVO_VIEW", str(helper))
                peer.login(config["GDS_MAIL_IMAP_USER"], config["GDS_MAIL_IMAP_PASSWORD"])
                for uid in range(1, 4):
                    m = EmailMessage()
                    m["Subject"], m["From"], m["To"] = f"Letter {uid}", "sender@localhost", "reader@localhost"
                    m.set_content(f"Plain original {uid}")
                    m.add_alternative(f"<p>HTML original {uid}</p>", subtype="html")
                    assert peer.append("INBOX", None, None, m.as_bytes(policy=SMTP))[0] == "OK"
                peer.select("INBOX", readonly=True)

                def seen(uid):
                    flag = peer.uid("FETCH", str(uid), "(UID FLAGS)")[1][0]
                    return b"\\Seen" in flag

                db = root / "data/gds-mail/workspace.sqlite3"

                def saved():
                    with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as store:
                        row = store.execute("SELECT value FROM workspace_preferences WHERE kind='layout'").fetchone()
                        return json.loads(row[0]) if row else {}

                def launch(offline=False):
                    process = subprocess.Popen([binary, *(["--offline"] if offline else [])], env=config, stdout=log, stderr=log)
                    wait(lambda: any(pid == process.pid for _, pid in windows(config)), "mail window missing")
                    time.sleep(1)
                    return process

                subprocess.run([binary, "headers"], env=config, stdout=subprocess.DEVNULL, check=True)
                app = launch()
                def screenshot(name):
                    if destination := os.environ.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
                        subprocess.run(["grim",str(Path(destination) / (name+".png"))],env=env,check=True)
                screenshot("start")
                click(310, 154)  # explicitly open UID3 with the default manual policy
                time.sleep(.5)
                assert not any(seen(i) for i in (1, 2, 3))
                click(26, 23)
                time.sleep(.4)
                screenshot("menu")
                click(80, 143)  # application menu / Workspace settings
                time.sleep(.4)
                screenshot("settings")
                click(476, 220)  # split
                click(615, 259)  # subject width
                click(516, 296)  # date width
                click(475, 363)  # default plain-text reading mode
                click(460, 467)  # mark when opened
                screenshot("changed")
                wait(lambda: saved().get("timing") == "immediate", "read policy failed")
                before = saved()
                assert before["split"] and before["mode"] == "text" and before["subject"] == 72 and before["date"] == 130
                click(550, 575)
                assert not any(seen(i) for i in (1, 2, 3))
                app.terminate()
                app.wait(timeout=6)
                app = launch(offline=True)
                assert saved() == before
                click(320, 205)  # second split row, UID2
                journal = root / "data/gds-mail/inbox.sqlite3"

                def state():
                    with sqlite3.connect(f"file:{journal}?mode=ro", uri=True) as store:
                        row = store.execute("SELECT state FROM imap_actions WHERE kind='seen' AND uid=2 ORDER BY id DESC LIMIT 1").fetchone()
                    return row[0] if row else None

                wait(lambda: state() == "pending", "offline open did not queue exact UID")
                assert not any(seen(i) for i in (1, 2, 3))
                app.terminate()
                app.wait(timeout=6)
                app = launch()
                wait(lambda: state() == "applied" and seen(2), "reconnect failed to mark the opened UID")
                assert not seen(1) and not seen(3)
                click(26, 23)
                click(80, 143)
                click(545, 467)  # delayed instead of immediate
                wait(lambda: saved().get("timing") == "delayed", "delayed policy failed")
                click(550, 598)  # Done, below the delay field
                click(320, 130)  # open UID3, then cover its body before the delay expires
                subprocess.run(["wtype", "-k", "F1"], env=env, check=True)
                time.sleep(saved()["seconds"] + .5)
                screenshot("help-over-reader")
                assert not seen(3), "shortcut dialog marked the covered message as read"
                subprocess.run(["wtype", "-k", "Escape"], env=env, check=True)
                time.sleep(.4)
                click(320, 130)
                wait(lambda: seen(3), "explicitly reopening UID3 did not arm a new timer")
                assert not seen(1)
                print("PASS: manual browsing preserved server flags, workspace persisted, offline open replayed only UID2, and the shortcut dialog kept UID3 unread until reopened")
        finally:
            for process in (app, pointer, keyboard, compositor):
                if process is not None and process.poll() is None:
                    process.terminate()
                    process.wait(timeout=8)


def main():
    binary = Path(sys.argv[1]).resolve()
    if len(sys.argv) == 4 and sys.argv[2] == "--private":
        session(Path(sys.argv[3]), binary)
        return
    with tempfile.TemporaryDirectory(prefix="gds-mail-workspace-") as temp:
        root = Path(temp)
        env = dict(os.environ)
        for name in ("DISPLAY", "WAYLAND_DISPLAY", "SWAYSOCK", "DBUS_SESSION_BUS_ADDRESS", "AT_SPI_BUS_ADDRESS"):
            env.pop(name, None)
        for name, folder in (("HOME", "home"), ("XDG_RUNTIME_DIR", "runtime"), ("XDG_CONFIG_HOME", "config"),
                             ("XDG_CACHE_HOME", "cache"), ("XDG_DATA_HOME", "data"), ("XDG_STATE_HOME", "state")):
            (root / folder).mkdir(mode=0o700)
            env[name] = str(root / folder)
        env.update(WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER="pixman",
                   WLR_LIBINPUT_NO_DEVICES="1", XDG_CURRENT_DESKTOP="sway", LANG="zh_CN.UTF-8",
                   LC_ALL="zh_CN.UTF-8", LANGUAGE="zh_CN", NO_AT_BRIDGE="1",
                   DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={root}/no-system-bus", PYTHONDONTWRITEBYTECODE="1")
        bus = root / "bus.conf"
        bus.write_text(f'<busconfig><type>session</type><listen>unix:tmpdir={root}/runtime</listen>'
                       '<auth>EXTERNAL</auth><policy context="default"><allow own="*"/>'
                       '<allow send_destination="*"/><allow receive_sender="*"/></policy></busconfig>')
        subprocess.run(["dbus-run-session", "--config-file="+str(bus), "--", sys.executable, "-B",
                        __file__, str(binary), "--private", str(root)], env=env, check=True)


if __name__ == "__main__":
    main()
