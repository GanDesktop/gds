#!/usr/bin/env python3
"""Run the headless GDS Mail E2E suite (business logic, alignment, zero-shock, motion, visual)."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

REQUIRED_CHECKPOINTS = [
    "01-inbox-split",
    "01b-reader-scrolled",
    "02-multiselect",
    "03-reader-popover",
    "04-security-envelope",
    "05-sidebar-collapsed",
    "06-account-switcher",
    "07-compose",
    "07b-compose-autocomplete",
    "08-unified-search",
    "09-settings-reading",
    "09b-settings-accounts",
    "09c-settings-security",
    "09d-settings-organize",
    "09e-settings-storage",
    "10-invitation",
    "10b-contacts",
    "10c-help",
    "11-light-theme",
    "11a-compact-width",
    "11b-micro-width",
]


def build_env(home: Path, runtime: Path, artifacts: Path, mode: str) -> dict[str, str]:
    env = os.environ.copy()
    for key in (
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_CURRENT_DESKTOP",
        "NIRI_SOCKET",
        "SWAYSOCK",
        "HYPRLAND_INSTANCE_SIGNATURE",
    ):
        env.pop(key, None)
    for key in list(env):
        if key.startswith("GDS_MAIL_"):
            env.pop(key, None)
    env.update(
        HOME=str(home),
        XDG_CONFIG_HOME=str(home / ".config"),
        XDG_DATA_HOME=str(home / ".local/share"),
        XDG_STATE_HOME=str(home / ".local/state"),
        XDG_CACHE_HOME=str(home / ".cache"),
        XDG_RUNTIME_DIR=str(runtime),
        DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={runtime}/unavailable-system-bus",
        GDS_E2E_MODE=mode,
        GDS_E2E_ARTIFACTS=str(artifacts),
    )
    return env


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="Path to gds-mail built with --features mail-e2e")
    parser.add_argument(
        "--mode",
        choices=("driven", "audit", "gallery"),
        default="driven",
        help="driven (strict assertions), audit (collect full report without failing), gallery",
    )
    parser.add_argument(
        "--artifacts",
        type=Path,
        default=None,
        help="Output artifacts directory (default: target/mail-e2e/run-<timestamp>)",
    )
    args = parser.parse_args()

    binary = args.binary.resolve()
    if not binary.is_file():
        raise SystemExit(f"Missing gds-mail binary: {binary}")

    repo_root = Path(__file__).resolve().parents[3]
    artifacts = (
        args.artifacts.resolve()
        if args.artifacts
        else repo_root / "target/mail-e2e" / f"run-{int(time.time())}"
    )
    if artifacts.exists():
        shutil.rmtree(artifacts)
    artifacts.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="gds-mail-e2e-") as tmp:
        root = Path(tmp)
        home = root / "home"
        runtime = root / "runtime"
        for d in (
            home / ".config",
            home / ".local/share",
            home / ".local/state",
            home / ".cache",
            runtime,
        ):
            d.mkdir(parents=True, exist_ok=True)
        os.chmod(runtime, 0o700)

        env = build_env(home, runtime, artifacts, args.mode)
        log_path = artifacts / f"{args.mode}.log"
        cmd = ["timeout", "--kill-after=5", "120", str(binary)]
        with log_path.open("w", encoding="utf-8") as log:
            res = subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT)

        output = log_path.read_text(encoding="utf-8", errors="replace")
        for line in output.splitlines():
            if "[mail-e2e]" in line or "FAIL" in line or "Error" in line:
                print(line)

        missing = []
        for cp in REQUIRED_CHECKPOINTS:
            png = artifacts / f"{cp}.png"
            a11y = artifacts / f"{cp}.accessibility.txt"
            if not png.is_file() or png.stat().st_size == 0:
                missing.append(png.name)
            if not a11y.is_file() or a11y.stat().st_size == 0:
                missing.append(a11y.name)

        report_path = artifacts / "geometry-report.json"
        if report_path.is_file():
            data = json.loads(report_path.read_text(encoding="utf-8"))
            checks = data.get("checks", [])
            failed = [c for c in checks if not c.get("passed")]
            print(
                f"Geometry & UX checks: {len(checks) - len(failed)}/{len(checks)} passed "
                f"({len(failed)} failed). Artifacts: {artifacts}"
            )
        else:
            print(f"No geometry-report.json produced; see {log_path}", file=sys.stderr)

        if res.returncode != 0:
            print(f"Mail E2E ({args.mode}) failed with exit code {res.returncode}; log: {log_path}", file=sys.stderr)
            return res.returncode
        if missing:
            print(f"Missing expected artifacts: {', '.join(missing)}", file=sys.stderr)
            return 1
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
