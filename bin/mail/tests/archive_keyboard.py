"""Verify the exact focused archive row and body passage over a private AT-SPI bus."""

import contextlib
from email.message import EmailMessage
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from desktop_open import wait, windows
from workspace_settings import main as private_desktop


def focused():
    sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/e2e"))
    from guest import application, atspi, walk

    spi = atspi()
    app = application(int(sys.argv[2]))
    for n in walk(app):
        if n.get_state_set().contains(spi.StateType.FOCUSED):
            print(n.get_name() or n.get_role_name())
            return


def session(root, binary):
    runtime = root / "runtime"
    env = dict(
        os.environ,
        LANG="C.UTF-8",
        LC_ALL="C.UTF-8",
        LANGUAGE="en",
        GSETTINGS_BACKEND="memory",
        XDG_SESSION_TYPE="wayland",
    )
    env.pop("NO_AT_BRIDGE", None)
    assert (
        env["XDG_RUNTIME_DIR"] == str(runtime)
        and str(runtime) in env["DBUS_SESSION_BUS_ADDRESS"]
    )
    env["GI_TYPELIB_PATH"] = os.pathsep.join(
        filter(None, [env["GDS_MAIL_ATSPI_TYPELIB"], env.get("GI_TYPELIB_PATH")])
    )
    # A configured but offline inbox exposes the normal sidebar without any network connection.
    env.update(
        GDS_MAIL_IMAP_HOST="127.0.0.1",
        GDS_MAIL_IMAP_PORT="51143",
        GDS_MAIL_IMAP_USER="archive@example.test",
        GDS_MAIL_IMAP_SECURITY="plain-local",
    )
    helper = (
        Path(__file__).resolve().parents[3]
        / "target/servo-view/debug/gds-mail-servo-view"
    )
    if helper.is_file():
        env["GDS_MAIL_SERVO_VIEW"] = str(helper)
    evidence = Path(env.get("GDS_MAIL_TEST_ARTIFACT_DIR", root))
    evidence.mkdir(parents=True, exist_ok=True)

    def stash(name):
        subprocess.run(
            ["grim", evidence / (name + ".png")], env=env, timeout=5, check=True
        )

    with contextlib.ExitStack() as stack:
        log = stack.enter_context((evidence / "desktop.log").open("w"))
        observed = stack.enter_context((evidence / "focus.log").open("w"))

        def start(args):
            p = subprocess.Popen(args, env=env, stdout=log, stderr=log)

            def stop():
                if p.poll() is None:
                    p.terminate()
                try:
                    p.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()

            stack.callback(stop)
            return p

        conf = root / "sway.conf"
        conf.write_text("output * mode 1100x740\ndefault_border none\n")
        start(["sway", "-c", conf])
        env["WAYLAND_DISPLAY"] = wait(
            lambda: next(
                (x.name for x in runtime.glob("wayland-*") if x.is_socket()), None
            ),
            "private display",
        )
        env["SWAYSOCK"] = str(
            wait(
                lambda: next(runtime.glob("sway-ipc*.sock"), None), "private compositor"
            )
        )
        start(["wtype", "-s", "3600000"])
        start(
            [
                env["GDS_MAIL_ATSPI_LAUNCHER"],
                "--launch-immediately",
                "--a11y=1",
                "--screen-reader=1",
            ]
        )

        def address():
            r = subprocess.run(
                [
                    "gdbus",
                    "call",
                    "--session",
                    "--dest",
                    "org.a11y.Bus",
                    "--object-path",
                    "/org/a11y/bus",
                    "--method",
                    "org.a11y.Bus.GetAddress",
                ],
                env=env,
                text=True,
                capture_output=True,
            )
            return (
                r.stdout.split("'")[1]
                if r.returncode == 0 and "'" in r.stdout
                else None
            )

        env["AT_SPI_BUS_ADDRESS"] = wait(address, "private AT-SPI")
        start([Path(env["GDS_MAIL_ATSPI_LAUNCHER"]).with_name("at-spi2-registryd")])

        def archive(*args):
            return json.loads(
                subprocess.check_output([binary, "archive", *args], env=env, text=True)
            )

        folder = archive("create", "Stored letters")["id"]
        subjects = ["Other archive row", "Two archive paragraphs"]
        for i in (1, 0):
            name = subjects[i]
            m = EmailMessage()
            m["From"] = "Archive Sender <sender@example.test>"
            m["Subject"] = name
            m["Message-ID"] = f"<stored-{i}@local.test>"
            m.set_content(
                "Archived first passage.\n\nArchived second passage."
                if i
                else "Another local letter."
            )
            path = root / f"{i}.eml"
            path.write_bytes(m.as_bytes())
            archive("import", folder, path)
        assert archive("list", folder)[1]["subject"] == subjects[1]
        app = start([binary, "--offline", "--new-instance"])
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), "mail window")

        def focus():
            r = subprocess.run(
                [
                    env["GDS_MAIL_ACCESSIBILITY_PYTHON"],
                    "-B",
                    __file__,
                    "--focused",
                    str(app.pid),
                ],
                env=env,
                text=True,
                capture_output=True,
                timeout=8,
            )
            return r.stdout.strip()

        def key(*args):
            subprocess.run(["wtype", *args], env=env, check=True, timeout=5)
            time.sleep(0.12)

        def at(name):
            try:
                wait(
                    lambda: focus() == name,
                    "expected focused " + name + "; found " + focus(),
                )
            except AssertionError:
                stash("unexpected-focus")
                raise
            print(name, file=observed, flush=True)

        def tab_to(name):
            for _ in range(65):
                value = focus()
                print("Tab · " + value, file=observed, flush=True)
                if value == name:
                    return
                key("-k", "Tab")
            stash("lost-tab")
            raise AssertionError("Could not reach " + name)

        tab_to("Local folders")
        key("-k", "Return")
        tab_to(subjects[1])
        key("-k", "Return")
        at("Message reader")
        key("-k", "F7")
        at("Archived first passage.")
        key("-k", "Down")
        at("Archived second passage.")
        stash("passages")
        key("-k", "F6")
        at(subjects[1])
        stash("row-after-F6")
        key("-k", "space")
        at("Message reader")
        key("-k", "F7")
        at("Archived first passage.")
        key("-M", "ctrl", "-k", "f", "-m", "ctrl")
        at("Find in message")
        key("-k", "F7")
        at("Find in message")
        key("-k", "F6")
        at("Find in message")
        key("--", "Archived")
        key("-k", "Escape")
        key("-k", "F7")
        at("Archived first passage.")
        key("-k", "Escape")
        at(subjects[1])
        stash("row-after-Escape")
        print(
            "Native Enter/Space open a local EML, F7 and Down focus both paragraphs, F6 and Escape restore the originating archive row; Escape inside find first closes the input."
        )


if __name__ == "__main__" and sys.argv[1:2] == ["--focused"]:
    focused()
elif __name__ == "__main__":
    private_desktop(__file__, session)
