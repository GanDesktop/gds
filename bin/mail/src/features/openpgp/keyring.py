"""Per-account OpenPGP keys, explicit mailbox bindings and protected key backups."""

import base64
import email.utils
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess


class CryptoError(ValueError):
    """A public diagnostic without key material or decrypted content."""


def need(condition, message):
    if not condition:
        raise CryptoError(message)


def encoded(data):
    return base64.b64encode(data).decode()


def decoded(data):
    return base64.b64decode(data, validate=True)


def run_gpg(args, data=b"", *, password=None, extra=()):
    fds = list(extra)
    secret = None
    try:
        if password is not None:
            need(
                password
                and len(password.encode()) <= 8192
                and not any(ch in password for ch in "\r\n\0"),
                "Use a non-empty, single-line passphrase of up to 8 KiB",
            )
            secret = os.memfd_create("gds-mail-passphrase")
            os.write(secret, password.encode() + b"\n")
            os.lseek(secret, 0, 0)
            args = [
                "--pinentry-mode",
                "loopback",
                "--passphrase-fd",
                str(secret),
                *args,
            ]
            fds.append(secret)
        proc = subprocess.run(
            [
                "gpg",
                "--no-options",
                "--batch",
                "--no-tty",
                "--no-auto-key-retrieve",
                "--auto-key-locate",
                "clear",
                "--status-fd",
                "2",
                "--homedir",
                str(HOME),
                *args,
            ],
            input=data,
            capture_output=True,
            pass_fds=tuple(fds),
            timeout=150,
        )
        statuses = [
            line[9:].split()
            for line in proc.stderr.decode(errors="replace").splitlines()
            if line.startswith("[GNUPG:] ")
        ]
        return proc.returncode, proc.stdout, statuses
    finally:
        if secret is not None:
            os.close(secret)


def gpg(args, data=b"", **kwargs):
    code, raw, status = run_gpg(args, data, **kwargs)
    need(
        code == 0,
        "GnuPG could not complete the operation. Check the key, passphrase or pinentry.",
    )
    return raw, status


def fingerprint(v):
    v = v.replace(" ", "").upper()
    need(
        re.fullmatch(r"(?:[0-9A-F]{40}|[0-9A-F]{64})", v),
        "Enter the complete key fingerprint",
    )
    return v


def address(raw):
    _, addr = email.utils.parseaddr(raw)
    need(
        addr and "@" in addr and not any(c.isspace() or ord(c) < 32 for c in addr),
        "Enter one mailbox address",
    )
    return addr.casefold()


def keys():
    args = ["--with-colons", "--fixed-list-mode", "--with-fingerprint"]
    sec, _ = gpg([*args, "--list-secret-keys"])
    private = set()
    primary = False
    for row in sec.decode().splitlines():
        cells = row.split(":")
        if cells[0] in {"sec", "ssb"}:
            primary = cells[0] == "sec"
        if cells[0] == "fpr" and primary:
            private.add(cells[9])
            primary = False
    pub, _ = gpg([*args, "--list-keys"])
    result = []
    key = None
    for line in pub.splitlines():
        row = line.split(b":")
        kind = row[0]
        if kind == b"pub":
            key = {
                "fingerprint": "",
                "addresses": [],
                "status": {b"r": "revoked", b"e": "expired", b"d": "disabled"}.get(
                    row[1], "valid"
                ),
                "can_sign": b"S" in row[11],
                "can_encrypt": b"E" in row[11],
                "secret": False,
            }
            result.append(key)
        elif key is not None and kind == b"fpr" and not key["fingerprint"]:
            key["fingerprint"] = row[9].decode("ascii")
            key["secret"] = key["fingerprint"] in private
        elif key is not None and kind == b"uid" and row[1] not in (b"r", b"e", b"d"):
            uid = re.sub(
                rb"\\x([a-fA-F0-9]{2})", lambda m: bytes([int(m[1], 16)]), row[9]
            ).decode(errors="replace")
            _, mail = email.utils.parseaddr(uid)
            if mail:
                key["addresses"].append(mail.casefold())
    return result


def records():
    db = sqlite3.connect(HOME / "mail-bindings.sqlite3", timeout=5)
    db.execute(
        "CREATE TABLE IF NOT EXISTS bindings(email TEXT COLLATE NOCASE NOT NULL,kind TEXT NOT NULL,fingerprint TEXT NOT NULL,PRIMARY KEY(email,kind))"
    )
    return db


def pin(mail, kind):
    with records() as db:
        row = db.execute(
            "SELECT fingerprint FROM bindings WHERE email=? AND kind=?", (mail, kind)
        ).fetchone()
    return row[0] if row else None


