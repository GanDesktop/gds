"""Switch the live mail UI region and theme over a saved draft; independently inspect SMTP/IMAP."""

from email import message_from_bytes, policy
from email.message import EmailMessage
import hashlib
import imaplib
import subprocess
import time
from urllib.parse import quote, urlencode

from desktop_open import drafts, local_server, wait, windows
from workspace_settings import main as private_desktop


def session(root, binary):
    from private_controls import private_controls
    from settings_controls import (
        app_environment,
        key,
        named,
        activate,
        option,
        persisted,
        shot,
    )

    with private_controls(root, "display-window.log", language="zh_CN") as (
        env,
        stack,
        launch,
        ui,
        evidence,
        log,
    ):
        env["TZ"] = "UTC"
        server, ports, _ = stack.enter_context(local_server(False))
        config = app_environment(env, server)

        def connect():
            peer = imaplib.IMAP4("127.0.0.1", ports["imap"])
            peer.login(server["GDS_MAIL_IMAP_USER"], server["GDS_MAIL_IMAP_PASSWORD"])
            return peer

        def inbox():
            with connect() as peer:
                peer.select("INBOX", readonly=True)
                return {
                    uid: peer.uid("fetch", uid, "(BODY.PEEK[])")[1][0][1]
                    for uid in peer.uid("search", None, "ALL")[1][0].split()
                }

        with connect() as peer:
            for hour in (5, 6):
                m = EmailMessage(policy=policy.SMTP)
                m["Subject"] = f"河岸观测站现场记录：冬令时切换后的交接说明 {hour}"
                m["From"], m["To"] = "river@example.test", "reader@localhost"
                m["Date"] = f"Sun, 1 Nov 2026 {hour:02d}:30:00 +0000"
                m.set_content("两次凌晨一点半。")
                assert peer.append("INBOX", None, None, m.as_bytes())[0] == "OK"
        original = {uid: hashlib.sha256(raw).digest() for uid, raw in inbox().items()}
        values = {
            "subject": "Field log",
            "body": "The original draft survives the language switch.",
        }
        uri = "mailto:reader@localhost?" + urlencode(values, quote_via=quote)

        def resize(width, height):
            subprocess.run(
                [
                    "swaymsg",
                    f"output HEADLESS-1 mode --custom {width}x{height}",
                ],
                env=env,
                check=True,
                stdout=subprocess.DEVNULL,
            )
            ui.size = (width, height)
            time.sleep(0.45)

        app = launch([binary, uri], config)
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), "native editor")
        before = wait(lambda: drafts(root / "data").get("Field log"), "saved draft")
        key(env, "-M", "ctrl", "-k", "comma", "-m", "ctrl")
        wait(lambda: named(ui, "界面语言"), "native appearance preferences")
        shot(env, evidence, "settings-appearance-zh")
        ui.click("界面语言", rightmost=True)
        wait(lambda: named(ui, "English"), "open language menu")
        key(env, "-k", "Escape")
        wait(
            lambda: named(ui, "界面语言") and not named(ui, "English"),
            "one Escape closes the language menu and keeps the settings page",
        )
        resize(560, 740)
        key(env, "-M", "ctrl", "-k", "Tab", "-m", "ctrl")
        wait(lambda: named(ui, "阅读布局"), "narrow settings category navigation")
        shot(env, evidence, "settings-narrow-zh")
        key(env, "-M", "ctrl", "-M", "shift", "-k", "Tab", "-m", "shift", "-m", "ctrl")
        wait(lambda: named(ui, "界面语言"), "return to Appearance on a narrow window")
        resize(1280, 900)
        key(env, "-k", "F1")
        wait(lambda: named(ui, "键盘快捷键"), "shortcut reference from settings")
        key(env, "-k", "Escape")
        wait(
            lambda: named(ui, "界面语言"), "Help returns to the same settings category"
        )
        key(env, "-k", "Escape")
        ui.click("邮件菜单")
        ui.click("帮助")
        wait(lambda: named(ui, "服务商登录与设置"), "native Help categories")
        activate(ui, "服务商登录与设置")
        ui.click("Gmail")
        wait(lambda: named(ui, "Gmail 客户端设置"), "Gmail guide sources")
        shot(env, evidence, "help-gmail-zh")

        resize(560, 740)
        wait(
            lambda: named(ui, "Gmail 客户端设置") and named(ui, "帮助分类"),
            "narrow Gmail article retains its sources",
        )
        option(ui, "帮助分类", "按症状排查")
        wait(lambda: named(ui, "TLS 或证书错误"), "narrow help topic choices")
        ui.click("TLS 或证书错误")
        shot(env, evidence, "help-narrow-zh")
        resize(1280, 900)
        ui.click("返回")
        ui.click("邮件菜单")
        activate(ui, "隐私与诊断")
        ui.click("连接故障帮助")
        wait(
            lambda: named(ui, "密码或授权码被拒"),
            "diagnostics opens its matching Help article",
        )
        shot(env, evidence, "help-troubleshooting-zh")
        ui.click("返回")
        assert drafts(root / "data").get("Field log") == before
        ui.click("邮件菜单")
        ui.click("设置")
        option(ui, "界面语言", "English")
        wait(
            lambda: ("GDS Mail", app.pid) in windows(env),
            "unchanged window retitled in English",
        )
        ui.click("Display time zone", field=True, rightmost=True)
        key(env, "--", "America/New_York")
        key(env, "-k", "Return")

        def pref(key, value):
            wait(lambda: persisted(root, "display").get(key) == value, f"{key}={value}")

        pref("zone", "America/New_York")
        option(ui, "Date", "Calendar date")
        pref("dates", "absolute")
        for label, stored in [
            ("Light", "light"),
            ("Dark", "dark"),
            ("High contrast", "contrast"),
        ]:
            option(ui, "Theme", label)
            pref("palette", stored)
        for size in (18, 20, 22, 24):
            ui.click("Increase · Interface text size")
            pref("font_size", size)
        saved = persisted(root, "display")
        assert (
            saved["language"] == "english"
            and drafts(root / "data").get("Field log") == before
        )
        shot(env, evidence, "settings-contrast")
        key(env, "-k", "Escape")
        if named(ui, "Interface language"):
            # A visible stepper tooltip is the uppermost native dismissible layer.
            key(env, "-k", "Escape")
        wait(lambda: named(ui, "Send now"), "Escape restores the original editor")
        ui.click("Send now")

        def accepted():
            for raw in inbox().values():
                msg = message_from_bytes(raw, policy=policy.default)
                if (
                    msg["Subject"] == values["subject"]
                    and values["body"] in msg.get_body().get_content()
                ):
                    return True
            return False

        wait(accepted, "delivery of original draft after navigating help and settings")
        after = inbox()
        assert len(after.keys() - original.keys()) == 1
        assert all(
            hashlib.sha256(after[uid]).digest() == digest
            for uid, digest in original.items()
        )
        wait(
            lambda: "Field log" not in drafts(root / "data"), "submitted draft removed"
        )
        app.terminate()
        app.wait(timeout=10)
        reopened = launch([binary], config)
        wait(
            lambda: ("GDS Mail", reopened.pid) in windows(env),
            "persisted language on restart",
        )
        assert persisted(root, "display") == saved
        print(
            "PASS in-window Settings and Help, Chinese wide and narrow help, shortcut return to appearance, unchanged draft and SMTP/IMAP delivery, time zone, three palettes, 24 px and restart."
        )


if __name__ == "__main__":
    private_desktop(__file__, session)
