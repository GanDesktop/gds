"""Nextcloud WebDAV and OCS Share API. A job may only address its explicitly selected origin."""
import base64
import contextlib
import datetime
import http.client
import json
import os
import stat
import sys
import urllib.parse as url
from xml.etree import ElementTree

CHUNK = 256 * 1024


def expect(condition, message):
    if not condition:
        raise ValueError(message)


def emit(**data):
    print(json.dumps(data), flush=True)


class Service:
    def __init__(self, job):
        self.job = job
        self.base = url.urlsplit(job["base"])
        self.prefix = self.base.path.rstrip("/")
        raw = (job["login"] + ":" + job["password"]).encode()
        self.auth = "Basic " + base64.b64encode(raw).decode()
        self.root = "/remote.php/dav/files/" + url.quote(job["login"], safe="") + "/"
        self.shares = "/ocs/v2.php/apps/files_sharing/api/v1/shares"

    def connection(self):
        cls = http.client.HTTPSConnection if self.base.scheme == "https" else http.client.HTTPConnection
        return cls(self.base.hostname, self.base.port, timeout=25)

    def request(self, method, path, headers=None, body=None, *, owner=True):
        with contextlib.closing(self.connection()) as conn:
            conn.request(method, self.prefix + path, body,
                         {**({"Authorization": self.auth} if owner else {}), **(headers or {})})
            response = conn.getresponse()
            raw = response.read(2 * 1024 * 1024 + 1)
            expect(len(raw) <= 2 * 1024 * 1024, "Cloud response exceeds supported size")
            return response.status, raw

    def ocs(self, method, key="", data=None, missing_ok=False):
        endpoint = self.shares + key
        if method == "GET":
            endpoint += "?" + url.urlencode({"format":"json", **(data or {})})
            body = None
        else:
            endpoint += "?format=json"
            body = url.urlencode(data or {}).encode() if method != "DELETE" else None
        status, raw = self.request(method, endpoint,
            {"OCS-APIRequest":"true","Content-Type":"application/x-www-form-urlencoded","Accept":"application/json"},body)
        if missing_ok and status == 404:
            return None
        expect(200 <= status < 300, f"Nextcloud share request returned HTTP {status}")
        reply = json.loads(raw)["ocs"]
        expect(reply["meta"]["status"] == "ok", "File service rejected the share")
        return reply["data"]

    def metadata(self, path):
        request = b'<d:propfind xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns"><d:prop><d:getcontentlength/><d:getetag/><oc:fileid/></d:prop></d:propfind>'
        status, data = self.request("PROPFIND",path,{"Depth":"0","Content-Type":"application/xml"},request)
        expect(status == 207, f"Cannot inspect the selected cloud file (HTTP {status})")
        root = ElementTree.fromstring(data)
        return {key:root.findtext(".//" + tag) for key,tag in [
            ("etag","{DAV:}getetag"),("size","{DAV:}getcontentlength"),("file_id","{http://owncloud.org/ns}fileid")]}

    def share_path(self):
        return "/GDS-Mail/" + self.job["id"] + "/" + self.job["name"]

    def dav_path(self):
        return self.root + url.quote(self.share_path().lstrip("/"),safe="/")

    def mine(self):
        shares = self.ocs("GET",data={"path":self.share_path(),"reshares":"false"})
        return [r for r in shares if str(r.get("share_type"))=="3"
                and r.get("label")=="GDS-Mail-" + self.job["id"] and r.get("path")==self.share_path()]

    def revoke(self):
        # A previously verified share can outlive its original WebDAV path after a user rename.
        # Use the provider's share ID and stable file ID so unrelated grants are preserved.
        if grant := self.job.get("grant"):
            entry = self.share(grant["share"], missing_ok=True)
            if entry is not None:
                expect(str(entry["file_source"]) == grant["file_id"] and entry["uid_owner"] == self.job["login"],
                       "The original share now refers to a different file or owner")
                self.ocs("DELETE", "/" + str(int(grant["share"])))
            expect(self.share(grant["share"], missing_ok=True) is None, "The original share is still active")
        # Before the first successful PUT the selected path may not yet exist.
        status, _ = self.request("PROPFIND",self.dav_path(),{"Depth":"0"})
        if status == 404:
            return
        expect(status==207, f"Cannot locate the cloud file (HTTP {status})")
        for share in self.mine():
            self.ocs("DELETE","/"+str(int(share["id"])))
        expect(not self.mine(), "The service still reports an active share")

    def share(self, share_id, missing_ok=False):
        key = str(int(share_id))
        data = self.ocs("GET", "/" + key, missing_ok=missing_ok)
        if missing_ok and data is None:
            return None
        if isinstance(data, list):
            expect(len(data) == 1, "The share is missing or ambiguous")
            data = data[0]
        expect(str(data["id"]) == key, "The service returned another share")
        return data

    def checked(self, share, meta):
        expiry = self.job["expires"]
        expect(datetime.date.fromisoformat(expiry)>datetime.date.today(), "The share has expired")
        target = url.urlsplit(share["url"])
        expect((target.scheme,target.netloc)==(self.base.scheme,self.base.netloc) and not target.username
               and not target.password and not target.fragment, "The share URL has a different origin")
        expect(share["path"]==self.share_path() and int(share["share_type"])==3 and int(share["permissions"]) in (1,17),
               "The sharing scope or permissions have changed")
        expect(str(share.get("expiration") or "")[:10]==expiry and
               bool(share.get("password"))==self.job["protected"], "The expiry or password policy has changed")
        expect(meta["etag"] and meta["file_id"] and str(share["file_source"])==meta["file_id"]
               and int(meta["size"])==self.job["size"],"Cloud file identity or size changed")
        token = share["token"]
        expect(token and url.unquote(target.path).rstrip("/").rsplit("/",1)[-1] == token,
               "The public URL does not match its share token")
        headers = {}
        if self.job["protected"]:
            reader = ("anonymous:" + self.job["share_password"]).encode()
            headers["Authorization"] = "Basic " + base64.b64encode(reader).decode()
        status, _ = self.request("HEAD", "/public.php/dav/files/" + url.quote(token,safe=""), headers, owner=False)
        expect(status == 200, f"The recipient cannot open the selected file with the approved access (HTTP {status})")
        return dict(share=str(share["id"]),url=share["url"],etag=meta["etag"],file_id=meta["file_id"],
                    expires=expiry,protected=self.job["protected"],permissions=int(share["permissions"]))

    def upload(self):
        # This namespace belongs to this explicit attachment; removing earlier public grants
        # before replacing bytes also reconciles a lost POST acknowledgement.
        for directory in ("GDS-Mail","GDS-Mail/"+self.job["id"]):
            status,_ = self.request("MKCOL",self.root+directory)
            expect(status in (201,405), f"Could not create the cloud upload folder (HTTP {status})")
        self.revoke()
        path = self.dav_path()
        with open(os.fsdecode(base64.b64decode(self.job["path"])), "rb", buffering=0) as src, contextlib.closing(self.connection()) as conn:
            def same_file():
                st = os.fstat(src.fileno())
                return stat.S_ISREG(st.st_mode) and [st.st_size, st.st_mtime_ns, st.st_dev, st.st_ino]==self.job["stamp"]
            expect(same_file(), "The selected local file changed. Select it again")
            conn.putrequest("PUT",self.prefix+path)
            conn.putheader("Authorization",self.auth)
            conn.putheader("Content-Type","application/octet-stream")
            conn.putheader("Content-Length",str(self.job["size"]))
            conn.endheaders()
            sent, last = 0, 0
            emit(progress=0)
            while data := src.read(CHUNK):
                sent += len(data)
                expect(sent <= self.job["size"], "The selected file grew during upload")
                conn.send(data)
                if sent-last>=1024*1024 or sent==self.job["size"]:
                    emit(progress=sent)
                    last=sent
            expect(sent==self.job["size"] and same_file(), "The selected file changed during upload")
            response = conn.getresponse()
            expect(response.status in (201,204),f"WebDAV upload returned HTTP {response.status}")
        meta = self.metadata(path)
        params=dict(path=self.share_path(), shareType=3, permissions=1, expireDate=self.job["expires"],
                    label="GDS-Mail-"+self.job["id"],sendMail="false")
        if self.job["protected"]:
            params["password"]=self.job["share_password"]
        emit(sharing=True)
        share = self.ocs("POST",data=params)
        try:
            return self.checked(self.share(share["id"]),meta)
        except Exception:
            self.revoke()
            raise

    def execute(self, action):
        if action=="authorize":
            self.metadata(self.root)
            return True
        if action=="revoke":
            self.revoke()
            return True
        if action=="upload":
            return self.upload()
        if action=="verify":
            grant=self.job["grant"]
            live=self.checked(self.share(grant["share"]),self.metadata(self.dav_path()))
            expect(live==grant, "The link or remote file changed since the outgoing message was prepared")
            return True
        raise ValueError("Invalid cloud operation")


if __name__=="__main__":
    try:
        job=json.loads(sys.stdin.buffer.readline())
        emit(result=Service(job).execute(job["action"]))
    except (OSError, ValueError, KeyError, TypeError, http.client.HTTPException, ElementTree.ParseError) as e:
        if isinstance(e,(KeyError,TypeError,ElementTree.ParseError)):
            print("The file service returned an invalid response",file=sys.stderr)
        else:
            print(str(e),file=sys.stderr)
        sys.exit(1)
