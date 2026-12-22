#!/usr/bin/env python3
"""Stage native Linux packages, sharing the application's desktop translations."""

import argparse
import json
from pathlib import Path
import shutil
import tomllib
import uuid


def google_oauth_registration(source: Path) -> bytes:
    """Read the public desktop-client registration fields distributed with Mail."""
    try:
        if not source.is_file():
            raise OSError
        data = json.loads(source.read_text(encoding="utf-8"))
    except OSError:
        raise ValueError("--google-oauth-client requires a readable file") from None
    except (ValueError, RecursionError):
        raise ValueError("--google-oauth-client requires valid UTF-8 JSON") from None
    desktop = data.get("installed") if isinstance(data, dict) else None
    if not isinstance(desktop, dict):
        raise ValueError("--google-oauth-client requires a Google Desktop registration with an 'installed' object")
    registration = {}
    for key in ("client_id", "client_secret"):
        value = desktop.get(key)
        if not isinstance(value, str) or not value.strip():
            raise ValueError(f"--google-oauth-client requires a nonempty installed.{key} string")
        registration[key] = value
    try:
        client_id = registration["client_id"]
        if len(client_id.encode("utf-8")) > 512 or any(ch.isspace() for ch in client_id):
            raise ValueError("--google-oauth-client requires installed.client_id of at most 512 bytes without whitespace")
        return (json.dumps({"installed": registration}, ensure_ascii=False) + "\n").encode("utf-8")
    except UnicodeEncodeError:
        raise ValueError("--google-oauth-client contains invalid Unicode in the registration") from None


def microsoft_oauth_registration(source: Path) -> bytes:
    """Microsoft public desktop clients register only the application GUID."""
    try:
        data = json.loads(source.read_text(encoding="utf-8"))
    except OSError:
        raise ValueError("--microsoft-oauth-client requires a readable file") from None
    except (ValueError, RecursionError):
        raise ValueError("--microsoft-oauth-client requires valid UTF-8 JSON") from None
    expected = "--microsoft-oauth-client requires only a public application (client) UUID"
    if not isinstance(data, dict) or set(data) != {"client_id"} or not isinstance(data["client_id"], str):
        raise ValueError(expected)
    try:
        client_id = uuid.UUID(data["client_id"])
    except ValueError:
        raise ValueError(expected) from None
    if not client_id.int or str(client_id) != data["client_id"].lower():
        raise ValueError(expected)
    return (json.dumps({"client_id": str(client_id)}) + "\n").encode("ascii")


def add_mail_registration_options(parser):
    for provider in ("google", "microsoft"):
        parser.add_argument(f"--{provider}-oauth-client", type=Path, metavar="FILE",
                            help=f"Install the {provider.title()} desktop registration in the Mail package")


