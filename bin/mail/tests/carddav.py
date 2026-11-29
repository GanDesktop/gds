"""Round-trip ordinary contacts commands against Radicale and an isolated desktop keyring."""

import base64
import contextlib
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from urllib.request import Request, urlopen

import accounts


@contextlib.contextmanager
def service(root):
    executable = shutil.which("radicale")
    if not executable:
        raise RuntimeError("Add Radicale to PATH to run this interoperability test")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    users = root / "users"
    password = secrets.token_urlsafe(24)
    users.write_text("lin:" + password + "\neditor:" + password + "\n")
    rights = root / "rights"
    rights.write_text(
        "[principal]\nuser = lin\ncollection = lin\npermissions = RW\n"
        "[staff]\nuser = lin\ncollection = lin/river\npermissions = rw\n"
        "[editor]\nuser = editor\ncollection = lin/river\npermissions = rw\n"
    )
    conf = root / "radicale.conf"
    conf.write_text(f"""[server]
hosts = 127.0.0.1:{port}
[auth]
type = htpasswd
htpasswd_filename = {users}
htpasswd_encryption = plain
delay = 0
[storage]
filesystem_folder = {root}/collections
[rights]
type = from_file
file = {rights}
""")
    with (root / "server.log").open("w") as log:
        process = None

        def restart():
            nonlocal process
            if process is not None:
                process.terminate()
                process.wait(timeout=10)
            process = subprocess.Popen([executable, "--config", conf], stdout=log, stderr=log)
            for _ in range(120):
                if process.poll() is not None:
                    raise RuntimeError((root / "server.log").read_text()[-2000:])
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                        break
                except OSError:
                    time.sleep(0.05)
            else:
                raise RuntimeError("Radicale did not accept connections")

        try:
            restart()
            base = f"http://127.0.0.1:{port}/lin/river/"

            def peer(method, tail="", data=None, pw=password, headers=None, login="lin"):
                request = Request(
                    base + tail,
                    data=data,
                    method=method,
                    headers={
                        "Authorization": "Basic " + base64.b64encode((login + ":" + pw).encode()).decode(),
                        **(headers or {}),
                    },
                )
                with urlopen(request, timeout=8) as response:
                    return response.read()

            peer(
                "MKCOL",
                data=b'<mkcol xmlns="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav"><set><prop><resourcetype><collection/><c:addressbook/></resourcetype></prop></set></mkcol>',
                headers={"Content-Type": "application/xml"},
            )
            yield base, peer, users, password, restart
        finally:
            process.terminate()
            process.wait(timeout=10)


def vcard(name, phone="10001"):
    return (
        f"BEGIN:VCARD\r\nVERSION:3.0\r\nUID:river-team\r\nFN:{name}\r\nN:River;;;;\r\n"
        f"TEL;TYPE=WORK:{phone}\r\nitem1.EMAIL;TYPE=WORK:lin@example.test\r\n"
        "X-STATION:East\r\nEND:VCARD\r\n"
    ).encode()


