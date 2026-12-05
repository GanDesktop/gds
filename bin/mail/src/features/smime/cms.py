"""CMS cryptography and X.509 path validation use OpenSSL. Plaintext and keys use anonymous FDs."""
import secrets
from asn1crypto import cms as cms_types


class Memory:
    def __init__(self):
        self.resources=contextlib.ExitStack()
        self.fds=[]
    def __enter__(self):return self
    def __exit__(self,*args):self.resources.close()
    def file(self,data=b""):
        fd=os.memfd_create("gds-smime",os.MFD_CLOEXEC)
        self.resources.callback(os.close,fd)
        self.fds.append(fd)
        if data:
            with os.fdopen(os.dup(fd),"wb") as stream:stream.write(data)
            os.lseek(fd,0,os.SEEK_SET)
        return f"/proc/self/fd/{fd}"
    def openssl(self,args,data=b""):
        return subprocess.run([os.environ.get("GDS_MAIL_OPENSSL","openssl"),*args],input=data,capture_output=True,
                              pass_fds=self.fds,check=False,timeout=90)


def chain(db,cert_bytes,address,purpose,embedded):
    rows=db.certs()
    roots=b"".join(r["pem"] for r in rows if r["role"]=="root")
    if not roots:return "Untrusted","No organizational root CA is trusted for this account"
    leaf=certificate(cert_bytes)
    info=attributes(leaf)
    if address not in info["emails"]:return "WrongIdentity","The certificate does not identify the From mailbox"
    others=[r["pem"] for r in rows if r["role"]=="intermediate"]+embedded
    crls=[bytes(row[0]) for row in db.db.execute("SELECT pem FROM revocations WHERE owner=?",(db.owner,))]
    with Memory() as mem:
        args=["verify","-auth_level","2","-no-CAfile","-no-CApath","-no-CAstore","-trusted",mem.file(roots),
              "-purpose","smimesign" if purpose=="sign" else "smimeencrypt","-verify_email",address]
        if others:args+=["-untrusted",mem.file(b"".join(others))]
        applicable=[c for c in crls if x509.load_pem_x509_crl(c).issuer==leaf.issuer]
        if applicable:args+=["-crl_check","-CRLfile",mem.file(b"".join(applicable))]
        result=mem.openssl([*args,mem.file(cert_bytes)])
    if result.returncode==0:return "Verified","Trusted certificate chain, usage and mailbox"
    errors={int(n) for n in re.findall(rb"error (\d+) at",result.stderr+result.stdout)}
    if 23 in errors:return "Revoked","The issuer has revoked this certificate"
    if errors.intersection({9,10}):return "Expired","A certificate in this chain is expired or not yet valid"
    if errors.intersection({12,11}):return "Untrusted","The available revocation list is expired or not yet valid"
    if 26 in errors:return "Invalid","The certificate is not valid for this S/MIME purpose"
    return "Untrusted","The certificate chain does not validate against this account’s trusted roots"


def signed_entity(db,entity,signer):
    with Memory() as mem:
        args=["cms","-sign","-binary","-md","sha256","-outform","DER","-signer",mem.file(signer["pem"]),
              "-inkey",mem.file(secret("get",signer["spki"]))]
        intermediates=[r["pem"] for r in db.certs() if r["role"]=="intermediate"]
        if intermediates:args+=["-certfile",mem.file(b"".join(intermediates))]
        signed=mem.openssl(args,entity)
    expect(signed.returncode==0,"The selected private key could not sign the message")
    boundary=("gds-smime-"+secrets.token_hex(16)).encode()
    return (b'Content-Type: multipart/signed; protocol="application/pkcs7-signature"; micalg=sha-256; boundary="'+boundary+
            b'"\r\n\r\n--'+boundary+b"\r\n"+entity+b"\r\n--"+boundary+
            b'\r\nContent-Type: application/pkcs7-signature; name="smime.p7s"\r\nContent-Disposition: attachment; filename="smime.p7s"\r\n'
            b'Content-Transfer-Encoding: base64\r\n\r\n'+canonical(base64.encodebytes(signed.stdout))+b"--"+boundary+b"--\r\n")


