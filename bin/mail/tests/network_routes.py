#!/usr/bin/env python3
"""Exercise account/system routes against GreenMail over authenticated loopback proxies."""
import base64
import contextlib
import json
import os
from pathlib import Path
import secrets
import select
import socket
import socketserver
import ssl
import struct
import subprocess
import sys
import threading
from unittest.mock import patch

import accounts
import local_demo


def certificate(directory):
    cert, key, store = (directory / name for name in ("test.crt", "test.key", "test.p12"))
    subprocess.run(["openssl","req","-x509","-newkey","rsa:2048","-nodes","-subj","/CN=mail-route.invalid",
                    "-days","1","-addext","subjectAltName=DNS:mail-route.invalid,DNS:localhost,IP:127.0.0.1",
                    "-addext","basicConstraints=critical,CA:TRUE","-keyout",key,"-out",cert],check=True,capture_output=True)
    subprocess.run(["openssl","pkcs12","-export","-in",cert,"-inkey",key,"-out",store,"-passout","pass:fixture"],check=True,capture_output=True)
    return cert,store


def relay(client, peer):
    while True:
        ready, _, _ = select.select([client, peer], [], [], 8)
        if not ready:
            return
        for stream in ready:
            data = stream.recv(65536)
            if not data:
                return
            (peer if stream is client else client).sendall(data)


