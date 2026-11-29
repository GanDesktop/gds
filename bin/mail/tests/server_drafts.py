#!/usr/bin/env python3
"""Two independent on-disk profiles share one disposable GreenMail drafts mailbox."""
import contextlib
from email import policy
from email.message import EmailMessage
from email.parser import BytesParser
import imaplib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server

def cli(app, env, *args, check=True):
    result = subprocess.run([app, *map(str,args)],env=env,stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE,text=True,timeout=45)
    if check:
        assert result.returncode == 0, (args,result.stderr)
        return json.loads(result.stdout)
    return result

def cmd(app,env,*args):
    return cli(app,env,"server-drafts",*args)

def save(app,env,folder,body,subject=None,key=None,attachment=None):
    text=folder/(str(time.time_ns())+".txt")
    text.write_text(body)
    result=cmd(app,env,"save","--body-file",text,
               *(("--subject",subject) if subject else ()),
               *(("--to","recipient@localhost") if not key else ()),
               *(("--id",key) if key else ()),*(("--attach",attachment) if attachment else ()))
    return result["id"]

@contextlib.contextmanager
def client(env):
    with imaplib.IMAP4("127.0.0.1",int(env["GDS_MAIL_IMAP_PORT"]),timeout=8) as imap:
        imap.login(env["GDS_MAIL_USER"],env["GDS_MAIL_PASSWORD"])
        yield imap

def messages(imap,folder):
    assert imap.select(folder)[0]=="OK"
    epoch=int(imap.response("UIDVALIDITY")[1][0])
    uids=imap.uid("SEARCH",None,"UNDELETED")[1][0].split()
    out={}
    for uid in uids:
        data=next(i[1] for i in imap.uid("FETCH",uid,"(UID BODY.PEEK[])")[1] if isinstance(i,tuple))
        out[int(uid)]=BytesParser(policy=policy.default).parsebytes(data)
    return epoch,out

