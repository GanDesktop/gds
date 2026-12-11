"""Sign and encrypt from the native composer and inspect real authoritative S/MIME results in its reader."""
import ast
import contextlib
import imaplib
import os
from pathlib import Path
import secrets
import re
import subprocess
import sys
import time

from jeepney import DBusAddress,new_method_return,new_error,new_signal,message_bus
from jeepney.io.blocking import open_dbus_connection
from jeepney.low_level import HeaderFields,MessageType

import accounts
from cloud_files_gui import Controls
from desktop_open import wait,windows
from smime import cli,setup,reference,latest
from workspace_settings import main as desktop


def chooser(root):
    assert str(root/"runtime") in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    with open_dbus_connection() as bus:
        assert bus.send_and_get_reply(message_bus.RequestName("org.freedesktop.portal.Desktop")).body==(1,)
        (root/"chooser-ready").touch()
        for msg in iter(bus.receive,None):
            if msg.header.message_type!=MessageType.method_call:continue
            meth=msg.header.fields.get(HeaderFields.member);sender=msg.header.fields[HeaderFields.sender]
            if meth=="Get": reply=new_method_return(msg,"v",(("u",5),))
            elif meth=="GetAll":reply=new_method_return(msg,"a{sv}",({"version":("u",5)},))
            elif meth=="OpenFile":
                (root/"portal-chosen").touch()
                path="/org/freedesktop/portal/desktop/request/"+sender[1:].replace(".","_")+"/"+msg.body[-1]["handle_token"][1]
                bus.send(new_method_return(msg,"o",(path,)));time.sleep(.1)
                m=new_signal(DBusAddress(path,interface="org.freedesktop.portal.Request"),"Response","ua{sv}",
                             (0,{"uris":("as",[(root/"certs/organization.pem").as_uri()])}))
                m.header.fields[HeaderFields.destination]=sender;bus.send(m);continue
            else:reply=new_error(msg,"org.freedesktop.DBus.Error.UnknownMethod")
            bus.send(reply)


