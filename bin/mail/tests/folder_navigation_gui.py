"""Navigate server mailbox hierarchies in expanded and compact native sidebars."""
import imaplib
import re
import subprocess
import time
from email.message import EmailMessage
from email.policy import SMTP

from desktop_open import local_server, wait, windows
from private_controls import private_controls
from settings_controls import activate, app_environment, has, named, shot
from workspace_settings import main


def session(root, binary):
    with private_controls(root, "folder-navigation.log", size=(1180, 780)) as fixture:
        env, stack, launch, ui, evidence, log = fixture
        server, ports, _ = stack.enter_context(local_server(False))
        cfg = app_environment(env, server)
        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as peer:
            peer.login(cfg["GDS_MAIL_IMAP_USER"], cfg["GDS_MAIL_IMAP_PASSWORD"])
            status, folders = peer.list()
            assert status == "OK"
            delimiter = re.search(rb'\) "(.)" ', folders[0]).group(1).decode()
            child = f"Projects{delimiter}Receipts"
            for path in ("Projects", child):
                assert peer.create(path)[0] == "OK"
            msg = EmailMessage()
            msg["Subject"] = "Navigation test letter"
            msg["From"], msg["To"] = "desk@localhost", "reader@localhost"
            msg.set_content("This message belongs to the nested folder.")
            assert peer.append(child, None, None, msg.as_bytes(policy=SMTP))[0] == "OK"
        subprocess.run([binary, "folders"], env=cfg, stdout=log, check=True)
        proc = launch([binary], cfg)
        wait(lambda: any(pid == proc.pid for _, pid in windows(env)), "mail window")
        def folder_visible():
            # The selected mailbox also appears in the heading and sorting controls.
            nodes = ui.widgets()
            candidates = {tuple(node) for _, label, node in nodes if label == child}
            pending = [node for _, label, node in nodes if label == "Mailboxes"]
            while pending:
                node = pending.pop()
                if tuple(node) in candidates:
                    return True
                pending.extend(ui.call(node, "org.a11y.atspi.Accessible", "GetChildren") or [])
            return False

        def capture(name):
            ui.pointer.stdin.write("650 460 0\n")
            ui.pointer.stdin.flush()
            time.sleep(0.25)
            shot(env, evidence, name)

        wait(lambda: folder_visible() and named(ui, "Collapse Projects"), "nested mailbox")
        # The native frame animates from its initial width after the compositor configures it.
        time.sleep(0.65)
        ui.click("Collapse Projects")
        wait(lambda: not folder_visible() and named(ui, "Expand Projects"), "hide descendants")
        ui.click("Expand Projects")
        ui.click(child)
        wait(lambda: has(ui, "Navigation test letter"), "select the full server mailbox path")
        capture("mailbox-expanded")

        ui.click("Mail menu")
        activate(ui, "Settings")
        wait(lambda: named(ui, "Back"), "window navigated to settings")
        ui.click("Back")
        wait(lambda: folder_visible() and has(ui, "Navigation test letter"), "restore mailbox")
        ui.click("Collapse Projects")
        subprocess.run(["swaymsg", "output", "*", "mode", "660x780"], env=env, check=True, stdout=log)
        ui.size = (660, 780)
        wait(lambda: folder_visible(), "selectable children reachable on the collapsed rail")
        time.sleep(0.45)
        ui.click(child)
        capture("mailbox-compact")
        subprocess.run(["swaymsg", "output", "*", "mode", "1180x780"], env=env, check=True, stdout=log)
        ui.size = (1180, 780)
        wait(lambda: named(ui, "Expand Projects") and not folder_visible(), "restore expanded tree state")
        print("PASS nested server folders, full-path selection, window history and the compact sidebar.")


if __name__ == "__main__":
    main(__file__, session)
