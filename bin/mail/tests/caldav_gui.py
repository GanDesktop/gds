"""Use the production agenda window and verify its writes with an independent CalDAV client."""

import datetime as dt
import secrets
import subprocess
import time

import accounts
from caldav import calendars, cli, seed, series
from desktop_open import local_server, wait, windows
from private_controls import private_controls
from workspace_settings import main as private_desktop


def session(root, binary):
    server = root / "server"
    server.mkdir()
    with (
        private_controls(root, "caldav-app.log", size=(1100, 740)) as (
            env,
            _,
            launch,
            ui,
            evidence,
            _,
        ),
        accounts.keyring(secrets.token_hex(12)),
        calendars(server) as (urls, peer, pw, rights),
        local_server(False) as (config, _, _),
    ):
        env["TZ"] = "UTC"
        seed(urls, peer)
        mako_conf = root / "mako.conf"
        mako_conf.write_text("default-timeout=0\n")
        launch(["mako", "--config", mako_conf])

        def shot(name):
            subprocess.run(["grim", evidence / (name + ".png")], env=env, check=True)

        def enter(label, value):
            ui.click(label, field=True)
            subprocess.run(
                ["wtype", "-M", "ctrl", "-k", "a", "-m", "ctrl", "--", value],
                env=env,
                check=True,
            )

        app_env = env | {k: v for k, v in config.items() if k.startswith("GDS_MAIL_")}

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
        launch([binary, "--new-instance"], app_env)
        wait(lambda: windows(env), "mailbox did not open")
        time.sleep(1)
        shot("01-mailbox")
        ui.click("Local calendar")
        wait(
            lambda: any("calendar" in t.lower() for t, _ in windows(env)),
            "local agenda did not open",
        )
        shot("02-agenda")
        ui.click("Server calendars")
        wait(
            lambda: any("server calendars" == t.lower() for t, _ in windows(env)),
            "CalDAV window did not open",
        )
        # The agenda window behind the calendar also has a Refresh action.
        # Scope controls to the active native window before clicking its contents.
        node = wait(
            lambda: next(
                (n for _, label, n in ui.widgets() if label == "Connect a calendar"),
                None,
            ),
            "calendar catalogue",
        )
        while True:
            parent = ui.call(
                node,
                "org.freedesktop.DBus.Properties",
                "Get",
                "ss",
                ("org.a11y.atspi.Accessible", "Parent"),
            )[1]
            if parent[1] == "/org/a11y/atspi/accessible/root":
                ui.registry = node
                break
            node = parent
        shot("03-calendars")
        ui.click("Personal")
        shot("04-events")
        ui.click("Edit this occurrence")
        shot("05-occurrence")
        original = run("events", one)["snapshot"]["rows"]
        new_time = (
            dt.datetime.fromisoformat(original[0]["start"]) + dt.timedelta(hours=1)
        ).isoformat()
        enter("New start · preserve the date or time format shown", new_time)
        ui.click("Reschedule this occurrence")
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
        ui.click("Edit this occurrence")
        enter("Minutes before the occurrence", "25")
        ui.click("Set display reminder")
        wait(
            lambda: b"TRIGGER:-PT25M" in peer("GET", urls[0] + "weekly.ics")[0],
            "GUI reminder did not sync",
        )
        time.sleep(0.6)
        ui.click("Edit this occurrence")
        ui.click("Cancel this occurrence")
        shot("07-confirm")
        ui.click("Cancel this occurrence")
        wait(
            lambda: b"STATUS:CANCELLED" in peer("GET", urls[0] + "weekly.ics")[0],
            "GUI cancellation did not sync",
        )
        wait(
            lambda: len(run("events", one)["snapshot"]["rows"]) == 2,
            "canceled event remained cached",
        )
        rights("r")
        ui.click("Refresh")
        wait(
            lambda: run("events", one)["snapshot"]["writable"] is False,
            "GUI refresh did not observe lost write access",
        )
        time.sleep(0.5)
        shot("08-read-only")
        rights()
        ui.click("Back")
        ui.click("Connect a calendar")
        shot("09-add-form")
        enter("Calendar name", "Studio")
        enter("CalDAV collection URL", urls[1])
        enter("Username", "lin")
        enter("Password", pw)
        ui.click("Connect")
        wait(lambda: len(run("list")) == 2, "GUI did not connect the second calendar")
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
        ui.click("Refresh")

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
        assert desktop_notice(), "Private Mako did not receive the calendar reminder"
        shot("11-reminder")
        print(
            "Private calendar window rescheduled one occurrence; independent CalDAV peer retained the series and neighbouring events."
        )


if __name__ == "__main__":
    private_desktop(script=__file__, exercise=session)
