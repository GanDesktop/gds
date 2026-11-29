"""Read, reply and submit with the keyboard and real Orca on a private Wayland desktop."""

import contextlib
import imaplib
from email import message_from_bytes, policy
from email.message import EmailMessage
import os
from pathlib import Path
from sqlite3 import connect
import smtplib
import subprocess
import sys
import threading

from desktop_open import drafts, local_server, wait, windows
from receipts import received
from workspace_settings import main as private_desktop


def start_accessible_desktop(env, runtime, conf, launch):
    launch(["sway", "-c", conf])
    env["WAYLAND_DISPLAY"] = wait(
        lambda: next(
            (p.name for p in runtime.glob("wayland-*") if p.is_socket()), None
        ),
        "private Wayland",
    )
    env["SWAYSOCK"] = str(
        wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "private Sway IPC")
    )
    launch(["wtype", "-s", "3600000"])
    launch(
        [
            env["GDS_MAIL_ATSPI_LAUNCHER"],
            "--launch-immediately",
            "--a11y=1",
            "--screen-reader=1",
        ]
    )

    def get_bus():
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
            text=True,
            capture_output=True,
        )
        return r.stdout.split("'")[1] if r.returncode == 0 and "'" in r.stdout else None

    env["AT_SPI_BUS_ADDRESS"] = wait(get_bus, "private accessibility bus")
    launch([Path(env["GDS_MAIL_ATSPI_LAUNCHER"]).with_name("at-spi2-registryd")])
    wait(
        lambda: (
            "true"
            in subprocess.run(
                [
                    "gdbus",
                    "call",
                    "--address",
                    env["AT_SPI_BUS_ADDRESS"],
                    "--dest",
                    "org.freedesktop.DBus",
                    "--object-path",
                    "/org/freedesktop/DBus",
                    "--method",
                    "org.freedesktop.DBus.NameHasOwner",
                    "org.a11y.atspi.Registry",
                ],
                env=env,
                text=True,
                capture_output=True,
            ).stdout
        ),
        "private AT-SPI registry",
    )


def start_audio(env, root, runtime, launch):
    # A private null sink accepts eSpeak audio without using the host speakers.
    audio = runtime / "pulse-socket"
    env["PULSE_SERVER"] = f"unix:{audio}"
    launch(
        [
            "pulseaudio",
            "-n",
            "--daemonize=no",
            "--exit-idle-time=-1",
            "-L",
            "module-null-sink sink_name=mail_test",
            "-L",
            f"module-native-protocol-unix socket={audio}",
        ]
    )
    wait(audio.is_socket, "private PulseAudio sink")
    dispatcher = runtime / "speech.sock"
    env["SPEECHD_ADDRESS"] = f"unix_socket:{dispatcher}"
    env["PYTHONPATH"] = os.pathsep.join(
        filter(None, (env["GDS_MAIL_SPEECHD_PYTHON"], env.get("PYTHONPATH")))
    )
    config = root / "speech-config"
    config.mkdir()
    module = (
        Path(env["GDS_MAIL_SPEECHD"]) / "etc/speech-dispatcher/modules/espeak-ng.conf"
    )
    (config / "speechd.conf").write_text(
        f'AddModule "espeak-ng" "sd_espeak-ng" "{module}"\n'
        'DefaultModule espeak-ng\nAudioOutputMethod "pulse"\n'
    )
    launch(
        [
            "speech-dispatcher",
            "-s",
            "-S",
            dispatcher,
            "-t",
            "0",
            "-C",
            config,
            "-P",
            runtime / "speech.pid",
            "-L",
            root,
        ]
    )
    wait(dispatcher.is_socket, "private Speech Dispatcher")


def start_orca(root, speech, launch, stack):
    # Orca line-buffers terminal output. Capture each utterance before sending the next key.
    master, slave = os.openpty()
    stream = stack.enter_context(os.fdopen(master, "rb", buffering=0))
    output = stack.enter_context(speech.open("wb", buffering=0))

    def record():
        try:
            while chunk := stream.read(65536):
                output.write(chunk)
        except OSError:
            pass  # The tty has closed.

    thread = threading.Thread(target=record, daemon=True)
    thread.start()
    stack.callback(thread.join, 5)
    stack.callback(os.close, slave)
    launch(
        [
            "bwrap",
            "--unshare-user",
            "--unshare-pid",
            "--die-with-parent",
            "--ro-bind",
            "/",
            "/",
            "--dev-bind",
            "/dev",
            "/dev",
            "--proc",
            "/proc",
            "--bind",
            root,
            root,
            "--",
            "orca",
            "--debug-file",
            os.ttyname(slave),
        ]
    )


