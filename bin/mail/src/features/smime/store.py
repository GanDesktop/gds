"""Account-local public certificates and pinning. Private keys only cross an in-memory keyring pipe."""
import base64
import contextlib
import datetime as dt
import email
from email import policy
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.hazmat.primitives.serialization import pkcs12
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

PEM=serialization.Encoding.PEM
DER=serialization.Encoding.DER
UTC=dt.timezone.utc


def expect(ok,message):
    if not ok:
        raise ValueError(message)


def b64(data):
    return base64.b64encode(data).decode("ascii")


def binary(data):
    return base64.b64decode(data,validate=True)


def fingerprint(cert):
    return cert.fingerprint(hashes.SHA256()).hex()


def spki(key):
    return hashlib.sha256(key.public_bytes(DER,serialization.PublicFormat.SubjectPublicKeyInfo)).hexdigest()


def mailbox_value(value):
    expect(isinstance(value,str) and 3<=len(value)<=254 and value.count("@")==1
           and all(32<ord(c)<127 and c not in ',;<>"()' for c in value), "Enter a single ASCII mailbox address")
    return value.lower()


def certificate(raw):
    return x509.load_pem_x509_certificate(raw) if b"-----BEGIN CERTIFICATE-----" in raw else x509.load_der_x509_certificate(raw)


def extension(cert,cls):
    try:return cert.extensions.get_extension_for_class(cls).value
    except x509.ExtensionNotFound:return None


def attributes(cert):
    san=extension(cert,x509.SubjectAlternativeName)
    mails=list(san.get_values_for_type(x509.RFC822Name)) if san else []
    if not mails:
        mails=[o.value for o in cert.subject.get_attributes_for_oid(NameOID.EMAIL_ADDRESS)]
    eku=extension(cert,x509.ExtendedKeyUsage)
    use=extension(cert,x509.KeyUsage)
    bc=extension(cert,x509.BasicConstraints)
    mail=eku is None or ExtendedKeyUsageOID.EMAIL_PROTECTION in eku
    return dict(fingerprint=fingerprint(cert),subject=cert.subject.rfc4514_string(),issuer=cert.issuer.rfc4514_string(),
                emails=sorted(set(m.lower() for m in mails)),spki=spki(cert.public_key()),
                not_before=cert.not_valid_before_utc.isoformat(),not_after=cert.not_valid_after_utc.isoformat(),
                ca=bool(bc and bc.ca and (use is None or use.key_cert_sign)),sign=bool(mail and (use is None or use.digital_signature or use.content_commitment)),
                encrypt=bool(mail and (use is None or use.key_encipherment or use.key_agreement)))


def secret(operation,slot,key=None):
    print(json.dumps(dict(keyring=operation,slot=slot,value=b64(key) if key is not None else None)),flush=True)
    reply=json.loads(sys.stdin.buffer.readline())
    expect(not reply.get("error"),reply.get("error"))
    return binary(reply["value"]) if reply.get("value") is not None else None


