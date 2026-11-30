"""Benchmark the *installed* Debian reader on an isolated Sway display and software Vulkan.

Host entry: reader_perf.py --candidate FILE.deb --image QA_IMAGE --artifacts NEW_DIRECTORY.
The already-built release QA image must include the native virtual pointer. All runtime
traffic is local to a --network=none container. Results and lossless drag footage go to /evidence.
"""

import argparse
import contextlib
import csv
from email.message import EmailMessage
from email import policy
import hashlib
import imaplib
import io
import json
import math
import os
from pathlib import Path
import platform
import pwd
import signal
import socket
import struct
import statistics
import subprocess
import sys
import threading
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent))
from check import BINARY, child, close_window, desktop, frame, point, windows  # noqa: E402 (test runner imports adjacent fixture helpers)
from desktop_open import local_server, wait  # noqa: E402 (test runner imports adjacent fixture helpers)

sys.path.insert(0, str(HERE.parents[3] / "examples/mail-reader/transport"))
from local_demo import greenmail_jar  # noqa: E402 (test runner imports adjacent fixture helpers)

COLORS = {"short": (42, 168, 149), "long": (175, 131, 210)}
BOTTOM = (231, 148, 64)
ROWS = (141, 219)
OUT = Path("/evidence")
MARK = (1110, 238, 20, 20)
TITLE = (682, 65, 365, 32)
FIELD = (678, 347, 610, 32)


def dump(path, data):
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")


def csv_file(path, records):
    if records:
        with path.open("w", newline="") as f:
            writer = csv.DictWriter(f, fieldnames=list(records[0]))
            writer.writeheader()
            writer.writerows(records)


def capture(env, area):
    from PIL import Image

    x, y, w, h = area
    data = subprocess.check_output(
        ["grim", "-t", "ppm", "-g", f"{x},{y} {w}x{h}", "-"], env=env, timeout=6
    )
    return Image.open(io.BytesIO(data)).convert("RGB")


def color(env):
    counts = capture(env, MARK).getcolors(MARK[2] * MARK[3])
    major = max(counts)[1]
    for k, v in COLORS.items():
        if all(abs(a - b) <= 2 for a, b in zip(v, major)):
            return k
    return None


def wait_for(probe, description, timeout=15):
    end = time.monotonic() + timeout
    polls = 0
    while time.monotonic() < end:
        polls += 1
        result = probe()
        if result:
            return result, polls
        time.sleep(0.004)
    raise RuntimeError("Timed out waiting for " + description)


def click(env, x, y):
    point(env, x, y, True)
    time.sleep(0.025)
    point(env, x, y, False)


def percentile(samples):
    values = sorted(samples)
    return {
        "n": len(values),
        "p50_ms": round(statistics.median(values), 2),
        "p95_ms": round(values[math.ceil(0.95 * len(values)) - 1], 2),
        "max_ms": round(values[-1], 2),
    }


def fixtures():
    messages = {}
    for index, kind in enumerate(("long", "short")):
        c = COLORS[kind]
        hexcolor = "#%02x%02x%02x" % c
        cap = "Select this field measurement for review"
        body = (
            f'<html><body style="margin:8px;background:#fafafa;color:#101010"><div style="background:{hexcolor};width:640px;'
            'height:100px;padding:12px 16px;font:18px/32px monospace">'
            f"Reader measurement {kind}<br>{cap}</div>"
        )
        sections = 300 if kind == "long" else 4
        for n in range(sections):
            shade = (206 + n % 23, 223 - n % 21, 230 - n % 17)
            body += f'<div style="padding:8px;height:82px;background:rgb{shade};font:16px/26px sans-serif"><strong>Station {n:03}</strong><br>River and wind observations from the fixed terrain survey fixture.</div>'
        body += f'<div style="height:310px;background:rgb{BOTTOM}">End of the {kind} field report</div></body></html>'
        m = EmailMessage(policy=policy.SMTP)
        m["From"] = "survey@localhost"
        m["To"] = "reader@localhost"
        m["Date"] = f"Mon, 30 Nov 2026 10:0{index}:00 +0000"
        m["Subject"] = "Field report — " + kind
        m["Message-ID"] = "<release-perf-" + kind + "@localhost>"
        m.set_content(body, subtype="html", cte="quoted-printable")
        messages[kind] = (m.as_bytes(), sections)
    return messages


