"""Verify that the in-window address book returns to the same editable draft."""

import json
import sqlite3
import subprocess

from desktop_open import local_server, wait, windows
from private_controls import private_controls
from settings_controls import activate
from workspace_settings import main as desktop


def session(root, binary):
    subject = "Address book navigation"
    body = "Keep this unsent paragraph."
    name = "Quinn Cypress"
    email = "quinn@example.test"
    with (
        private_controls(root, "contacts.log") as (env, _, launch, ui, evidence, _),
        local_server(False) as (server, _, _),
    ):
        app_env = env | {k: v for k, v in server.items() if k.startswith("GDS_MAIL_")}
        app = launch([binary], app_env)

        def single_window():
            return len([pid for _, pid in windows(env) if pid == app.pid]) == 1

        def write(label, value):
            ui.click(label, field=True)
            subprocess.run(["wtype", "--", value], env=env, check=True)

        def picture(name):
            if "GDS_MAIL_TEST_ARTIFACT_DIR" in env:
                subprocess.run(["grim", evidence / name], env=env, check=True)

        def draft(expected_recipient=None):
            folder = root / "data/gds-mail/drafts"
            for db in folder.glob("*.sqlite3"):
                with sqlite3.connect(db) as conn:
                    rows = conn.execute("SELECT id,fields FROM drafts").fetchall()
                if len(rows) == 1:
                    key, data = rows[0]
                    fields = json.loads(data)
                    if fields["subject"] == subject and fields["body"] == body:
                        if (
                            expected_recipient is None
                            or expected_recipient in fields["to"]
                        ):
                            return key
            return None

        wait(single_window, "mailbox window")
        activate(ui, "Compose")
        write("Subject", subject)
        write("Message", body)
        original = wait(draft, "original draft saved")
        ui.click("More draft actions")
        ui.click("Address book", rightmost=True)
        ui.click("New contact")
        assert single_window()
        write("Name", name)
        write("Email addresses, one per line", email)
        ui.click("Save")
        wait(
            lambda: any(email in label for _, label, _ in ui.widgets()), "saved contact"
        )
        picture("address-book.png")
        ui.click("Directories")
        ui.click("Connect CardDAV address book")
        wait(
            lambda: any(
                label == "Address book collection URL" for _, label, _ in ui.widgets()
            ),
            "CardDAV connection form",
        )
        picture("carddav-form.png")
        ui.click("Back")
        write("To", "Quinn")
        ui.click(
            wait(
                lambda: next(
                    (label for _, label, _ in ui.widgets() if email in label), None
                ),
                "recipient completion from the new contact",
            )
        )
        assert wait(lambda: draft(email), "edited original draft") == original
        assert single_window()
        picture("restored-draft.png")
        print(
            "One native window retained the draft, contact editor, CardDAV setup and recipient completion."
        )


if __name__ == "__main__":
    desktop(script=__file__, exercise=session)
