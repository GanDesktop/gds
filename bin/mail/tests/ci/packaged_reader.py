"""Verify the installed Debian payload, then read delivered HTML in the native window."""

import contextlib
from email.message import EmailMessage
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import smtplib
import subprocess
import tarfile
import tempfile
import tomllib

from check import BINARY, child, close_window, frame, local_server, wait, windows

SOURCE = Path("/source")
OUT = Path("/evidence")
HOST = Path(BINARY)
SERVO = Path("/usr/bin/gds-mail-servo-view")
COLORS = ((42, 168, 149), (191, 84, 123))


def sha(stream):
    return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_package():
    revision = os.environ["MAIL_TEST_REVISION"]
    version = tomllib.loads((SOURCE / "Cargo.toml").read_text())["package"]["version"]
    deb = Path("/candidate.deb")
    installed = subprocess.check_output(
        ["dpkg-query", "-W", "-f=${Version}", "gds-mail"], text=True
    )

    def field(name):
        return subprocess.check_output(["dpkg-deb", "-f", deb, name], text=True).strip()

    assert field("Package") == "gds-mail" and field("Architecture") == "amd64"
    assert field("Version") == installed and installed.split("-", 1)[0] == version
    displayed = subprocess.check_output([HOST, "--version"], text=True).strip()
    build = re.fullmatch(r"gds-mail (\S+) \(([0-9a-f]{9,40})\)", displayed)
    assert build and build[1] == version and revision.startswith(build[2]), (
        displayed,
        revision,
    )
    with (SOURCE / "Cargo.lock").open("rb") as data:
        host_lock = sha(data)
    with (SOURCE / "bin/mail/servo-view/Cargo.lock").open("rb") as data:
        servo_lock = sha(data)
    locks = {"mail.Cargo.lock.gz": host_lock, "servo.Cargo.lock.gz": servo_lock}
    verified = set()
    # Slim Debian images can omit installed documentation. Check the package's
    # own changelog and both dependency manifests directly from its data archive.
    with subprocess.Popen(
        ["dpkg-deb", "--fsys-tarfile", deb], stdout=subprocess.PIPE
    ) as extract:
        with tarfile.open(fileobj=extract.stdout, mode="r|") as archive:
            for member in archive:
                path = Path("/") / member.name
                if path in (HOST, SERVO):
                    with path.open("rb") as binary:
                        assert sha(binary) == sha(archive.extractfile(member)), path
                elif (
                    path.parent == Path("/usr/share/doc/gds-mail")
                    and path.name in locks
                ):
                    with gzip.GzipFile(fileobj=archive.extractfile(member)) as data:
                        assert sha(data) == locks[path.name], path
                elif path == Path("/usr/share/doc/gds-mail/changelog.Debian.gz"):
                    entry = (
                        gzip.decompress(archive.extractfile(member).read())
                        .decode()
                        .split(" -- ", 1)[0]
                    )
                    assert (
                        f"gds-mail ({installed})" in entry
                        and f"build of {revision}." in entry
                    ), entry
                else:
                    continue
                verified.add(path.name)
        assert extract.wait() == 0
    assert verified == {HOST.name, SERVO.name, "changelog.Debian.gz", *locks}, verified
    with deb.open("rb") as data:
        return dict(
            debian_version=installed,
            source_revision=revision,
            cli_version=displayed,
            package_sha256=sha(data),
            mail_lock_sha256=host_lock,
            servo_lock_sha256=servo_lock,
        )


def toplevels(node):
    if node.get("app_id") or node.get("window"):
        yield node
    for sub in node["nodes"] + node["floating_nodes"]:
        yield from toplevels(sub)


