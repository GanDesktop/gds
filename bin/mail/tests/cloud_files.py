"""Run GDS Mail against a fresh Nextcloud Files server, isolated keyring and real GreenMail."""
import base64
import contextlib
import datetime
from email import message_from_bytes, policy
import hashlib
import http.client
import imaplib
import json
import os
from pathlib import Path
import secrets
import socket
import sqlite3
import subprocess
import sys
import time
import urllib.parse as url

import accounts

USER = "fixture"


@contextlib.contextmanager
def nextcloud(root):
    php = os.environ["GDS_TEST_NEXTCLOUD_PHP"]
    tree = Path(os.environ["GDS_TEST_NEXTCLOUD"])
    config = root / "cloud-config"
    config.mkdir(mode=0o700)
    env = dict(os.environ, NEXTCLOUD_CONFIG_DIR=str(config))
    def occ(*args):
        return subprocess.check_output([php, "-d", "memory_limit=600M", tree/"occ", *args],
                                       env=env, text=True, stderr=subprocess.PIPE, timeout=80)
    occ("maintenance:install", "--database=sqlite", "--admin-user="+USER,
        "--admin-pass="+secrets.token_urlsafe(32), "--data-dir="+str(root/"nextcloud-data"))
    occ("config:system:set", "trusted_domains", "1", "--value=127.0.0.1")
    token = occ("user:auth-tokens:add", "-n", "--name=GDS-Mail fixture", USER).strip().splitlines()[-1]
    assert len(token)>32
    with socket.socket() as sock:
        sock.bind(("127.0.0.1",0))
        port=sock.getsockname()[1]
    with (root/"nextcloud.log").open("wb") as log:
        process=subprocess.Popen([php,"-d","memory_limit=600M","-S",f"127.0.0.1:{port}","-t",tree],
                                 env=env,stdout=log,stderr=log)
        try:
            for _ in range(120):
                try:
                    with socket.create_connection(("127.0.0.1",port),.2):
                        break
                except OSError:
                    time.sleep(.05)
            else:
                raise RuntimeError("Private Nextcloud failed to start")
            yield f"http://127.0.0.1:{port}",token,process
        finally:
            process.terminate()
            process.wait(8)


def command(binary, env, *args, secret=None, ok=True):
    cfg=dict(env)
    if ld:=os.environ.get("GDS_TEST_CLOUD_APP_LD"):
        cfg["LD_LIBRARY_PATH"]=ld
    res=subprocess.run([binary,*map(str,args)],env=cfg,input=secret,capture_output=True,text=True,timeout=55)
    assert (res.returncode==0)==ok,(args,res.returncode,res.stderr[-350:])
    return (json.loads(res.stdout) if res.stdout.strip() else None,res.stderr)


def request(base, method, path, token=None, data=None, headers=None):
    origin=url.urlsplit(base)
    with contextlib.closing(http.client.HTTPConnection(origin.hostname,origin.port,timeout=12)) as conn:
        auth={"Authorization":"Basic "+base64.b64encode((USER+":"+token).encode()).decode()} if token else {}
        conn.request(method,path,data,{**auth,**(headers or {})})
        response=conn.getresponse()
        return response.status,response.read()


