"""Operate the real composer with a private Wayland compositor, file portal, Nextcloud and SMTP."""
import ast
import contextlib
import imaplib
from email import message_from_bytes,policy
import os
from pathlib import Path
import secrets
import signal
import subprocess
import sys
import time

from jeepney import DBusAddress, new_method_call
from jeepney.io.blocking import open_dbus_connection
from jeepney.low_level import MessageType

import accounts
from cloud_files import command, nextcloud, request
from desktop_open import wait,windows
from workspace_settings import main as desktop

PATH="/org/freedesktop/portal/desktop"
FILE="cloud-ui-河岸.bin"


def portal(root):
    from jeepney import message_bus,new_error,new_method_return,new_signal
    from jeepney.low_level import HeaderFields
    assert str(root/"runtime") in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    with open_dbus_connection() as bus:
        assert bus.send_and_get_reply(message_bus.RequestName("org.freedesktop.portal.Desktop")).body==(1,)
        (root/"portal-ready").touch()
        for msg in iter(bus.receive,None):
            if msg.header.message_type!=MessageType.method_call:
                continue
            name=msg.header.fields.get(HeaderFields.member)
            sender=msg.header.fields[HeaderFields.sender]
            if name=="Get" and msg.body[1]=="version":
                reply=new_method_return(msg,"v",(("u",5),))
            elif name=="GetAll":
                reply=new_method_return(msg,"a{sv}",({"version":("u",5)},))
            elif name=="OpenFile":
                handle=msg.body[-1]["handle_token"][1]
                path=f"{PATH}/request/{sender[1:].replace('.','_')}/{handle}"
                bus.send(new_method_return(msg,"o",(path,)))
                time.sleep(.12)
                dest=root/FILE
                assert dest.is_file() and dest.parent==root
                response=new_signal(DBusAddress(path,interface="org.freedesktop.portal.Request"),"Response","ua{sv}",
                                    (0,{"uris":("as",[dest.as_uri()])}))
                response.header.fields[HeaderFields.destination]=sender
                bus.send(response)
                (root/"file-selected").touch()
                continue
            else:
                reply=new_error(msg,"org.freedesktop.DBus.Error.UnknownMethod")
            bus.send(reply)


class Controls:
    """AT-SPI supplies live widget bounds; activations use an actual virtual pointer."""
    def __init__(self,bus,pointer,size=(1280,900)):
        self.size=size
        self.bus=bus
        self.pointer=pointer
        self.registry=("org.a11y.atspi.Registry","/org/a11y/atspi/accessible/root")

    def call(self,node,iface,method,sig="",args=()):
        address=DBusAddress(node[1],bus_name=node[0],interface=iface)
        reply=self.bus.send_and_get_reply(new_method_call(address,method,sig,args),timeout=2)
        if reply.header.message_type!=MessageType.method_return:
            return None
        return reply.body[0] if reply.body else True

    def widgets(self):
        queue=[self.registry]
        seen=set()
        result=[]
        while queue:
            node=tuple(queue.pop(0))
            if node in seen:
                continue
            seen.add(node)
            prop=self.call(node,"org.freedesktop.DBus.Properties","Get","ss",("org.a11y.atspi.Accessible","Name"))
            role=self.call(node,"org.a11y.atspi.Accessible","GetRoleName")
            if prop:
                result.append((role,prop[1],node))
            queue.extend(self.call(node,"org.a11y.atspi.Accessible","GetChildren") or [])
        return result

    def click(self,name,roles=(None,"push button","button","menu item"),field=False,rightmost=False):
        deadline=time.monotonic()+12
        while True:
            nodes=self.widgets()
            matches=[node for role,label,node in nodes if role in roles and label==name]
            if field:
                matches=[node for node in matches if (self.call(node,"org.a11y.atspi.Component","GetExtents","u",(1,)) or (0,0,0,0))[3]>=25]
            if rightmost and len(matches)>1:
                def left(node):
                    bounds=self.call(node,"org.a11y.atspi.Component","GetExtents","u",(1,))
                    return bounds[0] if bounds else -1
                matches.sort(key=left,reverse=True)
            found=next(iter(matches),None)
            if found:break
            if time.monotonic()>=deadline:
                raise RuntimeError(f"Cannot find {name!r}: "+str([(r,n) for r,n,_ in nodes if n][:95]))
            time.sleep(.12)
        # A real pointer click follows native layout, including the compact menu.
        self.call(found,"org.a11y.atspi.Component","ScrollTo","u",(6,))
        bounds=self.call(found,"org.a11y.atspi.Component","GetExtents","u",(1,))
        print("native control",name,bounds,flush=True)
        width,height=self.size
        if bounds and 0<=bounds[0]+bounds[2]/2<width and 0<=bounds[1]+bounds[3]/2<height:
            x=round((bounds[0]+bounds[2]/2)*1100/width)
            y=round((bounds[1]+bounds[3]/2)*740/height)
            for pressed in (1,0):
                self.pointer.stdin.write(f"{x} {y} {pressed}\n")
                self.pointer.stdin.flush()
                time.sleep(.12)
        else:
            assert self.call(found,"org.a11y.atspi.Action","DoAction","i",(0,)),(name,bounds)
        time.sleep(.35)


