"""OpenPGP/MIME signs or encrypts the complete MIME entity, including its content headers."""

from email import policy
from email.parser import BytesParser
import secrets
import sys


def message(raw):
    return BytesParser(policy=policy.default).parsebytes(raw)


def wrapper(kind, protocol, parts, extra=""):
    boundary = "gds-" + secrets.token_hex(18)
    return (
        f'Content-Type: multipart/{kind}; protocol="{protocol}";{extra}\r\n boundary="{boundary}"\r\n\r\n'.encode()
        + b"".join(
            b"--" + boundary.encode() + b"\r\n" + part + b"\r\n" for part in parts
        )
        + b"--"
        + boundary.encode()
        + b"--\r\n"
    )


def seal(req):
    sender = address(req["sender"])
    allkeys = keys()
    raw = decoded(req["data"])
    need(
        all(
            str(part.get("Content-Transfer-Encoding", "")).strip().lower() != "binary"
            for part in message(raw).walk()
        ),
        "Encode binary MIME attachments as base64 before applying OpenPGP",
    )
    outer, entity = split_message(raw)
    if req["sign"]:
        key = key_for(allkeys, sender, "own")
        need(
            key["secret"] and key["can_sign"],
            "Selected private signing key is unusable",
        )
        sig, _ = gpg(
            [
                "--armor",
                "--digest-algo",
                "SHA256",
                "--local-user",
                key["fingerprint"],
                "--detach-sign",
                "--output",
                "-",
            ],
            entity,
        )
        entity = wrapper(
            "signed",
            "application/pgp-signature",
            [
                entity,
                b"Content-Type: application/pgp-signature; name=signature.asc\r\nContent-Transfer-Encoding: 7bit\r\n\r\n"
                + canonical(sig),
            ],
            ' micalg="pgp-sha256";',
        )
    if req["encrypt"]:
        recipients = set()
        for dest in [sender, *map(address, req["recipients"])]:
            own = pin(dest, "own")
            key = key_for(allkeys, dest, "own" if dest == sender or own else "contact")
            need(key["can_encrypt"], "Selected recipient key cannot encrypt")
            recipients.add(key["fingerprint"])
        flags = [part for fp in sorted(recipients) for part in ["--recipient", fp]]
        cipher, _ = gpg(
            [
                "--armor",
                "--trust-model",
                "always",
                "--throw-keyids",
                *flags,
                "--encrypt",
                "--output",
                "-",
            ],
            entity,
        )
        entity = wrapper(
            "encrypted",
            "application/pgp-encrypted",
            [
                b"Content-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n",
                b"Content-Type: application/octet-stream\r\nContent-Transfer-Encoding: 7bit\r\n\r\n"
                + canonical(cipher),
            ],
        )
    return encoded(join_message(outer, entity))


def result(v, signer=None, content=None):
    return dict(
        verdict=v,
        signer=signer,
        detail="",
        content=encoded(content) if content is not None else None,
    )


def verified(st, author, entity):
    tags = {v[0] for v in st}
    if "REVKEYSIG" in tags:
        return result("revoked", content=entity)
    if tags & {"EXPKEYSIG", "EXPSIG", "KEYEXPIRED", "SIGEXPIRED"}:
        return result("expired", content=entity)
    if "NO_PUBKEY" in tags:
        return result("unknown", content=entity)
    valid = [v for v in st if v[0] == "VALIDSIG"]
    if len(valid) != 1 or tags & {"BADSIG", "ERRSIG", "FAILURE"}:
        return result("invalid")
    fp = valid[0][-1] if len(valid[0]) >= 11 else valid[0][1]
    key = next((k for k in keys() if k["fingerprint"] == fp), None)
    if key is None:
        return result("unknown", fp, entity)
    if key["status"] in {"revoked", "expired"}:
        return result(key["status"], fp, entity)
    if not author or author not in key["addresses"]:
        return result("wrong-identity", fp, entity)
    return result(
        "verified"
        if fp in [pin(author, "contact"), pin(author, "own")]
        else "untrusted",
        fp,
        entity,
    )


def inspect(req):
    raw = decoded(req["data"])
    msg = message(raw)
    authors = msg.get_all("From", [])
    addresses = (
        authors[0].addresses if len(authors) == 1 and not authors[0].defects else ()
    )
    author = addresses[0].addr_spec.casefold() if len(addresses) == 1 else None
    _, entity = split_message(raw)
    for _ in range(3):
        part = message(entity)
        kind = part.get_content_type()
        if (
            kind == "multipart/signed"
            and part.get_param("protocol", "").lower() == "application/pgp-signature"
        ):
            children = raw_parts(entity, part.get_boundary())
            need(len(children) == 2, "OpenPGP signature must have two MIME parts")
            signature = message(children[1])
            need(
                signature.get_content_type() == "application/pgp-signature",
                "Invalid signature MIME type",
            )
            fd = os.memfd_create("gds-mail-signature")
            try:
                os.write(fd, signature.get_payload(decode=True))
                os.lseek(fd, 0, 0)
                _, _, st = run_gpg(
                    ["--verify", f"/proc/self/fd/{fd}", "-"], children[0], extra=(fd,)
                )
            finally:
                os.close(fd)
            return verified(st, author, children[0])
        if (
            kind == "multipart/encrypted"
            and part.get_param("protocol", "").lower() == "application/pgp-encrypted"
        ):
            if not req["decrypt"]:
                return result("encrypted")
            children = part.get_payload()
            need(
                isinstance(children, list)
                and len(children) == 2
                and children[0].get_content_type() == "application/pgp-encrypted"
                and children[0].get_payload(decode=True).strip() == b"Version: 1"
                and children[1].get_content_type() == "application/octet-stream",
                "Invalid encrypted MIME envelope",
            )
            _, plain, st = run_gpg(
                ["--max-output", str(32 * 1024 * 1024), "--decrypt"],
                children[1].get_payload(decode=True),
            )
            tags = {v[0] for v in st}
            integrity = "GOODMDC" in tags or any(
                v[0] == "DECRYPTION_INFO" and len(v) > 3 and v[3] != "0" for v in st
            )
            need(
                "DECRYPTION_OKAY" in tags
                and integrity
                and not tags & {"BADMDC", "DECRYPTION_FAILED"},
                "Could not decrypt and authenticate the message. Check the private key and pinentry",
            )
            if tags & {
                "VALIDSIG",
                "ERRSIG",
                "BADSIG",
                "NO_PUBKEY",
                "REVKEYSIG",
                "EXPKEYSIG",
            }:
                return verified(st, author, plain)
            entity = plain
            continue
        return result("unsigned", content=entity)
    raise CryptoError("Too many nested protection layers")


try:
    request = json.load(sys.stdin)
    HOME = Path(request.pop("home"))
    action = request["action"]
    value = (
        seal(request)
        if action == "seal"
        else inspect(request)
        if action == "inspect"
        else show(request)
    )
    print(json.dumps({"ok": value}))
except CryptoError as err:
    print(json.dumps({"error": str(err)}))
except (
    ValueError,
    KeyError,
    TypeError,
    OSError,
    subprocess.SubprocessError,
    sqlite3.Error,
):
    print(
        json.dumps(
            {
                "error": "OpenPGP operation failed. Verify the format, key permissions and GnuPG installation."
            }
        )
    )
