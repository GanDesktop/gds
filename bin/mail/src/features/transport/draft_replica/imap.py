"""Reconcile immutable draft revisions. Only verified UIDs in the configured folder are retired."""
HEADERS = "X-GDS-Draft-ID X-GDS-Draft-Version X-GDS-Draft-Parents Message-ID"
TOKEN = re.compile(r"[0-9a-f]{64}")


def token_for(key, local_hash):
    return hashlib.sha256((key + ":" + local_hash).encode()).hexdigest()


class DraftMailbox:
    def __init__(self, client, folder, account):
        self.client, self.folder, self.account = client, folder, account
        checked(client.select(quoted_folder(folder)))
        self.epoch = uid_number(client.response("UIDVALIDITY")[1][0])
        _, capabilities = client.capability()
        self.uidplus = any(b"UIDPLUS" in line.upper().split() or b"IMAP4REV2" in line.upper().split()
                           for line in capabilities if isinstance(line,bytes))
        self.content = {}

    def entries(self):
        result = {}
        for uid in uid_list(self.client, "UNDELETED"):
            response = checked(self.client.uid("FETCH", str(uid), f"(UID RFC822.SIZE BODY.PEEK[HEADER.FIELDS ({HEADERS})])"))
            header = fetch_literal(response, uid, rb"BODY\[HEADER\.FIELDS[^\]]*\]")
            if header is None:
                continue  # Expunged between SEARCH and FETCH.
            hdr = BytesParser(policy=policy.default).parsebytes(header)
            raw_id = str(hdr.get("X-GDS-Draft-ID","")).strip()
            message_id = str(hdr.get("Message-ID","")).strip()
            match = re.fullmatch(r"<([-0-9a-fA-F]{36})@drafts\.gds-mail\.local>", message_id)
            try:
                key = str(uuid.UUID(raw_id or (match[1] if match else "")))
            except ValueError:
                identity = message_id or f"uid:{self.folder}:{self.epoch}:{uid}"
                key = str(uuid.uuid5(uuid.NAMESPACE_URL, self.account + ":" + identity))
            version = str(hdr.get("X-GDS-Draft-Version","")).strip()
            parents = set(str(hdr.get("X-GDS-Draft-Parents","")).split())
            if not TOKEN.fullmatch(version):
                version = f"imap-{self.epoch}-{uid}"
                parents.clear()
            entry = dict(folder=self.folder,epoch=self.epoch,uid=uid,version=version)
            result.setdefault(key,[]).append((entry,parents))
        return result

    def bundle(self,key,head):
        uid=head["uid"]
        if uid not in self.content:
            sizes = checked(self.client.uid("FETCH",str(uid),"(UID RFC822.SIZE)"))
            size = next((int(m[1]) for row in sizes if isinstance(row,bytes)
                         and (m:=re.search(rb"RFC822\.SIZE (\d+)",row,re.I))),None)
            if size is None:
                raise MailError("A draft disappeared. Synchronize again.")
            if size <= MAX_MESSAGE:
                raw = fetch_literal(checked(self.client.uid("FETCH",str(uid),"(UID BODY.PEEK[])")),uid)
                if raw is None:
                    raise MailError("The draft changed during download. Synchronize again.")
            else:
                data=bytearray()
                while len(data)<size:
                    start=len(data)
                    count=min(size-start,512*1024)
                    section=rb"BODY\[\]<"+str(start).encode()+rb">"
                    chunk=fetch_literal(checked(self.client.uid("FETCH",str(uid),f"(UID BODY.PEEK[]<{start}.{count}>)")),uid,section)
                    if not chunk or len(chunk)>count:
                        raise MailError("The draft download was interrupted. Its local copy is preserved.")
                    data.extend(chunk)
                raw=bytes(data)
            self.content[uid] = decode_draft(key,raw)
        return self.content[uid]

    def versions(self,key,entries,base):
        versions = {}
        for head, parents in entries:
            token = head["version"]
            # Another client may copy GDS headers while modifying the actual MIME.
            if TOKEN.fullmatch(token) and (not base or head != base["head"]):
                bundle, exact = self.bundle(key,head)
                if not exact:
                    head = dict(head,version=f'imap-{self.epoch}-{head["uid"]}')
                    parents = {token}
            versions.setdefault(head["version"],[]).append((head, parents))
        parents = {p for copies in versions.values() for _, group in copies for p in group}
        return versions, (set(versions)-parents or set(versions))

    def check_epoch(self):
        rows=checked(self.client.status(quoted_folder(self.folder),"(UIDVALIDITY)"))
        generation=next((int(m[1]) for row in rows if isinstance(row,bytes) and (m:=re.search(rb"UIDVALIDITY (\d+)",row,re.I))),None)
        if generation!=self.epoch:
            raise MailError("The IMAP drafts folder changed generation. Synchronize again.")

    def retire(self, heads):
        if not heads:
            return
        self.check_epoch()
        for head in heads:
            if head["folder"] != self.folder or head["epoch"] != self.epoch:
                raise MailError("Draft folder identity changed. No deletion was performed.")
            uid = str(head["uid"])
            checked(self.client.uid("STORE", uid, "+FLAGS.SILENT", r"(\Deleted)"))
            if self.uidplus:
                checked(self.client.uid("EXPUNGE",uid))
        # Without UIDPLUS leave the acknowledged UID flagged. Never EXPUNGE a whole mailbox.

    def append(self,key,version,parents,bundle,sender):
        self.check_epoch()
        raw = compose_draft(key,version,parents,bundle,sender)
        checked(self.client.append(quoted_folder(self.folder),r"(\Draft)",None,raw))
        refreshed = self.entries().get(key, [])
        copies = [h for h,_ in refreshed if h["version"] == version]
        if not copies:
            raise MailError("Draft APPEND needs verification. Synchronize again before retrying.")
        return copies[0]