def proc_info(pid):
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
        # Parenthesized task names may contain spaces or ')'.
        name, values = stat[stat.index("(") + 1 :].rsplit(")", 1)
        parts = values.split()
        return (name, int(parts[1]), int(parts[19]))
    except (OSError, ValueError, IndexError):
        return None


def process_tree(pid):
    by_id = {
        int(p.name): proc_info(int(p.name))
        for p in Path("/proc").iterdir()
        if p.name.isdigit()
    }
    result = {}
    todo = [pid]
    while todo:
        p = todo.pop()
        if p in result or not by_id.get(p):
            continue
        result[p] = by_id[p]
        todo.extend(i for i, r in by_id.items() if r and r[1] == p)
    return result


class Memory:
    def __init__(self, pid):
        self.pid = pid
        self.seen = {}
        self.rows = []
        self.phase = "startup"
        self.start = time.perf_counter()
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self.monitor, daemon=True)

    def sample(self):
        stamp = round((time.perf_counter() - self.start) * 1000, 3)
        rows = []
        for pid, (name, _, birth) in process_tree(self.pid).items():
            try:
                smaps = Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines()
                metrics = {
                    line.split()[0].rstrip(":"): int(line.split()[1])
                    for line in smaps
                    if line.startswith(("Rss:", "Pss:"))
                }
                fds = len(list(Path(f"/proc/{pid}/fd").iterdir()))
                if "Rss" not in metrics or "Pss" not in metrics:
                    continue
                self.seen[pid] = birth
                rows.append(
                    dict(
                        t_ms=stamp,
                        phase=self.phase,
                        pid=pid,
                        birth=birth,
                        role="host" if pid == self.pid else name,
                        rss_kib=metrics["Rss"],
                        pss_kib=metrics["Pss"],
                        descriptors=fds,
                    )
                )
            except (FileNotFoundError, ProcessLookupError, PermissionError):
                continue
        self.rows.extend(rows)

    def monitor(self):
        while not self.stop.is_set():
            self.sample()
            self.stop.wait(0.18)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.thread.join()

    def remaining(self):
        return [
            pid
            for pid, birth in self.seen.items()
            if (info := proc_info(pid)) and info[2] == birth
        ]


def memory_output(samples, exit_ms):
    from PIL import Image, ImageDraw

    csv_file(OUT / "memory-processes.csv", samples)
    totals = {}
    for row in samples:
        t = row["t_ms"]
        r = totals.setdefault(
            t,
            dict(
                t_ms=t,
                phase=row["phase"],
                rss_kib=0,
                pss_kib=0,
                descriptors=0,
                processes=0,
            ),
        )
        for key in ("rss_kib", "pss_kib", "descriptors"):
            r[key] += row[key]
        r["processes"] += 1
    rows = [
        *totals.values(),
        dict(
            t_ms=exit_ms,
            phase="exited",
            rss_kib=0,
            pss_kib=0,
            descriptors=0,
            processes=0,
        ),
    ]
    assert any(row["role"] == "host" for row in samples) and any(
        row["role"].startswith("gds-mail-servo") for row in samples
    )
    csv_file(OUT / "memory-total.csv", rows)
    im = Image.new("RGB", (1060, 490), "white")
    g = ImageDraw.Draw(im)
    origin = (75, 395)
    endx = 1020
    ymax = max(64, math.ceil(max(r["rss_kib"] for r in rows) / 1024 / 64) * 64)
    tmax = max(1, rows[-1]["t_ms"])
    g.text((75, 20), "GDS Mail installed processes - memory over time", fill="#142b3a")
    g.text(
        (75, 41),
        "Sum of RSS (blue) and proportional set size (orange), sampled during one separate GUI session",
        fill="#3c5262",
    )
    for i in range(5):
        y = origin[1] - i * 75
        g.line((origin[0], y, endx, y), fill="#d8dedd")
        g.text((18, y - 7), f"{ymax * i / 4:.0f} MiB", fill="#253139")
    for key, col in [("rss_kib", "#176e9c"), ("pss_kib", "#be6530")]:
        points = [
            (
                origin[0] + (endx - origin[0]) * r["t_ms"] / tmax,
                origin[1] - (r[key] / 1024 / ymax) * 300,
            )
            for r in rows
        ]
        if len(points) > 1:
            g.line(points, fill=col, width=3)
    for i in range(6):
        g.text(
            (origin[0] + i * (endx - origin[0]) / 5 - 5, 407),
            f"{tmax * i / 5000:.1f}s",
            fill="#253139",
        )
    g.text(
        (75, 445),
        "Full per-PID measurements and activity phases are in memory-processes.csv.",
        fill="#3c5262",
    )
    im.save(OUT / "memory.png")
    return {
        "samples": len(rows),
        "peak_rss_mib": round(max(r["rss_kib"] for r in rows) / 1024, 1),
        "peak_pss_mib": round(max(r["pss_kib"] for r in rows) / 1024, 1),
        "phases": list(dict.fromkeys(r["phase"] for r in rows)),
    }


