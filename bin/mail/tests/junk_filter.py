#!/usr/bin/env python3
"""Exercise the production classifier, quarantine and raw recovery on a private IMAP/SMTP server."""

import imaplib
import json
import subprocess
import sys
from email.message import EmailMessage
from email.policy import SMTP
from pathlib import Path
from smtplib import SMTP as SMTPClient
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


def exercise(binary):
    with (
        local_server(False, extra_users=("second",)) as (env, ports, _),
        tempfile.TemporaryDirectory() as temp,
    ):
        env.update(
            HOME=temp,
            XDG_CONFIG_HOME=temp,
            DBUS_SESSION_BUS_ADDRESS=f"unix:path={temp}/no-bus",
        )
        user = env["GDS_MAIL_USER"]

        def cli(*args, other=False, raw=False, invalid_login=False):
            config = dict(env)
            if other:
                for k in ("GDS_MAIL_USER", "GDS_MAIL_IMAP_USER", "GDS_MAIL_SMTP_USER"):
                    config[k] = "second@localhost"
            if invalid_login:
                config["GDS_MAIL_IMAP_PASSWORD"] = "rejected-by-the-private-fixture"
            p = subprocess.run(
                [binary, *map(str, args)], env=config, capture_output=True, timeout=40
            )
            assert p.returncode == 0, (args, p.stderr.decode(), p.stdout[:300])
            return p.stdout if raw else json.loads(p.stdout)

        with imaplib.IMAP4("127.0.0.1", ports["imap"], timeout=12) as peer:
            peer.login(user, env["GDS_MAIL_PASSWORD"])

            def bodies(folder):
                assert peer.select(folder, readonly=True)[0] == "OK"
                result = {}
                for uid in peer.uid("SEARCH", None, "ALL")[1][0].split():
                    data = peer.uid("FETCH", uid, "(BODY.PEEK[])")[1]
                    result[int(uid)] = next(
                        part[1] for part in data if isinstance(part, tuple)
                    )
                return result

            def mail(seq, sender, subj, folder=None, attachment=bytes(range(32))):
                msg = EmailMessage(policy=SMTP)
                msg["From"] = sender
                msg["To"] = user
                msg["Subject"] = subj
                msg["Message-ID"] = f"<{seq}@junk.test>"
                msg.set_content(f"Original {seq} 原文。")
                msg.add_attachment(
                    attachment,
                    maintype="application",
                    subtype="octet-stream",
                    filename="附件.bin",
                )
                if folder:
                    assert peer.append(folder, None, None, msg.as_bytes())[0] == "OK"
                else:
                    with SMTPClient("127.0.0.1", ports["smtp"], timeout=8) as sender:
                        assert not sender.send_message(msg)

            def head(f="INBOX"):
                return cli("headers", "--folder", f)

            def moved(result):
                assert len(result) == 1 and result[0]["state"] == "applied", result
                return result[0]

            def mark(v, f, epoch, uid, queue=False):
                return cli(
                    "junk",
                    "train",
                    v,
                    "--folder",
                    f,
                    "--epoch",
                    epoch,
                    "--uid",
                    uid,
                    *(["--queue"] if queue else []),
                )

            def locate(f, seq):
                return next(
                    (
                        u
                        for u, b in bodies(f).items()
                        if f"<{seq}@junk.test>".encode() in b
                    ),
                    None,
                )

            for f in ("Quarantine", "Project", "Filed"):
                cli("actions", "create", f)
            cli("actions", "map", "junk", "Quarantine")
            mail("seed", "anchor@localhost", "Welcome")
            head()
            mail(
                "training", "offers@localhost", "credit bonus voucher", folder="Project"
            )
            info = head("Project")
            uid = locate("Project", "training")
            original = bodies("Project")[uid]
            cli("clear-bodies", "--folder", "Project")
            queue = mark("junk", "Project", info["uid_validity"], uid, True)
            assert (
                mark("junk", "Project", info["uid_validity"], uid, True)[0]["id"]
                == queue[0]["id"]
            )
            assert (
                cli("junk", "status")["junk"] == 1
                and locate("Project", "training") == uid
            )
            (failed,) = cli("actions", "flush", invalid_login=True)
            assert (
                failed["state"] == "failed"
                and locate("Project", "training") == uid
                and not locate("Quarantine", "training")
            )
            moved(cli("actions", "retry", failed["id"]))
            assert original == bodies("Quarantine")[locate("Quarantine", "training")]
            cli("junk", "enable")
            mail("legitimate", "office@localhost", "credit bonus voucher for employees")
            head()
            bad = locate("Quarantine", "legitimate")
            assert bad and not locate("INBOX", "legitimate")
            row = moved(
                mark("good", "Quarantine", head("Quarantine")["uid_validity"], bad)
            )
            assert row["target"] == "INBOX" and locate("INBOX", "legitimate")
            mail(
                "later", "office@localhost", "credit bonus voucher for employees again"
            )
            head()
            assert locate("INBOX", "later") and not locate("Quarantine", "later")
            # Independent peer validates a correction from a folder other than INBOX, and bytes remain exact.
            training = locate("Quarantine", "training")
            jepoch = head("Quarantine")["uid_validity"]
            entry = moved(mark("good", "Quarantine", jepoch, training))
            assert (
                entry["target"] == "Project"
                and original == bodies("Project")[entry["target_uid"]]
            )
            # Restore the training verdict, but an explicitly allowed sender wins on future mail.
            mepoch = head("Project")["uid_validity"]
            moved(mark("junk", "Project", mepoch, entry["target_uid"]))
            cli("junk", "allow", "offers@localhost")
            mail("allow", "offers@localhost", "credit bonus voucher")
            head()
            assert locate("INBOX", "allow") and not locate("Quarantine", "allow")
            cli("junk", "unallow", "offers@localhost")
            cli(
                "rules",
                "save",
                "--name",
                "user filing",
                "--subject",
                "manual-route",
                "--move-to",
                "Filed",
            )
            mail("rule", "offers@localhost", "manual-route credit bonus voucher")
            head()
            assert locate("Filed", "rule") and not locate("Quarantine", "rule")
            # MIME expansion deliberately exceeds the interactive reader's 8 MiB ceiling.
            mail(
                "evidence",
                "offers@localhost",
                "another offer",
                attachment=b"X" * (6 * 1024 * 1024 + 4096),
            )
            head()
            u = locate("Quarantine", "evidence")
            saved = bodies("Quarantine")[u]
            assert len(saved) > 8 * 1024 * 1024
            held = next(
                x
                for x in cli("junk", "status")["held"]
                if x["subject"] == "another offer"
            )
            assert held["automatic"] and held["saved"]
            peer.select("Quarantine")
            peer.uid("STORE", str(u), "+FLAGS.SILENT", r"(\Deleted)")
            assert peer.expunge()[0] == "OK"
            head("Quarantine")
            assert not locate("Quarantine", "evidence")
            restored = cli("junk", "recover", held["id"])
            assert cli("junk", "recover", held["id"])["duplicate"]
            assert cli("archive", "read", restored["id"], raw=True) == saved
            second = cli("junk", "status", other=True)
            assert (
                not second["enabled"]
                and not second["held"]
                and not second["junk"]
                and not second["good"]
                and not second["allow"]
            )
            print(
                "PASS private SMTP/IMAP: training, misclassification correction, origin restore, exact sender allowlist, rule priority, retry, account isolation, and byte-for-byte recovery after remote deletion"
            )


if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