def session(root,binary):
    env=dict(os.environ,LANGUAGE="en",LC_ALL="C.UTF-8",LANG="C.UTF-8",GSETTINGS_BACKEND="memory",XDG_SESSION_TYPE="wayland")
    env.pop("NO_AT_BRIDGE",None)
    assert str(root/"runtime") in env["DBUS_SESSION_BUS_ADDRESS"]
    evidence=Path(env.get("GDS_MAIL_TEST_ARTIFACT_DIR",str(root)));evidence.mkdir(exist_ok=True,parents=True)
    (root/"sway.conf").write_text('output * mode 1280x900\ndefault_border none\nfor_window [app_id="io.github.GanDesktop.Mail"] fullscreen enable\n')
    with contextlib.ExitStack() as stack:
        log=stack.enter_context((evidence/"smime-ui.log").open("w"))
        def start(cmd,cfg=None,**args):
            proc=subprocess.Popen(cmd,env=env if cfg is None else cfg,stdout=log,stderr=log,**args)
            def stop():
                if proc.poll() is None:
                    proc.terminate()
                    try:proc.wait(6)
                    except subprocess.TimeoutExpired:proc.kill();proc.wait()
            stack.callback(stop);return proc
        start(["sway","-c",root/"sway.conf"])
        env["WAYLAND_DISPLAY"]=wait(lambda:next((p.name for p in (root/"runtime").glob("wayland-*") if p.is_socket()),None),"private Wayland")
        env["SWAYSOCK"]=str(wait(lambda:next((root/"runtime").glob("sway-ipc*.sock"),None),"private Sway"))
        pointer=start([env["GDS_MAIL_TEST_POINTER"]],stdin=subprocess.PIPE,text=True)
        start(["wtype","-s","3600000"])
        launcher=Path(env["GDS_MAIL_ATSPI_LAUNCHER"])
        start([launcher,"--launch-immediately","--a11y=1"])
        def address():
            r=subprocess.run(["gdbus","call","--session","--dest","org.a11y.Bus","--object-path","/org/a11y/bus","--method","org.a11y.Bus.GetAddress"],env=env,capture_output=True,text=True)
            return ast.literal_eval(r.stdout)[0] if r.returncode==0 else None
        env["AT_SPI_BUS_ADDRESS"]=wait(address,"private accessibility bus")
        start([launcher.with_name("at-spi2-registryd")]);start([sys.executable,"-B",__file__,"--chooser",root])
        wait(lambda:(root/"chooser-ready").exists(),"private file portal")
        folder=root/"certs";folder.mkdir(mode=0o700)
        subprocess.run([env["GDS_TEST_SMIME_PYTHON"],"-B",str(Path(__file__).with_name("smime.py")),"--generate",folder],env=env,check=True)
        stack.enter_context(accounts.keyring(secrets.token_hex(16)))
        cfg,ports,_=stack.enter_context(accounts.local_demo.local_server(False,extra_users=("bob",)))
        cfg.update({k:env[k] for k in ("WAYLAND_DISPLAY","SWAYSOCK","XDG_DATA_HOME","LANGUAGE","LC_ALL","LANG","AT_SPI_BUS_ADDRESS")})
        cfg.pop("NO_AT_BRIDGE",None);cfg["GDS_MAIL_SENT_MODE"]="server"
        cfg["GDS_MAIL_SMIME_PYTHON"]=env["GDS_TEST_SMIME_PYTHON"];cfg["GDS_MAIL_OPENSSL"]=env["GDS_TEST_SMIME_OPENSSL"]
        appenv=dict(cfg)
        if ld:=os.environ.get("GDS_TEST_SMIME_LD"):appenv["LD_LIBRARY_PATH"]=ld
        fp,_=setup(binary,cfg,folder,"sender")
        cli(binary,cfg,"smime","distrust",fp)
        # Other organizations' and expired messages are transported into the actual private INBOX.
        with imaplib.IMAP4("127.0.0.1",ports["imap"]) as peer:
            peer.login(cfg["GDS_MAIL_IMAP_USER"],cfg["GDS_MAIL_IMAP_PASSWORD"])
            for kind,subject in (("outside","External company signature"),("old","Expired field certificate")):
                wire=reference(folder,kind).replace(b"Subject: Field measurements",b"Subject: "+subject.encode())
                assert peer.append("INBOX",None,None,wire)[0]=="OK"
        app=start([binary,"mailto:reader@localhost?subject=Signed%20field%20check&body=Protected%20field%20measurements."],appenv)
        wait(lambda:any(pid==app.pid for _,pid in windows(env)),"formal composer")
        ui=Controls(stack.enter_context(open_dbus_connection(env["AT_SPI_BUS_ADDRESS"])),pointer)
        def names():return [name for _,name,_ in ui.widgets()]
        def visible_text():
            png=subprocess.check_output(["grim","-t","png","-"],env=env,timeout=8)
            result=subprocess.run(["tesseract","stdin","stdout","-l","eng","--psm","11"],env=env,input=png,capture_output=True,timeout=10)
            assert result.returncode==0,result.stderr[-300:]
            return result.stdout.decode(errors="replace")
        def has(w):
            if any(w in x for x in names()):return True
            norm=lambda s:" ".join(re.findall(r"[a-z0-9]+",s.lower()))
            return norm(w) in norm(visible_text())
        def click_contains(value):
            found=wait(lambda:next((n for n in names() if value in n),None),value)
            ui.click(found)
        def snap(n):subprocess.run(["grim",evidence/(n+".png")],env=env,check=True)
        ui.click("Signing and encryption")
        ui.click("Message protection",field=True)
        ui.click("S/MIME · Sign and encrypt")
        ui.click("S/MIME certificates")
        wait(lambda:any(title=="S/MIME certificates" for title,_ in windows(env)),"native certificate manager")
        ui.click("Trust an organizational root CA")
        ui.click("Choose a certificate file")
        wait(lambda:"Trust this root CA" in names(),"certificate fingerprint preview")
        assert (root/"portal-chosen").exists() and has("SHA-256")
        snap("root-review");ui.click("Trust this root CA")
        wait(lambda:any(c["fingerprint"]==fp and c["role"]=="root" for c in cli(binary,cfg,"smime","list")),"explicit trust recorded")
        subprocess.run(["swaymsg","-t","command",'[title="^S/MIME certificates$"] kill'],env=env,check=True,stdout=log)
        wait(lambda:not any(title=="S/MIME certificates" for title,_ in windows(env)),"return to composer")
        snap("secure-compose");ui.click("Send now")
        def received():
            wire=latest(cfg)
            return wire if wire and b'Signed field check' in wire else None
        raw=wait(received,"S/MIME SMTP delivery")
        assert b"Protected field measurements." not in raw
        ui.click("Inbox")
        subprocess.run(["wtype","-k","F5"],env=env,check=True)
        click_contains("Signed field check")
        wait(lambda:has("Encrypted message"),"encrypted reader")
        snap("encrypted")
        ui.click("Decrypt or verify")
        wait(lambda:has("Valid signature · trusted sender"),"trusted signer")
        wait(lambda:has("Protected field measurements."),"revealed plaintext")
        snap("verified")
        ui.click("Clear revealed content")
        wait(lambda:not has("Protected field measurements."),"decrypted text cleared")
        for subject,label,shot in (("Expired field certificate","Signing key, certificate or signature expired","expired"),
                                  ("External company signature","Valid signature · untrusted identity","untrusted")):
            click_contains(subject)
            wait(lambda:has(label),label)
            snap(shot)
        print("PASS formal compose, root fingerprint review and trust, SMTP/IMAP, native decryption and clearing, valid/expired/untrusted reader states")


if __name__=="__main__":
    if sys.argv[1]=="--chooser":chooser(Path(sys.argv[2]))
    else:
        os.environ["GDS_TEST_SMIME_PYTHON"]=os.environ["GDS_MAIL_SMIME_PYTHON"]
        os.environ["GDS_TEST_SMIME_OPENSSL"]=os.environ["GDS_MAIL_OPENSSL"]
        if ld:=os.environ.pop("LD_LIBRARY_PATH",None):os.environ["GDS_TEST_SMIME_LD"]=ld
        desktop(__file__,session)