@contextlib.contextmanager
def scroll_device(env):
    """Create a wheel on the private Sway seat via wlr-virtual-pointer version 1."""

    def uints(*values):
        return struct.pack(f"={len(values)}I", *values)

    def string(value):
        data = value.encode() + b"\x00"
        return uints(len(data)) + data + b"\x00" * (-len(data) % 4)

    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
        connection.settimeout(5)
        connection.connect(os.path.join(env["XDG_RUNTIME_DIR"], env["WAYLAND_DISPLAY"]))

        def send(target, opcode, body=b""):
            connection.sendall(uints(target, ((len(body) + 8) << 16) | opcode) + body)

        # wl_display.get_registry and wl_display.sync delimit the initial set of globals.
        send(1, 1, uints(2))
        send(1, 0, uints(3))
        with connection.makefile("rb") as events:
            globals_by_name = {}
            while True:
                target, header = struct.unpack("=II", events.read(8))
                opcode = header & 0xFFFF
                body = events.read((header >> 16) - 8)
                if target == 1 and opcode == 0:
                    raise RuntimeError(f"Wayland display error: {body!r}")
                if target == 3 and opcode == 0:
                    break
                if target == 2 and opcode == 0:
                    number, length = struct.unpack("=II", body[:8])
                    name = body[8 : 8 + length - 1].decode()
                    globals_by_name[name] = number
            for interface, identifier in [
                ("wl_seat", 4),
                ("zwlr_virtual_pointer_manager_v1", 5),
            ]:
                send(
                    2,
                    0,
                    uints(globals_by_name[interface])
                    + string(interface)
                    + uints(1, identifier),
                )
            send(5, 0, uints(4, 6))  # create_virtual_pointer

            def wheel(steps):
                stamp = int(time.monotonic() * 1000) & 0xFFFFFFFF
                send(6, 1, uints(stamp, 1310, 430, 1440, 900))  # motion_absolute
                send(6, 5, uints(0))  # wl_pointer.axis_source.wheel
                # axis_discrete(time, vertical axis, 24.8 fixed units, wheel detents)
                send(6, 7, uints(stamp, 0, 15 * steps * 256, steps))
                send(6, 4)  # frame

            yield wheel
            send(6, 8)  # destroy


def try_scroll(env, wheel):
    click(env, 1310, 430)
    viewport = (835, 310, 300, 120)
    runs = []

    def at_bottom():
        return any(
            rgb == BOTTOM and n > 1000
            for n, rgb in capture(env, (910, 640, 140, 200)).getcolors(30000)
        )

    for n in range(8):
        before = hashlib.sha256(capture(env, viewport).tobytes()).digest()
        begin = time.perf_counter_ns()
        wheel(3)
        _, polls = wait_for(
            lambda: hashlib.sha256(capture(env, viewport).tobytes()).digest() != before,
            "a changed long-message viewport",
            8,
        )
        runs.append(
            dict(
                sample=n + 1,
                ms=round((time.perf_counter_ns() - begin) / 1e6, 3),
                polls=polls,
                wheel_steps=3,
            )
        )
        csv_file(OUT / "scroll.csv", runs)
        time.sleep(0.12)
    deadline = time.monotonic() + 36
    while not at_bottom() and time.monotonic() < deadline:
        wheel(24)
        time.sleep(0.08)
    assert at_bottom(), (
        "The 300-section message did not scroll through to its end marker"
    )
    frame(env).save(OUT / "long-mail-bottom.png")
    return percentile([r["ms"] for r in runs])


