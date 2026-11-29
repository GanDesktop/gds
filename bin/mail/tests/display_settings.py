"""Switch the live mail UI region and theme over a saved draft; independently inspect SMTP/IMAP."""

import contextlib
from email import message_from_bytes, policy
from email.message import EmailMessage
import hashlib
import imaplib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import time
from urllib.parse import quote, urlencode

from desktop_open import drafts, local_server, wait, windows
from workspace_settings import main as private_desktop


def session(root, binary):
    env = dict(os.environ, TZ="UTC")
    (root / "sway.conf").write_text("output * mode 1100x740\ndefault_border none\n")
    processes = []

    def start(args, environment=env, **kwargs):
        proc = subprocess.Popen(args, env=environment, **kwargs)
        processes.append(proc)
        return proc

    with (root / "display.log").open("w") as log:
        try:
            start(["sway", "-c", root / "sway.conf"], stdout=log, stderr=log)
            runtime = Path(env["XDG_RUNTIME_DIR"])
            assert runtime == root / "runtime"
            env["WAYLAND_DISPLAY"] = wait(
                lambda: next((p.name for p in runtime.glob("wayland-*") if p.is_socket()), None),
                "private Wayland",
            )
            env["SWAYSOCK"] = str(
                wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "private compositor")
            )
            pointer = start([env["GDS_MAIL_TEST_POINTER"]], stdin=subprocess.PIPE, text=True)
            start(["wtype", "-s", "3600000"])

            def click(x, y):
                # A native press and release must reach distinct compositor/app frames.
                for pressed in (1, 0):
                    pointer.stdin.write(f"{x} {y} {pressed}\n")
                    pointer.stdin.flush()
                    time.sleep(0.14)
                time.sleep(0.65)

            def open_layer(x, y, region):
                # Wait for the next native menu/dialog to paint before interacting with its rows.
                # The sampled rectangle is inside the new surface, away from the pointer and tooltip.
                def pixels():
                    return subprocess.check_output(["grim","-g",region,"-t","ppm","-"],env=env,timeout=4)
                previous = pixels()
                click(x,y)
                wait(lambda: pixels() != previous, f"visible settings surface at {region}")

            def capture(name):
                if folder := env.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
                    path = Path(folder)
                    path.mkdir(parents=True, exist_ok=True)
                    subprocess.run(["grim", path / f"{name}.png"], env=env, check=True)

            def type_text(value):
                subprocess.run(["wtype", "--", value], env=env, check=True)

            with local_server(False) as (config, ports, _):
                config.update({k: env[k] for k in ("WAYLAND_DISPLAY", "SWAYSOCK", "XDG_DATA_HOME", "TZ")})
                helper = (
                    Path(__file__).resolve().parents[3] / "target/servo-view/debug/gds-mail-servo-view"
                )
                if helper.is_file():
                    config.setdefault("GDS_MAIL_SERVO_VIEW", str(helper))

                def connect():
                    peer = imaplib.IMAP4("127.0.0.1", ports["imap"])
                    peer.login(config["GDS_MAIL_IMAP_USER"], config["GDS_MAIL_IMAP_PASSWORD"])
                    return peer

                with connect() as peer:
                    for hour in (5, 6):
                        m = EmailMessage(policy=policy.SMTP)
                        m["Subject"] = f"河岸观测站现场记录：冬令时切换后的交接说明 {hour}"
                        m["From"], m["To"] = "river@example.test", "reader@localhost"
                        m["Date"] = f"Sun, 1 Nov 2026 {hour:02d}:30:00 +0000"
                        m.set_content("两次凌晨一点半。")
                        assert peer.append("INBOX", None, None, m.as_bytes())[0] == "OK"

                def inbox():
                    with connect() as peer:
                        peer.select("INBOX", readonly=True)
                        return {
                            uid: peer.uid("fetch", uid, "(BODY.PEEK[])")[1][0][1]
                            for uid in peer.uid("search", None, "ALL")[1][0].split()
                        }

                original = {uid: hashlib.sha256(body).digest() for uid, body in inbox().items()}
                values = {
                    "subject": "Field log",
                    "body": "The original draft survives the language switch.",
                }
                uri = "mailto:reader@localhost?" + urlencode(values, quote_via=quote)
                app = start([binary, uri], environment=config, stdout=log, stderr=log)
                wait(lambda: any(pid == app.pid for _, pid in windows(env)), "GDS Mail editor window")
                wait(lambda: "Field log" in drafts(root / "data"), "autosaved mailbox draft")
                before = drafts(root / "data")["Field log"]
                time.sleep(0.7)
                capture("editor")
                open_layer(28, 23, "182,163 26x12")
                capture("menu")
                open_layer(75, 174, "295,186 32x15")
                capture("settings")
                open_layer(752, 226, "702,323 70x18")
                capture("languages")
                click(735, 331)
                capture("language-chosen")
                wait(lambda: ("GDS Mail", app.pid) in windows(env), "same window retitled in English")
                click(460, 467)
                type_text("America/New_York")
                click(810, 467)
                open_layer(740, 399, "700,459 64x19")
                click(740, 472)
                open_layer(750, 270, "702,331 70x18")
                click(735, 344)

                def prefs():
                    with contextlib.closing(
                        sqlite3.connect(root / "data/gds-mail/workspace.sqlite3")
                    ) as db:
                        row = db.execute(
                            "SELECT value FROM workspace_preferences WHERE kind='display'"
                        ).fetchone()
                    return json.loads(row[0]) if row else {}

                capture("light")
                wait(lambda: prefs().get("palette") == "light", "light theme")
                open_layer(750, 270, "702,331 70x18")
                click(735, 377)
                capture("dark")
                wait(lambda: prefs().get("palette") == "dark", "dark theme")
                open_layer(750, 270, "702,331 70x18")
                click(735, 408)
                for size, (x, y) in zip((18, 20, 22, 24), [(488, 313), (508, 310), (529, 309), (551, 307)], strict=True):
                    click(x, y)
                    wait(lambda: prefs().get("font_size") == size, f"live {size} px text")
                capture("large-font")
                saved = prefs()
                assert saved["language"] == "english" and saved["dates"] == "absolute"
                assert saved["palette"] == "contrast" and saved["zone"] == "America/New_York"
                assert drafts(root / "data")["Field log"] == before
                open_layer(807, 556, "278,177 50x16")
                capture("send-editor")
                click(938, 76)
                capture("sent")

                def accepted():
                    for body in inbox().values():
                        msg = message_from_bytes(body, policy=policy.default)
                        if (
                            msg["Subject"] == values["subject"]
                            and values["body"] in msg.get_body().get_content()
                        ):
                            return True
                    return False

                wait(accepted, "delivery of the original draft after language/appearance changes")
                after = inbox()
                assert len(after.keys() - original.keys()) == 1
                wait(lambda: "Field log" not in drafts(root / "data"), "acknowledged draft removed")
                assert all(
                    hashlib.sha256(after[uid]).digest() == digest for uid, digest in original.items()
                )
                app.terminate()
                app.wait(timeout=12)
                second = start([binary], environment=config, stdout=log, stderr=log)
                wait(lambda: ("GDS Mail", second.pid) in windows(env), "persisted language on restart")
                assert prefs() == saved
                print(
                    "PASS same native window and draft, SMTP/IMAP bytes, regional time zone, light/dark/high contrast, 24 px UI and restart."
                )
        finally:
            if folder := env.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
                log.flush()
                Path(folder).mkdir(parents=True, exist_ok=True)
                (Path(folder) / "app.log").write_bytes((root / "display.log").read_bytes())
            for proc in reversed(processes):
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=6)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()


if __name__ == "__main__":
    private_desktop(__file__, session)
