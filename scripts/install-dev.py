#!/usr/bin/env python3
"""Install local launchers for Cargo's mutable debug binaries."""

import argparse
import errno
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import tomllib

MARKER = "# Managed by GDS install-dev"
APPLICATIONS = {
    "files": ("io.github.GanDesktop.GdsFiles", "System;FileTools;FileManager;"),
    "agents": ("io.github.GanDesktop.GdsAgents", "Development;Utility;"),
    "mail": ("io.github.GanDesktop.Mail", "Network;Email;"),
    "images": ("io.github.GanDesktop.GdsImages", "Graphics;2DGraphics;RasterGraphics;Viewer;"),
    "calendar": ("io.github.GanDesktop.GdsCalendar", "Office;Calendar;"),
}


def write(path, text, mode):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temporary:
        temporary.write(text.encode())
        temporary.flush()
        os.fchmod(temporary.fileno(), mode)
        temporary_path = Path(temporary.name)
    try:
        temporary_path.replace(path)
    finally:
        temporary_path.unlink(missing_ok=True)


def save_original(path, backup):
    metadata = backup.with_suffix(".json")
    if metadata.exists():
        return
    backup.parent.mkdir(parents=True, exist_ok=True)
    exists = path.exists() or path.is_symlink()
    if exists:
        shutil.copy2(path, backup, follow_symlinks=False)
    write(metadata, json.dumps({"exists": exists}), 0o600)


def restore(path, backup):
    metadata = backup.with_suffix(".json")
    if not metadata.exists():
        return
    if path.is_symlink() or not path.is_file() or MARKER not in path.read_text():
        raise RuntimeError(f"development entry changed externally; keeping {path}")
    original = json.loads(metadata.read_text())
    if original["exists"]:
        try:
            backup.replace(path)
        except OSError as error:
            if error.errno != errno.EXDEV:
                raise
            # Stage on the destination filesystem, then publish atomically. Do
            # not consume the backup until copying AND replacement succeed.
            # copy2 without following links preserves relative/dangling links
            # as well as the regular-file metadata saved by save_original.
            with tempfile.TemporaryDirectory(dir=path.parent, prefix=".gds-restore-") as temporary:
                staged = Path(temporary) / "original"
                shutil.copy2(backup, staged, follow_symlinks=False)
                staged.replace(path)
            backup.unlink()
    else:
        path.unlink()
    metadata.unlink()


def desktop_string(value):
    return (
        str(value)
        .replace("\\", "\\\\")
        .replace("\n", "\\n")
        .replace("\r", "\\r")
        .replace("\t", "\\t")
    )


def desktop_argument(path):
    # Desktop Entry Spec 1.5 applies general string escaping before Exec quoting,
    # and does not expand field codes (`%...`) inside double-quoted arguments.
    escaped = str(path)
    for char in ("\\", '"', "`", "$"):
        escaped = escaped.replace(char, f"\\{char}")
    return desktop_string(f'"{escaped}"')


def refresh_desktop_database(applications):
    if not applications.is_dir():
        return
    updater = shutil.which("update-desktop-database")
    if not updater:
        return
    result = subprocess.run([updater, "-q", str(applications)], check=False)
    if result.returncode != 0:
        print(
            f"warning: update-desktop-database exited with {result.returncode} for {applications}",
            file=sys.stderr,
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--remove", action="store_true")
    parser.add_argument("application", choices=["all", *APPLICATIONS])
    args = parser.parse_args()
    runtime = os.environ.get("GDS_DEV_RUNTIME")
    if not args.remove and not runtime:
        parser.error("installation requires the GDS Nix environment; use just install-dev")

    project = Path(__file__).resolve().parent.parent
    state = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state") / "gds/development"
    applications = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share") / "applications"
    selected = [args.application]
    if args.application == "all":
        selected = list(APPLICATIONS) if args.remove else ["files", "images", "mail", "calendar"]
    for app in selected:
        app_id, categories = APPLICATIONS[app]
        binary = Path(os.environ.get("CARGO_TARGET_DIR") or project / "target") / "debug" / f"gds-{app}"
        launcher = Path.home() / ".local/bin" / f"gds-{app}"
        desktop = applications / f"{app_id}.desktop"
        backups = [(launcher, state / f"{app}-launcher.previous"), (desktop, state / f"{app}-desktop.previous")]
        if args.remove:
            for path, backup in backups:
                restore(path, backup)
            print(f"Restored previous {app} entries")
            continue

        if not binary.is_file():
            raise RuntimeError(f"build the development binary first: {binary}")
        if launcher.exists() or launcher.is_symlink():
            if launcher.is_symlink() or MARKER not in launcher.read_text():
                raise RuntimeError(f"refusing to replace an unrelated command: {launcher}")
        labels = tomllib.loads((project / "assets" / app / "desktop.toml").read_text())
        title = labels["default"]["Name"]
        localized = []
        for locale, entries in labels.items():
            suffix = "" if locale == "default" else f"[{locale}]"
            for key, value in entries.items():
                if key == "Name":
                    value += " (Dev)"
                localized.append(f"{key}{suffix}={value}")
        desktop_labels = "\n".join(localized)
        icon = project / "assets" / app / "icon-desktop.svg"
        app_runtime = os.environ.get("GDS_MAIL_DEV_RUNTIME", runtime) if app == "mail" else runtime
        command = shlex.join([app_runtime, str(binary)])
        for path, backup in backups:
            save_original(path, backup)
        write(launcher, f'#!/usr/bin/env bash\n{MARKER}\nexec {command} "$@"\n', 0o755)
        arguments = " -- %U" if app in ("files", "mail", "calendar") else (" -- %f" if app == "images" else "")
        if app == "files":
            file_mimes = tomllib.loads((project / "assets/files/mime-types.toml").read_text())[
                "mime_types"
            ]
            extra_entries = (
                f"MimeType={';'.join(file_mimes)};\nActions=new-window;\nStartupNotify=true\n"
            )
            extra_sections = f"""
[Desktop Action new-window]
Name=New Window
Name[zh_CN]=新建窗口
Exec={desktop_argument(launcher)} --new-window
"""
        elif app == "mail":
            extra_entries = "MimeType=x-scheme-handler/mailto;message/rfc822;\nStartupNotify=true\n"
            extra_sections = ""
        elif app == "calendar":
            extra_entries = (
                "MimeType=text/calendar;text/x-vcalendar;x-scheme-handler/webcal;x-scheme-handler/webcals;\n"
                "Actions=new-event;today;\n"
                "StartupNotify=true\n"
            )
            extra_sections = f"""
[Desktop Action new-event]
Name=New Event
Name[zh_CN]=新建事件
Exec={desktop_argument(launcher)} --new-event

[Desktop Action today]
Name=Go to Today
Name[zh_CN]=转到今天
Exec={desktop_argument(launcher)} --today
"""
        elif app == "images":
            image_mimes = tomllib.loads((project / "assets/images/mime-types.toml").read_text())[
                "mime_types"
            ]
            extra_entries = f"MimeType={';'.join(image_mimes)};\nStartupNotify=true\n"
            extra_sections = ""
        else:
            extra_entries = ""
            extra_sections = ""
        write(desktop, f"""{MARKER}
[Desktop Entry]
Type=Application
{desktop_labels}
Exec={desktop_argument(launcher)}{arguments}
Icon={desktop_string(icon)}
Categories={categories}
StartupWMClass={app_id}
Terminal=false
{extra_entries}{extra_sections}""", 0o644)
        print(f"Installed {title} development launcher: {launcher} -> {binary}")
    refresh_desktop_database(applications)


if __name__ == "__main__":
    main()
