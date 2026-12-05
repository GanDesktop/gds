"""Native GDS window fixture running entirely inside workspace_settings' private D-Bus."""

import ast
import contextlib
import os
from pathlib import Path
import subprocess
from jeepney.io.blocking import open_dbus_connection
from cloud_files_gui import Controls
from desktop_open import wait


def accessibility_controls(stack, launch, env, pointer, size):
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
    return Controls(
        stack.enter_context(open_dbus_connection(env["AT_SPI_BUS_ADDRESS"])),
        pointer,
        size,
    )


@contextlib.contextmanager
def private_controls(root, log_name, *, language="en", size=(1280, 900), virtual_pointer=True):
    locale = "zh_CN.UTF-8" if language == "zh_CN" else "C.UTF-8"
    env = dict(
        os.environ,
        LANGUAGE=language,
        LANG=locale,
        LC_ALL=locale,
        GSETTINGS_BACKEND="memory",
        XDG_SESSION_TYPE="wayland",
    )
    env.pop("NO_AT_BRIDGE", None)
    assert str(root / "runtime") in env["DBUS_SESSION_BUS_ADDRESS"]
    evidence = Path(env.get("GDS_MAIL_TEST_ARTIFACT_DIR", str(root)))
    evidence.mkdir(exist_ok=True, parents=True)
    (root / "sway.conf").write_text(
        f'output * mode {size[0]}x{size[1]}\ndefault_border none\nfor_window [app_id="io.github.GanDesktop.Mail"] fullscreen enable\n'
    )
    with contextlib.ExitStack() as stack:
        log = stack.enter_context((evidence / log_name).open("w"))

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
        pointer = None
        if virtual_pointer:
            pointer = launch([env["GDS_MAIL_TEST_POINTER"]], stdin=subprocess.PIPE, text=True)
        launch(["wtype", "-s", "3600000"])
        ui = accessibility_controls(stack, launch, env, pointer, size)
        try:
            yield env, stack, launch, ui, evidence, log
        except Exception:
            if os.environ.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
                (evidence / "failure-controls.txt").write_text(
                    "\n".join(f"{r}: {n}" for r, n, _ in ui.widgets() if n)
                )
                subprocess.run(
                    ["grim", evidence / "failure.png"], env=env, timeout=5, check=False
                )
            raise