def session(root,binary):
    env=dict(os.environ,LANGUAGE="en",LC_ALL="C.UTF-8",LANG="C.UTF-8",GSETTINGS_BACKEND="memory",XDG_SESSION_TYPE="wayland")
    env.pop("NO_AT_BRIDGE",None)
    assert str(root/"runtime") in env["DBUS_SESSION_BUS_ADDRESS"]
    evidence=Path(env.get("GDS_MAIL_TEST_ARTIFACT_DIR",str(root)))
    evidence.mkdir(exist_ok=True,parents=True)
    (root/"sway.conf").write_text("output * mode 1280x900\ndefault_border none\n")
    with contextlib.ExitStack() as stack:
        log=stack.enter_context((evidence/"cloud-ui.log").open("w"))
        def launch(args,config=None,**kwargs):
            proc=subprocess.Popen(args,env=env if config is None else config,stdout=log,stderr=log,**kwargs)
            def stop():
                if proc.poll() is None:
                    proc.terminate()
                    try:proc.wait(6)
                    except subprocess.TimeoutExpired:
                        proc.kill();proc.wait()
            stack.callback(stop)
            return proc
        launch(["sway","-c",root/"sway.conf"])
        env["WAYLAND_DISPLAY"]=wait(lambda:next((p.name for p in (root/"runtime").glob("wayland-*") if p.is_socket()),None),"private Wayland")
        env["SWAYSOCK"]=str(wait(lambda:next((root/"runtime").glob("sway-ipc*.sock"),None),"private Sway"))
        pointer=launch([env["GDS_MAIL_TEST_POINTER"]],stdin=subprocess.PIPE,text=True)
        launch(["wtype","-s","3600000"])
        launcher=Path(env["GDS_TEST_CLOUD_A11Y"])
        launch([launcher,"--launch-immediately","--a11y=1"])
        def address():
            r=subprocess.run(["gdbus","call","--session","--dest","org.a11y.Bus","--object-path","/org/a11y/bus","--method","org.a11y.Bus.GetAddress"],env=env,text=True,capture_output=True)
            return ast.literal_eval(r.stdout)[0] if r.returncode==0 else None
        env["AT_SPI_BUS_ADDRESS"]=wait(address,"private accessibility bus")
        launch([launcher.with_name("at-spi2-registryd")])
        launch([sys.executable,"-B",__file__,"--portal",root])
        wait(lambda:(root/"portal-ready").exists(),"private file chooser")
        stack.enter_context(accounts.keyring(secrets.token_hex(18)))
        base,token,server=stack.enter_context(nextcloud(root))
        cfg,ports,_=stack.enter_context(accounts.local_demo.local_server(False))
        cfg.update({k:env[k] for k in ("WAYLAND_DISPLAY","SWAYSOCK","XDG_DATA_HOME","LANGUAGE","LC_ALL","LANG","AT_SPI_BUS_ADDRESS")})
        cfg.pop("NO_AT_BRIDGE",None)
        cfg["GDS_MAIL_SENT_MODE"]="server"
        appenv=dict(cfg)
        if ld:=os.environ.get("GDS_TEST_CLOUD_APP_LD"):appenv["LD_LIBRARY_PATH"]=ld
        def cli(*args,**kwargs):return command(binary,cfg,*args,**kwargs)[0]
        (root/FILE).write_bytes(secrets.token_bytes(8*1024*1024))
        app=launch([binary,"mailto:reader@localhost?subject=Cloud%20UI&body=Uploaded%20field%20maps."],config=appenv)
        wait(lambda:any(pid==app.pid for _,pid in windows(env)),"formal composer")
        ui=Controls(stack.enter_context(open_dbus_connection(env["AT_SPI_BUS_ADDRESS"])),pointer)
        def picture(name):subprocess.run(["grim",evidence/f"{name}.png"],env=env,check=True,timeout=7)
        def widgets():return [name for _,name,_ in ui.widgets()]
        ui.click("More draft actions")
        picture("compose-menu")
        ui.click("Cloud attachments")
        for label,value in (("Nextcloud base URL",base),("Nextcloud user ID","fixture"),("Nextcloud app password",token)):
            ui.click(label,field=True)
            subprocess.run(["wtype","-"],env=env,text=True,input=value,check=True,timeout=6)
        ui.click("Authorize file service")
        wait(lambda:len(cli("cloud","sites"))==1,"service consent and separate keyring credential")
        wait(lambda:"Choose a file" in widgets(),"authorized cloud service")
        picture("cloud-service")
        ui.click("Choose a file")
        wait(lambda:(root/"file-selected").exists(),"user selected the private file")
        wait(lambda:"Upload or retry" in widgets(),"draft attachment")
        draft=next(x["id"] for x in cli("server-drafts","list")["drafts"] if x["subject"]=="Cloud UI")
        def cloud_asset():return next((s for s in cli("cloud","list") if s["draft"]==draft),{})
        # Pause the real service while the worker is connected. Cancellation must not wait for TCP timeout.
        os.kill(server.pid,signal.SIGSTOP)
        try:
            ui.click("Upload or retry")
            wait(lambda:"Cancel upload" in widgets(),"active cancellable upload")
            picture("cloud-cancel")
            ui.click("Cancel upload")
            wait(lambda:cloud_asset().get("state")=="cancelled","cancel interrupted the blocked network job")
            assert cli("server-drafts","show",draft)["local"]["clouds"][0]["id"]==cloud_asset()["reference"]["id"]
        finally:os.kill(server.pid,signal.SIGCONT)
        ui.click("Upload or retry")
        wait(lambda:cloud_asset().get("state")=="ready","verified cloud share after retry")
        wait(lambda:any("verified" in n.lower() for n in widgets()),"visible verified state")
        picture("cloud-ready")
        (root/FILE).unlink()
        grant=cloud_asset()["grant"]
        ui.click("Done")
        ui.click("Send now")
        def mail():
            with imaplib.IMAP4("127.0.0.1",ports["imap"],timeout=6) as peer:
                peer.login(cfg["GDS_MAIL_IMAP_USER"],cfg["GDS_MAIL_IMAP_PASSWORD"])
                peer.select("INBOX",readonly=True)
                uids=peer.uid("search",None,"ALL")[1][0].split()
                if not uids:return None
                return message_from_bytes(peer.uid("fetch",uids[0],"(BODY.PEEK[])")[1][0][1],policy=policy.default)
        msg=wait(mail,"cloud link submitted from the real composer")
        assert grant["url"] in msg.get_body(("plain",)).get_content() and not list(msg.iter_attachments())
        subprocess.run([binary,"mailto:?subject=Review%20previous%20cloud%20links"],env=appenv,check=True,timeout=8)
        ui.click("More draft actions")
        ui.click("Cloud attachments")
        ui.click("Show or hide other cloud attachments")
        ui.click("Revoke link")
        wait(lambda:cloud_asset().get("state")=="revoked","revocation after SMTP acknowledgement")
        result,data=request(base,"GET","/public.php/dav/files/"+grant["url"].rsplit("/",1)[-1])
        assert result>=400 and len(data)<1024*1024
        picture("cloud-revoked")
        print("PASS formal composer authorization, private file portal, blocked network cancellation, durable draft, retry, live scope, SMTP and revocation after delivery")


if __name__=="__main__":
    if len(sys.argv)==3 and sys.argv[1]=="--portal":
        portal(Path(sys.argv[2]))
    else:
        if loader:=os.environ.pop("LD_LIBRARY_PATH",None):os.environ["GDS_TEST_CLOUD_APP_LD"]=loader
        desktop(__file__,session)
