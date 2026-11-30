"""Independent NeoMutt/GPGME and GDS Mail exchange OpenPGP/MIME through a loopback GreenMail."""

import fcntl
import struct
import termios
import imaplib
import json
import os
from pathlib import Path
import pty
import select
import sqlite3
import subprocess
import sys
import tempfile
import time

from desktop_open import local_server

ALICE = "reader@localhost"
BOB = "peer@localhost"
PASSWORD = "private fixture backup password"


def command(args, env, stdin=None, good=True, timeout=30):
    p = subprocess.run(
        list(map(str, args)), input=stdin, env=env, capture_output=True, timeout=timeout
    )
    if good:
        assert p.returncode == 0, (args, p.stderr.decode(errors="replace")[:900])
    else:
        assert p.returncode != 0, args
    return p.stdout


def fetched(ports, pw, user, subject):
    with imaplib.IMAP4("127.0.0.1", ports["imap"]) as inbox:
        inbox.login(user, pw)
        inbox.select("INBOX", readonly=True)
        for _ in range(50):
            ids = inbox.uid("search", None, "SUBJECT", f'"{subject}"')[1][0].split()
            if ids:
                break
            time.sleep(0.1)
        assert len(ids) == 1, (user, subject, ids)
        return next(
            x[1]
            for x in inbox.uid("fetch", ids[0], "(BODY.PEEK[])")[1]
            if isinstance(x, tuple)
        )


def interact_send(args, env, recipient_fingerprint):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 140, 0, 0))
    app = subprocess.Popen(
        args, env=env, stdin=slave, stdout=slave, stderr=slave, start_new_session=True
    )
    os.close(slave)
    transcript = bytearray()
    sent = False
    selected = False
    try:
        deadline = time.monotonic() + 25
        while time.monotonic() < deadline:
            if select.select([master], [], [], 0.15)[0]:
                try:
                    chunk = os.read(master, 65536)
                except OSError:
                    break
                if not chunk:
                    break
                transcript.extend(chunk)
                if (
                    not selected
                    and b"PGP keys matching" in transcript
                    and recipient_fingerprint[-16:].encode() in transcript
                ):
                    os.write(master, b"\r")
                    selected = True
                if selected and b"([yes]/no)" in chunk:
                    os.write(master, b"y")
                if (
                    not sent
                    and (b"Send" in transcript or b"send" in transcript)
                    and b"Subject:" in transcript
                ):
                    os.write(master, b"y")
                    sent = True
            if app.poll() is not None:
                break
        assert b"Mail sent" in transcript and app.wait(timeout=3) == 0, bytes(
            transcript
        )[-3600:]
    finally:
        if app.poll() is None:
            app.kill()
            app.wait()
        os.close(master)


def peer_read(root, env, rc, wire):
    mbox = root / "peer.mbox"
    mbox.write_bytes(
        b"From reader@localhost Sat Feb 21 05:00:00 2026\n"
        + wire.replace(b"\r\n", b"\n")
        + b"\n"
    )
    rendered = root / "rendered.txt"
    with rc.open("a") as f:
        f.write(f'\nset display_filter="tee {rendered}"\n')
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 160, 0, 0))
    app = subprocess.Popen(
        ["neomutt", "-F", rc, "-R", "-f", mbox, "-e", "push <display-message>"],
        env=env,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        start_new_session=True,
    )
    transcript = bytearray()
    try:
        for _ in range(90):
            if select.select([master], [], [], 0.12)[0]:
                try:
                    transcript.extend(os.read(master, 65536))
                except OSError:
                    break
            if rendered.exists() and "Outbound encrypted body" in rendered.read_text(
                errors="replace"
            ):
                break
            if app.poll() is not None:
                break
        assert rendered.exists(), bytes(transcript)[-1600:]
        viewed = rendered.read_text(errors="replace")
        assert "Outbound encrypted body" in viewed, viewed[:600]
        assert (
            "good signature" in (viewed + transcript.decode(errors="replace")).lower()
        ), viewed[:1200]
    finally:
        app.terminate()
        try:
            app.wait(timeout=4)
        except subprocess.TimeoutExpired:
            app.kill()
            app.wait()
        os.close(slave)
        os.close(master)


