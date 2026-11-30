"""Check install, upgrade and data retention inside the disposable Debian release image."""
import contextlib
from email import message_from_bytes, policy
from email.message import EmailMessage
import os
from pathlib import Path
import pwd
import shutil
import smtplib
import subprocess
import sys
import tempfile
from urllib.parse import quote, urlencode

TESTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(TESTS))
from desktop_open import drafts, local_server, wait, windows
from receipts import received

BINARY = "/usr/bin/gds-mail"
SUBJECT = "Candidate upgrade draft"
BODY = "A draft written before upgrading."
SENTINEL = "Retain on uninstall"
COLOR = (42, 168, 149)


def run(*args, env=None, **kwargs):
    return subprocess.run(args, env=env, check=True, timeout=60, **kwargs)


@contextlib.contextmanager
def child(args, env, log):
    process = subprocess.Popen(args, env=env, stdout=log, stderr=log)
    try:
        yield process
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(8)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


@contextlib.contextmanager
def desktop(env, log):
    with tempfile.TemporaryDirectory() as temp, contextlib.ExitStack() as stack:
        runtime = Path(temp)
        conf = runtime / "sway.conf"
        conf.write_text("output * mode 1440x900\nxwayland disable\ndefault_border none\n")
        env = env | dict(XDG_RUNTIME_DIR=temp, WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1",
                         WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER="pixman", NO_AT_BRIDGE="1",
                         XDG_SESSION_TYPE="wayland", XDG_CURRENT_DESKTOP="sway")
        stack.enter_context(child(["sway", "-c", conf], env, log))
        env["WAYLAND_DISPLAY"] = wait(lambda: next((p.name for p in runtime.glob("wayland-*")
                                                    if p.is_socket()), None), "private display")
        env["SWAYSOCK"] = str(wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "Sway IPC"))
        stack.enter_context(child(["wtype", "-s", "3600000"], env, log))
        pointer = subprocess.Popen(["mail-test-pointer"], env=env, stdin=subprocess.PIPE)
        try:
            env["MAIL_TEST_POINTER_FD"] = str(pointer.stdin.fileno())
            yield env
        finally:
            pointer.stdin.close()
            pointer.wait(5)


def frame(env):
    from io import BytesIO
    from PIL import Image
    data = subprocess.check_output(["grim", "-"], env=env, timeout=6)
    return Image.open(BytesIO(data)).convert("RGB")


def document_visible(env, color):
    return any(rgb == color and count >= 1000 for count, rgb in frame(env).getcolors(1500000))


def close_window(env, process):
    run("swaymsg", '[app_id="io.github.GanDesktop.Mail"] kill', env=env, stdout=subprocess.DEVNULL)
    assert process.wait(12) == 0


def point(env, x, y, pressed):
    # The shared test pointer takes absolute coordinates on an 1100×740 reference plane.
    line = f"{round(x * 1100 / 1440)} {round(y * 740 / 900)} {int(pressed)}\n"
    os.write(int(env["MAIL_TEST_POINTER_FD"]), line.encode("ascii"))


def click(env, x, y):
    point(env, x, y, True)
    point(env, x, y, False)


def save_draft(env, log, subject, body):
    data = Path(env["XDG_DATA_HOME"])
    url = "mailto:recipient@localhost?" + urlencode({"subject": subject, "body": body}, quote_via=quote)
    with child([BINARY, url], env, log) as app:
        wait(lambda: drafts(data).get(subject, {}).get("body") == body, "saved original draft")
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), "original draft window")
        close_window(env, app)


def open_only_draft(env, stage):
    header = (235, 50, 505, 95)
    def title():
        return frame(env).crop(header).tobytes()
    before = title()
    click(env, 70, 146)
    wait(lambda: title() != before, "draft folder opened")
    frame(env).save(f"/evidence/{stage}-drafts.png")
    folder_header = title()
    click(env, 400, 186)
    wait(lambda: title() != folder_header, "restored draft editor opened")
    frame(env).save(f"/evidence/{stage}-editor.png")


def upgraded(env, log):
    data = Path(env["XDG_DATA_HOME"])
    assert drafts(data)[SUBJECT]["body"] == BODY
    with child([BINARY], env, log) as app:
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), "upgraded mailbox window")
        run("wtype", "-k", "F5", env=env)
        wait(lambda: document_visible(env, COLOR), "installed Servo rendered the received HTML")
        frame(env).save("/evidence/installed-inbox.png")
        open_only_draft(env, "upgraded")
        run("wtype", "-M", "ctrl", "-k", "Return", "-m", "ctrl", env=env)
        wait(lambda: received(env, "recipient@localhost"), "send the saved draft from the editor")
        wait(lambda: SUBJECT not in drafts(data), "accepted draft cleared")
        close_window(env, app)
    save_draft(env, log, SENTINEL, "Keep this draft after uninstall.")


