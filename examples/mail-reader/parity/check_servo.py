"""Exercise the exported GDS message in the released Servo browser via WebDriver."""

import argparse
import base64
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import socket
import subprocess
import threading
import time
from urllib.error import URLError
from urllib.request import Request, urlopen


HERE = Path(__file__).resolve().parent
SAMPLES = (
    HERE / "receipt.eml",
    HERE.parent / "presentation/newsletter.eml",
    HERE.parent / "assets/review.eml",
)
SQL = "SELECT subject\nFROM messages\nWHERE body LIKE '%报销%'\n  AND archived = 0\nORDER BY received_at DESC;"


def request(url, payload=None):
    data = None if payload is None else json.dumps(payload).encode()
    with urlopen(Request(url, data=data, headers={"Content-Type": "application/json"}), timeout=10) as reply:
        return json.load(reply)["value"]


def free_port():
    with closing(socket.socket()) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def check(sample, result, width):
    expected = {"found": True, "viewport": width}
    if sample == "newsletter":
        expected.update({
            "title": "入冬前的迁飞记录", "gradient": True,
            "heroPadding": "20px" if width == 360 else "44px",
            "counters": ["38", "246"], "counterSize": "30px" if width == 360 else "36px",
            "countOnSameRow": True, "stations": [["东滩", "112 次"], ["芦苇荡", "81 次"], ["旧渡口", "53 次"]],
            "barPercentages": [100, 72, 47], "reportLabel": True, "reportNavigable": False,
        })
    elif sample == "review":
        expected.update({"sql": SQL, "whiteSpace": "pre", "heading": True, "nestedQuote": True,
                         "signatureAlternative": True, "externalDecoded": False})
    else:
        expected.update({
            "headingColSpan": 2, "itemRowSpan": 2,
            "amounts": ["EUR 24.00", "EUR 12.00", "EUR 36.00"], "amountAlign": "right",
            "titleSize": "20px" if width == 360 else "26px", "titleWeight": "700",
            "titleColor": "rgb(24, 72, 87)", "wideHeight": 0 if width == 360 else 12,
            "narrowHeight": 12 if width == 360 else 0, "code": 'if ready:\n    print("offline")',
            "localImage": [24, 24], "remoteAlternative": True, "remoteTextVisible": True
        })
    errors = [f"{key}: expected {value!r}, got {result.get(key)!r}"
              for key, value in expected.items() if result.get(key) != value]
    if result.get("found") and sample == "review":
        insets = result.get("quoteInsets")
        if not insets or insets[1] <= insets[0]:
            errors.append(f"nested quote indent missing: {insets}")
    if result.get("found") and sample == "receipt":
        x, _, table_width, _ = result["table"]
        if table_width <= 0 or x + table_width > width + 1:
            errors.append(f"table outside the viewport: {result['table']}")
        if max(result["amountEdges"]) - min(result["amountEdges"]) > 1:
            errors.append("amount column edges differ by more than 1 CSS px")
        code_style = result["codeStyle"] or []
        if len(code_style) != 2 or code_style[0] != "pre" or "monospace" not in code_style[1]:
            errors.append(f"unexpected code style: {code_style!r}")
        if result["remoteImage"] not in (None, [0, 0]):
            errors.append(f"external image decoded: {result['remoteImage']}")
    return errors


def measure(servo_path, document, output, width):
    port = free_port()
    server = f"http://127.0.0.1:{port}"
    size = f"{width}x780"
    arguments = [servo_path, "-z", f"--webdriver={port}", "--device-pixel-ratio=1",
                 f"--window-size={size}", f"--screen-size={size}", "about:blank"]
    sample = document.stem
    stem = f"servo-{width}" if sample == "receipt" else f"servo-{sample}-{width}"
    with (output / f"{stem}.log").open("w") as log:
        process = subprocess.Popen(arguments, stdout=log, stderr=log)
        try:
            deadline = time.monotonic() + 20
            while True:
                try:
                    session = request(server + "/session", {"capabilities": {"alwaysMatch": {}}})
                    break
                except URLError:
                    if process.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError(f"Servo did not start. Inspect {log.name}")
                    time.sleep(0.05)
            endpoint = f"{server}/session/{session['sessionId']}"
            request(endpoint + "/url", {"url": document.as_uri()})
            # Local raster decode may complete on a later compositor frame.
            source = "measure.js" if sample == "receipt" else "measure_samples.js"
            script = (HERE / source).read_text() + f"\nreturn JSON.stringify(measure{sample.capitalize()}(document));"
            deadline = time.monotonic() + 5
            while True:
                raw = request(endpoint + "/execute/sync", {"script": script, "args": []})
                result = json.loads(raw)
                ready = result.get("found") and (sample != "receipt" or result.get("localImage") == [24, 24])
                if ready or time.monotonic() >= deadline:
                    break
                time.sleep(0.05)
            (output / f"{stem}.json").write_text(json.dumps(result, indent=2) + "\n")
            screenshot = request(endpoint + "/screenshot")
            (output / f"{stem}.png").write_bytes(base64.b64decode(screenshot, validate=True))
            return check(sample, result, width)
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reader", required=True, help="built GDS mail-reader executable")
    parser.add_argument("--servo", required=True, help="servoshell executable or matching launcher")
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    requests = []

    class Tracker(BaseHTTPRequestHandler):
        def do_GET(self):
            requests.append(self.path)
            self.send_response(204)
            self.end_headers()

    errors = []
    # This fixed loopback port is part of the MIME fixture. Occupied ports must fail the test.
    with ThreadingHTTPServer(("127.0.0.1", 18763), Tracker) as tracker:
        thread = threading.Thread(target=tracker.serve_forever, daemon=True)
        thread.start()
        try:
            for sample in SAMPLES:
                document = output / (sample.stem + ".html")
                with document.open("wb") as html:
                    subprocess.run([args.reader, "--export-html", str(sample)], check=True, stdout=html)
                for width in (360, 720):
                    findings = measure(args.servo, document, output, width)
                    errors.extend(f"{sample.stem} {width}px: {err}" for err in findings)
        finally:
            tracker.shutdown()
            thread.join()
    (output / "tracker.json").write_text(json.dumps(requests) + "\n")
    if requests:
        errors.append(f"unexpected outbound requests to the local test tracker: {requests}")
    if errors:
        raise SystemExit("\n".join(errors))
    print("Three MIME messages passed at 360 and 720 CSS px. Zero requests to the test tracker.")


if __name__ == "__main__":
    main()