def drag(env, log):
    from PIL import Image, ImageChops

    # Actual top header band; take the second text line's pixel baseline to avoid font-metric guesses.
    screenshot = frame(env)
    c = COLORS["long"]
    x0 = next(x for x in range(660, 820) if screenshot.getpixel((x, 242)) == c)
    ys = []
    for y in range(225, 316):
        dark = sum(
            max(screenshot.getpixel((x, y))) < 95 for x in range(x0 + 10, x0 + 350)
        )
        if dark >= 6:
            ys.append(y)
    groups = []
    for y in ys:
        if not groups or y > groups[-1][-1] + 1:
            groups.append([])
        groups[-1].append(y)
    assert groups, "The selectable text is not visible in the outgoing frame"
    text_y = round(statistics.mean(groups[-1]))
    sx = x0 + 15
    ex = sx + 256

    def move(x, y):
        subprocess.run(
            ["swaymsg", "seat", "seat0", "cursor", "set", str(x), str(y)],
            env=env,
            check=True,
            stdout=subprocess.DEVNULL,
            timeout=4,
        )

    move(1050, 490)
    time.sleep(0.25)
    video = OUT / "drag.mkv"
    before = frame(env)
    before.save(OUT / "drag-before.png")
    assert (
        max(
            before.crop((TITLE[0], TITLE[1], TITLE[0] + TITLE[2], TITLE[1] + TITLE[3]))
            .convert("L")
            .getextrema()
        )
        > 175
    )
    assert before.getpixel((FIELD[0], FIELD[1])) == (206, 223, 230)
    assert (
        sum(
            max(v) < 120
            for v in before.crop(
                (FIELD[0], FIELD[1], FIELD[0] + FIELD[2], FIELD[1] + FIELD[3])
            ).getdata()
        )
        > 150
    )
    # Force compositor sampling even when there is no damage. FFV1 stores the complete screen losslessly.
    proc = subprocess.Popen(
        ["wf-recorder", "-D", "-r", "60", "-c", "ffv1", "-x", "bgr0", "-f", video],
        env=env,
        stdout=log,
        stderr=log,
    )
    try:
        time.sleep(0.6)
        assert proc.poll() is None
        point(env, sx, text_y, True)
        time.sleep(0.12)
        for i in range(1, 49):
            move(round(sx + (ex - sx) * i / 48), text_y)
            time.sleep(0.024)
        point(env, ex, text_y, False)
        time.sleep(0.44)
        selected = frame(env)
        selected.save(OUT / "drag-selected.png")
        region = (sx, text_y - 12, ex, text_y + 10)
        change = ImageChops.difference(before.crop(region), selected.crop(region))
        span = change.getbbox()
        pixels = sum(max(v) > 40 for v in change.getdata())
        assert span and span[2] - span[0] > 220 and pixels > 2000, (
            "No sustained text highlight in the dragged range"
        )
    finally:
        if proc.poll() is None:
            proc.send_signal(signal.SIGINT)
        assert proc.wait(15) == 0
    # Decode and validate every recorded frame. Compare each ROI to its own first decoded frame,
    # preventing format conversion from being counted as a UI repaint.
    selection_left = TITLE[2] + FIELD[2]
    width = selection_left + ex - sx
    graph = (
        f"[0:v]split=3[t][b][s];[t]crop={TITLE[2]}:{TITLE[3]}:{TITLE[0]}:{TITLE[1]}[t2];"
        f"[b]crop={FIELD[2]}:{FIELD[3]}:{FIELD[0]}:{FIELD[1]}[b2];"
        f"[s]crop={ex - sx}:32:{sx}:{text_y - 16}[s2];[t2][b2][s2]hstack=inputs=3,format=rgb24"
    )
    frames = subprocess.Popen(
        [
            "ffmpeg",
            "-v",
            "error",
            "-i",
            video,
            "-filter_complex",
            graph,
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "pipe:1",
        ],
        stdout=subprocess.PIPE,
        stderr=log,
    )
    rows = []
    first = None
    size = width * 32 * 3
    while raw := frames.stdout.read(size):
        assert len(raw) == size
        img = Image.frombytes("RGB", (width, 32), raw)
        current = [
            img.crop((0, 0, TITLE[2], 32)),
            img.crop((TITLE[2], 0, selection_left, 32)),
        ]
        if first is None:
            first = current
        selection = img.crop((selection_left, 0, width, 32)).tobytes()
        row = {
            "frame": len(rows),
            "selection_sha256": hashlib.sha256(selection).hexdigest(),
        }
        for name, base, val in zip(("title", "body"), first, current):
            red, green, blue = ImageChops.difference(base, val).split()
            changed = ImageChops.lighter(ImageChops.lighter(red, green), blue)
            row[name + "_changed"] = val.width * val.height - changed.histogram()[0]
            red, green, blue = val.split()
            minimum = ImageChops.darker(ImageChops.darker(red, green), blue)
            row[name + "_white"] = sum(minimum.histogram()[245:])
        rows.append(row)
    assert frames.wait(10) == 0 and len(rows) >= 30
    csv_file(OUT / "drag-frames.csv", rows)
    appearances = len({row["selection_sha256"] for row in rows})
    assert appearances >= 5, "Recording missed the changing selection"
    assert (
        max(r["title_changed"] for r in rows) == 0
        and max(r["body_changed"] for r in rows) == 0
    ), "Stationary reader/title changed during drag; inspect lossless recording"
    probe = subprocess.check_output(
        [
            "ffprobe",
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name,pix_fmt,avg_frame_rate,width,height:format=duration",
            "-of",
            "json",
            video,
        ],
        text=True,
    )
    white_frames = sum(
        r["title_white"] >= TITLE[2] * TITLE[3] * 0.98
        or r["body_white"] >= FIELD[2] * FIELD[3] * 0.98
        for r in rows
    )
    assert not white_frames
    return {
        "frames": len(rows),
        "recording": json.loads(probe),
        "stable_title_area": TITLE,
        "stable_body_area": FIELD,
        "white_frames": white_frames,
        "max_title_changed_pixels": max(r["title_changed"] for r in rows),
        "max_body_changed_pixels": max(r["body_changed"] for r in rows),
        "highlight_changed_pixels": pixels,
        "distinct_selection_frames": appearances,
        "drag": [sx, text_y, ex, text_y],
    }


