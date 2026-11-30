"""Exercise installed desktop associations in a new headless Sway, private D-Bus and temporary HOME."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time

from email import message_from_bytes, policy
from urllib.parse import quote

from receipts import observe_submission, received
from local_demo import local_server

ROOT = Path(__file__).resolve().parents[3]
APP = "io.github.GanDesktop.Mail"
ENTRY = APP + ".desktop"


def wait(probe, message):
    for _ in range(200):
        value = probe()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError(message)


def run(*args, env):
    return subprocess.check_output(args, env=env, text=True, timeout=20).strip()


def launch(*args, env):
    subprocess.run(args, env=env, stdout=subprocess.DEVNULL, check=True, timeout=20)


def windows(env, app_id=APP):
    tree = json.loads(run("swaymsg", "-s", env["SWAYSOCK"], "-r", "-t", "get_tree", env=env))
    def walk(node):
        if (node.get("app_id") or "").lower() == app_id.lower():
            yield (node["name"], node["pid"])
        for child in node["nodes"] + node["floating_nodes"]:
            yield from walk(child)
    return list(walk(tree))


def drafts(data):
    rows = {}
    for db in data.rglob("drafts/*.sqlite3"):
        with contextlib.closing(sqlite3.connect(f"{db.as_uri()}?mode=rw", uri=True)) as conn:
            if not conn.execute("SELECT 1 FROM sqlite_master WHERE name='drafts'").fetchone():
                continue
            for (text,) in conn.execute("SELECT fields FROM drafts"):
                fields = json.loads(text)
                rows[fields["subject"]] = fields
    return rows


def session(root, binary, keyboard=False, meetings=False):
    env = os.environ.copy()
    runtime, data = root / "runtime", root / "data"
    assert env["XDG_RUNTIME_DIR"] == str(runtime) and str(runtime) in env["DBUS_SESSION_BUS_ADDRESS"]
    conf = root / "sway.conf"
    conf.write_text("output * mode 1100x740\ndefault_border none\n")
    with (root / "sway.log").open("w") as log:
        sway = subprocess.Popen(["sway", "-c", conf], env=env, stdout=log, stderr=log)
    try:
        env["WAYLAND_DISPLAY"] = wait(lambda: next((p.name for p in runtime.glob("wayland-*") if p.is_socket()), None), "no private Wayland display")
        env["SWAYSOCK"] = str(wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "no private Sway IPC"))
        pointer = subprocess.Popen([env["GDS_MAIL_TEST_POINTER"]], env=env, stdin=subprocess.PIPE, text=True)
        if meetings:
            from meetings_gui import exercise
            exercise(binary, env, pointer)
            return
        if keyboard:
            from keyboard_flow import exercise
            exercise(binary, env, pointer)
            return
        def click(x, y):
            pointer.stdin.write(f"{x} {y} 1\n{x} {y} 0\n")
            pointer.stdin.flush()
            time.sleep(.15)
        with local_server(False) as (account, ports, _), observe_submission(ports["smtp"]) as smtp:
            env.update({k: v for k, v in account.items() if k.startswith("GDS_MAIL_")})
            env["GDS_MAIL_SMTP_PORT"] = str(smtp.server_address[1])
            env["CARGO_TARGET_DIR"] = str(binary.parent.parent)
            run(sys.executable, "-B", ROOT / "scripts/install-dev.py", "mail", env=env)
            desktop = data / "applications" / ENTRY
            run("desktop-file-validate", desktop, env=env)
            assert ENTRY in (desktop.parent / "mimeinfo.cache").read_text()
            for kind in ("x-scheme-handler/mailto", "message/rfc822"):
                run("gio", "mime", kind, ENTRY, env=env)
                assert ENTRY in run("gio", "mime", kind, env=env).splitlines()[0]

            first = "mailto:first+tag@localhost?subject=%E4%B8%AD%E6%96%87%E4%B8%BB%E9%A2%98&body=line1%0D%0Aline2"
            launch("gio", "open", first, env=env)
            wait(lambda: "中文主题" in drafts(data), "cold mailto draft missing")
            one = wait(lambda: windows(env), "cold mailto did not open a window")
            assert len(one) == 1
            pid = one[0][1]
            forwarding_data = root / "unused-forwarder-profile"
            forwarding_env = dict(env, XDG_DATA_HOME=str(forwarding_data),
                                  LD_LIBRARY_PATH=env["GDS_MAIL_TEST_APP_LIBS"],
                                  GDS_MAIL_SERVO_VIEW=str(root / "no-forwarder-renderer"))
            run(binary, "mailto:?subject=Forwarded", env=forwarding_env)
            wait(lambda: "Forwarded" in drafts(data), "primary did not handle the forwarded draft")
            assert not forwarding_data.exists()
            assert {p for _, p in windows(env)} == {pid}
            messages = root / "Mail samples"
            messages.mkdir()
            for subject in ("EML A", "EML B"):
                (messages / (subject + ".eml")).write_bytes(
                    f"From: sample@localhost\r\nSubject: {subject}\r\n\r\nSample\r\n".encode()
                )
            eml = messages / "EML A.eml"
            assert "message/rfc822" in run("gio", "info", "-a", "standard::content-type", eml, env=env)
            launch("gio", "open", eml.as_uri(), env=env)
            wait(lambda: ("EML A", pid) in windows(env), "warm EML not opened by the same process")
            launch("gio", "launch", desktop,
                "mailto:second@localhost?to=extra@localhost&cc=copy@localhost&bcc=private@localhost&subject=Second",
                "mailto:?subject=Third&body=Literal+plus", (messages / "EML B.eml").as_uri(), env=env)
            wait(lambda: ("EML B", pid) in windows(env) and "Third" in drafts(data), "multi-argument desktop open lost a target")
            rows = drafts(data)
            assert rows["中文主题"]["to"] == "first+tag@localhost" and rows["中文主题"]["body"] == "line1\nline2"
            assert rows["Second"]["to"] == "second@localhost, extra@localhost"
            assert rows["Second"]["cc"] == "copy@localhost" and rows["Second"]["bcc"] == "private@localhost"
            assert rows["Third"]["body"] == "Literal+plus"
            assert {p for _, p in windows(env)} == {pid} and not smtp.connections
            # A separately launched build keeps its own window and leaves the desktop handler intact.
            separate_env = dict(env, XDG_DATA_HOME=str(root / "second-profile"),
                                LD_LIBRARY_PATH=env["GDS_MAIL_TEST_APP_LIBS"])
            separate = subprocess.Popen([binary, "--new-instance"], env=separate_env)
            try:
                wait(lambda: any(p == separate.pid for _, p in windows(env)), "independent mail window missing")
                launch("gio", "open", "mailto:?subject=Still%20primary", env=env)
                wait(lambda: "Still primary" in drafts(data), "independent window took the default handler")
                assert separate.pid != pid and {p for _, p in windows(env)} == {pid, separate.pid}
            finally:
                separate.terminate()
                separate.wait(timeout=10)
            os.kill(pid, signal.SIGTERM)
            wait(lambda: not windows(env), "mail windows did not close")
            # Activate the selected file inside the file manager, using its actual default handler.
            thunar = subprocess.Popen(["thunar", str(eml)], env=env, stdout=subprocess.DEVNULL)
            wait(lambda: windows(env, "thunar"), "file manager did not open")
            if capture := env.get("GDS_MAIL_QA_SCREENSHOT"):
                time.sleep(1)
                click(21, 14)
                run("grim", str(Path(capture).with_suffix(".thunar.png")), env=env)
            # Thunar resolves the file's default application and launches it.
            run("gdbus", "call", "--session", "--dest", "org.xfce.FileManager",
                "--object-path", "/org/xfce/FileManager", "--method", "org.xfce.FileManager.LaunchFiles",
                str(messages), "['EML A.eml']", "", "", env=env)
            reopened = wait(lambda: [(name, p) for name, p in windows(env) if name == "EML A" and p != pid], "cold EML missing")
            launch("gio", "open", "mailto:?subject=After%20EML", env=env)
            wait(lambda: "After EML" in drafts(data), "a document-only process did not open a composer")
            assert {p for _, p in windows(env)} == {reopened[0][1]} and not smtp.connections
            title, body = "桌面邮件发送验收", "This message was sent from the real composer."
            launch("gio", "open", "mailto:reader@localhost?subject="+quote(title)+"&body="+quote(body), env=env)
            wait(lambda: title in drafts(data), "editable submission draft missing")
            # Fullscreen the composer to give the real 1100x740 window reproducible geometry.
            run("swaymsg", "-s", env["SWAYSOCK"], f'[app_id="{APP}" title="^GDS Mail$"] focus, fullscreen enable', env=env)
            time.sleep(.4)
            if capture := env.get("GDS_MAIL_QA_SCREENSHOT"):
                run("grim", capture, env=env)
            assert not smtp.connections
            click(950, 74)
            wait(lambda: smtp.senders, "clicking Send did not submit the mailto draft")
            def delivered():
                return [m for raw in received(env, "reader@localhost") if (m := message_from_bytes(raw, policy=policy.default))["Subject"] == title]
            result = wait(delivered, "the submitted message did not reach the private inbox")
            assert len(result) == 1 and result[0]["To"] == "reader@localhost"
            assert result[0].get_body(preferencelist=("plain",)).get_content().strip() == body
            assert len(smtp.senders) == 1
            os.kill(reopened[0][1], signal.SIGTERM)
            if thunar.poll() is None:
                thunar.terminate()
                thunar.wait(timeout=5)
            print("PASS: both installed MIME defaults; cold and warm EML/mailto; file manager activation; one default handler and a separate preview process; all URI arguments and original drafts retained; zero SMTP before Send and one delivered message after clicking.")
    finally:
        if "pointer" in locals():
            pointer.stdin.close()
            pointer.wait(timeout=5)
        sway.terminate()
        sway.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--meetings", action="store_true", help="respond to an invitation and open the local agenda")
    parser.add_argument("--keyboard", action="store_true", help="exercise keyboard reading, filing and sending")
    parser.add_argument("--private-session", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args()
    binary = args.binary.resolve()
    if not binary.is_file() or (binary.parent.name, binary.name) != ("debug", "gds-mail"):
        parser.error("pass the built debug/gds-mail binary to test with the development launcher")
    if args.private_session is not None:
        session(args.private_session, binary, args.keyboard, args.meetings)
        return
    with tempfile.TemporaryDirectory(prefix="gds-desktop-open-") as temp:
        root = Path(temp)
        env = os.environ.copy()
        env["GDS_MAIL_TEST_APP_LIBS"] = env.get("LD_LIBRARY_PATH", "")
        for key in ("LD_LIBRARY_PATH", "DISPLAY", "WAYLAND_DISPLAY", "SWAYSOCK", "AT_SPI_BUS_ADDRESS", "DBUS_SESSION_BUS_ADDRESS"):
            env.pop(key, None)
        for name, subdir in {"HOME":"home","XDG_DATA_HOME":"data","XDG_CONFIG_HOME":"config","XDG_CACHE_HOME":"cache",
                              "XDG_STATE_HOME":"state","XDG_RUNTIME_DIR":"runtime"}.items():
            where = root / subdir
            where.mkdir(mode=0o700)
            env[name] = str(where)
        env.update(DBUS_SYSTEM_BUS_ADDRESS="unix:path="+str(root/"no-system-bus"), WLR_BACKENDS="headless",
                   WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER="pixman", WLR_LIBINPUT_NO_DEVICES="1",
                   XDG_CURRENT_DESKTOP="sway", LANGUAGE="en", GDK_BACKEND="wayland", GTK_USE_PORTAL="0", NO_AT_BRIDGE="1", PYTHONDONTWRITEBYTECODE="1", LC_ALL="C.UTF-8")
        bus = root / "bus.conf"
        bus.write_text(f'<busconfig><type>session</type><listen>unix:tmpdir={root}/runtime</listen>'
                       '<auth>EXTERNAL</auth><policy context="default"><allow own="*"/>'
                       '<allow send_destination="*"/><allow receive_sender="*"/></policy></busconfig>')
        subprocess.run(["dbus-run-session", "--config-file="+str(bus), "--", sys.executable, "-B", __file__,
                        str(binary), *(["--keyboard"] if args.keyboard else []), *(["--meetings"] if args.meetings else []), "--private-session", str(root)], env=env, check=True)


if __name__ == "__main__":
    main()
