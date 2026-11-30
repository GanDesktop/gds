"""Operate the native settings and help pages on the fixture's private Wayland output."""

from pathlib import Path
import os
import sqlite3
import json
import subprocess
import time


def key(env, *chord):
    subprocess.run(["wtype", *chord], env=env, check=True, timeout=8)
    time.sleep(0.18)


def named(ui, exact):
    return any(label == exact for _, label, _ in ui.widgets())


def has(ui, fragment):
    return next((label for _, label, _ in ui.widgets() if fragment in label), None)


def activate(ui, label):
    """Use the native default action, including for items in scrollable menus."""
    from desktop_open import wait

    node = wait(
        lambda: next((node for _, name, node in ui.widgets() if name == label), None),
        f"native control {label}",
    )
    assert ui.call(node, "org.a11y.atspi.Action", "DoAction", "i", (0,)), label
    time.sleep(0.3)


def option(ui, label, value):
    ui.click(label, rightmost=True)
    ui.click(
        value,
        roles=(
            None,
            "menu item",
            "list item",
            "option",
            "radio button",
            "button",
            "push button",
        ),
    )


def shot(env, target, name):
    if os.environ.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
        subprocess.run(
            ["grim", str(Path(target) / (name + ".png"))],
            env=env,
            check=True,
            timeout=8,
        )


def persisted(root, kind):
    path = root / "data/gds-mail/workspace.sqlite3"
    if not path.exists():
        return {}
    with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as db:
        row = db.execute(
            "SELECT value FROM workspace_preferences WHERE kind=?", (kind,)
        ).fetchone()
        return json.loads(row[0]) if row else {}


def app_environment(env, server):
    cfg = env | {k: v for k, v in server.items() if k.startswith("GDS_MAIL_")}
    helper = (
        Path(__file__).resolve().parents[3]
        / "target/servo-view/debug/gds-mail-servo-view"
    )
    if helper.is_file():
        cfg["GDS_MAIL_SERVO_VIEW"] = str(helper)
    return cfg