def run_session(args):
    env = dict(os.environ)
    latency = []
    load_start = os.getloadavg()

    def log_event(s):
        print(s, flush=True)

    with (OUT / "reader.log").open("w") as log, desktop(env, log) as gui:
        with child([BINARY], gui, log) as app:
            wait(
                lambda: any(pid == app.pid for _, pid in windows(gui)),
                "prepared native window",
            )
            subprocess.run(["wtype", "-k", "F5"], env=gui, check=True, timeout=6)
            wait_for(lambda: color(gui), "first real HTML paint", 35)
            mapping = {}
            for y in ROWS:
                click(gui, 405, y)
                time.sleep(0.45)
                k, _ = wait_for(lambda: color(gui), "warm corpus row")
                mapping[k] = y
            assert set(mapping) == set(COLORS), mapping
            click(gui, 400, ROWS[0])
            time.sleep(0.3)
            frame(gui).save(OUT / "prepared.png")
            close_window(gui, app)

        def measured(phase, num, t, polls, marker):
            latency.append(
                dict(
                    phase=phase,
                    sample=num,
                    ms=round((time.perf_counter_ns() - t) / 1e6, 3),
                    polls=polls,
                    visible=marker,
                )
            )
            csv_file(OUT / "latency.csv", latency)

        for i in range(args.cold):
            wait_for(lambda: color(gui) is None, "previous window to leave compositor")
            t = time.perf_counter_ns()
            with child([BINARY], gui, log) as app:
                marker, polls = wait_for(
                    lambda: color(gui), "cached inbox rendered after process launch", 30
                )
                measured("cold_process", i + 1, t, polls, marker)
                tree = process_tree(app.pid)
                close_window(gui, app)
                wait_for(
                    lambda: (
                        not any(
                            (r := proc_info(p)) and r[2] == info[2]
                            for p, info in tree.items()
                        )
                    ),
                    "release all cold-launch descendants",
                )
        log_event("cold-process samples complete")
        with child([BINARY], gui, log) as app:
            last, _ = wait_for(lambda: color(gui), "hot-switch initial message", 30)
            for i in range(args.hot):
                target = "long" if last == "short" else "short"
                t = time.perf_counter_ns()
                click(gui, 405, mapping[target])
                _, polls = wait_for(
                    lambda: color(gui) == target, "selected message's distinct marker"
                )
                measured("hot_switch", i + 1, t, polls, target)
                last = target
            close_window(gui, app)
        log_event("hot-switch samples complete")
        with child([BINARY], gui, log) as app, Memory(app.pid) as memory:
            wait_for(lambda: color(gui), "memory-run process startup", 30)
            memory.phase = "idle"
            time.sleep(0.8)
            for key in ("short", "long", "short", "long"):
                click(gui, 405, mapping[key])
                wait_for(lambda: color(gui) == key, "memory-run switch")
                memory.phase = "switch"
                time.sleep(0.2)
            memory.phase = "drag"
            dragged = drag(gui, log)
            memory.phase = "long-scroll"
            with scroll_device(gui) as wheel:
                scrolled = try_scroll(gui, wheel)
            memory.phase = "settled"
            time.sleep(0.8)
            memory.phase = "exit"
            t = time.perf_counter_ns()
            close_window(gui, app)
            wait_for(
                lambda: not memory.remaining(), "all monitored mail processes exit"
            )
            elapsed = (time.perf_counter_ns() - t) / 1e6
        leftovers = memory.remaining()
        assert not leftovers
        assert not any(pid in memory.seen for _, pid in windows(gui))
        # An adopted helper, missed between samples, must not survive after the parent quits.
        installed = {
            str(Path(BINARY).resolve()),
            str(Path("/usr/bin/gds-mail-servo-view").resolve()),
        }
        rem = []
        for pid in Path("/proc").iterdir():
            if not pid.name.isdigit():
                continue
            try:
                if os.readlink(pid / "exe") in installed:
                    rem.append(int(pid.name))
            except OSError:
                continue
        assert not rem, rem
        summary = {
            "cold_process": percentile(
                [r["ms"] for r in latency if r["phase"] == "cold_process"]
            ),
            "hot_switch": percentile(
                [r["ms"] for r in latency if r["phase"] == "hot_switch"]
            ),
            "scroll": scrolled,
            "drag": dragged,
            "memory": memory_output(
                memory.rows, round((time.perf_counter() - memory.start) * 1000, 3)
            ),
            "exit": {
                "ms": round(elapsed, 2),
                "monitored_pids": sorted(memory.seen),
                "remaining_pids": rem,
            },
        }
        summary["system_load"] = {
            "start_1_5_15min": load_start,
            "end_1_5_15min": os.getloadavg(),
        }
        dump(OUT / "reader-result.json", summary)
        methodology(summary)
        print(json.dumps(summary), flush=True)


