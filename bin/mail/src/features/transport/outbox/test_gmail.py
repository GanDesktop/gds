"""Offline contract for Gmail's write-once outbox worker."""
import base64
import contextlib
from email import policy
from email.parser import BytesHeaderParser
import http.client
import io
import json
import os
import unittest
from unittest.mock import MagicMock, patch

import gmail


ME = "mailbox@example.test"
A = "first@example.test"
B = "copy@example.test"
C = "blind@example.test"
MID = "<frozen-message@example.test>"
TOKEN = "private-token-for-tests"
BODY = b"--sig\r\nContent-Type: text/plain\r\n\r\nsigned body \t\r\n--sig--\r\n"


def snapshot(headers=None, recipients=None):
    if headers is None:
        headers = f"To: {A}\r\n"
    wire = (f"From: Owner <{ME}>\r\nMessage-ID: {MID}\r\n" + headers
            + 'Content-Type: multipart/signed; boundary="sig"\r\n\r\n').encode() + BODY
    return dict(sender=ME, recipients=[A] if recipients is None else recipients,
                message_id=MID, mime=base64.b64encode(wire).decode()), wire


class GmailWireTests(unittest.TestCase):
    def test_unmodified_mime_and_message_id(self):
        request, wire = snapshot(f'To: "Doe, Jane" <{A}>\r\nCc: {B}\r\n', [A, B])
        self.assertEqual(gmail.gmail_wire(request, ME, ME), (wire, [A, B]))

    def test_profile_sender_may_include_a_display_name(self):
        request, wire = snapshot()
        self.assertEqual(gmail.gmail_wire(request, ME, f'Jane Doe <{ME}>'), (wire, [A]))
        for profile in (f'Jane <{ME}>, {B}', f'Jane <{ME}>\r\nSender: {B}'):
            with self.subTest(profile=profile), self.assertRaises(gmail.InvalidSnapshot):
                gmail.gmail_wire(request, ME, profile)

    def test_bcc_only_and_signed_octets(self):
        request, wire = snapshot("", [C])
        out, rcpt = gmail.gmail_wire(request, ME, ME)
        self.assertEqual(out, f"Bcc: {C}\r\n".encode() + wire)
        self.assertEqual(base64.b64decode(request["mime"]), wire)
        self.assertEqual(rcpt, [C])

    def test_cc_only_and_existing_bcc(self):
        for header in (f"Cc: {C}\r\n", f"Bcc: {C}\r\n", f"To: undisclosed-recipients:;\r\nBcc: {C}\r\n"):
            with self.subTest(header=header):
                req, wire = snapshot(header, [C])
                self.assertEqual(gmail.gmail_wire(req, ME, ME), (wire, [C]))

    def test_repeated_addresses_and_distinct_local_part_case(self):
        req, wire = snapshot(f'To: "Doe, Jane" <{A}>,\r\n {A}\r\nCc: {A}, {B}\r\n',
                             [A, A, B, C, C, "FIRST@example.test"])
        out, rcpt = gmail.gmail_wire(req, ME, ME)
        headers = BytesHeaderParser(policy=policy.SMTPUTF8).parsebytes(out)
        self.assertEqual([a.addr_spec for a in headers["Bcc"].addresses], [C, "FIRST@example.test"])
        self.assertEqual(rcpt, [A, B, C, "FIRST@example.test"])
        self.assertTrue(out.endswith(wire))

    def test_quoted_and_unicode_blind_recipient_preserves_frozen_body(self):
        req, wire = snapshot(f"To: {A}\r\n", [A, '"with,comma"@example.test', "邮@example.test"])
        out, _ = gmail.gmail_wire(req, ME, ME)
        self.assertTrue(out.endswith(wire))
        self.assertIn('"with,comma"@example.test, 邮@example.test'.encode(), out.split(b"\r\n", 1)[0])

    def test_recipient_and_sender_validation(self):
        for header in (
            f"To: {A}\r\nCc: {C}\r\n", f"To: {A}\r\nBcc: {C}\r\n",
            f"To: {A}\r\nResent-Bcc: {C}\r\n", f"To: {A}\r\nTo: {A}\r\n",
            f"To: {A}\rBcc: {C}\r\n", f"To: {A}\nBcc: {C}\r\n", f"To : {A}\r\n",
            f"To: {A}\r\nX-Envelope-To: {C}\r\n", f"To: {A}\r\nApparently-To: {C}\r\n",
            f"To: {A}\r\nFrom: {ME}\r\n", f"To: {A}\r\nSender: {B}\r\n",
            f"To: {A}\r\nMessage-ID: {MID}\r\n", f"To: {A}, not-a-mailbox\r\n",
            f"To: Team: {A};\r\n", f"To: {A}\r\nCc: \"{C}\":;\r\n",
        ):
            with self.subTest(header=header), self.assertRaises(gmail.InvalidSnapshot):
                gmail.gmail_wire(snapshot(header)[0], ME, ME)
        req, _ = snapshot()
        for override in ({"message_id": "<different@test>"}, {"sender": B}, {"recipients": []},
                         {"recipients": [A, f"{B}, {C}"]}, {"recipients": [A, f"{B}\r\nBcc: {C}"]}):
            with self.subTest(override=override), self.assertRaises(gmail.InvalidSnapshot):
                gmail.gmail_wire(req | override, ME, ME)
        with self.assertRaises(gmail.InvalidSnapshot):
            gmail.gmail_wire(req, ME, B)


