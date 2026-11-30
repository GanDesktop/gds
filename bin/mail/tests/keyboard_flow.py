"""Wayland regression for list focus, editor shortcuts and consecutive IMAP operations."""
import contextlib
import hashlib
import imaplib
import subprocess
import time
from email import message_from_bytes, policy
from email.message import EmailMessage
from pathlib import Path

from desktop_open import drafts, run, wait, windows
from local_demo import local_server
from receipts import received


def exercise(binary, desktop, pointer):
    def screenshot(name):
        if destination := desktop.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
            run("grim", str(Path(destination) / (name + ".png")), env=desktop)

    def workspace_image(crop="270,180 580x270"):
        # Compare consistent content without the status footer or desktop clock.
        png = subprocess.check_output(["grim", "-g", crop, "-"], env=desktop, timeout=5)
        return hashlib.sha256(png).digest()

    def move_pointer(x, y):
        pointer.stdin.write(f"{x} {y} 0\n")
        pointer.stdin.flush()

    def key(*chord):
        run("wtype", *chord, env=desktop)
        # Let the compositor paint and move focus before delivering the next physical key.
        time.sleep(.2)

    with local_server(False, extra_users=("lin",)) as (account, ports, _):
        env = dict(desktop, **{k: v for k, v in account.items() if k.startswith("GDS_MAIL_")})
        if libs := desktop.get("GDS_MAIL_TEST_APP_LIBS"):
            env["LD_LIBRARY_PATH"] = libs
        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as peer:
            peer.login(env["GDS_MAIL_IMAP_USER"], env["GDS_MAIL_PASSWORD"])
            for folder in ("Archive", "Trash"):
                assert peer.create(folder)[0] == "OK"
            for subject in ("First", "Middle", "Last"):
                mail = EmailMessage()
                mail["Subject"], mail["From"], mail["To"] = subject, "lin@localhost", "reader@localhost"
                mail.set_content("Meet at the bridge.")
                assert peer.append("INBOX", None, None, mail.as_bytes(policy=policy.SMTP))[0] == "OK"

            def subjects(folder):
                assert peer.select(folder, readonly=True)[0] == "OK"
                items = []
                for uid in peer.uid("SEARCH", None, "ALL")[1][0].split():
                    parts = peer.uid("FETCH", uid, "BODY.PEEK[HEADER.FIELDS (SUBJECT)]")[1]
                    raw = next(x[1] for x in parts if isinstance(x, tuple))
                    items.append(str(message_from_bytes(raw, policy=policy.default)["Subject"]))
                return items

            for args in (["folders"], ["actions", "map", "archive", "Archive"],
                         ["actions", "map", "trash", "Trash"], ["headers"]):
                run(binary, *args, env=env)
            # Keep a virtual keyboard present as short-lived wtype clients come and go.
            with contextlib.ExitStack() as stack:
                def start(args, child_env):
                    proc = subprocess.Popen(args, env=child_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                    def stop():
                        if proc.poll() is None:
                            proc.terminate()
                            proc.wait(timeout=8)
                    stack.callback(stop)
                    return proc
                start(["wtype", "-s", "3600000"], desktop)
                move_pointer(1040, 680)
                app = start([binary], env)
                wait(lambda: any(pid == app.pid for _, pid in windows(desktop)), "no mail window")
                time.sleep(.7)
                key("-k", "F6")
                key("-k", "Down")
                key("-k", "Return")
                key("-k", "Escape")
                key("-k", "Return")
                key("-M", "ctrl", "-k", "r", "-m", "ctrl")
                data = Path(env["XDG_DATA_HOME"])
                title = "Re: Middle"
                wait(lambda: title in drafts(data), "did not return to the same message")
                key("xReply")
                key("-k", "Home")
                key("-k", "Delete")
                wait(lambda: drafts(data).get(title, {}).get("body", "").startswith("Reply"),
                     "Delete should edit the draft")
                saved = drafts(data)[title]
                editor = workspace_image()
                key("-k", "F1")
                wait(lambda: workspace_image() != editor, "F1 from the focused draft body did not show help")
                screenshot("help-from-composer")
                # A tooltip over the sidebar takes precedence over the page's Back shortcut.
                # Check both dismissals and the restored draft independently.
                tooltip_crop = "15,56 175x29"
                without_tooltip = workspace_image(tooltip_crop)
                key("HiddenEditorProbe")
                key("-k", "Tab")
                move_pointer(95, 114)
                wait(lambda: workspace_image(tooltip_crop) != without_tooltip, "help sidebar tooltip did not appear")
                screenshot("help-with-tooltip")
                key("-k", "Escape")
                wait(lambda: workspace_image(tooltip_crop) == without_tooltip, "Escape did not dismiss the tooltip")
                move_pointer(1040, 680)
                key("-k", "Escape")
                screenshot("composer-after-help")
                assert drafts(data).get(title) == saved, "Typing in Help changed the hidden draft"
                key("-M", "ctrl", "-k", "Return", "-m", "ctrl")
                screenshot("send-from-restored-editor")
                raw = wait(lambda: received(env, "lin@localhost"), "the keyboard reply was not delivered")
                mail = message_from_bytes(raw[0], policy=policy.default)
                assert len(raw) == 1 and mail["Subject"] == title
                body = mail.get_body(preferencelist=("plain",)).get_content()
                assert body.startswith("Reply") and "HiddenEditorProbe" not in body
                assert body.replace("\r\n", "\n").rstrip("\n") == saved["body"].replace("\r\n", "\n").rstrip("\n")
                assert not subjects("Trash")
                screenshot("after-send")
                key("-k", "F6")
                screenshot("after-F6")
                inbox = workspace_image()
                key("-k", "F1")
                wait(lambda: workspace_image() != inbox, "shortcut help did not appear")
                screenshot("shortcut-reference")
                key("-k", "Delete")
                key("-k", "Escape")
                wait(lambda: workspace_image() == inbox, "shortcut help did not return focus to the list")
                assert not subjects("Trash")
                key("-k", "F6")
                screenshot("before-archive")
                key("-k", "a")
                time.sleep(.5)
                screenshot("after-archive")
                wait(lambda: subjects("Archive") == ["Middle"], "Archive moved the wrong row")
                # Last, Middle, First in arrival-descending order. After Middle disappears,
                # First occupies its old row. A second key must operate on that row.
                time.sleep(.35)
                key("-k", "Delete")
                wait(lambda: subjects("Trash") == ["First"], "focus drifted after Archive")
                assert subjects("INBOX") == ["Last"]
                print("PASS: Esc restores the opened row, editor Delete edits text, F1 isolates the focused draft, Ctrl+Enter delivers once, "
                      "Delete in Help leaves the inbox untouched, and sequential Archive/Delete move the expected IMAP UIDs.")
