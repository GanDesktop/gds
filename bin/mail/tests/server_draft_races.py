"""Private IMAP relay for the two legal races that normal timing cannot guarantee."""
import concurrent.futures
import contextlib
import re
import socket
import socketserver
import threading


class Relay(socketserver.ThreadingTCPServer):
    daemon_threads=True
    allow_reuse_address=True
    def __init__(self,upstream):
        self.upstream=upstream
        self.barrier=None
        self.no_uidplus=False
        self.drop=False
        self.gate=threading.Lock()
        super().__init__(("127.0.0.1",0),Pipe)


class Pipe(socketserver.BaseRequestHandler):
    def handle(self):
        relay=self.server
        downstream=self.request
        upstream=socket.create_connection(("127.0.0.1",relay.upstream),timeout=20)
        upstream.settimeout(None)
        pending=[None]
        def responses():
            try:
                with upstream.makefile("rb") as src:
                    for line in src:
                        with relay.gate:
                            drop=relay.drop and pending[0] and line.upper().startswith(pending[0]+b" OK ")
                            if drop:relay.drop=False
                        if drop:
                            downstream.shutdown(socket.SHUT_RDWR)
                            return
                        if relay.no_uidplus and b"CAPABILITY" in line.upper():
                            line=re.sub(rb"(?i)\b(?:UIDPLUS|IMAP4REV2)\b",b"",line)
                        downstream.sendall(line)
            except OSError:
                pass
        reader=threading.Thread(target=responses,daemon=True);reader.start()
        try:
            with downstream.makefile("rb") as src:
                for line in src:
                    words=line.upper().split(None,2)
                    if len(words)>=2 and words[1]==b"APPEND":
                        pending[0]=words[0]
                        barrier=relay.barrier
                        if barrier is not None:barrier.wait(8)
                    upstream.sendall(line)
        except (OSError,threading.BrokenBarrierError):
            pass
        finally:
            with contextlib.suppress(OSError):upstream.shutdown(socket.SHUT_RDWR)
            upstream.close()
            reader.join(2)


def exercise_races(app,source,root):
    from server_drafts import cmd,cli,save,client,messages
    with Relay(int(source["GDS_MAIL_IMAP_PORT"])) as relay:
        thread=threading.Thread(target=relay.serve_forever,daemon=True);thread.start()
        try:
            folder="Race-Drafts"
            with client(source) as imap:assert imap.create(folder)[0]=="OK"
            A,B=(dict(source,GDS_MAIL_IMAP_PORT=str(relay.server_address[1]),XDG_DATA_HOME=str(root/k)) for k in ("race-a","race-b"))
            for env in A,B:
                cli(app,env,"folders");cli(app,env,"actions","map","drafts",folder)
            key=save(app,A,root,"base","write race")
            assert not cmd(app,A,"sync")["errors"];assert not cmd(app,B,"sync")["errors"]
            save(app,A,root,"racing A",key=key);save(app,B,root,"racing B",key=key)
            relay.barrier=threading.Barrier(2)
            with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
                task=[pool.submit(cmd,app,env,"sync") for env in (A,B)]
                for f in task:assert not f.result()["errors"]
            relay.barrier=None
            assert cmd(app,A,"sync")["conflicts"]==1
            row=cmd(app,A,"show",key); assert {v["fields"]["body"] for v in row["server"]}=={"racing A","racing B"}
            # A stale compare tag cannot authorize deletion of revisions the UI did not show.
            denied=cli(app,A,"server-drafts","resolve",key,"local","--if-match","stale",check=False)
            assert denied.returncode!=0 and "changed" in denied.stderr
            cmd(app,A,"resolve",key,"both","--if-match",row["comparison_tag"]);assert not cmd(app,A,"sync")["errors"]
            with client(source) as imap:
                _,items=messages(imap,folder);assert len(items)==2
            # Lose the tagged APPEND OK after GreenMail stores the literal, then restart the client.
            lost=save(app,A,root,"upload with missing confirmation","uncertain upload")
            relay.drop=True
            first=cli(app,A,"server-drafts","sync",check=False)
            assert first.returncode!=0 and not relay.drop
            assert not cmd(app,A,"sync")["errors"]
            with client(source) as imap:
                _,items=messages(imap,folder);assert sum(m["X-GDS-Draft-ID"]==lost for m in items.values())==1
            # A server lacking UIDPLUS may keep deleted UIDs until ordinary mailbox
            # maintenance. Never expunge another client's already-deleted message.
            with client(source) as imap:
                _,items=messages(imap,folder)
                unrelated=next(uid for uid,msg in items.items() if msg["X-GDS-Draft-ID"]!=lost)
                assert imap.uid("STORE",str(unrelated),"+FLAGS.SILENT",r"(\Deleted)")[0]=="OK"
            relay.no_uidplus=True
            cmd(app,A,"discard",lost,"--confirm");cmd(app,A,"sync")
            with client(source) as imap:
                imap.select(folder);all_uids=imap.uid("SEARCH",None,"ALL")[1][0].split()
                assert str(unrelated).encode() in all_uids
                assert not any(m["X-GDS-Draft-ID"]==lost for m in messages(imap,folder)[1].values())
            print("PASS simultaneous APPEND writers, cached comparison guard, both distinct versions, and exactly one uploaded draft after lost APPEND OK")
        finally:
            relay.shutdown();thread.join(3)
