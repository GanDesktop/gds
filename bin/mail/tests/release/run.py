"""Build a clean Debian desktop image and exercise two GDS Mail packages on loopback."""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
sys.path.insert(0, str(ROOT / "examples/mail-reader/transport"))
from local_demo import greenmail_jar


def mount(path, target, writable=False):
    return ["--mount", f"type=bind,src={path},dst={target}" + ("" if writable else ",readonly")]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--benchmark", action="store_true", help="Measure 100,000 headers and the live reader")
    parser.add_argument("--engine", default="docker", choices=["docker", "podman"])
    args = parser.parse_args()
    dest = args.artifacts.resolve()
    dest.mkdir(exist_ok=True, parents=True)
    command = [args.engine, "run", "--rm", "--init", "--network=none",
               "--env", "GDS_MAIL_GREENMAIL_JAR=/fixtures/greenmail.jar"]
    command += mount(greenmail_jar().resolve(), "/fixtures/greenmail.jar")
    command += mount(args.previous.resolve(strict=True), "/previous.deb")
    command += mount(args.candidate.resolve(strict=True), "/candidate.deb")
    command += mount(ROOT / "examples/mail-reader", "/src/examples/mail-reader")
    command += mount(HERE.parent, "/src/bin/mail/tests")
    images = {}
    with tempfile.TemporaryDirectory() as staging:
        for source, name in [(args.previous, "previous.deb"), (args.candidate, "candidate.deb")]:
            shutil.copyfile(source.resolve(strict=True), Path(staging) / name)
        shutil.copyfile(HERE.parent / "desktop_pointer.c", Path(staging) / "desktop_pointer.c")
        for phase, baseline in [("fresh", "candidate.deb"), ("upgrade", "previous.deb")]:
            iid = Path(staging) / f"{phase}.iid"
            subprocess.run([args.engine, "build", "-q", "-f", HERE / "Containerfile", "--iidfile", iid,
                            "--build-arg", f"BASELINE={baseline}", staging], check=True)
            images[phase] = iid.read_text().strip()
            evidence = dest / phase
            evidence.mkdir(exist_ok=True)
            subprocess.run([*command, *mount(evidence, "/evidence", writable=True), images[phase],
                            "python3", "-B", "/src/bin/mail/tests/release/check.py", phase], check=True)

    if args.benchmark:
        image = images["fresh"]
        metrics = dest / "search"
        metrics.mkdir(exist_ok=True)
        subprocess.run([*command, *mount(metrics, "/evidence", writable=True), image, "sh", "-ec",
                        'chown mailqa /evidence && exec runuser -u mailqa -- python3 -B '
                        '/src/bin/mail/tests/release/search_scale.py /evidence/search.json'], check=True)
        subprocess.run([sys.executable, "-B", HERE / "reader_perf.py", "--candidate", args.candidate,
                        "--image", image, "--engine", args.engine, "--artifacts", dest / "reader"], check=True)


if __name__ == "__main__":
    main()
