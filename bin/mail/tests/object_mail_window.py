"""Exercise native read, reply, send and account settings on isolated Sway."""

from pathlib import Path
import os
import subprocess as sp
import time
import accounts
from desktop_open import windows
from notifications import process, wait


def window(binary, profile, env, root, evidence, prefix, delivered):
    runtime = Path(env["XDG_RUNTIME_DIR"])
    env.update(
        WLR_BACKENDS="headless",
        WLR_HEADLESS_OUTPUTS="1",
        WLR_RENDERER="pixman",
        WLR_LIBINPUT_NO_DEVICES="1",
        XDG_CURRENT_DESKTOP="sway",
    )
    helper = accounts.ROOT / "target/servo-view/debug/gds-mail-servo-view"
    if helper.exists():
        env["GDS_MAIL_SERVO_VIEW"] = str(helper)
    cfg = root / "sway.conf"
    cfg.write_text("output * mode 1100x740\ndefault_border none\n")

    def call(*args):
        return sp.check_output(list(map(str, args)), env=env, timeout=15)

    with process(["sway", "-c", str(cfg)], env, root / "sway.log"):
        env["SWAYSOCK"] = str(
            wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "private Sway IPC")
        )
        env["WAYLAND_DISPLAY"] = wait(
            lambda: next(
                (p.name for p in runtime.glob("wayland-*") if p.is_socket()), None
            ),
            "private Wayland",
        )
        with (
            process(["wtype", "-s", "3600000"], env, root / "keyboard.log"),
            process([binary, "--account", profile], env, evidence / "window.log"),
        ):
            wait(lambda: windows(env), "native mailbox window")
            time.sleep(1.2)
            call("wtype", "-k", "F5")
            time.sleep(1)
            call(
                "wtype",
                "-M",
                "ctrl",
                "-k",
                "k",
                "-m",
                "ctrl",
                "-k",
                "F6",
                "-k",
                "Return",
            )
            time.sleep(0.7)
            call("grim", evidence / f"{prefix}-reader.png")
            call("wtype", "-M", "ctrl", "-k", "r", "-m", "ctrl")
            time.sleep(1)
            call("grim", evidence / f"{prefix}-compose.png")
            call("wtype", "-M", "ctrl", "-k", "Return", "-m", "ctrl")

            wait(delivered, "Native compose did not submit to other mailbox")
            if os.environ.get("OBJECT_MAIL_POINTER"):
                with sp.Popen(
                    [os.environ["OBJECT_MAIL_POINTER"]],
                    stdin=sp.PIPE,
                    text=True,
                    env=env,
                ) as pointer:

                    def click(x, y):
                        pointer.stdin.write(f"{x} {y} 1\n{x} {y} 0\n")
                        pointer.stdin.flush()
                        time.sleep(0.5)

                    click(70, 690)
                    call("grim", evidence / f"{prefix}-accounts.png")
                    click(903, 156)
                    call("grim", evidence / f"{prefix}-profile.png")
                    pointer.terminate()