@contextlib.contextmanager
def proxy(kind, credentials, allowed_ports, cert):
    log = []
    auth = (credentials["user"] + ":" + credentials["password"]).encode()
    class Service(socketserver.StreamRequestHandler):
        rbufsize = 0
        def setup(self):
            if kind == "https":
                ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                ctx.load_cert_chain(cert, cert.with_name("test.key"))
                self.request = ctx.wrap_socket(self.request, server_side=True)
            super().setup()

        def handle(self):
            self.connection.settimeout(8)
            try:
                if kind in ("http","https"):
                    first = self.rfile.readline().decode().strip().split()
                    if len(first) != 3 or first[0] != "CONNECT":
                        return
                    target, port = first[1].rsplit(":",1)
                    headers = {}
                    while line := self.rfile.readline(8192):
                        if line == b"\r\n":
                            break
                        key, value = line.split(b":", 1)
                        headers[key.lower()] = value.strip()
                    if headers.get(b"proxy-authorization") != b"Basic " + base64.b64encode(auth):
                        log.append(("denied", target, int(port)))
                        self.wfile.write(b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n")
                        return
                    ok = b"HTTP/1.1 200 Connection Established\r\n\r\n"
                else:
                    assert self.rfile.read(3) == b"\x05\x01\x02"
                    self.wfile.write(b"\x05\x02")
                    assert self.rfile.read(1) == b"\x01"
                    user = self.rfile.read(self.rfile.read(1)[0])
                    password = self.rfile.read(self.rfile.read(1)[0])
                    assert user + b":" + password == auth
                    self.wfile.write(b"\x01\x00")
                    assert self.rfile.read(4) == b"\x05\x01\x00\x03"
                    target = self.rfile.read(self.rfile.read(1)[0]).decode()
                    port = struct.unpack(">H",self.rfile.read(2))[0]
                    ok = b"\x05\x00\x00\x01\x7f\x00\x00\x01\x00\x00"
                port = int(port)
                # This controlled gateway can only forward to the private GreenMail listeners.
                if target != "mail-route.invalid" or port not in allowed_ports:
                    return
                log.append(("opened",target,port))
                with socket.create_connection(("127.0.0.1",port),timeout=8) as upstream:
                    self.wfile.write(ok)
                    relay(self.connection,upstream)
            except OSError:
                pass

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads=True
        def handle_error(self, _request, _address):
            # The untrusted-CA case intentionally ends the outer TLS handshake early.
            if not isinstance(sys.exc_info()[1], ssl.SSLError):
                super().handle_error(_request,_address)
    with Server(("127.0.0.1",0),Service) as server:
        thread = threading.Thread(target=server.serve_forever,daemon=True)
        thread.start()
        try:
            yield server.server_address[1],log
        finally:
            server.shutdown()


def exercise(binary):
    home=Path(os.environ["HOME"])
    assert str(home.parent) in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    env={k:v for k,v in os.environ.items() if not k.lower().endswith("_proxy") and k not in ("SSL_CERT_FILE","SSL_CERT_DIR")}
    env["GDS_MAIL_PYTHON"]=sys.executable
    if paths := os.environ.get("GDS_TEST_NETWORK_SCHEMAS"):
        env["XDG_DATA_DIRS"]=paths
    if library:=os.environ.get("GDS_TEST_GIO_LIBRARY"):
        env["GDS_MAIL_GIO_LIBRARY"]=library
    proxy_secret={"user":"proxy-"+secrets.token_hex(8),"password":"secret-"+secrets.token_hex(20)}
    wrong="incorrect-"+secrets.token_hex(12)
    output=[]
    def cli(*args, data=None, ok=True, other=None):
        result=subprocess.run([binary,*args],env=env | (other or {}),input=json.dumps(data) if data is not None else None,
                              capture_output=True,text=True,timeout=30)
        output.extend([result.stdout,result.stderr])
        assert (result.returncode == 0) == ok, (args,result.stderr)
        return result.stdout
    config=home/"public.json"
    with patch.object(local_demo,"fixture_certificate",certificate), local_demo.local_server(True) as (mail,ports,cert), \
            accounts.keyring(secrets.token_hex(24)), contextlib.ExitStack() as stack:
        gateways={kind:stack.enter_context(proxy(kind,proxy_secret,{ports["imaps"],ports["smtps"]},cert)) for kind in ("http","https","socks5")}
        settings={"name":"Corporate mailbox","from":"reader@localhost","sent_mode":"server",
                  "imap":{"host":"mail-route.invalid","security":"tls","port":ports["imaps"],"user":"reader@localhost"},
                  "smtp":{"host":"mail-route.invalid","security":"tls","port":ports["smtps"],"user":"reader@localhost"}}
        def policy(kind,ca=True):
            return dict(mode=kind,host="127.0.0.1",port=gateways[kind][0],authenticated=True,ca_file=str(cert) if ca else None)
        def write(network):
            config.write_text(json.dumps(settings | {"network":network}))
        def update(network, replacement=None, ok=True):
            write(network)
            cli("accounts","edit",account_id,"--settings",str(config),*(["--passwords-stdin"] if replacement else []),data=replacement,ok=ok)
        def outcomes(other=None):
            report=json.loads(cli("--account",account_id,"diagnostics","preview","--check",other=other))
            return {v["check"]:v["outcome"] for v in report["connection_checks"]}
        def headers():
            return json.loads(cli("--account",account_id,"headers"))
        write(policy("http"))
        account_id=json.loads(cli("accounts","add","--settings",str(config),data={
            "imap":mail["GDS_MAIL_PASSWORD"],"smtp":mail["GDS_MAIL_PASSWORD"],"proxy":proxy_secret}))["id"]
        key=accounts.stored(account_id)
        assert len(key)==1 and outcomes()["smtp"]=="ok"
        body=home/"body.txt";body.write_text("Corporate proxy round trip.")
        cli("--account",account_id,"send","--to","reader@localhost","--subject","Proxy delivery","--body-file",str(body))
        assert "Proxy delivery" in json.dumps(headers())
        def roundtrip(label):
            cli("--account",account_id,"send","--to","reader@localhost","--subject",label,"--body-file",str(body))
            assert label in json.dumps(headers())
        for proto in ("imaps","smtps"):
            assert ("opened","mail-route.invalid",ports[proto]) in gateways["http"][1]
        update(policy("http",ca=False))
        assert outcomes()["imap"]=="tls"
        update(policy("http"),{"proxy":proxy_secret | {"password":wrong}})
        assert outcomes()["imap"]=="proxy-authentication"
        update(policy("https"),ok=False)
        update(policy("https"),{"proxy":proxy_secret})
        assert outcomes()["smtp"]=="ok" and "Proxy delivery" in json.dumps(headers())
        roundtrip("TLS proxy delivered")
        assert key.isdisjoint(accounts.stored(account_id))
        update(policy("socks5"),{"proxy":proxy_secret})
        assert outcomes()["imap"]=="ok" and outcomes()["smtp"]=="ok"
        roundtrip("SOCKS5 delivered")
        print("Real SMTP delivery and IMAP read through HTTP CONNECT, HTTPS CONNECT and SOCKS5; rejected proxy login and untrusted TLS distinguished.",flush=True)
        update({"mode":"direct","ca_file":str(cert)})
        assert outcomes()["imap"]=="dns"
        settings["smtp"]["host"]="127.0.0.1"
        unused=socket.socket();unused.bind(("127.0.0.1",0))
        settings["smtp"]["port"]=unused.getsockname()[1]
        write({"mode":"direct","ca_file":str(cert)})
        cli("accounts","edit",account_id,"--settings",str(config),"--passwords-stdin",data={"smtp":mail["GDS_MAIL_PASSWORD"]})
        assert outcomes()["smtp"]=="connection"
        unused.close()
        settings["smtp"]["host"]="mail-route.invalid";settings["smtp"]["port"]=ports["smtps"]
        update({"mode":"system","ca_file":str(cert)},{"smtp":mail["GDS_MAIL_PASSWORD"]})
        system={"HTTPS_PROXY":"http://"+proxy_secret["user"]+":"+proxy_secret["password"]+"@127.0.0.1:"+str(gateways["http"][0])}
        assert outcomes(system)["smtp"]=="ok" and outcomes(system|{"NO_PROXY":"mail-route.invalid"})["imap"]=="dns"
        desktop = dict(GSETTINGS_BACKEND="keyfile", GIO_USE_PROXY_RESOLVER="gnome", XDG_CURRENT_DESKTOP="GNOME")
        # Configure only the test user's own keyfile backend. GNOME uses the
        # HTTPS proxy server for TLS targets, with the credential settings of HTTP.
        def gset(schema, key, value):
            subprocess.run(["gsettings","set","org.gnome.system.proxy"+schema,key,value],env=env|desktop,check=True,capture_output=True)
        gset("","mode","manual")
        gset(".http","host","127.0.0.1")
        gset(".http","port",str(gateways["http"][0]))
        gset(".http","use-authentication","true")
        gset(".http","authentication-user",proxy_secret["user"])
        gset(".http","authentication-password",proxy_secret["password"])
        gset("","use-same-proxy","true")
        assert outcomes(desktop)["imap"]=="ok"
        update(policy("http"),{"proxy":proxy_secret})
        assert "Proxy delivery" in json.dumps(headers()) and outcomes()["smtp"]=="ok"
        for database in (Path(os.environ["XDG_DATA_HOME"])/"gds-mail").rglob("*"):
            if database.is_file():
                output.append(database.read_bytes().decode("latin1"))
        for marker in [proxy_secret["user"],proxy_secret["password"],wrong,mail["GDS_MAIL_PASSWORD"]]:
            assert all(marker not in item for item in output), "Secret found in local data, CLI or diagnostics"
        cli("accounts","remove",account_id)
        assert not accounts.stored(account_id)
        print("System proxy and NO_PROXY, DNS vs connection refusal, reconnect after proxy changes, secret rotation/deletion and marker scans passed.",flush=True)


if __name__=="__main__":
    binary=str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(binary)
    else:
        os.environ["GDS_TEST_NETWORK_SCHEMAS"]=os.environ.get("XDG_DATA_DIRS","/usr/local/share:/usr/share")
        if library := os.environ.get("GDS_MAIL_GIO_LIBRARY"):
            os.environ["GDS_TEST_GIO_LIBRARY"]=library
        accounts.isolated(binary,__file__)