def methodology(result):
    ref = json.loads((OUT / "reference.json").read_text())
    cold = result["cold_process"]
    hot = result["hot_switch"]
    scroll = result["scroll"]
    drag_info = result["drag"]
    mem = result["memory"]
    (OUT / "methodology.md").write_text(f"""# Installed GDS Mail reader measurements

Package `{ref["versions"]["gds-mail"]}` on Debian 13, {ref["cpu"]}, {ref["logical_cpus"]} logical CPUs available. Private 1440×900 headless Sway with pixman, software Vulkan with Mesa lavapipe. Package and image digests, software versions, cgroup limits and kernel appear in `reference.json`. The machine was shared. `reader-result.json` includes the system load before and after the run.

| Interaction | n | P50 (ms) | P95 (ms) |
| --- | ---: | ---: | ---: |
| New process to visible cached HTML | {cold["n"]} | {cold["p50_ms"]} | {cold["p95_ms"]} |
| Open another message in the same process | {hot["n"]} | {hot["p50_ms"]} | {hot["p95_ms"]} |
| Three wheel steps in a 300-section message | {scroll["n"]} | {scroll["p50_ms"]} | {scroll["p95_ms"]} |

Two deterministic messages were appended over IMAP to a private loopback GreenMail server. One initial application launch filled its normal local mailbox cache. Each cold sample starts before spawning a fresh installed application and ends when a composited capture contains the HTML marker. Application and helper processes exited between samples, and the compositor had removed the previous message marker before the next launch. The Linux page cache was warm. Hot samples alternate between the two already-cached messages, timed from the start of the mouse click to the first compositor capture of the destination marker. The polling and screen capture interval adds observation latency. The median uses both middle values for an even count and P95 is the nearest rank. Individual readings are in `latency.csv` and `scroll.csv`. This measures local reading separately from account setup or the first server download.

The memory, scrolling and drag tests use a separate process run. Each scroll sample requires a changed body viewport. Subsequent wheel input has to reach the orange marker after all 300 sections. `long-mail-bottom.png` records the result. The corpus section counts, lengths and SHA-256 digests appear in `corpus.json`.

The monitor walks the application process tree and reads Linux `smaps_rollup` for each live PID roughly every 180 ms plus collection time. Peak summed RSS was {mem["peak_rss_mib"]} MiB and peak summed PSS was {mem["peak_pss_mib"]} MiB. Summed RSS double-counts shared pages. `memory-processes.csv` includes PID/start ticks and file descriptor counts. `memory-total.csv` and `memory.png` show the timeline; its final zero follows verification that all observed PIDs and both installed executables disappeared. Normal window close took {result["exit"]["ms"]} ms. The separate compositor, recorder, mail server and monitoring process are excluded.

`drag.mkv` contains a full-screen lossless FFV1 recording at a requested 60 Hz. The recorder requests frames even without compositor damage. Constant-rate encoding may repeat a sampled frame. A single continuous virtual-pointer drag crossed the selected text. `drag-before.png` and `drag-selected.png` differ on {drag_info["highlight_changed_pixels"]} sufficiently changed pixels in the selected line. Its rectangle had {drag_info["distinct_selection_frames"]} distinct images in the recording. All {drag_info["frames"]} decoded frames were compared with the first in two stationary, text-bearing areas: the subject and a separate paragraph outside the selection. There were {drag_info["white_frames"]} frames with at least 98% near-white pixels in either area. Per-frame counts in `drag-frames.csv` document both areas. This observation covers the compositor samples and these areas; it does not establish continuous display behavior between frames.
""")


