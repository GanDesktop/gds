"""Install, authorize, run, revoke and upgrade local JSON extensions using the native UI."""

import imaplib
import json
import os
from email.message import EmailMessage
from email import policy
from pathlib import Path
import smtplib
import sqlite3
import subprocess

from desktop_open import local_server, wait, windows
from private_controls import private_controls
from workspace_settings import main as desktop


def session(root, binary):
    with private_controls(root, "extension-window.log") as (
        env,
        stack,
        launch,
        ui,
        evidence,
        log,
    ):
        server, ports, _ = stack.enter_context(
            local_server(False, extra_users=("peer",))
        )
        cfg = env | {k: v for k, v in server.items() if k.startswith("GDS_MAIL_")}
        cfg["GDS_MAIL_SENT_MODE"] = "server"
        if ld := os.environ.get("GDS_TEST_EXT_LD"):
            cfg["LD_LIBRARY_PATH"] = ld
        renderer = (
            Path(__file__).resolve().parents[3]
            / "target/servo-view/debug/gds-mail-servo-view"
        )
        if renderer.is_file():
            cfg["GDS_MAIL_SERVO_VIEW"] = str(renderer)
        file = root / "workflows.json"
        sample = (
            Path(__file__).resolve().parents[1]
            / "examples/extensions/correspondence.json"
        )
        source = json.loads(sample.read_text())
        file.write_text(json.dumps(source))
        incoming = EmailMessage()
        incoming["From"] = "Support <peer@localhost>"
        incoming["To"] = "reader@localhost"
        incoming["Subject"] = "Press correction 24"
        incoming["Message-ID"] = "<case-24@localhost>"
        incoming.set_content("Body private to this letter.")
        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as imap:
            imap.login("reader@localhost", cfg["GDS_MAIL_PASSWORD"])
            assert (
                imap.append("INBOX", None, None, incoming.as_bytes(policy=policy.SMTP))[
                    0
                ]
                == "OK"
            )
        app = launch([binary], cfg)
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), "formal inbox")

        def names():
            return [n for _, n, _ in ui.widgets()]

        def contains(p):
            return next((n for n in names() if p in n), None)

        def click_match(v):
            ui.click(wait(lambda: contains(v), v))

        def picture(v):
            subprocess.run(
                ["grim", evidence / (v + ".png")], env=env, timeout=5, check=True
            )

        def present():
            return len(delivered("Acknowledgement of receipt"))

        def delivered(subject):
            with imaplib.IMAP4("127.0.0.1", ports["imap"]) as imap:
                imap.login("peer@localhost", cfg["GDS_MAIL_PASSWORD"])
                imap.select("INBOX", readonly=True)
                return imap.uid("search", None, "SUBJECT", f'"{subject}"')[1][0].split()

        def flags():
            with sqlite3.connect(root / "data/gds-mail/extensions.sqlite3") as db:
                return db.execute(
                    "select enabled,read_headers,send_mail from extensions"
                ).fetchone()

        subprocess.run(["wtype", "-k", "F5"], env=env, check=True)
        click_match("Press correction 24")
        ui.click("More message actions")
        ui.click("Use a mail extension")
        wait(
            lambda: any(title == "Mail extensions" for title, _ in windows(env)),
            "extension manager",
        )
        ui.click("Local extension JSON file", field=True)
        subprocess.run(["wtype", "-"], input=str(file), text=True, env=env, check=True)
        ui.click("Review extension")
        wait(
            lambda: contains("Requests access to selected message headers"),
            "permission review",
        )
        picture("manifest-review")
        ui.click("Install this version")
        wait(lambda: flags() == (0, 0, 0), "new grants off")
        ui.click("Enable extension")
        wait(
            lambda: contains("Disable extension") and flags() == (1, 0, 0),
            "enabled in UI",
        )
        ui.click("Allow reading selected headers")
        wait(
            lambda: contains("Revoke header access") and flags() == (1, 1, 0),
            "header permission enabled",
        )
        ui.click("Show correspondence reference")
        wait(lambda: contains("Message-ID: <case-24@localhost>"), "selected reference")
        assert not contains("Body private to this letter.")
        picture("allowed-headers")
        ui.click("Revoke header access")
        wait(lambda: flags() == (1, 0, 0), "revoked read grant")
        ui.click("Show correspondence reference")
        assert not contains("Message-ID: <case-24@localhost>")
        ui.click("Allow reading selected headers")
        wait(
            lambda: contains("Revoke header access") and flags() == (1, 1, 0),
            "header permission enabled",
        )
        ui.click("Allow confirmed sending")
        wait(
            lambda: contains("Revoke sending") and flags() == (1, 1, 1),
            "sending permission enabled",
        )
        # Backup snapshots the reviewed manifest. A restored account must grant its own permissions.
        bundle = root / "extensions-mail.zip"
        subprocess.run(
            [binary, "backup", "create", bundle], env=cfg, stdout=log, check=True
        )
        other = root / "another-device"
        other.mkdir()
        restored = cfg | {"XDG_DATA_HOME": str(other)}
        subprocess.run(
            [binary, "backup", "restore", bundle, "--confirm"],
            env=restored,
            stdout=log,
            check=True,
        )
        subprocess.run(
            [binary, "backup", "activate"], env=restored, stdout=log, check=True
        )
        with sqlite3.connect(other / "gds-mail/extensions.sqlite3") as conn:
            saved = conn.execute(
                "select manifest,enabled,read_headers,send_mail from extensions"
            ).fetchone()
            assert json.loads(saved[0]) == source and saved[1:] == (0, 0, 0)
        assert flags() == (1, 1, 1)
        ui.click("Acknowledge receipt")
        wait(
            lambda: (
                contains("peer@localhost") and contains("Thank you for your message.")
            ),
            "send preview",
        )
        assert present() == 0
        picture("send-preview")
        ui.click("Cancel")
        assert present() == 0
        ui.click("Acknowledge receipt")
        ui.click("Confirm and send")
        wait(lambda: present() == 1, "one confirmed SMTP delivery")
        wait(
            lambda: contains("Accepted for delivery"), "confirmed submission completed"
        )
        ui.click("Revoke sending")
        wait(lambda: flags() == (1, 1, 0), "revoked send grant")
        ui.click("Acknowledge receipt")
        assert "Confirm and send" not in names() and present() == 1
        ui.click("Disable extension")
        wait(lambda: flags() == (0, 1, 0), "disabled extension")
        source["api_version"] = 9
        source["version"] = "2.0"
        source["actions"] = {"new-format": True}
        file.write_text(json.dumps(source))
        ui.click("Review extension")
        ui.click("Install this version")
        wait(
            lambda: contains("Incompatible API") and flags() == (0, 0, 0),
            "future API quarantined",
        )
        ui.click("Enable extension")
        assert flags() == (0, 0, 0)
        picture("incompatible")
        subprocess.run(
            ["swaymsg", "-t", "command", '[title="^Mail extensions$"] kill'],
            env=env,
            stdout=log,
            check=True,
        )
        wait(
            lambda: not any(title == "Mail extensions" for title, _ in windows(env)),
            "back to unchanged inbox",
        )
        b = root / "normal-body"
        b.write_text("Ordinary correspondence")
        subprocess.run(
            [
                binary,
                "send",
                "--to",
                "peer@localhost",
                "--subject",
                "Ordinary mail",
                "--body-file",
                b,
            ],
            env=cfg,
            check=True,
            stdout=log,
            stderr=log,
        )
        assert len(delivered("Ordinary mail")) == 1 and present() == 1
        incoming.replace_header("Subject", "Ordinary reply after upgrade")
        incoming.replace_header("Message-ID", "<fresh-after-disable@localhost>")
        with smtplib.SMTP("127.0.0.1", ports["smtp"]) as smtp:
            smtp.login("peer@localhost", cfg["GDS_MAIL_PASSWORD"])
            smtp.send_message(incoming)
        subprocess.run(["wtype", "-k", "F5"], env=env, check=True)
        click_match("Ordinary reply after upgrade")
        wait(
            lambda: "Ordinary reply after upgrade" in names(),
            "new ordinary IMAP letter opened",
        )
        picture("normal-mail")

        print(
            "PASS native package review, separate grants and revocation, current mail headers, cancellation, one confirmed SMTP delivery, incompatible upgrade and independent regular send/read",
            flush=True,
        )


if __name__ == "__main__":
    if ld := os.environ.pop("LD_LIBRARY_PATH", None):
        os.environ["GDS_TEST_EXT_LD"] = ld
    desktop(__file__, session)
