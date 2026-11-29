#!/usr/bin/env python3
"""Verify equivalent plain and HTML on separate recipient mailboxes over loopback."""
import email
from email.policy import default
from html.parser import HTMLParser
import imaplib
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import local_server


class RenderedText(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.text = []
        self.links = []
        self.tags = []

    def handle_data(self, text):
        self.text.append(text)

    def handle_starttag(self, tag, attrs):
        self.tags.append(tag)
        if tag == "a":
            self.links.append(dict(attrs)["href"])


def read_last(port, name, password):
    with imaplib.IMAP4("127.0.0.1", port, timeout=10) as mailbox:
        mailbox.login(name + "@localhost", password)
        mailbox.select("INBOX", readonly=True)
        uids = mailbox.uid("SEARCH", None, "ALL")[1][0].split()
        assert uids, name
        chunks = mailbox.uid("FETCH", uids[-1], "(UID BODY.PEEK[])")[1]
        return email.message_from_bytes(next(x[1] for x in chunks if isinstance(x, tuple)), policy=default)


def verify(plain_message, html_message, body, links):
    assert plain_message["Message-ID"] == html_message["Message-ID"]
    alternative = next(part for part in plain_message.walk()
                       if part.get_content_type() == "multipart/alternative")
    assert [part.get_content_type() for part in alternative.iter_parts()] == ["text/plain", "text/html"]
    text_only = plain_message.get_body(("plain",)).get_content().replace("\r\n", "\n")
    markup = html_message.get_body(("html",)).get_content().replace("\r\n", "\n")
    reader = RenderedText()
    # EmailMessage terminates the encoded HTML MIME part with one CRLF after its closing tag.
    reader.feed(markup.rstrip("\n"))
    assert text_only == (body if body.endswith("\n") else body + "\n"), repr(text_only)
    assert "".join(reader.text) == body, repr(reader.text)
    assert reader.links == links and set(reader.tags) <= {"pre", "span", "a"}, (reader.tags, reader.links)


def exercise(binary):
    with (local_server(False) as (source, _, _),
          local_server(False, extra_users=("plain-side", "html-side")) as (destination, ports, _)):
        env = dict(source, GDS_MAIL_SENT_MODE="append", GDS_MAIL_SENT_FOLDER="Sent")
        env.update({key: val for key, val in destination.items() if key.startswith("GDS_MAIL_SMTP_")})
        # The sent copy belongs on the first server, independent of both readers' second server.
        with imaplib.IMAP4("127.0.0.1", int(source["GDS_MAIL_IMAP_PORT"]), timeout=5) as mailbox:
            mailbox.login(source["GDS_MAIL_USER"], source["GDS_MAIL_PASSWORD"])
            assert mailbox.create("Sent")[0] == "OK"
        with TemporaryDirectory() as temporary:
            home = Path(temporary)
            body = "\n中文  测试\t  对齐\n\n> 第一层引用\n> > 第二层  保持空格\n> >\n> >  https://example.test/文档?a=1&b=2。\n\n<script>字面内容</script>\n\n"
            body_path = home / "body.txt"
            body_path.write_text(body)
            attachment = home / "附件.bin"
            attachment.write_bytes(bytes(range(256)))
            for attached in (False, True):
                result = subprocess.run([binary, "send", "--to", "plain-side@localhost, html-side@localhost",
                                         "--subject", "带附件与纯文本回复", "--body-file", str(body_path),
                                         *(["--attach", str(attachment)] if attached else [])],
                                        env=env, capture_output=True, timeout=35)
                assert result.returncode == 0, result.stderr.decode()
                plain = read_last(ports["imap"], "plain-side", destination["GDS_MAIL_PASSWORD"])
                markup = read_last(ports["imap"], "html-side", destination["GDS_MAIL_PASSWORD"])
                verify(plain, markup, body, ["https://example.test/文档?a=1&b=2"])
                assert markup.get_content_type() == ("multipart/mixed" if attached else "multipart/alternative")
                if attached:
                    part, = markup.iter_attachments()
                    assert part.get_filename() == attachment.name
                    assert part.get_payload(decode=True) == attachment.read_bytes()
        with imaplib.IMAP4("127.0.0.1", int(source["GDS_MAIL_IMAP_PORT"]), timeout=5) as mailbox:
            mailbox.login(source["GDS_MAIL_USER"], source["GDS_MAIL_PASSWORD"])
            assert mailbox.select("Sent", readonly=True)[1] == [b"2"]
    print("PASS separate local SMTP and IMAP servers, two recipient clients, identical Chinese and quoted bodies, "
          "spaces/tabs/blank lines, literal markup, clickable URL, attachment bytes and sender's Sent copies")


if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