class GmailSubmissionTests(unittest.TestCase):
    def run_request(self, *, code=200, body=b'{"id":"17bde9"}', ack=b"continue\n",
                    connect_error=None, write_error=None, read_error=None, request=None,
                    length=None, auth="xoauth2"):
        request = snapshot()[0] if request is None else request
        connection = MagicMock()
        connection.connect.side_effect = connect_error
        response = connection.getresponse.return_value
        response.status = code
        response.getheader.return_value = str(len(body)) if length is None else length
        response.read.return_value = body
        response.read.side_effect = read_error
        stdout = io.StringIO()
        stream = io.BytesIO(ack)
        stdin = MagicMock(buffer=stream)

        def post(method, path, *, body, headers):
            self.assertEqual([json.loads(v)["event"] for v in stdout.getvalue().splitlines()], ["envelope"])
            self.assertEqual(stream.tell(), len(ack))
            self.assertEqual((method, path), ("POST", "/gmail/v1/users/me/messages/send"))
            self.assertEqual(headers["Authorization"], "Bearer " + TOKEN)
            self.assertEqual(headers["Content-Type"], "application/json")
            content = json.loads(body)
            self.assertEqual(list(content), ["raw"])
            self.assertEqual(content["raw"], base64.urlsafe_b64encode(base64.b64decode(request["mime"])).decode())
            if write_error:
                raise write_error

        connection.request.side_effect = post
        with (patch.dict(os.environ, {"GDS_MAIL_SMTP_AUTH": auth, "GDS_MAIL_SMTP_USER": ME,
                                      "GDS_MAIL_FROM": ME, "GDS_MAIL_SMTP_PASSWORD": TOKEN}),
              patch.object(gmail.http.client, "HTTPSConnection", return_value=connection) as https,
              patch.object(gmail.sys, "stdin", stdin), contextlib.redirect_stdout(stdout)):
            gmail.submit(request)
        if https.called:
            args, kwargs = https.call_args
            self.assertEqual(args, ("gmail.googleapis.com",))
            self.assertTrue(kwargs["context"].check_hostname)
            connection.close.assert_called_once()
        events = [json.loads(x) for x in stdout.getvalue().splitlines()]
        self.assertNotIn(TOKEN, stdout.getvalue())
        for event in events:
            if event["event"] == "result":
                self.assertNotIn(ME, json.dumps(event))
                self.assertNotIn(A, json.dumps(event))
        return events, connection

    def test_acceptance_requires_authorization_and_gmail_resource_id(self):
        events, conn = self.run_request()
        self.assertEqual(events[0]["recipients"], [{"address": A, "state": "ready", "code": 0}])
        self.assertIs(events[0]["will_send"], True)
        self.assertEqual((events[1]["state"], events[1]["code"], events[1]["gmail_id"]),
                         ("accepted", 200, "17bde9"))
        conn.request.assert_called_once()
        for ack in (b"", b"quit\n"):
            events, conn = self.run_request(ack=ack)
            self.assertEqual([e["event"] for e in events], ["envelope"])
            conn.request.assert_not_called()

    def test_explicit_refusal_and_ambiguous_http_never_repeat_post(self):
        for code, state in ((400, "rejected"), (401, "rejected"), (403, "rejected"), (429, "deferred"),
                            (408, "unknown"), (500, "unknown"), (503, "unknown"), (302, "unknown"),
                            (307, "unknown"), (202, "unknown"), (204, "unknown")):
            with self.subTest(code=code):
                events, conn = self.run_request(code=code, body=f"{ME} {TOKEN}".encode())
                self.assertEqual((events[-1]["state"], events[-1]["code"]), (state, code))
                conn.request.assert_called_once()

    def test_actionable_refusal_details_do_not_include_server_text(self):
        info = {"@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "SERVICE_DISABLED"}
        for code, error, state, expected in (
            (401, {}, "rejected", "Sign in to Google again"),
            (403, {"details": [info]}, "rejected", "enable the Gmail API"),
            (403, {"details": [info | {"metadata": {"service": gmail.HOST}}]}, "rejected", "enable the Gmail API"),
            (403, {"details": [info | {"metadata": {"service": "other.googleapis.com"}}]}, "rejected", "app access policy"),
            (403, {"details": [{"reason": "SERVICE_DISABLED"}]}, "rejected", "app access policy"),
            (403, {"errors": [{"reason": "accessNotConfigured"}]}, "rejected", "app access policy"),
            (403, {"details": "invalid", "errors": [{"reason": []}]}, "rejected", "app access policy"),
            (403, {"errors": [{"domain": "usageLimits", "reason": "rateLimitExceeded"}]}, "deferred", "same outbox item later"),
            (403, {"errors": [{"reason": "userRateLimitExceeded"}]}, "deferred", "same outbox item later"),
            (429, {}, "deferred", "same outbox item later"),
        ):
            with self.subTest(code=code, error=error):
                body = json.dumps({"error": error | {"message": f"{TOKEN} {ME} SERVICE_DISABLED"}}).encode()
                events, conn = self.run_request(code=code, body=body)
                self.assertEqual((events[-1]["state"], events[-1]["code"]), (state, code))
                self.assertIn(expected, events[-1]["detail"])
                conn.request.assert_called_once()

    def test_malformed_details_preserve_explicit_403_refusal(self):
        for kwargs in ({"body": b"["}, {"body": b" " * (gmail.MAX_REPLY + 1)},
                       {"read_error": TimeoutError()}, {"length": "50000"}):
            with self.subTest(failure=tuple(kwargs)):
                events, conn = self.run_request(code=403, **kwargs)
                self.assertEqual((events[-1]["state"], events[-1]["code"]), ("rejected", 403))
                self.assertIn("app access policy", events[-1]["detail"])
                conn.getresponse.return_value.read.assert_called_once_with(gmail.MAX_REPLY + 1)
                conn.request.assert_called_once()

    def test_incomplete_malformed_and_oversized_success_body_are_unknown(self):
        for body in (b"", b"not-json", b"{}", b"[]", b'{"id":""}', b'{"id":"contains space"}',
                     b'{"id":123}', b'{"id":"fake","error":{}}', b" " * (gmail.MAX_REPLY + 1)):
            with self.subTest(body=body[:20]):
                events, conn = self.run_request(body=body)
                self.assertEqual(events[-1]["state"], "unknown")
                conn.request.assert_called_once()
        events, _ = self.run_request(length="9999")
        self.assertEqual(events[-1]["state"], "unknown")

    def test_network_failure_respects_persisted_boundary(self):
        events, conn = self.run_request(connect_error=OSError("private destination"))
        self.assertEqual([e["state"] for e in events], ["postponed"])
        conn.request.assert_not_called()
        for failure in ({"write_error": BrokenPipeError(TOKEN)}, {"read_error": TimeoutError(ME)},
                        {"read_error": http.client.IncompleteRead(b"private")}):
            events, conn = self.run_request(**failure)
            self.assertEqual(events[-1]["state"], "unknown")
            conn.request.assert_called_once()

    def test_password_or_envelope_mismatch_is_rejected_without_connecting(self):
        req, _ = snapshot()
        for kwargs in ({"auth": ""}, {"request": req | {"sender": "other@example.test"}}):
            events, conn = self.run_request(**kwargs)
            self.assertEqual([e["state"] for e in events], ["rejected"])
            conn.connect.assert_not_called()
            conn.request.assert_not_called()


if __name__ == "__main__":
    unittest.main()
