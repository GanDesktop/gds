"""One non-root Dovecot/Pigeonhole process, LMTP, IMAP and ManageSieve on loopback."""

import contextlib
import grp
import os
import pwd
import secrets
import socket
import subprocess
import tempfile
import time
from pathlib import Path


@contextlib.contextmanager
def dovecot():
    base = Path(os.environ["GDS_SIEVE_DOVECOT"])
    pigeon = Path(os.environ["GDS_SIEVE_PIGEONHOLE"])
    with tempfile.TemporaryDirectory(prefix="gds-mail-pigeonhole-") as temp:
        root = Path(temp)
        ports = []
        with contextlib.ExitStack() as closer:
            for _ in range(4):
                sock = closer.enter_context(socket.socket())
                sock.bind(("127.0.0.1", 0))
                ports.append(sock.getsockname()[1])
        imap, sieve, lmtp, sieve_tls = ports
        for name in ("run", "state", "home", "home/sieve", "data", "config", "libexec"):
            (root / name).mkdir(mode=0o700, exist_ok=True)
        for pkg in (base, pigeon):
            for program in (pkg / "libexec/dovecot").iterdir():
                target = root / "libexec" / program.name
                if not target.exists():
                    target.symlink_to(program)
        cert = root / "cert.pem"
        key = root / "key.pem"
        subprocess.run(
            [
                "openssl",
                "req",
                "-newkey",
                "rsa:2048",
                "-x509",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=localhost",
                "-addext",
                "subjectAltName=DNS:localhost,IP:127.0.0.1",
                "-keyout",
                key,
                "-out",
                cert,
            ],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        login = "reader@local.test"
        secret = secrets.token_hex(16)
        uid = os.getuid()
        gid = os.getgid()
        unixuser = pwd.getpwuid(uid).pw_name
        group = grp.getgrgid(gid).gr_name
        users = root / "passwords"
        users.write_text(f"{login}:{{PLAIN}}{secret}:{uid}:{gid}::{root}/home::\n")
        users.chmod(0o600)
        config = root / "dovecot.conf"
        config.write_text(f"""base_dir = {root}/run
state_dir = {root}/state
listen = 127.0.0.1
protocols = imap lmtp sieve
libexec_dir = {root}/libexec
mail_plugin_dir = {pigeon}/lib/dovecot/modules
log_path = {root}/service.log
info_log_path = {root}/service.log
default_internal_user = {unixuser}
default_internal_group = {group}
default_login_user = {unixuser}
mail_uid = {uid}
mail_gid = {gid}
first_valid_uid = {uid}
mail_home = {root}/home
mail_location = maildir:~/Maildir
ssl = yes
ssl_cert = <{cert}
ssl_key = <{key}
auth_mechanisms = plain login
auth_username_format = %Lu
passdb {{
 driver = passwd-file
 args = {users}
}}
userdb {{
 driver = passwd-file
 args = {users}
}}
namespace inbox {{
 inbox = yes
 separator = /
}}
service imap-login {{
 chroot =
 inet_listener imap {{
  port = {imap}
 }}
 inet_listener imaps {{
  port = 0
 }}
}}
service managesieve-login {{
 chroot =
 inet_listener sieve {{
  port = {sieve}
 }}
 inet_listener sieve-tls {{
  port = {sieve_tls}
  ssl = yes
 }}
}}
service lmtp {{
 user = {unixuser}
 inet_listener local-lmtp {{
  address = 127.0.0.1
  port = {lmtp}
 }}
}}
service anvil {{
 chroot =
}}
service auth {{
 user = {unixuser}
}}
service auth-worker {{
 user = {unixuser}
}}
protocol lmtp {{
 postmaster_address = postmaster@local.test
 mail_plugins = sieve
}}
plugin {{
 sieve = file:~/sieve;active=~/.dovecot.sieve
}}
""")
        # Nixpkgs 2.3 looks for external settings modules at this absolute prefix.
        # Supply that prefix exclusively in a private mount namespace.
        plugins = pigeon / "lib/dovecot/modules/settings"
        command = [
            "bwrap",
            "--die-with-parent",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--bind",
            temp,
            temp,
            "--tmpfs",
            "/run",
            "--dir",
            "/run/current-system/sw/lib/dovecot/modules",
            "--ro-bind",
            str(plugins),
            "/run/current-system/sw/lib/dovecot/modules/settings",
            str(base / "sbin/dovecot"),
            "-F",
            "-c",
            str(config),
        ]
        with (root / "stderr").open("w") as log:
            proc = subprocess.Popen(command, stdout=log, stderr=log)
        try:
            for _ in range(150):
                if proc.poll() is not None:
                    break
                try:
                    with socket.create_connection(("127.0.0.1", sieve), 0.2):
                        break
                except OSError:
                    time.sleep(0.04)
            if proc.poll() is not None:
                raise RuntimeError(
                    (root / "stderr").read_text() + (root / "service.log").read_text()
                    if (root / "service.log").exists()
                    else (root / "stderr").read_text()
                )
            env = {
                k: v
                for k, v in os.environ.items()
                if not k.startswith("GDS_MAIL_")
                or k in ("GDS_MAIL_PYTHON", "GDS_MAIL_SERVO_VIEW")
            }
            env.update(
                HOME=str(root / "home"),
                GDS_MAIL_USER=login,
                GDS_MAIL_PASSWORD=secret,
                GDS_MAIL_IMAP_HOST="localhost",
                GDS_MAIL_IMAP_PORT=str(imap),
                GDS_MAIL_IMAP_SECURITY="starttls",
                GDS_MAIL_IMAP_USER=login,
                GDS_MAIL_IMAP_PASSWORD=secret,
                SSL_CERT_FILE=str(cert),
                XDG_DATA_HOME=str(root / "data"),
                XDG_CONFIG_HOME=str(root / "config"),
            )
            yield (
                root,
                env,
                dict(imap=imap, sieve=sieve, lmtp=lmtp, sieve_tls=sieve_tls),
            )
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=8)