def scenario(binary, root, env, ports):
    root = Path(root)

    def cli(*args, data=None, good=True):
        data = command([binary, *args], env, data, good)
        return json.loads(data) if good and data.strip() else None

    def crypto(*args, **kw):
        return cli("protection", *args, **kw)

    def gpg(home, *args, data=b""):
        return command(["gpg", "--homedir", home, "--batch", "--yes", *args], env, data)

    crypto("keys")
    alice_home = next((Path(env["XDG_DATA_HOME"]) / "gds-mail-keys").glob("*/pgp"))
    bob_home = root / "b"
    bob_home.mkdir(mode=0o700)
    (bob_home / "gpg.conf").write_text("trust-model pgp\n")
    homes = [alice_home, bob_home]
    try:
        for home, addr in [(alice_home, ALICE), (bob_home, BOB)]:
            gpg(
                home,
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "",
                "--quick-gen-key",
                addr,
                "default",
                "default",
                "1y",
            )

        def fp(home):
            return next(
                l.split(":")[9]
                for l in gpg(home, "--with-colons", "--fingerprint", "--list-keys")
                .decode()
                .splitlines()
                if l.startswith("fpr:")
            )

        alice = fp(alice_home)
        bob = fp(bob_home)
        crypto("bind", ALICE, alice, "--own")
        public = root / "alice.asc"
        crypto("export", alice, public)
        gpg(bob_home, "--import", data=public.read_bytes())
        gpg(bob_home, "--local-user", bob, "--quick-lsign-key", alice)
        bobpub = root / "bob.asc"
        bobpub.write_bytes(gpg(bob_home, "--armor", "--export", bob))
        peer_env = env | {
            "GNUPGHOME": str(bob_home),
            "TERM": "xterm",
            "EMAIL": BOB,
            "HOME": str(root),
            "LC_ALL": "C.UTF-8",
        }
        rc = root / "neomuttrc"
        (root / "Mail").mkdir()
        # A real SMTP connection authenticates only to this fixture's loopback port.
        rc.write_text(f'''set crypt_use_gpgme=yes
set pgp_sign_as="{bob}"
set crypt_autosign=yes
set crypt_protected_headers_write=no
set crypt_autoencrypt=no
set from="{BOB}"
set use_from=yes
set copy=no
set editor=true
set fast_reply=yes
set autoedit=yes
set abort_unmodified=no
set hostname="localhost"
set ssl_force_tls=no
set ssl_starttls=no
set smtp_url="smtp://peer%40localhost@127.0.0.1:{ports["smtp"]}/"
set smtp_pass="{env["GDS_MAIL_PASSWORD"]}"
set assumed_charset="utf-8"
''')
        rc.chmod(0o600)

        def peer_send(subject, body, encrypt):
            draft = root / "peer-body"
            draft.write_text(body + "\n")
            args = [
                "neomutt",
                "-F",
                rc,
                "-e",
                "set crypt_autoencrypt=" + ("yes" if encrypt else "no"),
                "-i",
                draft,
                "-s",
                subject,
                "--",
                ALICE,
            ]
            interact_send(args, peer_env, alice)
            wire = fetched(ports, env["GDS_MAIL_PASSWORD"], ALICE, subject)
            path = root / (subject + ".eml")
            path.write_bytes(wire)
            return path

        signed = peer_send("Peer-sign", "Peer signed text", False)
        assert b"multipart/signed" in signed.read_bytes().lower(), signed.read_bytes()[
            :600
        ]
        assert crypto("inspect", signed)["verdict"] == "unknown"
        secret_key = root / "private-material"
        secret_key.write_bytes(gpg(bob_home, "--export-secret-keys", bob))
        crypto("import", secret_key, good=False)
        assert not any(k["fingerprint"] == bob for k in crypto("keys")["keys"])
        crypto("import", bobpub)
        assert crypto("inspect", signed)["verdict"] == "untrusted"
        crypto("bind", BOB, bob)
        assert crypto("inspect", signed)["verdict"] == "verified"
        wrong = root / "wrong.eml"
        import re

        wrong.write_bytes(
            re.sub(
                rb"(?im)^From:[^\r\n]*", b"From: other@localhost", signed.read_bytes()
            )
        )
        assert crypto("inspect", wrong)["verdict"] == "wrong-identity"
        changed = root / "altered.eml"
        changed.write_bytes(
            signed.read_bytes().replace(b"Peer signed text", b"Peer edited text")
        )
        assert crypto("inspect", changed)["verdict"] == "invalid"
        encrypted = peer_send("Peer-encrypt", "Inbound encrypted body", True)
        assert b"Inbound encrypted body" not in encrypted.read_bytes()
        assert crypto("inspect", encrypted)["verdict"] == "encrypted"
        clear = root / "revealed.mime"
        assert (
            crypto("inspect", encrypted, "--decrypt", "--save-content", clear)[
                "verdict"
            ]
            == "verified"
        )
        assert b"Inbound encrypted body" in clear.read_bytes()
        body = root / "body.txt"
        body.write_text("Outbound encrypted body")
        cli(
            "send",
            "--to",
            BOB,
            "--subject",
            "Outbound GDS",
            "--body-file",
            body,
            "--sign",
            "--encrypt",
        )
        outbound = fetched(ports, env["GDS_MAIL_PASSWORD"], BOB, "Outbound GDS")
        assert (
            b"multipart/encrypted" in outbound.lower()
            and b"Outbound encrypted body" not in outbound
        )
        peer_read(root, peer_env, rc, outbound)
        queue = Path(env["XDG_DATA_HOME"]) / "gds-mail/outbox/queue.sqlite3"
        assert b"Outbound encrypted body" not in queue.read_bytes()
        # Key backups are separately encrypted; an account restore cannot silently replace trust.
        backup = root / "private-backup.gpg"
        crypto("backup", alice, backup, data=PASSWORD.encode())
        assert b"PRIVATE KEY" not in backup.read_bytes()
        isolation = env | {
            "GDS_MAIL_IMAP_USER": "another@localhost",
            "GDS_MAIL_USER": "another@localhost",
            "GDS_MAIL_FROM": "another@localhost",
        }
        assert not json.loads(command([binary, "protection", "keys"], isolation))[
            "keys"
        ]
        command(
            [binary, "protection", "restore", backup], isolation, b"incorrect", False
        )
        command([binary, "protection", "restore", backup], isolation, PASSWORD.encode())
        restored_plain = root / "restored-content.mime"
        command(
            [
                binary,
                "protection",
                "inspect",
                encrypted,
                "--decrypt",
                "--save-content",
                restored_plain,
            ],
            isolation,
        )
        assert b"Inbound encrypted body" in restored_plain.read_bytes()
        restored = json.loads(command([binary, "protection", "keys"], isolation))
        assert restored["keys"][0]["secret"] and not restored["bindings"]
        homes.extend((Path(isolation["XDG_DATA_HOME"]) / "gds-mail-keys").glob("*/pgp"))
        cert = bob_home / "openpgp-revocs.d" / (bob + ".rev")
        rev = root / "revocation.asc"
        rev.write_bytes(
            b"-----BEGIN PGP PUBLIC KEY BLOCK-----"
            + cert.read_bytes().split(b":-----BEGIN PGP PUBLIC KEY BLOCK-----", 1)[1]
        )
        crypto("import", rev)
        assert crypto("inspect", signed)["verdict"] == "revoked"
        cli(
            "send",
            "--to",
            BOB,
            "--subject",
            "Revoked key",
            "--body-file",
            body,
            "--encrypt",
            good=False,
        )
        print(
            "NeoMutt/GPGME and GDS Mail exchanged signed and encrypted messages over SMTP/IMAP. Verified, unknown, untrusted, revoked, tampered and identity-mismatch verdicts, protected key backup and account isolation passed."
        )
    finally:
        for home in homes:
            subprocess.run(
                ["gpgconf", "--homedir", home, "--kill", "gpg-agent"],
                env=env,
                capture_output=True,
            )


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    with (
        tempfile.TemporaryDirectory(prefix="gpg-mail-", dir="/tmp") as temp,
        local_server(False, extra_users=("peer",)) as (env, ports, _),
    ):
        root = Path(temp)
        env = {
            k: v
            for k, v in env.items()
            if k
            not in (
                "DISPLAY",
                "WAYLAND_DISPLAY",
                "DBUS_SESSION_BUS_ADDRESS",
                "GNUPGHOME",
                "GPG_TTY",
            )
        }
        for label, subdir in (
            ("HOME", "h"),
            ("XDG_DATA_HOME", "d"),
            ("XDG_RUNTIME_DIR", "r"),
            ("XDG_CONFIG_HOME", "c"),
            ("XDG_CACHE_HOME", "cache"),
        ):
            path = root / subdir
            path.mkdir(mode=0o700)
            env[label] = str(path)
        env["GDS_MAIL_SENT_MODE"] = "server"
        scenario(binary, root, env, ports)