def in_container(args):
    assert (
        Path("/installed-runtime.tsv").exists()
        and os.geteuid() == 0
        and Path("/candidate.deb").is_file()
    )
    user = pwd.getpwnam("mailqa")
    os.chown(OUT, user.pw_uid, user.pw_gid)
    subprocess.run(["dpkg", "-i", "/candidate.deb"], check=True)
    versions = {
        p: subprocess.check_output(["dpkg-query", "-W", "-f=${Version}", p], text=True)
        for p in (
            "gds-mail",
            "sway",
            "mesa-vulkan-drivers",
            "wf-recorder",
            "ffmpeg",
            "grim",
        )
    }
    meta = {
        "versions": versions,
        "package_sha256": hashlib.file_digest(
            open("/candidate.deb", "rb"), "sha256"
        ).hexdigest(),
        "os": Path("/etc/os-release").read_text(),
        "kernel": platform.release(),
        "architecture": platform.machine(),
        "cpu": next(
            s.split(":", 1)[1].strip()
            for s in Path("/proc/cpuinfo").read_text().splitlines()
            if s.startswith("model name")
        ),
        "logical_cpus": len(os.sched_getaffinity(0)),
        "meminfo": Path("/proc/meminfo").read_text().splitlines()[0],
        "cgroup": {
            n: Path("/sys/fs/cgroup", n).read_text().strip()
            for n in ("cpu.max", "memory.max")
            if Path("/sys/fs/cgroup", n).exists()
        },
        "image": os.environ.get("READER_QA_IMAGE"),
        "compositor": "Sway headless 1440×900, pixman",
        "cold_n": args.cold,
        "hot_n": args.hot,
    }
    icd = next(Path("/usr/share/vulkan/icd.d").glob("lvp_icd*.json"))
    meta["vulkan_icd"] = str(icd)
    dump(OUT / "reference.json", meta)
    corpus = fixtures()
    dump(
        OUT / "corpus.json",
        {
            k: {
                "bytes": len(raw),
                "sha256": hashlib.sha256(raw).hexdigest(),
                "sections": n,
            }
            for k, (raw, n) in corpus.items()
        },
    )
    with local_server(False) as (env, ports, _):
        with imaplib.IMAP4("127.0.0.1", ports["imap"]) as peer:
            peer.login(env["GDS_MAIL_IMAP_USER"], env["GDS_MAIL_IMAP_PASSWORD"])
            for raw, _ in corpus.values():
                assert peer.append("INBOX", None, None, raw)[0] == "OK"
        env.update(
            HOME=user.pw_dir,
            XDG_CONFIG_HOME=user.pw_dir + "/.config",
            XDG_DATA_HOME=user.pw_dir + "/.local/share",
            XDG_CACHE_HOME=user.pw_dir + "/.cache",
            LANG="C.UTF-8",
            LC_ALL="C.UTF-8",
            LANGUAGE="en",
            VK_DRIVER_FILES=str(icd),
            VK_ICD_FILENAMES=str(icd),
            LIBGL_ALWAYS_SOFTWARE="1",
            GALLIUM_DRIVER="llvmpipe",
            GDS_MAIL_SENT_MODE="server",
            DBUS_SYSTEM_BUS_ADDRESS="unix:path=/nonexistent-system-bus",
            PYTHONDONTWRITEBYTECODE="1",
        )
        for name in (
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "SWAYSOCK",
            "DBUS_SESSION_BUS_ADDRESS",
            "XDG_RUNTIME_DIR",
        ):
            env.pop(name, None)
        subprocess.run(
            [
                "runuser",
                "--user",
                user.pw_name,
                "--preserve-environment",
                "--",
                "dbus-run-session",
                "--",
                "python3",
                "-B",
                __file__,
                "--session",
                "--cold",
                str(args.cold),
                "--hot",
                str(args.hot),
            ],
            check=True,
            env=env,
        )


