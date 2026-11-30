#!/usr/bin/env python3
"""Exercise the production workspace and IMAP read policy on a private Sway and D-Bus."""

import imaplib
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
    from private_controls import private_controls
    from settings_controls import (
        activate,
        app_environment,
        has,
        key,
        named,
        option,
        persisted,
        shot,
    )

    with private_controls(
        root, "workspace-window.log", language="zh_CN", size=(1100, 740)
    ) as (env, stack, launch, ui, evidence, log):
        server, ports, _ = stack.enter_context(local_server(False))
        config = app_environment(env, server)
        peer = stack.enter_context(imaplib.IMAP4("127.0.0.1", ports["imap"]))
        peer.login(config["GDS_MAIL_IMAP_USER"], config["GDS_MAIL_IMAP_PASSWORD"])
        for uid in range(1, 4):
            m = EmailMessage()
            m["Subject"], m["From"], m["To"] = (
                f"Letter {uid}",
                "sender@localhost",
                "reader@localhost",
            )
            m.set_content(f"Plain original {uid}")
            m.add_alternative(f"<p>HTML original {uid}</p>", subtype="html")
            assert peer.append("INBOX", None, None, m.as_bytes(policy=SMTP))[0] == "OK"
        peer.select("INBOX", readonly=True)

        def seen(uid):
            return b"\\Seen" in peer.uid("FETCH", str(uid), "(UID FLAGS)")[1][0]

        def app(offline=False):
            proc = launch([binary, *(["--offline"] if offline else [])], config)
            wait(lambda: any(pid == proc.pid for _, pid in windows(env)), "mail window")
            wait(
                lambda: has(ui, "共 3 封") or has(ui, "上次同步"),
                "cached inbox sync status",
            )
            time.sleep(0.55)
            return proc

        def open_letter(uid):
            label = has(ui, f" · Letter {uid} ·")
            if label:
                ui.click(label)
            else:
                # GDS may expose just the virtual list container before its first pointer focus.
                # This fixture is fixed at 1100×740, with three known descending UIDs.
                split = persisted(root, "layout").get("split") is True
                y = 130 + (3 - uid) * 79 if split else 154 + (3 - uid) * 36
                for pressed in (1, 0):
                    ui.pointer.stdin.write(f"320 {y} {pressed}\n")
                    ui.pointer.stdin.flush()
                    time.sleep(0.13)
            wait(lambda: named(ui, f"Letter {uid}"), f"reader opened seeded UID {uid}")

        def open_settings():
            ui.click("邮件菜单")
            wait(
                lambda: named(ui, "设置") and named(ui, "帮助"),
                "single Settings and Help menu entries",
            )
            assert not named(ui, "工作区设置") and not named(ui, "外观与语言")
            ui.click("设置")
            wait(lambda: named(ui, "工作区与阅读"), "settings category rail")
            if not named(ui, "阅读布局"):
                activate(ui, "工作区与阅读")
            wait(lambda: named(ui, "阅读布局"), "reading category opened")

        def preference(key, value):
            wait(
                lambda: persisted(root, "layout").get(key) == value,
                f"stored {key}={value}",
            )

        subprocess.run([binary, "headers"], env=config, stdout=log, check=True)
        proc = app()
        open_letter(3)
        assert not any(seen(i) for i in (1, 2, 3))
        open_settings()
        option(ui, "阅读布局", "列表与正文并排")
        preference("split", True)
        option(ui, "阅读布局", "随窗口调整")
        preference("split", None)
        option(ui, "阅读布局", "列表与正文并排")
        preference("split", True)
        ui.click("增大 · 主题占主题与发件人列的比例")
        preference("subject", 72)
        ui.click("增大 · 日期列宽度")
        preference("date", 130)
        option(ui, "默认阅读模式", "文本")
        preference("mode", "text")
        option(ui, "打开正文后标为已读", "立即标记")
        preference("timing", "immediate")
        shot(env, evidence, "settings-workspace-zh")
        before = persisted(root, "layout")
        ui.click("返回")
        assert not any(seen(i) for i in (1, 2, 3))
        proc.terminate()
        proc.wait(timeout=8)
        proc = app(offline=True)
        assert persisted(root, "layout") == before
        open_letter(2)
        journal = root / "data/gds-mail/inbox.sqlite3"

        def operation():
            with sqlite3.connect(journal.as_uri() + "?mode=ro", uri=True) as db:
                row = db.execute(
                    "SELECT state FROM imap_actions WHERE kind='seen' AND uid=2 ORDER BY id DESC LIMIT 1"
                ).fetchone()
                return row[0] if row else None

        wait(lambda: operation() == "pending", "offline opening queued exactly UID2")
        assert not any(seen(i) for i in (1, 2, 3))
        proc.terminate()
        proc.wait(timeout=8)
        proc = app()
        wait(lambda: operation() == "applied" and seen(2), "reconnected explicit read")
        assert not seen(1) and not seen(3)
        open_settings()
        option(ui, "打开正文后标为已读", "延时标记")
        preference("timing", "delayed")
        ui.click("返回")
        open_letter(3)
        key(env, "-k", "F1")
        wait(lambda: named(ui, "键盘快捷键"), "in-window help over reader")
        time.sleep(persisted(root, "layout")["seconds"] + 0.5)
        assert not seen(3), "hidden reader marked a message as read"
        key(env, "-k", "Escape")
        open_letter(3)
        wait(lambda: seen(3), "explicit reopen arms read timer")
        assert not seen(1)
        print(
            "PASS native Settings navigation, re-open and restart persistence, manual read flags, offline replay for UID2 alone, and help blocks the reader timer."
        )


def main(script=__file__, exercise=session):
    binary = Path(sys.argv[1]).resolve()
    if len(sys.argv) == 4 and sys.argv[2] == "--private":
        exercise(Path(sys.argv[3]), binary)
        return
    with tempfile.TemporaryDirectory(prefix="gds-mail-workspace-") as temp:
        root = Path(temp)
        env = dict(os.environ)
        for name in (
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "SWAYSOCK",
            "DBUS_SESSION_BUS_ADDRESS",
            "AT_SPI_BUS_ADDRESS",
        ):
            env.pop(name, None)
        for name, folder in (
            ("HOME", "home"),
            ("XDG_RUNTIME_DIR", "runtime"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
        ):
            (root / folder).mkdir(mode=0o700)
            env[name] = str(root / folder)
        env.update(
            WLR_BACKENDS="headless",
            WLR_HEADLESS_OUTPUTS="1",
            WLR_RENDERER="pixman",
            WLR_LIBINPUT_NO_DEVICES="1",
            XDG_CURRENT_DESKTOP="sway",
            LANG="zh_CN.UTF-8",
            LC_ALL="zh_CN.UTF-8",
            LANGUAGE="zh_CN",
            NO_AT_BRIDGE="1",
            DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={root}/no-system-bus",
            PYTHONDONTWRITEBYTECODE="1",
        )
        bus = root / "bus.conf"
        bus.write_text(
            f"<busconfig><type>session</type><listen>unix:tmpdir={root}/runtime</listen>"
            '<auth>EXTERNAL</auth><policy context="default"><allow own="*"/>'
            '<allow send_destination="*"/><allow receive_sender="*"/></policy></busconfig>'
        )
        subprocess.run(
            [
                "dbus-run-session",
                "--config-file=" + str(bus),
                "--",
                sys.executable,
                "-B",
                script,
                str(binary),
                "--private",
                str(root),
            ],
            env=env,
            check=True,
        )


if __name__ == "__main__":
    main()
