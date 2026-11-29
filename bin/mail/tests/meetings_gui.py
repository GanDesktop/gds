"""Drive the invitation card and agenda through the real pointer on a private Wayland seat."""

import contextlib
import subprocess
import time
from pathlib import Path

from desktop_open import wait, windows
from meetings import READER, cli, deliver, invitation, local_server, replies


def exercise(binary, desktop, pointer):
    runtime = desktop["XDG_RUNTIME_DIR"]
    assert runtime in desktop["DBUS_SESSION_BUS_ADDRESS"] and desktop[
        "SWAYSOCK"
    ].startswith(runtime + "/")

    def click(x, y):
        for state in (1, 0):
            pointer.stdin.write(f"{x} {y} {state}\n")
        pointer.stdin.flush()
        time.sleep(0.4)

    def shot(name):
        if target := desktop.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
            subprocess.run(
                ["grim", str(Path(target) / (name + ".png"))], env=desktop, check=True
            )

    with local_server(False, extra_users=("lead",)) as (account, _, _):
        app_env = desktop | {
            k: v for k, v in account.items() if k.startswith("GDS_MAIL_")
        }
        app_env.update(GDS_MAIL_SENT_MODE="server", TZ="Europe/Berlin")
        if libs := desktop.get("GDS_MAIL_TEST_APP_LIBS"):
            app_env["LD_LIBRARY_PATH"] = libs
        deliver(app_env, invitation("Quarterly planning", recipients=(READER,)))
        cli(binary, app_env, "headers")
        with (
            subprocess.Popen(["wtype", "-s", "120000"], env=desktop) as keyboard,
            subprocess.Popen(
                [binary, "--new-instance"], env=app_env, stdout=subprocess.DEVNULL
            ) as app,
        ):
            try:
                wait(lambda: windows(desktop), "no meeting test window")
                time.sleep(0.8)
                shot("inbox")
                click(485, 154)
                time.sleep(0.8)
                shot("invitation")
                assert replies(app_env) == []
                click(278, 427)
                subprocess.run(
                    ["wtype", "-M", "ctrl", "-k", "a", "-m", "ctrl", "Studio"],
                    env=desktop,
                    check=True,
                )
                click(275, 458)
                wait(
                    lambda: len(replies(app_env)) == 1,
                    "RSVP button did not deliver a reply",
                )
                wait(
                    lambda: (
                        cli(binary, app_env, "meetings", "list")[0]["delivery"]
                        == "accepted"
                    ),
                    "SMTP did not acknowledge the reply",
                )
                time.sleep(0.6)
                shot("accepted")
                click(93, 337)
                wait(
                    lambda: any(
                        title == "Local calendar" for title, _ in windows(desktop)
                    ),
                    "local calendar window did not open",
                )
                time.sleep(0.4)
                shot("agenda")
                rows = cli(binary, app_env, "meetings", "list")
                assert (
                    len(rows) == 1
                    and rows[0]["response"] == "accepted"
                    and rows[0]["target"] == "Studio"
                )
                assert (
                    "ATTENDEE;PARTSTAT=ACCEPTED:mailto:" + READER
                    in replies(app_env)[0][2]
                )
                click(1050, 24)
                wait(
                    lambda: len(windows(desktop)) == 1,
                    "closing the agenda should restore the reader",
                )
                click(357, 426)
                wait(
                    lambda: len(replies(app_env)) == 2,
                    "changing participation did not reach the organizer",
                )
                assert (
                    "ATTENDEE;PARTSTAT=TENTATIVE:mailto:" + READER
                    in replies(app_env)[-1][2]
                )
                print(
                    "Private GUI selected the Studio calendar, accepted, opened/closed the agenda and sent an updated tentative response."
                )
            finally:
                app.terminate()
                keyboard.terminate()