class CertificateStore:
    def __init__(self,root,owner):
        path=Path(root)/"smime.sqlite3"
        with open(os.open(path,os.O_CREAT|os.O_RDWR,0o600),"rb"):pass
        self.db=sqlite3.connect(path,timeout=10)
        self.owner=owner
        self.db.executescript("""
        CREATE TABLE IF NOT EXISTS certificates(
            owner TEXT, fingerprint TEXT, pem BLOB NOT NULL, attributes TEXT NOT NULL, role TEXT NOT NULL,
            PRIMARY KEY(owner,fingerprint));
        CREATE TABLE IF NOT EXISTS selections(
            owner TEXT,address TEXT,purpose TEXT,fingerprint TEXT NOT NULL,PRIMARY KEY(owner,address,purpose));
        CREATE TABLE IF NOT EXISTS requests(owner TEXT,spki TEXT,address TEXT NOT NULL, csr BLOB NOT NULL,
            PRIMARY KEY(owner,spki));
        CREATE TABLE IF NOT EXISTS revocations(owner TEXT,digest TEXT,pem BLOB NOT NULL,PRIMARY KEY(owner,digest));
        """)

    def keys(self):
        stored={row[0] for row in self.db.execute("SELECT spki FROM requests WHERE owner=?",(self.owner,))}
        stored.update(json.loads(row[0])["spki"] for row in self.db.execute("SELECT attributes FROM certificates WHERE owner=? AND role='personal'",(self.owner,)))
        return stored

    def certs(self):
        return [dict(json.loads(meta),pem=pem,role=role) for meta,pem,role in self.db.execute(
            "SELECT attributes,pem,role FROM certificates WHERE owner=? ORDER BY fingerprint",(self.owner,))]

    def preferred(self):
        return {(address,purpose):fp for address,purpose,fp in self.db.execute(
            "SELECT address,purpose,fingerprint FROM selections WHERE owner=?",(self.owner,))}

    def catalog(self):
        prefs=self.preferred()
        now=dt.datetime.now(UTC)
        out=[]
        for row in self.certs():
            row.pop("pem")
            row["selected"]=[f"{purpose} {addr}" for (addr,purpose),fp in prefs.items() if fp==row["fingerprint"]]
            row["validity"]="expired" if dt.datetime.fromisoformat(row["not_after"])<=now else (
                "future" if dt.datetime.fromisoformat(row["not_before"])>now else "current")
            out.append(row)
        return out

    def put(self,cert,role):
        meta=attributes(cert)
        if role in ("root","intermediate"):
            expect(meta["ca"],"This certificate cannot issue certificates")
            if role=="root":
                expect(cert.subject==cert.issuer,"Select a self-issued organizational root CA")
                cert.verify_directly_issued_by(cert)
        else:
            expect(not meta["ca"] and meta["emails"],"Select a personal certificate containing an email address")
        old=self.db.execute("SELECT role FROM certificates WHERE owner=? AND fingerprint=?",(self.owner,meta["fingerprint"])).fetchone()
        if old and (old[0]=="personal" and role=="contact" or old[0]=="root" and role=="intermediate"):
            role=old[0]
        self.db.execute("INSERT INTO certificates VALUES(?,?,?,?,?) ON CONFLICT(owner,fingerprint) DO UPDATE SET role=excluded.role",
                        (self.owner,meta["fingerprint"],cert.public_bytes(PEM),json.dumps(meta),role))
        return meta

    def import_file(self,j):
        raw=binary(j["bytes"])
        kind=j["kind"]
        if kind=="crl":
            crl=x509.load_pem_x509_crl(raw) if b"-----BEGIN" in raw else x509.load_der_x509_crl(raw)
            issuers=[certificate(row["pem"]) for row in self.certs() if row["role"] in ("root","intermediate")]
            expect(any(c.subject==crl.issuer and crl.is_signature_valid(c.public_key()) for c in issuers),
                   "Import the CRL issuer certificate first and check its signature")
            self.db.execute("INSERT OR REPLACE INTO revocations VALUES(?,?,?)",(self.owner,hashlib.sha256(crl.public_bytes(DER)).hexdigest(),crl.public_bytes(PEM)))
            return "crl"
        if kind=="identity":
            key,leaf,others=pkcs12.load_key_and_certificates(raw,j["password"].encode() if j.get("password") else None)
            expect(key and leaf and spki(key.public_key())==spki(leaf.public_key()),"PKCS#12 must include a matching certificate and private key")
            info=self.put(leaf,"personal")
            self.store_key(key)
            for extra in others:
                if attributes(extra)["ca"]:
                    self.put(extra,"intermediate")
        elif kind=="issued":
            cert=certificate(raw)
            expect(spki(cert.public_key()) in self.keys(),"No matching requested or historical private key belongs to this account")
            key=serialization.load_pem_private_key(secret("get",spki(cert.public_key())),None)
            expect(spki(key.public_key())==spki(cert.public_key()),"Stored private key does not match the issued certificate")
            info=self.put(cert,"personal")
        else:
            expect(kind in ("root","intermediate","contact"),"Unknown certificate role")
            info=self.put(certificate(raw),kind)
        return info["fingerprint"]

    def store_key(self,key):
        data=key.private_bytes(PEM,serialization.PrivateFormat.PKCS8,serialization.NoEncryption())
        secret("put",spki(key.public_key()),data)

    def request(self,address):
        address=mailbox_value(address)
        key=rsa.generate_private_key(public_exponent=65537,key_size=3072)
        csr=(x509.CertificateSigningRequestBuilder().subject_name(x509.Name([x509.NameAttribute(NameOID.COMMON_NAME,address)]))
             .add_extension(x509.SubjectAlternativeName([x509.RFC822Name(address)]),critical=False).sign(key,hashes.SHA256()))
        pem=csr.public_bytes(PEM)
        self.store_key(key)
        self.db.execute("INSERT INTO requests VALUES(?,?,?,?)",(self.owner,spki(key.public_key()),address,pem))
        return b64(pem)

    def select(self,fp,address,purpose):
        address=mailbox_value(address)
        expect(purpose in ("sign","encrypt"),"Choose a sign or encrypt purpose")
        row=next((r for r in self.certs() if r["fingerprint"]==fp),None)
        expect(row and row["role"] in ("personal","contact") and address in row["emails"] and row[purpose]
               and (purpose!="sign" or row["role"]=="personal"),"Certificate address, private key or usage does not match")
        verdict,detail=chain(self,row["pem"],address,purpose,[])
        expect(verdict=="Verified",detail)
        self.db.execute("INSERT OR REPLACE INTO selections VALUES(?,?,?,?)",(self.owner,address,purpose,fp))

    def selected(self,address,purpose,own=False):
        address=mailbox_value(address)
        fp=self.preferred().get((address,purpose))
        choices=[r for r in self.certs() if address in r["emails"] and r[purpose] and r["role"] in ("personal","contact")
                 and (not own or r["role"]=="personal")]
        if fp:
            choices=[r for r in choices if fp==r["fingerprint"]]
        expect(len(choices)==1,f"Select one authorized {purpose} certificate for {address}")
        found=choices[0]
        verdict,detail=chain(self,found["pem"],address,purpose,[])
        expect(verdict=="Verified",detail)
        return found

    def distrust(self,fp):
        expect(self.db.execute("UPDATE certificates SET role='intermediate' WHERE owner=? AND fingerprint=? AND role='root'",
                               (self.owner,fp)).rowcount==1,"Unknown trusted root")
