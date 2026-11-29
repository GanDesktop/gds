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
import tempfile
import tomllib

MARKER = "# Managed by GDS install-dev"
APPLICATIONS = {
    "files": ("io.github.GanDesktop.GdsFiles", "System;FileTools;FileManager;"),
    "mail": ("io.github.GanDesktop.Mail", "Network;Email;"),
    "agents": ("io.github.GanDesktop.GdsAgents", "Development;Utility;"),
    "images": ("io.github.GanDesktop.GdsImages", "Graphics;2DGraphics;RasterGraphics;Viewer;"),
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


def desktop_argument(path):
    escaped = str(path).replace("\\", "\\\\").replace('"', '\\"')
    escaped = escaped.replace("`", "\\`").replace("$", "\\$").replace("%", "%%")
    return f'"{escaped}"'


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
        selected = list(APPLICATIONS) if args.remove else ["files", "images"]
    for app in selected:
        app_id, categories = APPLICATIONS[app]
        target = Path(os.environ.get("CARGO_TARGET_DIR") or project / "target") if app == "mail" else project / "target"
        binary = target.resolve() / "debug" / f"gds-{app}"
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
        command = shlex.join([runtime, str(binary)])
        if app == "mail":
            icon = project / "assets/mail/icon-solid.svg"
            renderer = Path(os.environ.get("GDS_MAIL_SERVO_VIEW") or project / "target/servo-view/debug/gds-mail-servo-view").resolve()
            if not renderer.is_file():
                raise RuntimeError(f"build the mail renderer first: {renderer}")
            command = shlex.join(["env", f"GDS_MAIL_SERVO_VIEW={renderer}", os.environ.get("GDS_MAIL_DEV_RUNTIME", runtime), str(binary)])
        for path, backup in backups:
            save_original(path, backup)
        write(launcher, f'#!/usr/bin/env bash\n{MARKER}\nexec {command} "$@"\n', 0o755)
        arguments = " -- %U" if app in ("files", "mail") else (" -- %f" if app == "images" else "")
        if app == "files":
            extra_entries = "MimeType=inode/directory;\nActions=new-window;\nStartupNotify=true\n"
            extra_sections = f"""
[Desktop Action new-window]
Name=New Window
Name[zh_CN]=新建窗口
Exec={desktop_argument(launcher)} --new-window
"""
        elif app == "mail":
            extra_entries = "MimeType=x-scheme-handler/mailto;message/rfc822;\nStartupNotify=true\n"
            extra_sections = ""
        elif app == "images":
            extra_entries = "MimeType=image/png;image/jpeg;image/webp;image/gif;image/svg+xml;image/svg+xml-compressed;image/bmp;image/tiff;image/x-icon;image/x-tga;image/x-portable-anymap;image/qoi;\n"
            extra_sections = ""
        else:
            extra_entries = ""
            extra_sections = ""
        write(desktop, f"""{MARKER}
[Desktop Entry]
Type=Application
{desktop_labels}
Exec={desktop_argument(launcher)}{arguments}
Icon={icon}
Categories={categories}
StartupWMClass={app_id}
Terminal=false
{extra_entries}{extra_sections}""", 0o644)
        print(f"Installed {title} development launcher: {launcher} -> {binary}")
    if "mail" in selected and applications.is_dir() and (update := shutil.which("update-desktop-database")):
        subprocess.run([update, str(applications)], check=True)


if __name__ == "__main__":
    main()