def exercise(app):
    with tempfile.TemporaryDirectory(prefix="gds-draft-devices-") as tmp, local_server(False,extra_users=("recipient",)) as (source,_,_):
        root=Path(tmp)
        A,B=(dict(source,XDG_DATA_HOME=str(root/k),GDS_MAIL_SENT_MODE="server") for k in ("laptop","desktop"))
        folder="Working-Drafts"
        def sync(env):
            result=cmd(app,env,"sync")
            assert result["folder"]==folder and not result["errors"],result
            return result
        def show(env,key):return cmd(app,env,"show",key)
        with client(A) as m:assert m.create(folder)[0]=="OK"
        for env in A,B:
            cli(app,env,"folders");cli(app,env,"actions","map","drafts",folder)
        path=root/"说明.bin"; content=b"\x00draft attachment\xfe";path.write_bytes(content)
        key=save(app,A,root,"shared first version","草稿",attachment=path);path.unlink()
        assert sync(A)["conflicts"]==0
        with client(A) as m:
            epoch,store=messages(m,folder)
            assert len(store)==1 and next(iter(store.values()))["X-GDS-Draft-ID"]==key
        assert sync(B)["conflicts"]==0
        assert show(B,key)["local"]["body"]=="shared first version"
        save(app,A,root,"laptop changes",key=key);save(app,B,root,"desktop offline edit",key=key)
        sync(A);assert sync(B)["conflicts"]==1
        comparison=show(B,key)
        assert comparison["local"]["body"]=="desktop offline edit" and comparison["server"][0]["fields"]["body"]=="laptop changes"
        cmd(app,B,"resolve",key,"both")
        assert len(cmd(app,B,"list")["drafts"])==2
        sync(B);sync(A)
        assert sorted(show(A,r["id"])["local"]["body"] for r in cmd(app,A,"list")["drafts"])==["desktop offline edit","laptop changes"]
        with client(B) as m:
            _,items=messages(m,folder)
            assert len(items)==2
            for item in items.values():
                file,=[p for p in item.walk() if p.get_filename()=="说明.bin"]
                assert file.get_payload(decode=True)==content
        # A server deletion cannot consume disconnected edits.
        save(app,B,root,"kept despite remote deletion",key=key)
        with client(A) as m:
            _,items=messages(m,folder)
            uid=next(u for u,msg in items.items() if msg["X-GDS-Draft-ID"]==key)
            assert m.uid("STORE",str(uid),"+FLAGS.SILENT",r"(\Deleted)")[0]=="OK";m.expunge()
        assert sync(B)["conflicts"]==1
        comparison=show(B,key)
        assert comparison["local"]["body"]=="kept despite remote deletion" and comparison["server"]==[]
        cmd(app,B,"resolve",key,"local");sync(B)
        # SMTP acceptance freezes the submitted body, then only its mapped draft UID is removed.
        sent=cmd(app,B,"send",key)
        assert sent["delivery"]=="accepted",sent
        sync(B)
        with client(A) as m:
            _,items=messages(m,folder)
            assert len(items)==1 and all(x["X-GDS-Draft-ID"]!=key for x in items.values())
        with imaplib.IMAP4("127.0.0.1",int(A["GDS_MAIL_IMAP_PORT"])) as m:
            m.login("recipient@localhost",A["GDS_MAIL_PASSWORD"])
            _,items=messages(m,"INBOX");delivered,=items.values()
            assert delivered.get_body(("plain",)).get_content().strip()=="kept despite remote deletion"
            assert not any(h.lower().startswith("x-gds-draft") for h in delivered.keys())
            assert not any(p.get_content_type()=="application/vnd.gds.draft+json" for p in delivered.walk())
            assert next(p for p in delivered.walk() if p.get_filename()=="说明.bin").get_payload(decode=True)==content
        # Edit an ordinary third-party draft, with no GDS-specific fields.
        foreign=EmailMessage();foreign["Subject"]="Other client";foreign["To"]="recipient@localhost"
        foreign["Message-ID"]="<ordinary-other-client@example.test>";foreign.set_content("outside GDS")
        with client(B) as m:assert m.append(folder,r"(\Draft)",None,foreign.as_bytes(policy=policy.SMTP))[0]=="OK"
        sync(B)
        other=next(r["id"] for r in cmd(app,B,"list")["drafts"] if r["subject"]=="Other client")
        assert show(B,other)["local"]["body"]=="outside GDS"
        cmd(app,B,"discard",other,"--confirm");sync(B)
        with client(B) as m:
            _,items=messages(m,folder);assert all(v["Subject"]!="Other client" for v in items.values())
        # A replacement mailbox can reuse UID 1 for an unrelated message.
        survivors=cmd(app,B,"list")["drafts"];assert len(survivors)==1
        old=survivors[0]["id"];save(app,B,root,"not an instruction for the replacement UID",key=old)
        with client(B) as m:
            m.select("INBOX");assert m.rename(folder,"Detached-drafts")[0]=="OK";assert m.create(folder)[0]=="OK"
            foreign.replace_header("Message-ID","<new-mailbox@example.test>")
            foreign.replace_header("Subject","Unrelated UID");assert m.append(folder,r"(\Draft)",None,foreign.as_bytes(policy=policy.SMTP))[0]=="OK"
            epoch2,items=messages(m,folder);assert list(items)==[1]
        assert sync(B)["conflicts"]==1
        assert show(B,old)["local"]["body"]=="not an instruction for the replacement UID"
        with client(B) as m:
            _,items=messages(m,folder);assert list(items)==[1] and items[1]["Subject"]=="Unrelated UID"
        # Transfer beyond a single IMAP literal and ordinary clients' rich + CID drafts.
        from rich_composition import PNG
        with client(A) as m:
            fancy=EmailMessage();fancy["Message-ID"]="<cross-client-rich@example.test>";fancy["Subject"]="External rich"
            fancy["From"]="other-sender@example.test";fancy["To"]="recipient@localhost";fancy.set_content("Equivalent fallback")
            fancy.add_alternative('<p><b>Original</b> <a href="https://example.test/plan">plan</a> <img src="cid:diagram" alt="diagram"></p>',subtype="html")
            fancy.get_payload()[-1].add_related(PNG,maintype="image",subtype="png",cid="<diagram>",disposition="inline",filename="diagram.png")
            assert m.append(folder,r"(\Draft)",None,fancy.as_bytes(policy=policy.SMTP))[0]=="OK"
        sync(B)
        rich_id=next(r["id"] for r in cmd(app,B,"list")["drafts"] if r["subject"]=="External rich")
        rich=show(B,rich_id)["local"]
        assert "Original" in rich["body"] and rich["attachments"][0]["inline"]
        assert rich["sender_hint"]=="other-sender@example.test"
        invalid=cli(app,B,"server-drafts","send",rich_id,check=False)
        assert invalid.returncode!=0 and "configured sender identity" in invalid.stderr
        assert any(s["style"]=={"Link":"https://example.test/plan"} for s in rich["format"])
        big=root/"large.bin";block=bytes(range(256))*4096;big.write_bytes(block*7)
        large_id=save(app,B,root,"large attach","Oversized IMAP literal",attachment=big)
        sync(B);sync(A)
        recovered=show(A,large_id)["local"]["attachments"][0]
        assert recovered["size"]==big.stat().st_size
        import sqlite3
        db=next((Path(A["XDG_DATA_HOME"])/"gds-mail"/"drafts").glob("*.sqlite3"))
        with sqlite3.connect(db) as conn:
            blob,=conn.execute("SELECT bytes FROM snapshots WHERE draft=? AND id=?",(large_id,recovered["id"])).fetchone()
        assert blob==big.read_bytes()
        print("PASS third-party HTML/CID, 7 MiB immutable attachment in matching bytes across bounded IMAP reads")
        from server_draft_races import exercise_races
        exercise_races(app,source,root)
        print("PASS two profiles, offline edits, compare/keep both, original attachment bytes, remote deletion, SMTP cleanup, foreign draft, old/new UIDVALIDITY",epoch,epoch2)

if __name__=="__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