def mail_registrations(parser, args):
    registrations = {}
    for provider, normalize in (("google", google_oauth_registration),
                                ("microsoft", microsoft_oauth_registration)):
        source = getattr(args, f"{provider}_oauth_client")
        if source is not None:
            if args.component != "mail":
                parser.error(f"--{provider}-oauth-client requires --component mail")
            try:
                registrations[provider] = normalize(source)
            except ValueError as error:
                parser.error(str(error))
    return registrations


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("binaries", type=Path)
    parser.add_argument("--component", choices=["all", "files", "images", "portal", "mail"], default="all")
    parser.add_argument("--libexec-dir", default="usr/libexec")
    add_mail_registration_options(parser)
    args = parser.parse_args()
    registrations = mail_registrations(parser, args)
    root, binaries = args.root, args.binaries
    portal_path = f"{args.libexec_dir}/xdg-desktop-portal-gds"
    project = Path(__file__).resolve().parents[2]

    def install(source, destination):
        path = root / destination
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, path)

    def write(destination, content):
        path = root / destination
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)

    if args.component == "mail":
        install(binaries / "gds-mail", "usr/bin/gds-mail")
        install(project / "LICENSE", "usr/share/licenses/gds-mail/LICENSE")
        for provider in ("google", "microsoft"):
            client = root / f"usr/share/gds-mail/{provider}-oauth.json"
            if provider in registrations:
                client.parent.mkdir(parents=True, exist_ok=True)
                client.write_bytes(registrations[provider])
                client.chmod(0o644)
            else:
                client.unlink(missing_ok=True)

    for component, binary, destination in [
        ("files", "gds-files", "usr/bin/gds-files"),
        ("images", "gds-images", "usr/bin/gds-images"),
        ("portal", "xdg-desktop-portal-gds", portal_path),
    ]:
        if args.component not in ("all", component):
            continue
        install(binaries / binary, destination)
        install(project / "LICENSE", f"usr/share/licenses/{binary}/LICENSE")

    files_mime_types = ";".join(
        tomllib.loads((project / "assets/files/mime-types.toml").read_text())["mime_types"]
    ) + ";"
    image_mime_types = ";".join(
        tomllib.loads((project / "assets/images/mime-types.toml").read_text())["mime_types"]
    ) + ";"
    for app, app_id, arguments, categories, mime_types in [
        ("mail", "io.github.GanDesktop.Mail", "%U", "Network;Email;", "x-scheme-handler/mailto;message/rfc822;"),
        ("files", "io.github.GanDesktop.GdsFiles", "%U", "System;FileTools;FileManager;", files_mime_types),
        ("images", "io.github.GanDesktop.GdsImages", "%f", "Graphics;2DGraphics;RasterGraphics;Viewer;",
         image_mime_types),
    ]:
        if args.component != app and (args.component != "all" or app == "mail"):
            continue
        assets = project / "assets" / app
        install(assets / "icon-desktop.svg", f"usr/share/icons/hicolor/scalable/apps/{app_id}.svg")
        metainfo = assets / f"{app_id}.metainfo.xml"
        if metainfo.is_file():
            install(metainfo, f"usr/share/metainfo/{app_id}.metainfo.xml")
        install(project / "src/appearance/theme/provider/system/noctalia/assets/gds.json",
                f"usr/share/gds-{app}/noctalia/gds.json")
        labels = tomllib.loads((assets / "desktop.toml").read_text())
        desktop = ["[Desktop Entry]", "Type=Application"]
        for locale, entries in labels.items():
            suffix = "" if locale == "default" else f"[{locale}]"
            desktop.extend(f"{key}{suffix}={value}" for key, value in entries.items())
        desktop.extend([f"Exec=gds-{app} -- {arguments}", f"Icon={app_id}",
                        f"Categories={categories}", f"MimeType={mime_types}", "StartupNotify=true",
                        f"StartupWMClass={app_id}", "Terminal=false"])
        if app == "files":
            desktop.extend(["DBusActivatable=true", "Actions=new-window;", "",
                            "[Desktop Action new-window]", "Name=New Window",
                            "Name[zh_CN]=新建窗口", "Exec=gds-files --new-window"])
            write(f"usr/share/dbus-1/services/{app_id}.service", f"""[D-BUS Service]
Name={app_id}
Exec=/usr/bin/gds-files --dbus-service
""")
        write(f"usr/share/applications/{app_id}.desktop", "\n".join([*desktop, ""]))
    if args.component not in ("all", "portal"):
        return
    write("usr/share/xdg-desktop-portal/portals/gds.portal", """[portal]
DBusName=org.freedesktop.impl.portal.desktop.gds
Interfaces=org.freedesktop.impl.portal.FileChooser;
""")
    write("usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.gds.service", f"""[D-BUS Service]
Name=org.freedesktop.impl.portal.desktop.gds
Exec=/{portal_path}
SystemdService=xdg-desktop-portal-gds.service
""")
    write("usr/lib/systemd/user/xdg-desktop-portal-gds.service", f"""[Unit]
Description=GDS Portal
PartOf=graphical-session.target
After=graphical-session.target

[Service]
Type=dbus
BusName=org.freedesktop.impl.portal.desktop.gds
ExecStart=/{portal_path}
Slice=session.slice
""")


if __name__ == "__main__":
    main()