def host(args):
    if not args.candidate or not args.artifacts:
        raise SystemExit("Provide --candidate and --artifacts")
    dest = args.artifacts.resolve()
    dest.mkdir(parents=True, exist_ok=True)
    if any(dest.iterdir()):
        raise SystemExit("Use an empty evidence directory")
    image = subprocess.check_output(
        [args.engine, "image", "inspect", args.image, "--format", "{{.Id}}"], text=True
    ).strip()
    cmd = [
        args.engine,
        "run",
        "--rm",
        "--init",
        "--network=none",
        "-e",
        "GDS_MAIL_GREENMAIL_JAR=/fixtures/greenmail.jar",
        "-e",
        "READER_QA_IMAGE=" + image,
    ]
    for src, target, mode in [
        (args.candidate.resolve(strict=True), "/candidate.deb", "ro"),
        (greenmail_jar().resolve(), "/fixtures/greenmail.jar", "ro"),
        (HERE.parent, "/src/bin/mail/tests", "ro"),
        (HERE.parents[3] / "examples/mail-reader", "/src/examples/mail-reader", "ro"),
        (dest, OUT, "rw"),
    ]:
        cmd += ["-v", f"{src}:{target}:{mode}"]
    subprocess.run(
        [
            *cmd,
            image,
            "python3",
            "-B",
            "/src/bin/mail/tests/release/reader_perf.py",
            "--container",
            "--cold",
            str(args.cold),
            "--hot",
            str(args.hot),
        ],
        check=True,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument("--candidate", type=Path)
    parser.add_argument("--image", default="gds-mail-qa:pointer")
    parser.add_argument("--artifacts", type=Path)
    parser.add_argument("--engine", choices=("docker", "podman"), default="docker")
    parser.add_argument("--cold", type=int, default=20)
    parser.add_argument("--hot", type=int, default=40)
    parser.add_argument("--container", action="store_true")
    parser.add_argument("--session", action="store_true")
    args = parser.parse_args()
    if args.cold < 1 or args.hot < 2:
        parser.error("At least one cold launch and two hot switches are required")
    (run_session if args.session else in_container if args.container else host)(args)