def compositor_proof(env, app, report):
    tree = json.loads(
        subprocess.check_output(["swaymsg", "-r", "-t", "get_tree"], env=env)
    )
    windows = list(toplevels(tree))
    if len(windows) != 1 or windows[0]["pid"] != app.pid:
        return False
    renderer = None
    for proc in Path("/proc").glob("[0-9]*"):
        try:
            if (proc / "exe").readlink() == SERVO and f"PPid:\t{app.pid}\n" in (
                proc / "status"
            ).read_text():
                renderer = int(proc.name)
                break
        except (FileNotFoundError, PermissionError):
            continue
    if renderer is None:
        return False
    rect = windows[0]["rect"]
    shot = frame(env)
    area = shot.crop(
        (rect["x"], rect["y"], rect["x"] + rect["width"], rect["y"] + rect["height"])
    )
    counts = {
        rgb: n for n, rgb in area.getcolors(area.width * area.height) if rgb in COLORS
    }
    if any(counts.get(rgb, 0) < 1000 for rgb in COLORS):
        return False
    shot.save(OUT / "native-inbox.png")
    report.update(
        window=windows[0]["app_id"],
        host_pid=app.pid,
        renderer_pid=renderer,
        native_windows=len(windows),
        body_colors={str(rgb): counts[rgb] for rgb in COLORS},
    )
    return True


def reader(report):
    with (
        tempfile.TemporaryDirectory() as temp,
        local_server(False) as (account, ports, _),
        (OUT / "native-window.log").open("w") as log,
        contextlib.ExitStack() as stack,
    ):
        root = Path(temp)
        env = dict(
            account,
            HOME=temp,
            XDG_CONFIG_HOME=str(root / "config"),
            XDG_CACHE_HOME=str(root / "cache"),
            XDG_RUNTIME_DIR=temp,
            XDG_SESSION_TYPE="wayland",
            XDG_CURRENT_DESKTOP="sway",
            WLR_BACKENDS="headless",
            WLR_HEADLESS_OUTPUTS="1",
            WLR_LIBINPUT_NO_DEVICES="1",
            WLR_RENDERER="pixman",
            NO_AT_BRIDGE="1",
            LANG="C.UTF-8",
        )
        conf = root / "sway.conf"
        conf.write_text(
            "output * mode 1440x900\nxwayland disable\ndefault_border none\n"
        )
        letter = EmailMessage()
        letter["From"] = letter["To"] = env["GDS_MAIL_USER"]
        letter["Subject"] = "Packaged HTML reader"
        letter.set_content("Plain text alternative without either colored region.")
        letter.add_alternative(
            '<table><tr><td style="width:160px;height:55px;background:#2aa895">One</td>'
            '<td style="width:160px;height:55px;background:#bf547b">Two</td></tr></table>',
            subtype="html",
        )
        with smtplib.SMTP("127.0.0.1", ports["smtp"], timeout=10) as smtp:
            smtp.login(env["GDS_MAIL_USER"], env["GDS_MAIL_PASSWORD"])
            smtp.send_message(letter)
        stack.enter_context(child(["sway", "-c", conf], env, log))
        env["WAYLAND_DISPLAY"] = wait(
            lambda: next(
                (p.name for p in root.glob("wayland-*") if p.is_socket()), None
            ),
            "private Wayland compositor",
        )
        env["SWAYSOCK"] = str(
            wait(
                lambda: next(root.glob("sway-ipc*.sock"), None),
                "private compositor IPC",
            )
        )
        stack.enter_context(child(["wtype", "-s", "3600000"], env, log))
        with child([BINARY], env, log) as app:
            wait(
                lambda: any(pid == app.pid for _, pid in windows(env)),
                "installed inbox window",
            )
            subprocess.run(["wtype", "-k", "F5"], env=env, check=True)
            try:
                wait(
                    lambda: compositor_proof(env, app, report),
                    "embedded HTML in the installed inbox",
                )
            except AssertionError:
                frame(env).save(OUT / "native-inbox-failure.png")
                raise
            close_window(env, app)


if __name__ == "__main__":
    result = verify_package()
    (OUT / "native.json").write_text(json.dumps(result, indent=2) + "\n")
    reader(result)
    (OUT / "native.json").write_text(json.dumps(result, indent=2) + "\n")
    print(
        "PASS matching Debian package and full source revision; installed Servo child rendered both HTML "
        f"colors in the only native window: {json.dumps(result)}",
        flush=True,
    )