def session(root, binary):
    runtime = root / "runtime"
    env = dict(
        os.environ,
        LANGUAGE="en",
        LANG="C.UTF-8",
        LC_ALL="C.UTF-8",
        GSETTINGS_BACKEND="memory",
        XDG_SESSION_TYPE="wayland",
        PIPEWIRE_RUNTIME_DIR=str(runtime),
        PULSE_SERVER="unix:" + str(runtime / "no-audio"),
    )
    env.pop("NO_AT_BRIDGE", None)
    assert (
        env["XDG_RUNTIME_DIR"] == str(runtime)
        and str(runtime) in env["DBUS_SESSION_BUS_ADDRESS"]
    )
    evidence = Path(env.get("GDS_MAIL_TEST_ARTIFACT_DIR", str(root)))
    evidence.mkdir(parents=True, exist_ok=True)
    speech = evidence / "orca.log"
    conf = root / "sway.conf"
    conf.write_text("output * mode 1100x740\ndefault_border none\n")

    with contextlib.ExitStack() as stack:
        log = stack.enter_context((evidence / "desktop.log").open("w"))

        def launch(args):
            proc = subprocess.Popen(args, env=env, stdout=log, stderr=log)

            def stop():
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(6)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()

            stack.callback(stop)
            return proc

        def key(*args):
            subprocess.run(["wtype", *args], env=env, check=True, timeout=5)

        def said(words, offset=0):
            def find():
                if not speech.exists():
                    return False
                with speech.open("rb") as transcript:
                    transcript.seek(offset)
                    lines = transcript.read().decode(errors="replace").splitlines()
                return any(
                    "SPEECH OUTPUT:" in line and words.lower() in line.lower()
                    for line in lines
                )

            try:
                wait(find, f"Orca did not speak {words!r}")
            except AssertionError:
                subprocess.run(["grim", evidence / "unspoken.png"], env=env, timeout=5)
                raise

        def press_and_hear(chord, *words):
            offset = speech.stat().st_size
            key(*chord)
            for phrase in words:
                said(phrase, offset)

        start_accessible_desktop(env, runtime, conf, launch)
        start_audio(env, root, runtime, launch)
        start_orca(root, speech, launch, stack)
        said("Screen reader on.")
        assert (
            "Using speech server factory: speechdispatcherfactory"
            in speech.read_text(errors="replace")
        )

        account, ports, _ = stack.enter_context(
            local_server(False, extra_users=("billing",))
        )
        env.update({k: v for k, v in account.items() if k.startswith("GDS_MAIL_")})
        app = launch([binary])
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), "mail window")
        letter = EmailMessage(policy=policy.SMTP)
        letter["From"], letter["To"], letter["Subject"] = (
            "billing@localhost",
            "reader@localhost",
            "November invoice",
        )
        letter.set_content("Short alternate text.")
        letter.add_alternative(
            "<h1>Invoice details</h1><p>Balance due <b>128.40</b> EUR</p>"
            '<blockquote><p>Pay by Friday</p></blockquote><a href="https://billing.example.test/statement">Read statement</a>'
            '<p><a href="mailto:billing@localhost?subject=Ask%20billing">Ask billing</a></p>',
            subtype="html",
        )
        letter.add_attachment(
            b"fixture",
            maintype="application",
            subtype="octet-stream",
            filename="charges.bin",
        )
        with smtplib.SMTP("127.0.0.1", ports["smtp"]) as smtp:
            smtp.send_message(letter)
        key("-k", "F5")
        # The cache is an independent synchronization witness before assigning list focus.
        db = Path(env["XDG_DATA_HOME"]) / "gds-mail/inbox.sqlite3"

        def synchronized():
            if not db.exists():
                return False
            with contextlib.closing(connect(f"{db.as_uri()}?mode=ro", uri=True)) as c:
                return c.execute(
                    "SELECT 1 FROM imap_headers WHERE instr(header,?)>0",
                    (str(letter["Subject"]).encode(),),
                ).fetchone()

        wait(synchronized, "F5 synchronized the external submission")

        # The database commit can precede the native frame that publishes the new list.
        probe_env = env | {
            "GI_TYPELIB_PATH": os.pathsep.join(
                filter(
                    None, (env["GDS_MAIL_ATSPI_TYPELIB"], env.get("GI_TYPELIB_PATH"))
                )
            )
        }
        wait(
            lambda: (
                subprocess.run(
                    [
                        env["GDS_MAIL_ACCESSIBILITY_PYTHON"],
                        "-B",
                        __file__,
                        "--folder-ready",
                        str(app.pid),
                    ],
                    env=probe_env,
                    capture_output=True,
                    timeout=10,
                ).returncode
                == 0
            ),
            "visible inbox synchronization result",
        )
        # Sync can already have focused the row. Approach it from another named control
        # so Orca has an actual focus change to announce in either startup order.
        press_and_hear(["-M", "ctrl", "-k", "k", "-m", "ctrl"], "Search")
        key("-k", "F6")
        for item in ("November invoice", "unread", "Attachment"):
            said(item)
        # Another client flags the focused row. Reading must still open this same message
        # when the refresher has replaced the list's snapshot.
        with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=6) as peer:
            peer.login("reader@localhost", env["GDS_MAIL_PASSWORD"])
            peer.select("INBOX")
            assert peer.store("1", "+FLAGS", r"(\Flagged)")[0] == "OK"
        key("-k", "F5")

        def flag_synced():
            with contextlib.closing(connect(f"{db.as_uri()}?mode=ro", uri=True)) as c:
                return c.execute(
                    "SELECT 1 FROM imap_headers WHERE instr(flags, 'Flagged') > 0"
                ).fetchone()

        wait(flag_synced, "flag refreshed from the other IMAP client")
        press_and_hear(["-k", "Return"], "Message reader")
        press_and_hear(["-k", "F7"], "Invoice details")
        press_and_hear(["-k", "Down"], "128.40")
        press_and_hear(["-k", "Down"], "Quotation", "Pay by Friday")
        press_and_hear(
            ["-k", "Down"], "Read statement", "billing.example.test/statement"
        )
        subprocess.run(
            ["grim", evidence / "reading.png"], env=env, check=True, timeout=5
        )
        press_and_hear(["-k", "End"], "Ask billing", "mailto:billing@localhost")
        press_and_hear(["-k", "Home"], "Invoice details")
        press_and_hear(["-M", "shift", "-k", "Tab", "-m", "shift"], "Attachments")
        press_and_hear(["-k", "Tab"], "Invoice details")
        press_and_hear(["-k", "Tab"], "Synchronization activity")
        press_and_hear(["-k", "F6"], "November invoice", "Attachment")
        press_and_hear(["-k", "Return"], "Message reader")
        press_and_hear(["-M", "ctrl", "-k", "r", "-m", "ctrl"], "Write your message")
        wait(
            lambda: "Re: November invoice" in drafts(Path(env["XDG_DATA_HOME"])),
            "reply draft",
        )
        key("Payment confirmed.")
        key("-M", "ctrl", "-k", "Return", "-m", "ctrl")
        raw = wait(
            lambda: received(env, "billing@localhost"),
            "keyboard reply received through IMAP",
        )
        msg = message_from_bytes(raw[0], policy=policy.default)
        assert len(raw) == 1 and msg["Subject"] == "Re: November invoice"
        assert (
            "Payment confirmed."
            in msg.get_body(preferencelist=("plain",)).get_content()
        )
        press_and_hear(["-k", "F6"], "November invoice")
        press_and_hear(["-k", "Return"], "Message reader")
        press_and_hear(["-k", "F7"], "Invoice details")
        press_and_hear(["-k", "End"], "Ask billing")
        key("-k", "Return")
        wait(
            lambda: (
                drafts(Path(env["XDG_DATA_HOME"])).get("Ask billing", {}).get("to")
                == "billing@localhost"
            ),
            "mailto passage opened an addressed draft",
        )
        print(
            "PASS Orca spoke the unread row, attachment, amount, quotation and full link; keyboard reply delivered exactly once"
        )


if __name__ == "__main__" and sys.argv[1:2] == ["--folder-ready"]:
    sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/e2e"))
    from guest import application, walk

    sys.exit(
        0
        if any(
            "Folder synced" in (node.get_name() or "")
            for node in walk(application(int(sys.argv[2])))
        )
        else 1
    )
elif __name__ == "__main__":
    private_desktop(__file__, session)
