"""Concurrent, bounded, RFC 9111-aware remote image fetcher for GDS Mail HTML reader."""
import base64
import concurrent.futures
import json
import signal
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request


BASE_HEADERS = {
    "Accept": "image/webp,image/png,image/jpeg,image/gif,*/*;q=0.5",
    "User-Agent": "GDS-Mail/1.0",
}


def extract_headers(headers, redirect_no_store):
    if headers is None:
        return {"redirect_no_store": bool(redirect_no_store)}
    cc_values = headers.get_all("Cache-Control") or []
    vary_values = headers.get_all("Vary") or []
    pragma_values = headers.get_all("Pragma") or []
    return {
        "cache_control": ", ".join(cc_values) if cc_values else None,
        "expires": headers.get("Expires"),
        "etag": headers.get("ETag"),
        "last_modified": headers.get("Last-Modified"),
        "date": headers.get("Date"),
        "age": headers.get("Age"),
        "pragma": ", ".join(pragma_values) if pragma_values else None,
        "vary": ", ".join(vary_values) if vary_values else None,
        "redirect_no_store": bool(redirect_no_store),
    }


class SafeRedirect(urllib.request.HTTPRedirectHandler):
    max_redirections = 5

    def __init__(self):
        super().__init__()
        self.saw_no_store = False

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if headers is not None:
            for cc in headers.get_all("Cache-Control") or []:
                if any(
                    part.split("=", 1)[0].strip().lower() == "no-store"
                    for part in cc.split(",")
                ):
                    self.saw_no_store = True
        parsed = urllib.parse.urlsplit(newurl)
        if parsed.scheme not in ("http", "https") or not parsed.hostname:
            return None
        if parsed.username is not None or parsed.password is not None:
            return None
        # Do not forward conditional validators across redirects.
        return urllib.request.Request(newurl, headers=dict(BASE_HEADERS))


def fetch_one(url, max_bytes, etag=None, last_modified=None):
    parsed = urllib.parse.urlsplit(url)
    if parsed.scheme not in ("http", "https") or not parsed.hostname:
        return None
    if parsed.username is not None or parsed.password is not None:
        return None
    req_headers = dict(BASE_HEADERS)
    if etag:
        req_headers["If-None-Match"] = etag
    if last_modified:
        req_headers["If-Modified-Since"] = last_modified
    request = urllib.request.Request(url, headers=req_headers)
    redirect = SafeRedirect()
    opener = urllib.request.build_opener(
        urllib.request.ProxyHandler({}),
        redirect,
    )
    req_time = int(time.time())
    try:
        with opener.open(request, timeout=10) as response:
            resp_time = int(time.time())
            chunks = []
            total = 0
            while True:
                chunk = response.read(65536)
                if not chunk:
                    break
                total += len(chunk)
                if total > max_bytes:
                    return None
                chunks.append(chunk)
            data = b"".join(chunks)
            if not data:
                return None
            return {
                "status": int(getattr(response, "status", 200)),
                "b64": base64.b64encode(data).decode("ascii"),
                "headers": extract_headers(response.headers, redirect.saw_no_store),
                "request_time": req_time,
                "response_time": resp_time,
            }
    except urllib.error.HTTPError as err:
        resp_time = int(time.time())
        if err.code == 304:
            return {
                "status": 304,
                "headers": extract_headers(err.headers, redirect.saw_no_store),
                "request_time": req_time,
                "response_time": resp_time,
            }
        if err.code in (404, 410):
            return {"status": int(err.code)}
        return None
    except Exception:
        return None


def main():
    inputs = json.load(sys.stdin)
    items = inputs.get("items") or []
    max_bytes = min(int(inputs.get("max_bytes", 4 * 1024 * 1024)), 4 * 1024 * 1024)
    lock = threading.Lock()

    def run(item):
        idx = item["id"]
        result = fetch_one(
            item["url"],
            max_bytes,
            etag=item.get("etag"),
            last_modified=item.get("last_modified"),
        )
        if not result:
            return
        result["id"] = idx
        line = json.dumps(result)
        with lock:
            sys.stdout.write(line + "\n")
            sys.stdout.flush()

    workers = max(1, min(6, len(items)))
    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        list(pool.map(run, items))


try:
    signal.alarm(25)
    main()
except Exception:
    pass
