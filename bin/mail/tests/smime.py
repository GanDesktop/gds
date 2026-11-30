"""S/MIME enrollment, trust, renewal and real SMTP/IMAP interoperability with OpenSSL CMS."""
import contextlib
import datetime as dt
import imaplib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys

import accounts


def generate(folder,action="fixture",csr=None):
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes,serialization
    from cryptography.hazmat.primitives.asymmetric import rsa
    from cryptography.hazmat.primitives.serialization import pkcs12
    from cryptography.x509.oid import NameOID,ExtendedKeyUsageOID
    now=dt.datetime.now(dt.timezone.utc)
    pem=serialization.Encoding.PEM
    def issue(name,mail,issuer=None,authority=False,expired=False,request=None):
        key=rsa.generate_private_key(public_exponent=65537,key_size=2048) if not request else None
        pub=key.public_key() if key else request.public_key()
        ca,cakey=issuer or (None,None)
        dn=x509.Name([x509.NameAttribute(NameOID.COMMON_NAME,name)])
        builder=(x509.CertificateBuilder().subject_name(dn).issuer_name(ca.subject if ca else dn)
                 .public_key(pub).serial_number(x509.random_serial_number()).not_valid_before(now-dt.timedelta(days=4))
                 .not_valid_after(now+(dt.timedelta(days=-1) if expired else dt.timedelta(days=90)))
                 .add_extension(x509.BasicConstraints(ca=authority,path_length=None),True)
                 .add_extension(x509.SubjectKeyIdentifier.from_public_key(pub),False)
                 .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(cakey.public_key() if cakey else pub),False)
                 .add_extension(x509.KeyUsage(True,False,not authority,False,False,authority,authority,None,None),True))
        if not authority:
            builder=builder.add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.EMAIL_PROTECTION]),False).add_extension(x509.SubjectAlternativeName([x509.RFC822Name(mail)]),False)
        leaf=builder.sign(cakey or key,hashes.SHA256())
        (folder/f"{name}.pem").write_bytes(leaf.public_bytes(pem))
        if key:
            (folder/f"{name}.key").write_bytes(key.private_bytes(pem,serialization.PrivateFormat.PKCS8,serialization.NoEncryption()))
            if not authority:
                (folder/f"{name}.p12").write_bytes(pkcs12.serialize_key_and_certificates(name.encode(),key,leaf,
                    [ca] if ca else [],serialization.BestAvailableEncryption(b"fixture-export")))
        return leaf,key
    if action=="issued":
        issuer=x509.load_pem_x509_certificate((folder/"department.pem").read_bytes())
        issuer_key=serialization.load_pem_private_key((folder/"department.key").read_bytes(),None)
        r=x509.load_pem_x509_csr(csr.read_bytes());assert r.is_signature_valid
        assert r.extensions.get_extension_for_class(x509.SubjectAlternativeName).value.get_values_for_type(x509.RFC822Name)==["bob@localhost"]
        return issue("renewed","bob@localhost",(issuer,issuer_key),request=r)
    root=issue("organization","",authority=True)
    intermediate=issue("department","",root,authority=True)
    alice=issue("sender","reader@localhost",intermediate)
    issue("receiver","bob@localhost",intermediate)
    issue("old","reader@localhost",intermediate,expired=True)
    unknown=issue("outside-ca","",authority=True)
    issue("outside","reader@localhost",unknown)
    crl=(x509.CertificateRevocationListBuilder().issuer_name(intermediate[0].subject).last_update(now-dt.timedelta(minutes=1)).next_update(now+dt.timedelta(days=4))
         .add_revoked_certificate(x509.RevokedCertificateBuilder().serial_number(alice[0].serial_number).revocation_date(now-dt.timedelta(minutes=1)).build())
         .sign(intermediate[1],hashes.SHA256()))
    (folder/"department.crl").write_bytes(crl.public_bytes(pem))


def cli(binary,env,*args,password=None,ok=True):
    cfg=dict(env,GDS_MAIL_SMIME_PYTHON=os.environ["GDS_TEST_SMIME_PYTHON"],GDS_MAIL_OPENSSL=os.environ["GDS_TEST_SMIME_OPENSSL"])
    if ld:=os.environ.get("GDS_TEST_SMIME_LD"):cfg["LD_LIBRARY_PATH"]=ld
    out=subprocess.run([binary,*map(str,args)],env=cfg,input=password,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,timeout=50)
    assert (out.returncode==0)==ok,(args,out.stderr[-400:])
    if not ok:return out.stderr
    try:return json.loads(out.stdout)
    except ValueError:return out.stdout


