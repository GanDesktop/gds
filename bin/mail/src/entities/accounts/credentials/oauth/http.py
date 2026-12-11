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


def gmail_profile_failure(status, error):
    # Keep only recognized reasons. Google error messages and metadata may identify an account.
    if isinstance(error, dict) and status == 403:
        reasons = set()
        for field in ("details", "errors"):
            entries = error.get(field)
            if isinstance(entries, list):
                reasons.update(item["reason"] for item in entries
                               if isinstance(item, dict) and isinstance(item.get("reason"), str))
        if reasons.intersection({"SERVICE_DISABLED", "accessNotConfigured"}):
            return "disabled"
        if reasons.intersection({"ACCESS_TOKEN_SCOPE_INSUFFICIENT", "insufficientPermissions"}):
            return "scope"
        if reasons.intersection({"rateLimitExceeded", "userRateLimitExceeded", "quotaExceeded"}):
            return "retry"
    if status == 403:
        return "forbidden"
    if status == 401:
        return "unauthenticated"
    if status == 429 or 500 <= status < 600:
        return "retry"
    return "other"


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
            error = json.loads(err.read(32768))
            reason = error.get("error")
        except (UnicodeError, ValueError, AttributeError):
            error, reason = {}, None
        if inputs.get("bearer"):
            return {"error": "profile_failed", "problem": gmail_profile_failure(err.code, reason)}
        if reason == "invalid_request" and str(error.get("error_description", "")).strip(". ").lower() == "client_secret is missing":
            return {"error": "missing_client_secret"}
        # Provider response bodies can contain codes, tokens, identifiers and addresses.
        allowed = {"invalid_grant", "invalid_client", "invalid_scope", "access_denied",
                   "unauthorized_client", "temporarily_unavailable"}
        return {"error": reason if isinstance(reason,str) and reason in allowed else "provider_error"}


try:
    signal.alarm(20)
    json.dump(main(), sys.stdout)
except OSError:
    json.dump({"error": "provider_unavailable", "problem": "connection"}, sys.stdout)
except Exception:
    json.dump({"error": "provider_unavailable"}, sys.stdout)
