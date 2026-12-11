#!/usr/bin/env python3
"""Generate receiver-signed local mail, verify distrust cases, and count pixel requests."""
import argparse
import base64
import importlib.util
import json
import subprocess
import tempfile
from email import policy
from email.message import EmailMessage
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import dkim

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('receiver_verifier', ROOT/'src/features/privacy/verify.py')
verifier = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verifier)


def generate(folder,base):
    folder.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        private = Path(tmp)/'key.pem'
        subprocess.run(['openssl','genrsa','-out',private,'2048'],check=True,capture_output=True)
        der=subprocess.check_output(['openssl','rsa','-in',private,'-pubout','-outform','DER'],stderr=subprocess.DEVNULL)
        pin=dict(service='mx.receiver.test',selector='inbound',key=base64.b64encode(der).decode())
        (folder/'pin.json').write_text(json.dumps(pin))
        key=private.read_bytes()
        def mail(name, *, sender='person@sender.test',reply=None,report='dmarc=pass header.from=sender.test; dkim=pass header.d=sender.test',signed=True):
            m=EmailMessage(policy=policy.SMTP)
            m['From']=f'Library <{sender}>';m['To']='reader@receiver.test'
            m['Subject']=f'Privacy {name}';m['Message-ID']=f'<privacy-{name}@sender.test>'
            if reply:m['Reply-To']=reply
            m['Authentication-Results']=pin['service']+'; '+report
            m.set_content(f'<html><body><h1>Library {name}</h1><img width="84" height="42" alt="Remote stamp" src="{base}/{name}.png"></body></html>',subtype='html')
            raw=m.as_bytes()
            if signed:
                covered=[b'from',b'to',b'subject',b'message-id',b'authentication-results',b'mime-version',b'content-type',b'content-transfer-encoding']
                if reply:covered.append(b'reply-to')
                raw=dkim.sign(raw,b'inbound',pin['service'].encode(),key,include_headers=covered)+raw
            (folder/(name+'.eml')).write_bytes(raw)
            return raw
        legitimate=mail('A')
        assert verifier.result(legitimate,pin)['aligned_domain']=='sender.test'
        mail('B');mail('C');mail('D');mail('account2');mail('other',sender='colleague@sender.test')
        assert verifier.result(mail('unsigned',signed=False),pin) is None
        assert verifier.result(mail('different-domain',report='dmarc=pass header.from=other.test'),pin)['aligned_domain']=='other.test'
        assert verifier.result(mail('fail',report='dmarc=fail header.from=sender.test'),pin)['aligned_domain'] is None
        assert verifier.result(mail('reply',reply='other@sender.test'),pin)['aligned_domain']=='sender.test'
        for invalid in [legitimate.replace(b'person@sender.test',b'other@sender.test'),legitimate+b'changed',
                        b'Authentication-Results: mx.receiver.test; dmarc=pass header.from=sender.test\r\n'+legitimate]:
            assert verifier.result(invalid,pin) is None
        assert verifier.result(legitimate,dict(pin,selector='another')) is None
        explicit = dict(pin, selector="inbound._domainkey.mx.receiver.test")
        assert verifier.result(legitimate, explicit)["aligned_domain"] == "sender.test"
        methods = mail("spf", report="spf=pass smtp.mailfrom=sender.test; dmarc=pass header.from=sender.test")
        assert verifier.result(methods, pin)["methods"] == ["SPF pass", "DMARC pass"]
        duplicate = mail("duplicate-method", report="dmarc=pass header.from=sender.test; dmarc=fail header.from=sender.test")
        assert verifier.result(duplicate, pin)["aligned_domain"] is None
        raw = (folder / "unsigned.eml").read_bytes()
        covers = [b"from", b"authentication-results", b"mime-version", b"content-type", b"content-transfer-encoding"]
        for signature in [
            dkim.sign(raw, b"inbound", pin["service"].encode(), key, include_headers=covers, length=True),
            dkim.sign(raw, b"inbound", pin["service"].encode(), key, include_headers=[b"from"]),
        ]:
            assert verifier.result(signature + raw, pin) is None

    return pin


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('directory',type=Path);p.add_argument('--serve',action='store_true')
    args=p.parse_args();folder=args.directory
    if (folder/'pin.json').exists():p.error('choose a new directory')
    if not args.serve:
        generate(folder,'http://127.0.0.1:1')
        print('Receiver signature and ambiguity cases passed');return
    class Tracker(BaseHTTPRequestHandler):
        def do_GET(self):
            with (folder/'requests.jsonl').open('a') as log:log.write(json.dumps(self.path)+'\n')
            from reader_tracker import marker
            data=marker()
            self.send_response(200);self.send_header('Content-Type','image/png');self.send_header('Cache-Control','no-store')
            self.send_header('Content-Length',str(len(data)));self.end_headers();self.wfile.write(data)
        def log_message(self,*_):pass
    with ThreadingHTTPServer(('127.0.0.1',0),Tracker) as server:
        generate(folder,'http://127.0.0.1:'+str(server.server_port))
        (folder/'requests.jsonl').touch()
        print(folder,flush=True);server.serve_forever()


if __name__=='__main__':main()