def exercise(binary):
    root=Path(os.environ["HOME"]).parent
    with nextcloud(root) as (base,token,_), accounts.keyring(secrets.token_hex(18)), accounts.local_demo.local_server(False) as (env,ports,_):
        env["GDS_MAIL_SENT_MODE"]="server"
        def cli(*args,**kwargs):
            return command(binary,env,*args,**kwargs)[0]
        def messages():
            with imaplib.IMAP4("127.0.0.1",ports["imap"],timeout=10) as imap:
                imap.login(env["GDS_MAIL_IMAP_USER"],env["GDS_MAIL_IMAP_PASSWORD"])
                imap.select("INBOX",readonly=True)
                uids=imap.uid("search",None,"ALL")[1][0].split()
                return [message_from_bytes(imap.uid("fetch",uid,"(BODY.PEEK[])")[1][0][1],policy=policy.default) for uid in uids]
        request_expiry=str(datetime.date.today()+datetime.timedelta(days=8))
        site=cli("cloud","authorize",base,USER,secret=token)["id"]
        assert [s["id"] for s in cli("cloud","sites")]==[site]
        assert not command(binary,dict(env,GDS_MAIL_SMTP_USER="another@localhost"),"cloud","list")[0]
        assert not command(binary,dict(env,GDS_MAIL_IMAP_USER="other-inbox@localhost"),"cloud","sites")[0]
        document=root/"河岸样本 & attachments.dat"
        # An ordinary non-sparse 48-MiB fixture, compared independently on the service.
        document.write_bytes(secrets.token_bytes(48*1024*1024))
        original=hashlib.sha256(document.read_bytes()).digest()
        body=root/"body.txt"
        body.write_text("See the field report.")
        def draft(subject):
            return cli("server-drafts","save","--to",env["GDS_MAIL_FROM"],"--subject",subject,"--body-file",body)["id"]
        def add(d,protected=False):
            return cli("cloud","add","--draft",d,"--site",site,"--expires",request_expiry,
                       *(["--protected"] if protected else []),document)["id"]
        first=draft("Cloud private acceptance")
        # Seed the same serialized bold span produced by the native rich-text editor,
        # then send via the public draft command and inspect both MIME alternatives independently.
        store,=list((Path(env["XDG_DATA_HOME"])/"gds-mail"/"drafts").glob("*.sqlite3"))
        with contextlib.closing(sqlite3.connect(store)) as db,db:
            db.execute("UPDATE drafts SET fields=json_set(fields, '$.format',json(?)) WHERE id=?",
                       (json.dumps([{"range":{"start":0,"end":3},"style":"Bold"}]),first))
        item=add(first,True)
        reader_pass=secrets.token_urlsafe(24)
        assert command(binary,env,"server-drafts","send",first,ok=False)[0] is None
        assert not messages()
        # A failed local identity check can be retried if the selected file becomes available.
        moved=root/"moved"
        document.rename(moved)
        command(binary,env,"cloud","upload",item,secret=reader_pass,ok=False)
        assert cli("cloud","list")[0]["state"]=="failed"
        assert cli("server-drafts","show",first)["local"]["clouds"][0]["id"]==item
        moved.rename(document)
        grant,progress=command(binary,env,"cloud","upload",item,secret=reader_pass)
        ticks=[int(v) for v in progress.splitlines() if v.isdigit()]
        assert len(ticks)>3 and ticks==sorted(ticks) and ticks[-1]==document.stat().st_size
        assert grant["protected"] and grant["expires"]==request_expiry and grant["permissions"] in (1,17)
        assert cli("cloud","verify",item)[0]["grant"]==grant
        urlpath="/remote.php/dav/files/"+USER+"/GDS-Mail/"+item+"/"+url.quote(document.name)
        status,data=request(base,"GET",urlpath,token)
        assert status==200 and hashlib.sha256(data).digest()==original
        link_token=grant["url"].rsplit("/",1)[-1]
        status,_=request(base,"GET","/public.php/dav/files/"+link_token)
        assert status in (401,403),status
        auth="Basic "+base64.b64encode(("anonymous:"+reader_pass).encode()).decode()
        status,download=request(base,"GET","/public.php/dav/files/"+link_token,headers={"Authorization":auth})
        assert status==200 and hashlib.sha256(download).digest()==original,status
        # OCS redacts passwords to the same marker; the recipient-side HEAD must detect rotation.
        first_api="/ocs/v2.php/apps/files_sharing/api/v1/shares/"+grant["share"]+"?format=json"
        headers={"OCS-APIRequest":"true","Content-Type":"application/x-www-form-urlencoded"}
        def change_password(pw):
            status,resp=request(base,"PUT",first_api,token,url.urlencode({"password":pw}),headers)
            assert status==200 and json.loads(resp)["ocs"]["meta"]["status"]=="ok"
        change_password(secrets.token_urlsafe(26))
        assert command(binary,env,"cloud","verify",item,ok=False)[0] is None
        withheld=cli("server-drafts","send",first)
        assert withheld["delivery"]!="accepted" and not messages()
        change_password(reader_pass)
        document.rename(moved)
        assert cli("server-drafts","send",first)["delivery"]=="accepted"
        delivered,=messages()
        assert grant["url"] in delivered.get_body(("plain",)).get_content()
        markup=delivered.get_body(("html",)).get_content()
        assert grant["url"] in markup and "河岸样本 &amp; attachments.dat" in markup
        assert markup.find(grant["url"]) < markup.find("</body>") and "<strong>" in markup
        assert reader_pass.encode() not in delivered.as_bytes() and token.encode() not in delivered.as_bytes()
        assert not list(delivered.iter_attachments()) and len(delivered.as_bytes())<12000
        assert first not in [x["id"] for x in cli("server-drafts","list")["drafts"]]
        assert cli("cloud","revoke",item)["revoked"]==item
        assert cli("cloud","list")[0]["state"]=="revoked"
        moved.rename(document)
        second=draft("Provider changes must stop SMTP")
        second_item=add(second)
        second_grant=cli("cloud","upload",second_item)
        public_path="/public.php/dav/files/"+second_grant["url"].rsplit("/",1)[-1]
        status,download=request(base,"GET",public_path)
        assert status==200 and hashlib.sha256(download).digest()==original,(status,len(download))
        ocs="/ocs/v2.php/apps/files_sharing/api/v1/shares/"+second_grant["share"]+"?format=json"
        headers={"OCS-APIRequest":"true","Content-Type":"application/x-www-form-urlencoded"}
        status,resp=request(base,"PUT",ocs,token,url.urlencode({"expireDate":str(datetime.date.today()+datetime.timedelta(days=10))}),headers)
        assert status==200 and json.loads(resp)["ocs"]["meta"]["status"]=="ok"
        held=cli("server-drafts","send",second)
        assert held["delivery"]!="accepted" and len(messages())==1
        assert cli("server-drafts","show",second)["local"]["clouds"][0]["id"]==second_item
        cli("cloud","revoke",second_item)
        status,revoked=request(base,"GET",public_path)
        assert status>=400 and hashlib.sha256(revoked).digest()!=original,(status,len(revoked),revoked[:90] if len(revoked)<10000 else "")
        assert request(base,"GET",ocs,token,headers=headers)[0]==404
        cli("cloud","detach","--draft",second,second_item)
        assert not cli("server-drafts","show",second)["local"].get("clouds")
        print("PASS Nextcloud WebDAV, OCS, public and password-protected read-only links, separate account, 48 MiB progress, source disappearance, retry, delivery, live policy change blocked SMTP, and revocation")


if __name__=="__main__":
    binary=str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:
        exercise(binary)
    else:
        if loader:=os.environ.pop("LD_LIBRARY_PATH",None):
            os.environ["GDS_TEST_CLOUD_APP_LD"]=loader
        accounts.isolated(binary,__file__)
