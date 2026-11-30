"""Sign and decrypt through the native mail client. Only local keys, mail and a private desktop."""

import ast
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from jeepney.io.blocking import open_dbus_connection
from cloud_files_gui import Controls
from desktop_open import local_server, wait, windows
from openpgp import ALICE, command, fetched
from workspace_settings import main as desktop


def session(root, binary):
    env = dict(
        os.environ,
        LANGUAGE="en",
        LANG="C.UTF-8",
        LC_ALL="C.UTF-8",
        GSETTINGS_BACKEND="memory",
        XDG_SESSION_TYPE="wayland",
    )
    env.pop("NO_AT_BRIDGE", None)
    assert str(root / "runtime") in env["DBUS_SESSION_BUS_ADDRESS"]
    evidence = Path(env.get("GDS_MAIL_TEST_ARTIFACT_DIR", str(root)))
    evidence.mkdir(exist_ok=True, parents=True)
    (root / "sway.conf").write_text(
        'output * mode 1280x900\ndefault_border none\nfor_window [app_id="io.github.GanDesktop.Mail"] fullscreen enable\n'
    )
    with contextlib.ExitStack() as stack:
        log = stack.enter_context((evidence / "pgp-window.log").open("w"))

        def launch(args, cfg=None, **kwargs):
            proc = subprocess.Popen(
                args, env=env if cfg is None else cfg, stdout=log, stderr=log, **kwargs
            )

            def stop():
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=6)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()

            stack.callback(stop)
            return proc

        launch(["sway", "-c", root / "sway.conf"])
        env["WAYLAND_DISPLAY"] = wait(
            lambda: next(
                (p.name for p in (root / "runtime").glob("wayland-*") if p.is_socket()),
                None,
            ),
            "private Wayland",
        )
        env["SWAYSOCK"] = str(
            wait(
                lambda: next((root / "runtime").glob("sway-ipc*.sock"), None),
                "private Sway",
            )
        )
        pointer = launch(
            [env["GDS_MAIL_TEST_POINTER"]], stdin=subprocess.PIPE, text=True
        )
        launch(["wtype", "-s", "3600000"])
        launcher = Path(env["GDS_MAIL_ATSPI_LAUNCHER"])
        launch([launcher, "--launch-immediately", "--a11y=1"])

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
                capture_output=True,
                text=True,
            )
            return ast.literal_eval(r.stdout)[0] if r.returncode == 0 else None

        env["AT_SPI_BUS_ADDRESS"] = wait(address, "private accessibility bus")
        launch([launcher.with_name("at-spi2-registryd")])
        server, ports, _ = stack.enter_context(local_server(False))
        cfg = env | {k: v for k, v in server.items() if k.startswith("GDS_MAIL_")}
        cfg["GDS_MAIL_SENT_MODE"] = "server"
        renderer = (
            Path(__file__).resolve().parents[3]
            / "target/servo-view/debug/gds-mail-servo-view"
        )
        if renderer.is_file():
            cfg["GDS_MAIL_SERVO_VIEW"] = str(renderer)
        appenv = dict(cfg)
        if loader := os.environ.get("GDS_TEST_PGP_LD"):
            appenv["LD_LIBRARY_PATH"] = loader
        command([binary, "protection", "keys"], appenv)
        home = next((Path(env["XDG_DATA_HOME"]) / "gds-mail-keys").glob("*/pgp"))
        stack.callback(
            subprocess.run,
            ["gpgconf", "--homedir", home, "--kill", "gpg-agent"],
            env=cfg,
            capture_output=True,
        )
        command(
            [
                "gpg",
                "--homedir",
                home,
                "--batch",
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "",
                "--quick-gen-key",
                ALICE,
                "default",
                "default",
                "1y",
            ],
            cfg,
        )
        fingerprint = json.loads(command([binary, "protection", "keys"], appenv))[
            "keys"
        ][0]["fingerprint"]
        app = launch(
            [
                binary,
                "mailto:reader@localhost?subject=Covered%20message&body=Meeting%20in%20Room%20292.",
            ],
            appenv,
        )
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), "formal composer")
        ui = Controls(
            stack.enter_context(open_dbus_connection(env["AT_SPI_BUS_ADDRESS"])),
            pointer,
        )

        def names():
            return [name for _, name, _ in ui.widgets()]

        def visible(v):
            return any(v in n for n in names())

        def click_match(v):
            ui.click(wait(lambda: next((n for n in names() if v in n), None), v))

        def picture(v):
            subprocess.run(
                ["grim", evidence / (v + ".png")], env=env, check=True, timeout=5
            )

        ui.click("Message protection", field=True)
        ui.click("OpenPGP · Sign and encrypt")
        ui.click("OpenPGP keys")
        wait(
            lambda: any(title == "OpenPGP keys" for title, _ in windows(env)),
            "scoped key manager",
        )
        click_match(ALICE + " ·")
        ui.click("Identity or correspondent email", field=True)
        subprocess.run(
            [
                "wtype",
                "-",
            ],
            env=env,
            input=ALICE,
            text=True,
            check=True,
        )
        ui.click("Use for my sending identity")
        wait(
            lambda: any(
                x["fingerprint"] == fingerprint
                for x in json.loads(command([binary, "protection", "keys"], appenv))[
                    "bindings"
                ]
            ),
            "explicit identity binding",
        )
        picture("key-manager")
        subprocess.run(
            ["swaymsg", "-t", "command", '[title="^OpenPGP keys$"] kill'],
            env=env,
            check=True,
            stdout=log,
        )
        wait(
            lambda: not any(title == "OpenPGP keys" for title, _ in windows(env)),
            "return to protected draft",
        )
        picture("composer")
        ui.click("Send now")
        raw = fetched(ports, cfg["GDS_MAIL_PASSWORD"], ALICE, "Covered message")
        assert (
            b"multipart/encrypted" in raw.lower() and b"Meeting in Room 292." not in raw
        )
        ui.click("Inbox")
        subprocess.run(["wtype", "-k", "F5"], env=env, check=True)
        click_match("Covered message")
        try:
            wait(lambda: visible("Encrypted message"), "protected reader")
        except AssertionError:
            picture("reader-state")
            print(names(), flush=True)
            raise
        picture("encrypted")
        ui.click("Decrypt or verify")
        wait(
            lambda: (
                visible("Valid signature · trusted sender")
                and visible("Meeting in Room 292.")
            ),
            "signature and decrypted text",
        )
        picture("decrypted")
        ui.click("Clear revealed content")
        wait(lambda: not visible("Meeting in Room 292."), "manual screen clearing")
        ui.click("Decrypt or verify")
        wait(lambda: visible("Meeting in Room 292."), "reopened plaintext")
        deadline = time.monotonic() + 70
        while time.monotonic() < deadline and visible("Meeting in Room 292."):
            time.sleep(1)
        assert not visible("Meeting in Room 292."), (
            "preview still visible after configured timeout"
        )
        picture("expired-preview")
        for f in (Path(env["XDG_DATA_HOME"]) / "gds-mail").rglob("*"):
            # Local compose drafts are deliberately plaintext. The incoming index, received
            # cache and frozen outbox are checked separately from draft snapshots.
            if f.is_file() and "draft" not in str(
                f.relative_to(Path(env["XDG_DATA_HOME"]))
            ):
                assert b"Meeting in Room 292." not in f.read_bytes(), f.name
        print(
            "PASS scoped native key binding, protected native composer and GreenMail delivery, trusted decrypt, manual and one-minute automatic clearing",
            flush=True,
        )


if __name__ == "__main__":
    if loader := os.environ.pop("LD_LIBRARY_PATH", None):
        os.environ["GDS_TEST_PGP_LD"] = loader
    desktop(__file__, session)