def key_for(allkeys, mail, kind):
    fp = pin(mail, kind)
    need(
        fp is not None,
        "Select and verify a key fingerprint for each mailbox before sending",
    )
    key = next((k for k in allkeys if k["fingerprint"] == fp), None)
    need(
        key and key["status"] == "valid" and mail in key["addresses"],
        "A selected key is missing, expired, revoked or no longer matches the mailbox",
    )
    return key


def show(req):
    action = req["action"]
    if action == "list":
        with records() as db:
            bindings = [
                dict(email=e, kind=k, fingerprint=f)
                for e, k, f in db.execute(
                    "SELECT email,kind,fingerprint FROM bindings ORDER BY email,kind"
                )
            ]
        return dict(keys=keys(), bindings=bindings)
    if action == "generate":
        mail = address(req["email"])
        pw = req["password"]
        need(
            pw and "\n" not in pw and "\r" not in pw,
            "Enter a passphrase to protect the private key",
        )
        _, st = gpg(
            ["--quick-generate-key", mail, "default", "default", "2y"], password=pw
        )
        return next(v[2] for v in st if v[0] == "KEY_CREATED")
    if action in {"bind", "unbind"}:
        mail = address(req["email"])
        kind = req["kind"]
        need(kind in ("own", "contact"), "Invalid key binding")
        with records() as db:
            if action == "unbind":
                db.execute(
                    "DELETE FROM bindings WHERE email=? AND kind=?", (mail, kind)
                )
                return True
            fp = fingerprint(req["fingerprint"])
            key = next((k for k in keys() if k["fingerprint"] == fp), None)
            need(
                key and mail in key["addresses"] and key["status"] == "valid",
                "Fingerprint must identify a valid key with this mailbox",
            )
            need(
                kind != "own" or key["secret"],
                "This signing identity needs its private key",
            )
            db.execute(
                "INSERT OR REPLACE INTO bindings VALUES(?,?,?)", (mail, kind, fp)
            )
        return True
    if action == "import":
        data = decoded(req["data"])
        # show-only distinguishes secret key packets independently of ASCII armor labels.
        _, info, _ = run_gpg(
            ["--with-colons", "--import-options", "show-only", "--dry-run", "--import"],
            data,
        )
        need(
            not any(x.startswith((b"sec:", b"ssb:")) for x in info.splitlines()),
            "Use protected backup restore to import a private key",
        )
        _, st = gpg(["--import"], data)
        need(
            any(v[0] == "IMPORT_RES" and (int(v[1]) > 0 or int(v[9]) > 0) for v in st),
            "No OpenPGP key or revocation found",
        )
        return True
    if action in {"export", "backup", "revoke"}:
        fp = fingerprint(req["fingerprint"])
        key = next((k for k in keys() if k["fingerprint"] == fp), None)
        need(key is not None, "No such key")
        if action == "revoke":
            rev = HOME / "openpgp-revocs.d" / (fp + ".rev")
            need(rev.is_file(), "Import the key owner's public revocation certificate")
            revoked = rev.read_bytes().split(
                b":-----BEGIN PGP PUBLIC KEY BLOCK-----", 1
            )
            need(len(revoked) == 2, "No revocation certificate found")
            gpg(["--import"], b"-----BEGIN PGP PUBLIC KEY BLOCK-----" + revoked[1])
            return True
        if action == "export":
            return encoded(gpg(["--armor", "--export", fp])[0])
        need(key["secret"], "This account does not hold the private key")
        secret, _ = gpg(["--armor", "--export-secret-keys", fp])
        need(secret and req["password"], "Set a passphrase for this key backup")
        return encoded(
            gpg(
                [
                    "--symmetric",
                    "--cipher-algo",
                    "AES256",
                    "--no-symkey-cache",
                    "--output",
                    "-",
                ],
                secret,
                password=req["password"],
            )[0]
        )
    if action == "restore":
        data = decoded(req["data"])
        code, plain, st = run_gpg(
            ["--no-symkey-cache", "--max-output", "8388608", "--decrypt"],
            data,
            password=req["password"],
        )
        need(
            code == 0
            and any(v[0] == "GOODMDC" for v in st)
            and plain.startswith(b"-----BEGIN PGP PRIVATE KEY BLOCK-----"),
            "Cannot decrypt this protected key backup",
        )
        _, st = gpg(["--import"], plain)
        need(any(v[0] == "IMPORT_OK" for v in st), "No private key imported")
        return True
    raise CryptoError("Unknown OpenPGP key operation")