def reconcile(mail,key,local,remote,protected,sender):
    watched = local.get("hash")
    base, choice, intent = local.get("base"), local.get("choice"), local.get("intent")
    versions, live = mail.versions(key,remote,base)
    heads = [versions[t][0][0] for t in sorted(live)]
    all_heads = [h for group in versions.values() for h,_ in group]
    def result(kind, **kwargs):
        return dict(id=key, observed=watched, kind=kind, **kwargs)
    def conflict():
        return result("conflict",variants=[dict(head=h,bundle=mail.bundle(key,h)[0]) for h in heads])
    def accept(head):
        return result("adopt",head=head,bundle=mail.bundle(key,head)[0])
    def publish():
        latest = mail.entries().get(key,[])
        if {(h["uid"],h["version"]) for h,_ in remote} != {(h["uid"],h["version"]) for h,_ in latest}:
            moved, tips = mail.versions(key,latest,base)
            reviewed = [moved[t][0][0] for t in sorted(tips)]
            return result("conflict",variants=[dict(head=h,bundle=mail.bundle(key,h)[0]) for h in reviewed])
        if watched is None:
            mail.retire(all_heads)
            return result("gone")
        version=token_for(key,watched)
        if version in live:
            chosen=versions[version][0][0]
        else:
            if local.get("bundle") is None:
                raise MailError("The local draft changed; synchronize again.")
            chosen=mail.append(key,version,live,local["bundle"],sender)
        mail.retire([h for h in all_heads if h!=chosen])
        return result("base",head=chosen)
    if choice is not None:
        # An explicit comparison authorizes only the server versions the user saw.
        # A completed upload with missing acknowledgement is safe to recognize again.
        if watched and live == {token_for(key,watched)}:
            return result("base",head=heads[0])
        if sorted(choice["heads"],key=lambda h:h["uid"]) != sorted(heads,key=lambda h:h["uid"]):
            return conflict()
        preferred=choice.get("preferred")
        if preferred and watched==preferred[1] and preferred[0] in heads:
            mail.retire([h for h in all_heads if h!=preferred[0]])
            return result("base",head=preferred[0])
        return publish()
    if not base:
        if watched and live=={token_for(key,watched)}:
            return result("base",head=heads[0])
        if not live:
            return publish() if watched else result("gone")
        if len(live)==1 and intent and live=={token_for(key,intent)}:
            return publish()
        if watched is None and not local.get("conflict") and not intent and len(live)==1:
            return accept(heads[0])
        return conflict()
    previous=base["head"]
    if not live:
        if watched is None:
            return result("gone")
        if (watched==base["hash"] and key!=protected and not local.get("conflict")
                and (previous["epoch"],previous["folder"])==(mail.epoch,mail.folder)):
            return result("gone")
        return conflict()
    if watched and live=={token_for(key,watched)}:
        head=heads[0]
        if head==previous and watched==base["hash"] and not local.get("conflict") and len(all_heads)==1:
            return None
        mail.retire([h for h in all_heads if h!=head])
        return result("base",head=head)
    if len(heads)!=1:
        return conflict()
    head=heads[0]
    if head["version"] == previous["version"] and head["folder"] == previous["folder"]:
        if watched!=base["hash"]:
            return publish()
        return result("base",head=head) if head!=previous or local.get("conflict") else None
    if watched is not None and watched==base["hash"] and key!=protected and not local.get("conflict"):
        return accept(head)
    return conflict()


def sync_server(req):
    local=req["request"]["local"]
    with mailbox_connection() as client:
        catalog=folder_catalog(client)
        mapped=req.get("folder")
        candidates=[f["name"] for f in catalog if f["selectable"] and f["name"].upper()!="INBOX"
                    and (f["name"]==mapped if mapped else any(s.lower()==r"\drafts" for s in f["flags"]))]
        if len(candidates)!=1:
            return dict(folder=None,updates=[],errors=[])
        mail=DraftMailbox(client,candidates[0],req["account"])
        index=mail.entries()
        output,errors=[],[]
        private=set(req["request"].get("private",[]))
        for key in sorted((set(local)|set(index))-private):
            try:
                rec=local.get(key,{})
                change=reconcile(mail,key,rec,index.get(key,[]),req["request"].get("protected"),req.get("sender"))
                if change:
                    output.append(change)
            except MailError as exc:
                errors.append(str(exc))
        return dict(folder=mail.folder,updates=output,errors=errors)


if __name__ == "gds_drafts":
    try:
        print(json.dumps(sync_server(json.load(sys.stdin)),ensure_ascii=False))
    except (AuthenticationFailure, MailError) as exc:
        print(str(exc),file=sys.stderr)
        sys.exit(1)
    except (OSError, imaplib.IMAP4.error, ValueError, KeyError, TypeError):
        print("Server drafts could not be synchronized. Local edits were preserved.",file=sys.stderr)
        sys.exit(1)