def probe(binary, base, peer, users, password, restart):
    env = dict(os.environ, NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")

    def cli(*args, value=None, success=True, environment=env):
        result = subprocess.run(
            [binary, "contacts", *args],
            input=value,
            text=True,
            capture_output=True,
            env=environment,
            timeout=35,
        )
        assert password not in result.stdout + result.stderr
        assert (result.returncode == 0) == success, (args, result.stderr)
        return json.loads(result.stdout) if success and result.stdout.strip() else result.stderr.strip()

    peer("PUT", "lin.vcf", vcard("林知"), headers={"Content-Type": "text/vcard"})
    book = cli(
        "carddav", "add", "--name", "River Directory", "--url", base, "--login", "lin", value=password
    )["id"]

    def dav(action, *args, **kw):
        return cli("carddav", action, book, *args, **kw)

    def one():
        return next(row for row in dav("cards") if row["href"].endswith("/lin.vcf"))

    def edit(name):
        row = one()
        dav(
            "edit",
            row["href"],
            "--revision",
            str(row["revision"]),
            "--name",
            name,
            "--email",
            "lin@example.test",
        )

    def resolve(choice):
        row = one()
        dav("resolve", row["href"], "--revision", str(row["revision"]), "--keep", choice)

    def suggestion(query):
        return [s for s in cli("suggest", query) if s["kind"] == "directory"]

    assert suggestion("林知")[0]["source"] == "River Directory"
    assert not cli(
        "carddav",
        "list",
        environment=dict(
            env,
            GDS_MAIL_IMAP_HOST="127.0.0.1",
            GDS_MAIL_IMAP_PORT="1993",
            GDS_MAIL_IMAP_USER="other",
            GDS_MAIL_IMAP_SECURITY="plain-local",
            GDS_MAIL_IMAP_PASSWORD="fixture",
        ),
    )
    peer("PUT", "lin.vcf", vcard("远端改名"), headers={"Content-Type": "text/vcard"})
    dav("sync")
    assert suggestion("远端改名")
    edit("本机改名")
    assert suggestion("本机改名")
    assert "远端改名" in peer("GET", "lin.vcf").decode()
    peer("PUT", "lin.vcf", vcard("对方改名", phone="10002"), headers={"Content-Type": "text/vcard"})
    dav("sync")
    row = one()
    assert (
        row["conflict"]
        and row["server"]["fields"]["name"] == "对方改名"
        and row["pending"]["save"]["name"] == "本机改名"
    )
    assert "对方改名" in peer("GET", "lin.vcf").decode()
    resolve("local")
    dav("sync")
    updated = peer("GET", "lin.vcf").decode().upper()
    assert (
        "FN:本机改名" in updated
        and "10002" in updated
        and "X-STATION:EAST" in updated
        and "TYPE=WORK" in updated
    )
    added = dav("create", "--name", "周澄", "--email", "zhou@example.test")["href"].rsplit("/", 1)[1]
    dav("sync")
    assert "周澄" in peer("GET", added).decode()
    row = next(c for c in dav("cards") if c["href"].endswith("/" + added))
    dav("delete", row["href"], "--revision", str(row["revision"]))
    dav("sync")
    assert all(not c["href"].endswith("/" + added) for c in dav("cards"))
    edit("离线排队")
    peer("DELETE", "lin.vcf")
    dav("sync")
    assert one()["conflict"] and one()["server"] is None
    resolve("local")
    dav("sync")
    recreated = peer("GET", "lin.vcf").decode()
    assert "离线排队" in recreated and "10002" in recreated and "X-STATION:East" in recreated
    edit("采用服务器")
    peer("PUT", "lin.vcf", vcard("最终联系人"), headers={"Content-Type": "text/vcard"})
    dav("sync")
    resolve("server")
    assert suggestion("最终联系人")
    permissions = users.parent / "rights"
    original = permissions.read_text()
    permissions.write_text(original.replace("permissions = rw", "permissions = r", 1))
    restart()
    edit("保留待写")
    assert "refused a write" in dav("sync", success=False)
    assert cli("carddav", "list")[0]["read_only"]
    peer("PUT", "lin.vcf", vcard("只读更新"), login="editor", headers={"Content-Type": "text/vcard"})
    dav("sync")
    assert one()["conflict"]
    resolve("server")
    assert suggestion("只读更新")
    permissions.write_text(original)
    restart()
    dav("reconnect", value=password)
    new_password = secrets.token_urlsafe(24)
    users.write_text("lin:" + new_password + "\n")
    assert "401" in dav("sync", success=False)
    assert cli("carddav", "list")[0]["blocked"]
    assert suggestion("只读更新")[0]["source"] == "River Directory"
    assert "paused" in dav("sync", success=False).lower()
    assert (
        password.encode() not in (Path(env["XDG_DATA_HOME"]) / "gds-mail" / "contacts.sqlite3").read_bytes()
    )
    peer("PUT", "lin.vcf", vcard("恢复访问"), pw=new_password, headers={"Content-Type": "text/vcard"})
    dav("reconnect", value=new_password)
    assert suggestion("恢复访问")
    edit("我的旧联系人")
    peer("DELETE", "lin.vcf", pw=new_password)
    other = vcard("编辑部新联系人").replace(b"UID:river-team", b"UID:other-person")
    peer("PUT", "lin.vcf", other, pw=new_password, headers={"Content-Type": "text/vcard"})
    dav("sync")
    assert one()["conflict"]
    resolve("local")
    dav("sync")
    assert "编辑部新联系人" in peer("GET", "lin.vcf", pw=new_password).decode()
    saved = next(c for c in dav("cards") if c["server"]["fields"]["name"] == "我的旧联系人")
    assert saved["uid"] not in ("river-team", "other-person")
    copy = peer("GET", saved["href"].rsplit("/", 1)[1], pw=new_password).decode()
    assert saved["uid"] in copy and "X-STATION:East" in copy
    dav("forget")
    assert not suggestion("我的旧联系人")
    print(
        "Radicale: scoped offline completion, both write directions, preservation of untouched fields, concurrent edit/deletion, revocation, reconnection and removal passed."
    )


def main():
    binary = str(Path(sys.argv[1]).resolve())
    if "--private-session" not in sys.argv:
        accounts.isolated(binary, __file__)
        return
    with accounts.keyring(secrets.token_urlsafe(20)), tempfile.TemporaryDirectory() as tmp:
        with service(Path(tmp)) as case:
            probe(binary, *case)


if __name__ == "__main__":
    main()