def cfg_for(cfg,user):
    return dict(cfg,GDS_MAIL_USER=user,GDS_MAIL_FROM=user,GDS_MAIL_IMAP_USER=user,GDS_MAIL_SMTP_USER=user)


def setup(binary,cfg,folder,role):
    def run(*args,**kwargs):return cli(binary,cfg,"smime",*args,**kwargs)
    fp=run("import","root",folder/"organization.pem")["fingerprint"]
    run("import","intermediate",folder/"department.pem")
    id=run("import","identity",folder/(role+".p12"),password="fixture-export")["fingerprint"]
    own="reader@localhost" if role=="sender" else "bob@localhost"
    other="receiver" if role=="sender" else "sender"
    cid=run("import","contact",folder/(other+".pem"))["fingerprint"]
    run("select",id,own,"sign")
    run("select",id,own,"encrypt")
    run("select",cid,"bob@localhost" if role=="sender" else "reader@localhost","encrypt")
    return fp,id


def openssl(*args,data=None):
    p=subprocess.run([os.environ["GDS_TEST_SMIME_OPENSSL"],*map(str,args)],input=data,capture_output=True,timeout=20)
    assert p.returncode==0,p.stderr[-350:]
    return p.stdout


def reference(folder,identity="sender",opaque=False):
    entity=b"Content-Type: text/plain; charset=utf-8\r\n\r\nField measurements: 83\r\n"
    sealed=openssl("cms","-sign","-binary","-md","sha256","-outform","SMIME","-signer",folder/(identity+".pem"),
                   "-inkey",folder/(identity+".key"),*(["-certfile",folder/"department.pem"] if identity!="outside" else []),
                   *(["-nodetach"] if opaque else []),data=entity)
    return b"From: Field team <reader@localhost>\r\nTo: bob@localhost\r\nSubject: Field measurements\r\n"+sealed


def latest(config):
    with imaplib.IMAP4("127.0.0.1",int(config["GDS_MAIL_IMAP_PORT"]),timeout=8) as peer:
        peer.login(config["GDS_MAIL_IMAP_USER"],config["GDS_MAIL_IMAP_PASSWORD"])
        peer.select("INBOX",readonly=True)
        items=peer.uid("search",None,"ALL")[1][0].split()
        return peer.uid("fetch",items[-1],"(BODY.PEEK[])")[1][0][1] if items else None


