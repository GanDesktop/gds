"""Wire-format and SMTP envelope checks. Run with python3 -B test_mail_worker.py."""
import imaplib
import unittest
from unittest.mock import MagicMock

import mail_worker as worker


DRAFT = {"subject": "多位收件人", "plain": "body", "html": None}
SENDER = "Sender <me@example.test>"


class EnvelopeTests(unittest.TestCase):
    def test_submit_uses_all_mailboxes_and_omits_bcc_from_message(self):
        draft = DRAFT | {"to": '"Ada, A" <ada@example.test>, bob@example.test',
                         "cc": "Eve <eve@example.test>",
                         "bcc": "blind@example.test, bob@example.test"}
        message, sender, recipients = worker.compose(draft, SENDER)
        connection = MagicMock()
        connection.send_message.return_value = {}
        worker.submit(connection, message, sender, recipients)
        args, kwargs = connection.send_message.call_args
        self.assertEqual(kwargs, {"from_addr": "me@example.test",
                                  "to_addrs": ["ada@example.test", "bob@example.test",
                                               "eve@example.test", "blind@example.test"]})
        submitted, = args
        self.assertEqual(submitted["To"].addresses[0].display_name, "Ada, A")
        self.assertEqual(submitted["Cc"].addresses[0].addr_spec, "eve@example.test")
        self.assertIsNone(submitted["Bcc"])
        self.assertNotIn(b"blind@example.test", submitted.as_bytes())

    def test_blind_only_and_cc_only_submission(self):
        recipient = "someone@example.test"
        blind, _, blind_envelope = worker.compose(DRAFT | {"bcc": recipient}, SENDER)
        self.assertEqual(blind_envelope, [recipient])
        self.assertIsNone(blind["To"])
        self.assertIsNone(blind["Bcc"])
        copy, _, copy_envelope = worker.compose(DRAFT | {"cc": recipient}, SENDER)
        self.assertEqual(copy_envelope, [recipient])
        self.assertEqual(copy["Cc"].addresses[0].addr_spec, recipient)

    def test_empty_and_invalid_lists_are_rejected(self):
        with self.assertRaises(worker.MailError):
            worker.compose(DRAFT, SENDER)
        with self.assertRaises(worker.MailError):
            worker.compose(DRAFT | {"to": "valid@example.test", "bcc": "broken"}, SENDER)
        with self.assertRaises(worker.MailError):
            worker.compose(DRAFT | {"cc": "ok@example.test\r\nTo: injected@example.test"}, SENDER)

    def test_attachment_and_thread_round_trip_preserves_bcc_privacy(self):
        import base64
        from email import policy
        from email.parser import BytesParser
        payload = bytes(range(256))
        d = DRAFT | {"bcc": "hidden@example.test", "plain": "", "subject": "",
                     "attachments": [{"name": "资料.bin", "content": base64.b64encode(payload).decode()}],
                     "thread": {"in_reply_to": "<parent@example.test>", "references": ["<old@example.test>", "<parent@example.test>"]}}
        msg, _, envelope = worker.compose(d, SENDER)
        parsed = BytesParser(policy=policy.default).parsebytes(msg.as_bytes())
        attachment, = parsed.iter_attachments()
        self.assertEqual((attachment.get_filename(), attachment.get_payload(decode=True)), ("资料.bin", payload))
        self.assertEqual(parsed.get_content_type(), "multipart/mixed")
        self.assertEqual(parsed.get_body().get_content_type(), "text/html")
        self.assertEqual(parsed["In-Reply-To"], "<parent@example.test>")
        self.assertEqual(parsed["References"], "<old@example.test> <parent@example.test>")
        self.assertEqual(envelope, ["hidden@example.test"])
        self.assertIsNone(parsed["Bcc"])

    def test_forward_as_attachment_keeps_exact_mime_octets(self):
        import base64
        from email.policy import SMTP
        cases = [(b"Subject: Exact\r\nX-Repeat: 1\r\nX-Repeat: 2\r\n\r\nhello", "rfc822"),
                 (b"Subject: ASCII\r\n\r\nbody\r\n", "rfc822"),
                 ("Subject: 中文\n\n消息\n".encode(), "global")]
        for source, typ in cases:
            with self.subTest(typ=typ):
                d = DRAFT | {"to": "r@example.test", "attachments": [
                    {"name": "original.eml", "mime": "message/rfc822",
                     "content": base64.b64encode(source).decode()}]}
                message, _, _ = worker.compose(d, SENDER)
                wire = message.as_bytes(policy=SMTP)
                boundary = b"--" + message.get_boundary().encode()
                parts = wire.split(boundary)
                headers, body = parts[-2].lstrip(b"\r\n").split(b"\r\n\r\n", 1)
                self.assertIn(("Content-Type: message/" + typ).encode(), headers)
                # The CRLF before the next MIME boundary belongs to that boundary.
                body = body.removesuffix(b"\r\n")
                recovered = base64.b64decode(body) if typ == "global" else body
                self.assertEqual(recovered, source)

    def test_smtp_size_refusal_is_reported_as_a_limit(self):
        connection = MagicMock()
        connection.send_message.side_effect = worker.smtplib.SMTPDataError(552, b"too large")
        message, sender, recipients = worker.compose(DRAFT | {"to": "a@example.test"}, SENDER)
        with self.assertRaisesRegex(worker.MailError, "size or storage limit"):
            worker.submit(connection, message, sender, recipients)

    def test_partial_acceptance_is_reported_after_one_submission(self):
        connection = MagicMock()
        connection.send_message.return_value = {"a@example.test": (550, b"refused")}
        message, sender, recipients = worker.compose(DRAFT | {"to": "a@example.test, b@example.test"}, SENDER)
        with self.assertRaisesRegex(worker.MailError, "accepted delivery for 1 recipient"):
            worker.submit(connection, message, sender, recipients)
        connection.send_message.assert_called_once()


