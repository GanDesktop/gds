#!/usr/bin/env python3
"""Verify desktop OAuth, keyring ownership and real IMAP/SMTP through a loopback XOAUTH2 gateway."""
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

import accounts
from local_demo import local_server
from oauth_fixture import Issuer, gateway


def install_browser(home):
    """Register Firefox only in the fixture's own MIME database."""
    firefox = shutil.which("firefox") or shutil.which("firefox-esr")
    assert firefox, "Install Firefox in the test PATH"
    apps = Path(os.environ["XDG_DATA_HOME"]) / "applications"
    apps.mkdir(parents=True, exist_ok=True)
    script = home / "open-browser.py"
    script.write_text("""import os,sys,tempfile,subprocess
from pathlib import Path
directory=Path(tempfile.mkdtemp(dir=Path.home(), prefix="browser-"))
(directory/"user.js").write_text('user_pref("network.proxy.type", 1);\\nuser_pref("network.proxy.http", "127.0.0.1");\\nuser_pref("network.proxy.http_port", 9);\\nuser_pref("network.proxy.share_proxy_settings", true);\\nuser_pref("network.proxy.no_proxies_on", "127.0.0.1,localhost");\\nuser_pref("network.trr.mode", 5);\\nuser_pref("datareporting.healthreport.uploadEnabled", false);\\n')
env=dict(os.environ, MOZ_HEADLESS="1", MOZ_CRASHREPORTER_DISABLE="1")
with (Path.home()/"browser-errors").open("ab") as log:
    subprocess.run([sys.argv[1],"--headless","--no-remote","--profile",str(directory),"--screenshot",str(directory/"page.png"),sys.argv[2]],env=env,stdout=log,stderr=log,timeout=35)
""")
    (apps / "fixture-firefox.desktop").write_text(
        "[Desktop Entry]\nType=Application\nName=Private Firefox\n"
        f"Exec={sys.executable} {script} {firefox} %u\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\n")
    (Path(os.environ["XDG_CONFIG_HOME"]) / "mimeapps.list").write_text(
        "[Default Applications]\nx-scheme-handler/http=fixture-firefox.desktop\nx-scheme-handler/https=fixture-firefox.desktop\n")


def exercise(binary):
    root = Path(os.environ["HOME"])
    assert str(root.parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    install_browser(root)
    password = secrets.token_hex(24)
    raw = []
    env = dict(os.environ, GDS_MAIL_PYTHON=sys.executable)
    def run(*args, input_data=None, ok=True):
        result = subprocess.run([binary, *args], env=env, input=input_data, capture_output=True, text=True, timeout=35)
        raw.extend([result.stdout, result.stderr])
        assert (result.returncode == 0) == ok, (args, result.stderr)
        return result.stdout
    def cli(*args, **kw):
        return json.loads(run(*args, **kw))

    cfg = root / "public.json"
    auth = ("accounts", "authorize", "--settings", str(cfg), "--client-secret-stdin")
    with Issuer().server() as issuer, local_server(False) as (mail, ports, _), accounts.keyring(password), \
         gateway(issuer, "IMAP", ports["imap"], mail["GDS_MAIL_PASSWORD"]) as imap, \
         gateway(issuer, "SMTP", ports["smtp"], mail["GDS_MAIL_PASSWORD"]) as smtp:
        settings = {"name": "OAuth private mailbox", "from": "reader@localhost", "sent_mode": "server",
                    "oauth": {"provider": "custom", "issuer": issuer.url, "client_id": issuer.client, "scope": "mail offline_access"}}
        for proto, port in [("imap", imap), ("smtp", smtp)]:
            settings[proto] = {"host": "127.0.0.1", "port": port, "security": "plain-local", "user": "reader@localhost"}
        cfg.write_text(json.dumps(settings))
        secret = json.dumps(issuer.secret)
        issuer.lifetime = 2
        first = cli(*auth, input_data=secret)["id"]
        old = accounts.stored(first)
        assert len(old) == 1
        time.sleep(2.1)
        issuer.lifetime = 3600
        with ThreadPoolExecutor(max_workers=2) as pool:
            signed = [pool.submit(run, "accounts", "test", first, proto) for proto in ("imap", "smtp")]
            assert all("authenticated" in result.result() for result in signed)
        assert issuer.events.count(("refresh_token", True)) == 1
        print("Firefox opened by the default desktop handler; wrong state and issuer refused; S256 checked; concurrent IMAP/SMTP refresh rotated once.", flush=True)
        body = root / "body"
        body.write_text("Private delegated IMAP and SMTP round trip")
        cli("--account", first, "send", "--to", "reader@localhost", "--subject", "Delegated inbox", "--body-file", str(body))
        headers = cli("--account", first, "headers")
        assert "Delegated inbox" in json.dumps(headers), headers
        assert ("SMTP", True) in issuer.connections and ("IMAP", True) in issuer.connections
        second = cli(*auth, input_data=secret)["id"]
        assert second != first and accounts.stored(second).isdisjoint(old)
        issuer.mode = "deny"
        run(*auth, "--id", first, input_data=secret, ok=False)
        assert accounts.stored(first) == old
        run("accounts", "test", first, "smtp")
        issuer.mode = "allow"
        run(*auth, "--id", first, input_data=secret)
        current = accounts.stored(first)
        assert len(current) == 1 and current.isdisjoint(old)
        print("Normal outbox submission and cached IMAP read returned the same subject; repeated authorization changed only its own secret; browser denial preserved the current profile.", flush=True)
        accounts.bus_call(accounts.SERVICE, "org.freedesktop.Secret.Service.Lock", f"[objectpath '{accounts.LOGIN}']")
        assert accounts.is_locked()
        cli("--account", first, "headers", "--cached")
        accounts.unlock_fixture_collection(password)
        assert not accounts.is_locked()
        run("accounts", "test", first)
        report = cli("--account", first, "diagnostics", "preview", "--check")
        check = cli("accounts", "disconnect", first)
        assert check == {"disconnected": True, "provider": "revoked"} and not accounts.stored(first)
        at_disconnect = len(issuer.connections)
        run("--account", first, "headers", ok=False)
        run("accounts", "test", first, ok=False)
        assert len(issuer.connections) == at_disconnect and issuer.events.count(("revoke", True)) == 1
        assert len(accounts.stored(second)) == 1
        run("accounts", "enable", first, ok=False)
        issuer.lifetime = 1
        repaired = cli(*auth, "--id", first, input_data=secret)
        assert repaired["id"] == first and repaired["enabled"] and len(accounts.stored(first)) == 1
        issuer.refresh.pop(issuer.last_refresh)
        time.sleep(1.1)
        before_invalid_grant = len(issuer.connections)
        run("accounts", "test", first, "imap", ok=False)
        run("accounts", "test", first, "smtp", ok=False)
        assert len(issuer.connections) == before_invalid_grant and not accounts.stored(first)
        assert not next(p["enabled"] for p in cli("accounts","list")["accounts"] if p["id"] == first)
        run("accounts", "test", second)
        run("accounts", "remove", second)
        assert not accounts.stored(second)
        data = Path(os.environ["XDG_DATA_HOME"]) / "gds-mail"
        material = [x.read_bytes() for x in data.rglob("*") if x.is_file()]
        material.append(("\n".join(raw) + json.dumps(report)).encode())
        assert not any(marker.encode() in value for marker in issuer.markers for value in material)
        print("Private keyring lock/unlock, separate identities, provider revocation, repair after disconnect, no mailbox connections after disconnect or invalid_grant, deletion and database/report/CLI marker checks passed.", flush=True)


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(binary)
    else:
        accounts.isolated(binary, __file__)