def encrypted_entity(db,entity,sender,recipients):
    # Include a private decryption certificate for the sender's own Sent copy.
    certificates=[db.selected(sender,"encrypt",own=True)]
    for address in dict.fromkeys(recipients):
        certificates.append(db.selected(address,"encrypt"))
    with Memory() as mem:
        args=["cms","-encrypt","-binary","-aes-256-gcm","-outform","DER"]
        unique={r["fingerprint"]:r for r in certificates}
        sealed=mem.openssl(args+[mem.file(r["pem"]) for r in unique.values()],entity)
    expect(sealed.returncode==0,"OpenSSL could not encrypt for every selected certificate")
    return (b'Content-Type: application/pkcs7-mime; smime-type=authEnveloped-data; name="smime.p7m"\r\n'
            b'Content-Disposition: attachment; filename="smime.p7m"\r\nContent-Transfer-Encoding: base64\r\n\r\n'
            +canonical(base64.encodebytes(sealed.stdout)))


def seal(db,j):
    raw=binary(j["raw"])
    outer,entity=split_message(raw)
    entity=canonical(entity)
    if j["sign"]:entity=signed_entity(db,entity,db.selected(j["sender"],"sign",own=True))
    if j["encrypt"]:entity=encrypted_entity(db,entity,j["sender"],j["recipients"])
    return b64(join_message(outer,entity))


def report(verdict,detail,signer=None,content=None):
    return dict(verdict=verdict,detail=detail,signer=signer,content=b64(content) if content is not None else None)


def verify_entity(db,der,detached,identity):
    try:
        signed=cms_types.ContentInfo.load(der,strict=True)["content"]["signer_infos"]
        strong={"sha224","sha256","sha384","sha512","sha3_224","sha3_256","sha3_384","sha3_512"}
        if any(info["digest_algorithm"]["algorithm"].native not in strong for info in signed):
            return report("Invalid","This signature uses an unsupported or obsolete digest")
    except (KeyError,TypeError,ValueError):
        return report("Invalid","Malformed CMS signature")
    with Memory() as mem:
        signers=mem.file()
        bundle=mem.file()
        args=["cms","-verify","-binary","-inform","DER","-noverify","-signer",signers,"-certsout",bundle]
        candidates=b"".join(r["pem"] for r in db.certs() if r["role"] in ("personal","contact"))
        if candidates:args+=["-certfile",mem.file(candidates)]
        if detached is not None:args+=["-content",mem.file(canonical(detached))]
        checked=mem.openssl(args,der)
        if checked.returncode!=0:
            if b"signer certificate not found" in checked.stderr.lower():return report("Unknown","Import the signing certificate to verify this signature")
            return report("Invalid","The CMS signature or signed bytes do not match")
        try:
            certs=x509.load_pem_x509_certificates(Path(signers).read_bytes())
            blob=Path(bundle).read_bytes()
            embedded=[c.public_bytes(PEM) for c in x509.load_pem_x509_certificates(blob)] if blob.strip() else []
        except ValueError:return report("Unknown","The signer certificate is missing or unreadable")
    if not certs:return report("Unknown","The message does not include its signer certificate")
    labels=", ".join(c.subject.rfc4514_string() for c in certs)
    if not identity:return report("WrongIdentity","The outer message has no unique valid From mailbox",labels,checked.stdout)
    for c in certs:
        verdict,detail=chain(db,c.public_bytes(PEM),identity,"sign",embedded)
        if verdict!="Verified":return report(verdict,detail,labels,checked.stdout)
    return report("Verified","The signature, trusted certificate chain and From mailbox match",labels,checked.stdout)


def inspect_entity(db,entity,identity,decrypt,depth=0):
    expect(depth<4,"Too many nested S/MIME protections")
    msg=email.message_from_bytes(entity,policy=policy.default)
    typ=msg.get_content_type().lower()
    if typ=="multipart/signed":
        protocol=str(msg.get_param("protocol") or "").lower()
        if protocol not in ("application/pkcs7-signature","application/x-pkcs7-signature"):
            return report("Unsigned","This entity does not contain an S/MIME signature")
        parts=raw_parts(entity,msg.get_boundary())
        if len(parts)!=2:return report("Invalid","Malformed multipart/signed message")
        signature=email.message_from_bytes(parts[1],policy=policy.default)
        if signature.get_content_type().lower()!=protocol:return report("Invalid","The signature MIME type does not match the declaration")
        der=signature.get_payload(decode=True)
        if not der:return report("Invalid","The detached signature is empty")
        return unwrap_signed(db,verify_entity(db,der,parts[0],identity),identity,decrypt,depth)
    if typ not in ("application/pkcs7-mime","application/x-pkcs7-mime"):
        return report("Unsigned","No S/MIME signature",content=entity if depth else None)
    der=msg.get_payload(decode=True)
    if not der:return report("Invalid","Empty CMS entity")
    try:oid=cms_types.ContentInfo.load(der,strict=True)["content_type"].dotted
    except (ValueError,TypeError):return report("Invalid","Malformed CMS ContentInfo")
    if oid=="1.2.840.113549.1.7.2":return unwrap_signed(db,verify_entity(db,der,None,identity),identity,decrypt,depth)
    if oid not in ("1.2.840.113549.1.7.3","1.2.840.113549.1.9.16.1.23"):
        return report("Unknown","Unsupported CMS content type")
    if not decrypt:return report("Encrypted","This message requires a local recipient private key")
    candidates=sorted((r for r in db.certs() if r["role"]=="personal"),key=lambda r:r["not_after"],reverse=True)
    for choice in candidates:
        try:key=secret("get",choice["spki"])
        except ValueError:continue
        with Memory() as mem:
            result=mem.openssl(["cms","-decrypt","-binary","-inform","DER","-recip",mem.file(choice["pem"]),"-inkey",mem.file(key)],der)
        if result.returncode==0:return inspect_entity(db,result.stdout,identity,True,depth+1)
    return report("Encrypted","No available private key could open this message. Unlock the keyring or import its original PKCS#12 identity")


