"""Transport for OAuth public clients. Only the pipe carries confidential fields."""
import json
import signal
import sys
import urllib.error
import urllib.parse
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def main():
    inputs = json.load(sys.stdin)
    body = inputs.get("form")
    data = None if body is None else urllib.parse.urlencode(body).encode("ascii")
    request = urllib.request.Request(inputs["url"], data, {"Accept": "application/json"})
    if inputs.get("bearer"):
        request.add_header("Authorization", "Bearer " + inputs["bearer"])
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        with opener.open(request, timeout=8) as response:
            if inputs.get("revoke"):
                return {}
            payload = response.read(131073)
            if len(payload) > 131072:
                raise ValueError
            return json.loads(payload)
    except urllib.error.HTTPError as err:
        try:
            reason = json.loads(err.read(32768)).get("error")
        except (UnicodeError, ValueError, AttributeError):
            reason = None
        # Provider response bodies can contain codes, tokens, identifiers and addresses.
        allowed = {"invalid_grant", "invalid_client", "invalid_scope", "access_denied",
                   "unauthorized_client", "temporarily_unavailable"}
        return {"error": reason if isinstance(reason,str) and reason in allowed else "provider_error"}


try:
    signal.alarm(20)
    json.dump(main(), sys.stdout)
except Exception:
    json.dump({"error": "provider_unavailable"}, sys.stdout)