def selected_mailbox(count, epoch):
    client = MagicMock(spec=imaplib.IMAP4)
    client.capability.return_value = ("OK", [b"IMAP4rev1"])
    client.select.return_value = ("OK", [str(count).encode("ascii")])
    codes = {"UIDVALIDITY": str(epoch).encode("ascii"), "PERMANENTFLAGS": b"(\\Seen)"}
    client.response.side_effect = lambda code: (code, [codes[code]])
    return client


class MailboxTests(unittest.TestCase):
    def test_folder_wire_names(self):
        self.assertEqual(worker.quoted_folder("~peter/mail/台北/日本語"),
                         '"~peter/mail/&U,BTFw-/&ZeVnLIqe-"')
        self.assertEqual(worker.quoted_folder('Work & "notes"'), '"Work &- \\"notes\\""')
        with self.assertRaises(worker.MailError):
            worker.quoted_folder("Bad\nName")

    def test_incremental_refresh_only_requests_existing_flags_and_window_identities(self):
        client = selected_mailbox(count=2, epoch=4)
        client.uid.side_effect = [
            ("OK", [b"1 (UID 1 FLAGS ())", b"2 (UID 9 FLAGS (\\Seen))"]),
            ("OK", [b"1 9"]),
        ]
        result = worker.header_page(client, {"folder": "Archive", "epoch": 4,
                                             "known": [1, 3, 9], "bodies": [1, 3, 9]})
        self.assertEqual((result["epoch"], result["checkpoint"]), (4, 9))
        self.assertEqual(result["deleted"], [3])
        self.assertEqual(result["flags"][9], ["\\Seen"])
        self.assertEqual((result["headers"], result["bodies"]), ([], []))
        self.assertEqual([c.args[0] for c in client.uid.call_args_list], ["FETCH", "SEARCH"])

    def test_failed_flag_reconciliation_does_not_produce_deletions(self):
        for disconnect in (False, True):
            with self.subTest(disconnect=disconnect):
                client = selected_mailbox(count=4, epoch=2)
                if disconnect:
                    client.uid.side_effect = imaplib.IMAP4.abort("connection closed")
                    failure = self.assertRaisesRegex(imaplib.IMAP4.abort, "closed")
                else:
                    client.uid.return_value = ("NO", [b"temporary failure"])
                    failure = self.assertRaisesRegex(worker.MailError, "rejected")
                with failure:
                    worker.header_page(client, {"folder": "INBOX", "epoch": 2, "known": [12]})
                client.uid.assert_called_once_with("FETCH", "12", "(UID FLAGS)")

    def test_catalog_honors_hierarchy_quoted_names_and_literals(self):
        client = MagicMock()
        client.list.return_value = ("OK", [
            b'(\\Noselect) "/" "Projects"', (b'() "/" {16}', b'Projects/A &- B'), b"",
            b'() NIL inbox',
        ])
        client.lsub.return_value = ("OK", [b'() NIL inbox'])
        catalog = worker.folder_catalog(client)
        self.assertEqual([f["name"] for f in catalog], ["INBOX", "Projects", "Projects/A & B"])
        self.assertTrue(catalog[0]["subscribed"])
        self.assertFalse(catalog[2]["subscribed"])
        self.assertFalse(catalog[1]["selectable"])
        self.assertIsNone(catalog[0]["delimiter"])

    def test_matches_body_uid_before_or_after_literal(self):
        prefix = (b"6 (UID 91 BODY[] {3}", b"one")
        suffix = (b"7 (BODY[] {3}", b"two")
        parts = [prefix, b")", suffix, b" UID 95)", b"9 (UID 99 FLAGS (\\Seen))"]
        self.assertEqual(worker.fetch_literal(parts, 91), b"one")
        self.assertEqual(worker.fetch_literal(parts, 95), b"two")
        self.assertIsNone(worker.fetch_literal(parts, 99))

    def test_expunge_between_metadata_and_body_preserves_remaining_identity(self):
        # Sequence numbers changed after the initial search. UID 99 vanished and
        # an unsolicited flags response refers to a different message.
        client = MagicMock()
        client.select.return_value = ("OK", [b"123"])
        client.response.return_value = ("UIDVALIDITY", [b"9"])
        client.uid.side_effect = [
            ("OK", [b"4 99"]),
            ("OK", [b"107 (UID 4 RFC822.SIZE 3)", b"123 (UID 99 RFC822.SIZE 3)"]),
            ("OK", [b"121 (UID 120 FLAGS (\\Seen))"]),
            ("OK", [(b"106 (BODY[] {3}", b"raw"), b" UID 4)"]),
        ]
        validity, total, skipped, received = worker.read_page(client, "Archive")
        client.select.assert_called_once_with('"Archive"', readonly=True)
        self.assertEqual([call.args for call in client.uid.call_args_list],
                         [("SEARCH", None, "104:123"), ("FETCH", "99,4", "(UID RFC822.SIZE)"),
                          ("FETCH", "99", "(UID BODY.PEEK[])"), ("FETCH", "4", "(UID BODY.PEEK[])")])
        self.assertEqual((validity, total, skipped, received), (9, 123, 19, [(4, b"raw")]))


if __name__ == "__main__":
    unittest.main()
