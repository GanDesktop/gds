"""Open an attached EML and close its parent in a new private native desktop session."""

from email.message import EmailMessage
from email import policy
import os
from pathlib import Path

from desktop_open import run, wait, windows
from private_controls import private_controls
from settings_controls import named, shot
from workspace_settings import main


def exercise(root, binary):
    inner = EmailMessage()
    inner["Subject"] = "Enclosed letter"
    inner.set_content("This letter stays open independently.")
    outer = EmailMessage()
    outer["Subject"] = "Envelope letter"
    outer.set_content("Open the attached message.")
    outer.add_attachment(inner, filename="enclosed.eml")
    envelope = root / "envelope.eml"
    envelope.write_bytes(outer.as_bytes(policy=policy.SMTP))

    with private_controls(root, "document-windows.log", size=(1100, 740)) as session:
        env, _, launch, ui, evidence, _ = session
        app_env = env.copy()
        if libraries := env.get("GDS_MAIL_TEST_APP_LIBS"):
            app_env["LD_LIBRARY_PATH"] = libraries
        # A configured sender makes the inbox inspect its durable queue even when offline.
        # Opening local files must leave both the queue and the draft store unopened.
        app_env.update(GDS_MAIL_SMTP_HOST="127.0.0.1", GDS_MAIL_SMTP_USER="reader@localhost")
        app = launch([binary, envelope], app_env)
        wait(lambda: windows(env) == [("Envelope letter", app.pid)], "outer document window")
        previous = None

        def attachments_ready():
            nonlocal previous
            node = next((node for _, name, node in ui.widgets() if name == "Attachments (1)"), None)
            bounds = node and ui.call(node, "org.a11y.atspi.Component", "GetExtents", "u", (1,))
            settled = bool(
                bounds and bounds[2] > 0 and bounds[3] > 0 and previous == bounds
            )
            previous = bounds
            return settled

        wait(attachments_ready, "attachment list button after sidebar layout")
        ui.click("Attachments (1)")
        preview = wait(
            lambda: next(
                (name for _, name, _ in ui.widgets() if name.startswith("Preview ") and "enclosed.eml" in name),
                None,
            ),
            "attached email preview",
        )
        ui.click(preview)
        wait(
            lambda: sorted(windows(env)) == [("Enclosed letter", app.pid), ("Envelope letter", app.pid)],
            "two document windows in the same application",
        )
        run("swaymsg", '[title="^Envelope letter$"] kill', env=env)
        wait(lambda: windows(env) == [("Enclosed letter", app.pid)], "enclosed document remains")
        run("wtype", "-k", "F1", env=env)
        wait(lambda: named(ui, "Workspace"), "remaining document accepts keyboard input")
        shot(env, evidence, "independent-enclosed-letter")
        run("swaymsg", '[title="^Enclosed letter$"] kill', env=env)
        wait(lambda: app.poll() is not None, "last local document exits")
        assert app.returncode == 0
        data = Path(app_env["XDG_DATA_HOME"]) / "gds-mail"
        assert not (data / "outbox" / "queue.sqlite3").exists(), "reading EML opened the outbox"
        assert not list((data / "drafts").glob("*.sqlite3")), "reading EML restored the composer"
        print("PASS enclosed EML survives its parent, accepts keyboard input, and exits on last close.", flush=True)


if __name__ == "__main__":
    if libraries := os.environ.pop("LD_LIBRARY_PATH", None):
        os.environ["GDS_MAIL_TEST_APP_LIBS"] = libraries
    if evidence := os.environ.get("J23_EVIDENCE"):
        os.environ["GDS_MAIL_TEST_ARTIFACT_DIR"] = str(Path(evidence) / "document-windows")
    main(__file__, exercise)
