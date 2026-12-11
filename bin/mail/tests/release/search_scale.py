"""Measure successful production searches against a new 100,000-header offline mailbox."""
import json
import math
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import sys
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from list_scale import prepare


def timing(values):
    ordered = sorted(values)
    return {"samples_ms": values, "p50_ms": ordered[math.ceil(len(ordered)*0.5)-1],
            "p95_ms": ordered[math.ceil(len(ordered)*0.95)-1]}


def benchmark(binary, folder):
    argv = prepare(Path(binary), folder)
    env = {k: v for k, v in os.environ.items() if not k.startswith("GDS_MAIL_")}
    env.update(dict(argument.split("=", 1) for argument in argv[1:-2]))
    env.update(HOME=str(folder), XDG_CONFIG_HOME=str(folder / "config"))
    def search(uid, *options):
        key = (uid * 71029) % 100000
        expected = f"Item {key:06} (UID {uid:06})"
        start = perf_counter()
        result = subprocess.run([binary, "search", f"Item {key:06}", "--folder", "INBOX", *options],
                                env=env, check=True, capture_output=True, text=True, timeout=900)
        elapsed = 1000 * (perf_counter() - start)
        hits = json.loads(result.stdout)
        assert [(item["subject"], item["uid"]) for item in hits] == [(expected, uid)]
        return round(elapsed, 2)
    build = search(91234, "--rebuild")
    samples = [search((i * 3571) % 100000 + 1) for i in range(30)]
    db = folder / "data/gds-mail/inbox.sqlite3"
    return {"headers": 100000, "rebuild_and_first_search_ms": build,
            "search_process": timing(samples), "database_bytes": db.stat().st_size}


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="gds-mail-search-") as temp:
        summary = benchmark("/usr/bin/gds-mail", Path(temp) / "mailbox")
    summary["kernel"] = platform.release()
    summary["package"] = subprocess.check_output(
        ["dpkg-query", "-W", "-f=${Version}", "gds-mail"], text=True)
    Path(sys.argv[1]).write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps({key: value for key, value in summary["search_process"].items()
                      if key != "samples_ms"}))
