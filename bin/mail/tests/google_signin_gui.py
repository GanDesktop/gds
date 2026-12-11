"""Add a Google Workspace address in GDS Mail on a private desktop with a simulated provider."""

import json
import os
from pathlib import Path
import secrets
import shlex
import subprocess
import sys
import tempfile
from urllib.parse import parse_qs, urlsplit

from desktop_open import wait, windows
from oauth_binding import Lab, USER, bindings
from oauth_signin_portal import portal
from private_controls import private_controls
from settings_controls import activate, has, key, named, shot
from workspace_settings import main as desktop


CLIENT = "gds-test-desktop.apps.googleusercontent.com"
BUTTON = "Sign in with Google"


def worker(home, args):
    """Inspect the real provider request before the existing fixture routes it to loopback."""
    os.environ["GDS_MAIL_NETWORK"] = json.dumps(
        {"mode": "direct", "ca_file": str(home / "loopback.pem")}
    )
    if len(args) == 3:
        raw = sys.stdin.buffer.read()
        obj = json.loads(raw)
        secret = (home / "expected-secret").read_text()
        if obj["url"] == "https://oauth2.googleapis.com/token":
            form = obj["form"]
            assert form["client_id"] == CLIENT and form["client_secret"] == secret
            assert form["code_verifier"] and form["grant_type"] == "authorization_code"
            (home / "token-post").touch()
        else:
            assert obj["url"].startswith(
                "https://gmail.googleapis.com/gmail/v1/users/me/profile?"
            )
            assert secret.encode() not in raw and obj["bearer"]
            (home / "profile-get").touch()
        body = tempfile.TemporaryFile()
        body.write(raw)
        body.seek(0)
        os.dup2(body.fileno(), 0)
    router = home / "fixture-worker"
    os.execv(router, [str(router), *args])


def google_request(home, uri):
    url = urlsplit(uri)
    assert (url.scheme, url.netloc, url.path) == (
        "https",
        "accounts.google.com",
        "/o/oauth2/v2/auth",
    )
    q = parse_qs(url.query)
    assert q["client_id"] == [CLIENT] and q["login_hint"] == [USER]
    assert (
        q["code_challenge_method"] == ["S256"]
        and len(q["code_challenge"][0]) == 43
    )
    assert q["state"] and q["response_type"] == ["code"]
    assert urlsplit(q["redirect_uri"][0]).hostname == "127.0.0.1"
    secret = json.loads((home / "registration.json").read_text())[
        "installed"
    ]["client_secret"]
    assert "client_secret" not in q and secret not in uri


