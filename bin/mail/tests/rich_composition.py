#!/usr/bin/env python3
"""Reopen a real draft and use its durable MIME in two private GreenMail inboxes."""
import base64
from pathlib import Path
import subprocess
import sys

from plain_composition import RenderedText, local_server, read_last

DRIVER = "features::draft::tests::rich_draft_restores_both_formats_and_freezes_related_bytes"
PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAADwAAAAgCAIAAADBiozFAAAAPElEQVR4nO3OQQkAIAAAMbF/O1+2sYFfTxgswMbc6zvj+UA6TFpaOkBaWjpAWlo6QFpaOkBaWjpAWvriACDrmbWA/MEiAAAAAElFTkSuQmCC")


def verify(plain_message, rich_message, expected_png, attachment=False):
    assert plain_message["Message-ID"] == rich_message["Message-ID"]
    alt = next(part for part in rich_message.walk() if part.get_content_type() == "multipart/alternative")
    plain, related = list(alt.iter_parts())
    assert [plain.get_content_type(), related.get_content_type()] == ["text/plain", "multipart/related"]
    assert related.get_param("type") == "text/html"
    markup, image = list(related.iter_parts())
    assert markup.get_content_type() == "text/html"
    assert image.get_content_type() == "image/png" and image.get_content_disposition() == "inline"
    assert image.get_payload(decode=True) == expected_png and image.get_filename() == "new.png"
    html = markup.get_content()
    content_id = str(image["Content-ID"]).strip("<>")
    assert html.count(f'cid:{content_id}') == 1
    reader = RenderedText()
    reader.feed(html)
    assert {"a","strong","em","ol","li","img"}.issubset(reader.tags)
    assert reader.links == ["https://example.test/review"]
    text = plain_message.get_body(("plain",)).get_content().replace("\r\n","\n")
    assert "Rich report · Italic Review link <https://example.test/review>" in text
    assert "1. Alpha\n2. Beta" in text and "Privacy" in text
    for excluded in ("Dangerous","tracker","remove.png","file:"):
        assert excluded not in html + text
    if attachment:
        file, = list(rich_message.iter_attachments())
        assert file.get_filename() == "ordinary.txt" and file.get_payload(decode=True) == b"ordinary"


def exercise(binary):
    with local_server(False, extra_users=("plain-side","html-side")) as (env, ports, _):
        result = subprocess.run([binary, DRIVER, "--exact"], env=dict(env, GDS_MAIL_RICH_LOOPBACK="1",
                                GDS_MAIL_SENT_MODE="server"), capture_output=True, text=True, timeout=60)
        assert result.returncode == 0 and "1 passed" in result.stdout, (result.stdout, result.stderr)
        mail = [read_last(ports["imap"], name, env["GDS_MAIL_PASSWORD"]) for name in ("plain-side","html-side")]
        verify(*mail, PNG, attachment=True)
    print("PASS restored draft, missing original image, immutable outbox, SMTP, independent plain and HTML recipients, related and normal attachment bytes")


if __name__ == "__main__":
    exercise(str(Path(sys.argv[1]).resolve()))