def unwrap_signed(db,result,identity,decrypt,depth):
    if not decrypt or not result.get("content"):return result
    payload=binary(result["content"])
    if email.message_from_bytes(payload,policy=policy.default).get_content_type().lower() not in (
        "application/pkcs7-mime","application/x-pkcs7-mime","multipart/signed"):return result
    inner=inspect_entity(db,payload,identity,True,depth+1)
    if inner["content"] is None or inner["verdict"] not in ("Verified","Unsigned"):return inner
    return dict(result,content=inner["content"])


def inspect_message(db,j):
    raw=binary(j["raw"])
    m=email.message_from_bytes(raw,policy=policy.default)
    try:
        headers=m.get_all("From",[])
        authors=headers[0].addresses if len(headers)==1 and not headers[0].defects else []
        identity=mailbox_value(authors[0].addr_spec) if len(authors)==1 else None
    except (ValueError,IndexError,AttributeError):identity=None
    _,entity=split_message(raw)
    return inspect_entity(db,entity,identity,j["decrypt"])


def export_identity(db,j):
    expect(j.get("password"),"Enter a password for the encrypted PKCS#12 export")
    row=next((r for r in db.certs() if r["fingerprint"]==j["fingerprint"] and r["role"]=="personal"),None)
    expect(row,"Unknown private identity for this account")
    key=serialization.load_pem_private_key(secret("get",row["spki"]),None)
    bundle=pkcs12.serialize_key_and_certificates(row["subject"].encode(),key,certificate(row["pem"]),
             [certificate(r["pem"]) for r in db.certs() if r["role"]=="intermediate"],
             serialization.BestAvailableEncryption(j["password"].encode()))
    return b64(bundle)


def main():
    j=json.loads(sys.stdin.buffer.readline())
    db=CertificateStore(j["root"],j["scope"])
    with db.db:
        action=j["action"]
        if action=="preview":
            raw=binary(j["bytes"])
            if j["kind"]=="identity":
                key,cert,_=pkcs12.load_key_and_certificates(raw,j["password"].encode() if j["password"] else None)
                expect(key and cert,"PKCS#12 has no identity")
            elif j["kind"]=="crl":
                rev=x509.load_pem_x509_crl(raw) if b"-----BEGIN" in raw else x509.load_der_x509_crl(raw)
                cert=None
                result=dict(subject=rev.issuer.rfc4514_string(),fingerprint=rev.fingerprint(hashes.SHA256()).hex(),emails=[])
            else:cert=certificate(raw)
            if cert:result=attributes(cert)
        elif action=="list":result=db.catalog()
        elif action=="request":result=db.request(j["address"])
        elif action=="import":result=db.import_file(j)
        elif action=="select":result=db.select(j["fingerprint"],j["address"],j["purpose"])
        elif action=="distrust":result=db.distrust(j["fingerprint"])
        elif action=="export":result=export_identity(db,j)
        elif action=="seal":result=seal(db,j)
        elif action=="inspect":result=inspect_message(db,j)
        else:raise ValueError("Unknown S/MIME action")
    print(json.dumps(dict(result=result)),flush=True)


try:main()
except (ValueError,OSError,KeyError,IndexError,TypeError,sqlite3.Error,subprocess.SubprocessError) as e:
    print(json.dumps(dict(error=str(e))),flush=True)