def session(root, binary):
    import accounts

    home = root / "home"
    config = home / "registration.json"
    with private_controls(root, "google-signin.log") as (
        env,
        stack,
        launch,
        ui,
        evidence,
        _,
    ):
        lab = stack.enter_context(Lab(home).serve())
        stack.enter_context(accounts.keyring(secrets.token_hex(16)))
        bindings(lab)
        observer = home / "observe-worker"
        command = shlex.join(
            [sys.executable, "-B", str(Path(__file__).resolve()), "--worker", str(home)]
        )
        observer.write_text("#!/bin/sh\nexec " + command + ' "$@"\n')
        observer.chmod(0o700)
        cfg = {k: v for k, v in env.items() if not k.startswith("GDS_MAIL_")}
        cfg.update(
            GDS_MAIL_GOOGLE_OAUTH_FILE=str(config), GDS_MAIL_PYTHON=str(observer)
        )
        launch([sys.executable, "-B", __file__, "--portal", str(home)])
        wait(lambda: (home / "portal-ready").exists(), "private OpenURI portal")
        proc = launch([binary, "--new-instance", "--offline"], cfg)
        wait(
            lambda: any(pid == proc.pid for _, pid in windows(env)),
            "native GDS Mail window",
        )
        activate(ui, "Add an account")
        wait(lambda: named(ui, BUTTON), "Google action next to the email field")
        ui.click("Email address", roles=(None, "text", "entry"), field=True)
        key(env, USER)
        shot(env, evidence, "google-add-account")
        activate(ui, BUTTON)
        wait(
            lambda: has(ui, "Google sign-in hasn’t been configured"),
            "localized unavailable registration",
        )
        assert not (home / "browser-open").exists()
        advanced = "Advanced · Use a custom Google registration"

        def hidden_registration():
            return not named(ui, "Desktop client ID") and not named(
                ui, "Desktop registration secret, if required"
            )

        assert hidden_registration()
        shot(env, evidence, "google-standard")
        activate(ui, advanced)
        assert named(ui, "Desktop client ID") and named(
            ui, "Desktop registration secret, if required"
        )
        activate(ui, "Use standard Google sign-in")
        assert hidden_registration()

        secret = secrets.token_urlsafe(28)
        (home / "expected-secret").write_text(secret)
        config.write_text(
            json.dumps({"installed": {"client_id": CLIENT, "client_secret": secret}})
        )
        (home / "hold").touch()
        activate(ui, BUTTON)
        wait(lambda: (home / "browser-open").exists(), "validated PKCE request")
        activate(ui, "Cancel")
        wait(lambda: has(ui, "Browser sign-in cancelled"), "cancelled authorization")
        assert not (home / "token-post").exists()
        (home / "hold").unlink()
        (home / "browser-open").unlink()
        lab.profile_disabled = True
        activate(ui, BUTTON)
        wait(lambda: has(ui, "Google reports that the Gmail API is disabled"), "disabled API feedback")
        assert not lab.imap_auth
        lab.profile_disabled = False
        activate(ui, BUTTON)
        wait(
            lambda: lab.imap_auth == [USER],
            "Firefox callback, token exchange, Google identity and IMAP authentication",
        )

        def saved():
            result = subprocess.run(
                [binary, "accounts", "list"],
                env=cfg,
                capture_output=True,
                text=True,
                check=True,
                timeout=6,
            )
            rows = json.loads(result.stdout)["accounts"]
            assert len(rows) <= 1
            return rows and rows[0]

        initial = wait(saved, "saved Google mailbox")
        settings = initial["settings"]
        wait(lambda: named(ui, "Accounts · " + USER), "activated Workspace mailbox")
        shot(env, evidence, "google-account-connected")
        assert settings["from"] == USER and settings["oauth"] == {
            "provider": "google",
            "client_id": CLIENT,
        }
        assert [settings[p]["host"] for p in ("imap", "smtp")] == [
            "imap.gmail.com",
            "smtp.gmail.com",
        ]
        assert (
            secret not in json.dumps(settings)
            and (home / "token-post").exists()
            and (home / "profile-get").exists()
        )
        assert lab.scope["google"] == ["https://mail.google.com/"] and lab.profiles == [
            USER
        ]

        def reauthorize(installed_id, installed_secret, expected_secret, revision):
            config.write_text(
                json.dumps(
                    {
                        "installed": {
                            "client_id": installed_id,
                            "client_secret": installed_secret,
                        }
                    }
                )
            )
            (home / "expected-secret").write_text(expected_secret)
            ui.click("Accounts · " + USER)
            ui.click("Edit account")
            assert hidden_registration()
            activate(ui, BUTTON)
            wait(
                lambda: saved()["revision"] > revision, "reauthorized existing account"
            )
            row = saved()
            assert (
                row["id"] == initial["id"]
                and row["settings"]["oauth"]["client_id"] == CLIENT
            )
            return row["revision"]

        rotated = secrets.token_urlsafe(28)
        revision = reauthorize(CLIENT, rotated, rotated, initial["revision"])
        reauthorize(
            "another-desktop.apps.googleusercontent.com",
            secrets.token_urlsafe(28),
            rotated,
            revision,
        )
        assert lab.imap_auth == [USER] * 3
        print(
            "PASS native Google sign-in, missing registration, advanced fields and cancellation; private Firefox, PKCE, token-only registration secret, verified Workspace identity, IMAP and saved account. Reauthorization used the rotated same-ID secret and preserved the original registration after the installed ID changed."
        )


if __name__ == "__main__":
    if sys.argv[1] == "--portal":
        portal(Path(sys.argv[2]), google_request)
    elif sys.argv[1] == "--worker":
        worker(Path(sys.argv[2]), sys.argv[3:])
    else:
        desktop(script=__file__, exercise=session)
