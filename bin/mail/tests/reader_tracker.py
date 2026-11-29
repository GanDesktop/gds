#!/usr/bin/env python3
"""Create two messages with distinct loopback image trackers for a GDS Mail privacy check."""
import argparse
import json
import struct
import zlib
from email import policy
from email.parser import BytesParser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def marker():
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    width, height = 54, 28
    pixels = (b"\0" + bytes.fromhex("349e89") * width) * height
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))


def make_message(template, base, letter):
    message = BytesParser(policy=policy.default).parsebytes(template)
    message.replace_header("Subject", f"Tracker control {letter}")
    message.replace_header("Message-ID", f"<reader-privacy-{letter}@test.invalid>")
    html = message.get_body(("html",))
    original = html.get_content().replace("http://127.0.0.1:18763/parity-tracker.png", base + "/image.png")
    probes = f"""<link rel="stylesheet" href="{base}/external.css"><script src="{base}/external.js"></script>
<style>@import url({base}/import.css); @font-face {{font-family:probe;src:url({base}/font.woff2)}}
.font {{font-family:probe}} .background {{background-image:url({base}/background.png)}}</style>
<p class="font background">Workshop participants</p>
<form method="post" action="{base}/submit"><input value="12"><input type="submit"></form>"""
    lines = "".join(f"<p>阅读样本第 {i:02} 行。 A long section for scrolling and selecting.</p>" for i in range(40))
    html.set_content(original.replace("</body>", probes + lines + "</body>"), subtype="html", charset="utf-8")
    return message.as_bytes(policy=policy.SMTP)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    log = args.output / "requests.jsonl"
    if log.exists() or any((args.output / f"{letter}.eml").exists() for letter in "AB"):
        parser.error("choose a fresh output directory")
    log.touch()
    png = marker()

    class Tracker(BaseHTTPRequestHandler):
        def do_GET(self):
            with log.open("a", encoding="utf-8") as stream:
                stream.write(json.dumps({"method": self.command, "path": self.path}) + "\n")
            if self.path not in {"/A/image.png", "/B/image.png"} or self.command != "GET":
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", "image/png")
            self.send_header("Content-Length", str(len(png)))
            self.end_headers()
            self.wfile.write(png)

        do_POST = do_GET

        def log_message(self, *unused):
            pass

    template = (Path(__file__).resolve().parents[3] / "examples/mail-reader/parity/receipt.eml").read_bytes()
    with ThreadingHTTPServer(("127.0.0.1", 0), Tracker) as server:
        for letter in "AB":
            path = args.output / f"{letter}.eml"
            path.write_bytes(make_message(template, f"http://127.0.0.1:{server.server_port}/{letter}", letter))
            print(path, flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