def user_phase(phase):
    env = os.environ.copy()
    with open("/evidence/" + phase + ".log", "w") as log, desktop(env, log) as gui:
        if phase == "before":
            save_draft(gui, log, SUBJECT, BODY)
        elif phase == "retained":
            assert drafts(Path(gui["XDG_DATA_HOME"]))[SENTINEL]["body"] == "Keep this draft after uninstall."
            with child([BINARY], gui, log) as app:
                wait(lambda: any(pid == app.pid for _, pid in windows(gui)), "reinstalled mailbox")
                open_only_draft(gui, "reinstalled")
                click(gui, 800, 440)
                run("wtype", "-M", "ctrl", "-k", "End", "-m", "ctrl", env=gui)
                run("wtype", " Retained after reinstall.", env=gui)
                wait(lambda: drafts(Path(gui["XDG_DATA_HOME"])).get(SENTINEL, {}).get("body", "").endswith(
                    "Retained after reinstall."), "edit the retained draft with the reinstalled application")
                close_window(gui, app)
        else:
            upgraded(gui, log)


def check(upgrade):
    assert os.geteuid() == 0 and Path("/installed-runtime.tsv").exists()
    evidence = Path("/evidence")
    user = pwd.getpwnam("mailqa")
    os.chown(evidence, user.pw_uid, user.pw_gid)
    shutil.copyfile("/installed-runtime.tsv", evidence / "runtime-packages.tsv")
    current = subprocess.check_output(["dpkg-deb", "-f", "/candidate.deb", "Version"], text=True).strip()
    assert subprocess.check_output(["dpkg-query", "-W", "-f=${Version}", "gds-mail"], text=True) == current
    previous = subprocess.check_output(["dpkg-deb", "-f", "/previous.deb", "Version"], text=True).strip()
    if upgrade:
        assert subprocess.run(["dpkg", "--compare-versions", current, "gt", previous]).returncode == 0
        run("dpkg", "-i", "/previous.deb")
    assert shutil.which("cargo") is None and not Path("/nix/store").exists()
    data = Path(user.pw_dir) / ".local/share"
    with local_server(False, extra_users=("recipient",)) as (account, ports, _):
        env = account | dict(HOME=user.pw_dir, XDG_DATA_HOME=str(data), LANG="C.UTF-8",
                             LC_ALL="C.UTF-8", PYTHONDONTWRITEBYTECODE="1")
        def phase(name):
            run("dbus-run-session", "--", sys.executable, "-B", __file__, name, env=env,
                user=user.pw_uid, group=user.pw_gid, extra_groups=[])
        phase("before")
        if upgrade:
            run("dpkg", "-i", "/candidate.deb")
        letter = EmailMessage(policy=policy.SMTP)
        letter["To"], letter["From"], letter["Subject"] = "reader@localhost", "recipient@localhost", "Installed reader"
        letter.set_content("Release fixture")
        letter.add_alternative('<p style="display:block;width:400px;height:100px;background:#2aa895">Installed HTML</p>', subtype="html")
        with smtplib.SMTP("127.0.0.1", ports["smtp"], timeout=6) as smtp:
            smtp.login("reader@localhost", env["GDS_MAIL_PASSWORD"])
            smtp.send_message(letter)
        phase("after")
        raw = wait(lambda: received(env, "recipient@localhost"), "upgraded package SMTP/IMAP round trip")
        msg = message_from_bytes(raw[0], policy=policy.default)
        assert len(raw) == 1 and msg["Subject"] == SUBJECT
        assert BODY in msg.get_body(preferencelist=("plain",)).get_content()
        assert SENTINEL in drafts(data)
        run("dpkg", "--purge", "gds-mail")
        assert not Path(BINARY).exists() and not Path("/usr/bin/gds-mail-servo-view").exists()
        assert SENTINEL in drafts(data)
        run("dpkg", "-i", "/candidate.deb")
        phase("retained")
    path = f"upgrade {previous} -> {current}" if upgrade else f"fresh install {current}"
    print(f"PASS Debian {path}, saved draft, received HTML, SMTP, purge and reinstall")


if __name__ == "__main__":
    if sys.argv[1] in ("fresh", "upgrade"):
        check(sys.argv[1] == "upgrade")
    else:
        user_phase(sys.argv[1])