def exercise(binary):
    root=Path(os.environ["HOME"]).parent
    folder=root/"organization-fixture";folder.mkdir(mode=0o700)
    generate(folder)
    with accounts.keyring(secrets.token_hex(16)), accounts.local_demo.local_server(False,extra_users=("bob",)) as (cfg,_,__):
        bob=cfg_for(cfg,"bob@localhost")
        authority,sender=setup(binary,cfg,folder,"sender")
        _,receiver=setup(binary,bob,folder,"receiver")
        tag=secrets.token_hex(18)
        def send(subject,content):
            body=folder/"body.txt";body.write_text(content)
            cli(binary,cfg,"send","--to","bob@localhost","--subject",subject,"--body-file",body,"--scheme","smime","--sign","--encrypt")
            wire=latest(bob)
            assert wire and content.encode() not in wire
            return wire
        def inspect(env,raw,decrypt=False):
            src=folder/"incoming.eml";src.write_bytes(raw)
            return cli(binary,env,"protection","inspect",src,*(["--decrypt"] if decrypt else []))
        # Independent verification/decryption uses only OpenSSL and the receiving party's original key.
        old=send("S/MIME private measurement",tag)
        signed=openssl("cms","-decrypt","-binary","-inform","SMIME","-recip",folder/"receiver.pem","-inkey",folder/"receiver.key",data=old)
        content=openssl("cms","-verify","-inform","SMIME","-CAfile",folder/"organization.pem",data=signed)
        assert tag.encode() in content
        assert inspect(bob,old)["verdict"]=="encrypted"
        assert inspect(bob,old,True)["verdict"]=="verified"
        for kind,expected in [("sender","verified"),("old","expired"),("outside","untrusted")]:
            for opaque in (True,False):assert inspect(bob,reference(folder,kind,opaque))["verdict"]==expected,(kind,opaque)
        content=b"Content-Type: text/plain\r\n\r\nIndependent encrypted reading\r\n"
        public_header=b"From: reader@localhost\r\nTo: bob@localhost\r\n"
        external=openssl("cms","-encrypt","-binary","-aes-256-cbc","-outform","SMIME",folder/"receiver.pem",data=content)
        assert inspect(bob,public_header+external)["verdict"]=="encrypted"
        decoded=folder/"external-clear.mime"
        external_path=folder/"external-cbc.eml";external_path.write_bytes(public_header+external)
        assert cli(binary,bob,"protection","inspect",external_path,"--decrypt","--save-content",decoded)["verdict"]=="unsigned"
        assert decoded.read_bytes()==content
        outside_signed=openssl("cms","-sign","-binary","-md","sha256","-outform","SMIME","-nodetach","-signer",
                               folder/"sender.pem","-inkey",folder/"sender.key",data=external)
        assert inspect(bob,public_header+outside_signed,True)["verdict"]=="verified"
        # Resolve a signer omitted from the MIME part against the account's known public certificates.
        for name,expected in [("sender","verified"),("outside","unknown")]:
            no_cert=openssl("cms","-sign","-binary","-nocerts","-md","sha256","-outform","SMIME","-signer",
                            folder/(name+".pem"),"-inkey",folder/(name+".key"),data=content)
            omitted=inspect(bob,public_header+no_cert);assert omitted["verdict"]==expected,(name,omitted)
        detached=reference(folder)
        assert inspect(bob,detached.replace(b"measurements: 83",b"measurements: 93"))["verdict"]=="invalid"
        assert inspect(bob,detached.replace(b"reader@localhost",b"mismatch@localhost"))["verdict"]=="wrong-identity"
        # Re-enrollment creates a *new* private key. The CA returns only a signed public certificate.
        csr=folder/"renewal.csr"
        cli(binary,bob,"smime","request","bob@localhost",csr)
        generate(folder,"issued",csr)
        renewed=cli(binary,bob,"smime","import","issued",folder/"renewed.pem")["fingerprint"]
        assert renewed!=receiver
        for use in ("sign","encrypt"):cli(binary,bob,"smime","select",renewed,"bob@localhost",use)
        cli(binary,cfg,"smime","import","contact",folder/"renewed.pem")
        cli(binary,cfg,"smime","select",renewed,"bob@localhost","encrypt")
        new=send("Renewed certificate",tag+"-new")
        # OpenSSL cannot read the new version with the old key; the client reads both.
        other=subprocess.run([os.environ["GDS_TEST_SMIME_OPENSSL"],"cms","-decrypt","-binary","-inform","SMIME","-recip",folder/"receiver.pem","-inkey",folder/"receiver.key"],input=new,capture_output=True)
        assert other.returncode!=0
        assert inspect(bob,new,True)["verdict"]==inspect(bob,old,True)["verdict"]=="verified"
        exported=folder/"identity-backup.p12"
        cli(binary,bob,"smime","export",renewed,exported,password="distinct-backup-secret")
        openssl("pkcs12","-in",exported,"-noout","-passin","stdin",data=b"distinct-backup-secret\n")
        cli(binary,bob,"smime","import","crl",folder/"department.crl")
        assert inspect(bob,detached)["verdict"]=="revoked"
        cli(binary,cfg,"smime","distrust",authority)
        assert inspect(cfg,detached)["verdict"]=="untrusted"
        assert all(x["fingerprint"]!=renewed or x["role"]!="personal" for x in cli(binary,cfg,"smime","list"))
        print("PASS independent OpenSSL CMS and real SMTP/IMAP, opaque/detached signatures, encrypted recipients, wrong identity, expiry, trust, revocation, CSR renewal, retained historical decryption keys and encrypted export")


if __name__=="__main__":
    if sys.argv[1]=="--generate":generate(Path(sys.argv[2]));sys.exit(0)
    binary=str(Path(sys.argv[1]).resolve())
    if "--private-session" in sys.argv:exercise(binary)
    else:
        os.environ["GDS_TEST_SMIME_PYTHON"]=os.environ["GDS_MAIL_SMIME_PYTHON"]
        os.environ["GDS_TEST_SMIME_OPENSSL"]=os.environ["GDS_MAIL_OPENSSL"]
        if ld:=os.environ.pop("LD_LIBRARY_PATH",None):os.environ["GDS_TEST_SMIME_LD"]=ld
        accounts.isolated(binary,__file__)
