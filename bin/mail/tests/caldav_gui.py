"""Use the production agenda window and verify its writes with an independent CalDAV client."""

import contextlib
import datetime as dt
import os
from pathlib import Path
import secrets
import subprocess
import time

import accounts
from caldav import calendars, cli, seed, series
from desktop_open import local_server, wait, windows
from workspace_settings import main as private_desktop


def session(root, binary):
    env = dict(
        os.environ, LANG="en_US.UTF-8", LC_ALL="en_US.UTF-8", LANGUAGE="en_US", TZ="UTC"
    )
    runtime = root / "runtime"
    assert (
        runtime == Path(env["XDG_RUNTIME_DIR"])
        and str(runtime) in env["DBUS_SESSION_BUS_ADDRESS"]
    )
    (root / "sway.conf").write_text(
        'output * mode 1100x740\ndefault_border none\nfor_window [app_id="io.github.GanDesktop.Mail"] fullscreen enable\n'
    )
    processes = []

    def start(args, environment=env, **kw):
        p = subprocess.Popen(args, env=environment, **kw)
        processes.append(p)
        return p

    def shot(name):
        if target := env.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
            Path(target).mkdir(parents=True, exist_ok=True)
            subprocess.run(
                ["grim", str(Path(target) / (name + ".png"))], env=env, check=True
            )

    server = root / "server"
    server.mkdir()
    with (
        (root / "caldav-app.log").open("w") as log,
        accounts.keyring(secrets.token_hex(12)),
        calendars(server) as (urls, peer, pw, rights),
        local_server(False) as (config, _, _),
    ):
        try:
            seed(urls, peer)
            start(["sway", "-c", root / "sway.conf"], stdout=log, stderr=log)
            env["WAYLAND_DISPLAY"] = wait(
                lambda: next(
                    (p.name for p in runtime.glob("wayland-*") if p.is_socket()), None
                ),
                "private Wayland",
            )
            env["SWAYSOCK"] = str(
                wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "private Sway")
            )
            mako_conf = root / "mako.conf"
            mako_conf.write_text("default-timeout=0\n")
            start(["mako", "--config", mako_conf], stdout=log, stderr=log)
            pointer = start(
                [env["GDS_MAIL_TEST_POINTER"]], stdin=subprocess.PIPE, text=True
            )
            start(["wtype", "-s", "3600000"])

            def click(x, y):
                for state in (1, 0):
                    pointer.stdin.write(f"{x} {y} {state}\n")
                    pointer.stdin.flush()
                    time.sleep(0.13)
                time.sleep(0.5)

            def enter(x, y, value):
                click(x, y)
                subprocess.run(
                    ["wtype", "-M", "ctrl", "-k", "a", "-m", "ctrl", "--", value],
                    env=env,
                    check=True,
                )
                time.sleep(0.2)

            app_env = env | {
                k: v for k, v in config.items() if k.startswith("GDS_MAIL_")
            }
            helper = (
                Path(__file__).resolve().parents[3]
                / "target/servo-view/debug/gds-mail-servo-view"
            )
            if helper.is_file():
                app_env["GDS_MAIL_SERVO_VIEW"] = str(helper)

            def run(*args, **kw):
                return cli(binary, app_env, *args, **kw)

            one = run(
                "add",
                "--name",
                "Personal",
                "--url",
                urls[0],
                "--login",
                "lin",
                stdin=pw,
            )["id"]
            start([binary, "--new-instance"], app_env, stdout=log, stderr=log)
            wait(lambda: windows(env), "mailbox did not open")
            time.sleep(1)
            shot("01-mailbox")
            click(89, 337)
            wait(
                lambda: any("calendar" in t.lower() for t, _ in windows(env)),
                "local agenda did not open",
            )
            shot("02-agenda")
            click(895, 24)
            wait(
                lambda: any("server calendars" == t.lower() for t, _ in windows(env)),
                "CalDAV window did not open",
            )
            time.sleep(0.5)
            shot("03-calendars")
            click(75, 110)
            shot("04-events")
            click(82, 248)
            shot("05-occurrence")
            original = run("events", one)["snapshot"]["rows"]
            new_time = (
                dt.datetime.fromisoformat(original[0]["start"]) + dt.timedelta(hours=1)
            ).isoformat()
            enter(150, 155, new_time)
            click(114, 190)
            wait(
                lambda: b"RECURRENCE-ID" in peer("GET", urls[0] + "weekly.ics")[0],
                "GUI did not save a single occurrence",
            )
            wait(
                lambda: run("events", one)["snapshot"]["rows"][0]["start"] == new_time,
                "calendar cache did not update",
            )
            time.sleep(0.5)
            shot("06-updated")
            assert [e["start"] for e in run("events", one)["snapshot"]["rows"][1:]] == [
                e["start"] for e in original[1:]
            ]
            click(90, 249)
            enter(150, 247, "25")
            click(104, 282)
            wait(
                lambda: b"TRIGGER:-PT25M" in peer("GET", urls[0] + "weekly.ics")[0],
                "GUI reminder did not sync",
            )
            time.sleep(0.6)
            click(90, 249)
            click(90, 316)
            shot("07-confirm")
            click(90, 155)
            wait(
                lambda: b"STATUS:CANCELLED" in peer("GET", urls[0] + "weekly.ics")[0],
                "GUI cancellation did not sync",
            )
            wait(
                lambda: len(run("events", one)["snapshot"]["rows"]) == 2,
                "canceled event remained cached",
            )
            rights("r")
            click(119, 131)
            wait(
                lambda: run("events", one)["snapshot"]["writable"] is False,
                "GUI refresh did not observe lost write access",
            )
            time.sleep(0.5)
            shot("08-read-only")
            rights()
            click(45, 131)
            click(97, 78)
            shot("09-add-form")
            enter(160, 99, "Studio")
            enter(160, 154, urls[1])
            enter(160, 214, "lin")
            enter(160, 274, pw)
            click(68, 315)
            wait(
                lambda: len(run("list")) == 2, "GUI did not connect the second calendar"
            )
            time.sleep(0.5)
            shot("10-second-calendar")
            # A due event on this newly connected calendar must generate a native
            # desktop notification without placing its title or collection on D-Bus.
            marker = "Private calendar meeting"
            peer(
                "PUT",
                urls[1] + "due.ics",
                series(
                    marker, "due-now", dt.datetime.now(dt.UTC) + dt.timedelta(minutes=3)
                ),
                headers={"Content-Type": "text/calendar"},
            )
            click(119, 131)

            def desktop_notice():
                payload = subprocess.check_output(
                    ["makoctl", "list", "-j"],
                    env=env,
                    text=True,
                    stderr=subprocess.DEVNULL,
                )
                assert marker not in payload and "Studio" not in payload
                return "Calendar reminder" in payload

            deadline = time.monotonic() + 65
            while not desktop_notice() and time.monotonic() < deadline:
                time.sleep(0.4)
            assert desktop_notice(), (
                "Private Mako did not receive the calendar reminder"
            )
            shot("11-reminder")
            print(
                "Private calendar window rescheduled one occurrence; independent CalDAV peer retained the series and neighbouring events."
            )
        finally:
            for p in reversed(processes):
                if p.poll() is None:
                    p.terminate()
                with contextlib.suppress(subprocess.TimeoutExpired):
                    p.wait(timeout=5)
            if directory := env.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
                Path(directory, "application.log").write_text(
                    (root / "caldav-app.log").read_text()
                )


if __name__ == "__main__":
    private_desktop(script=__file__, exercise=session)
