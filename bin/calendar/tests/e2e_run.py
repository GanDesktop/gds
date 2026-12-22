#!/usr/bin/env python3
"""Run the GDS Calendar headless GPU (wgpu + vello) visual E2E and gallery suite."""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
from pathlib import Path

EXPECTED_CAPTURES = [
    "01-week-dark-wide.png",
    "02-month-dark-wide.png",
    "03-day-dark-wide.png",
    "04-agenda-dark-wide.png",
    "05-quick-add-dark-wide.png",
    "06-create-modal-dark-wide.png",
    "07-invitation-rsvp-dark-wide.png",
    "08-settings-dark-wide.png",
    "09-shortcuts-dark-wide.png",
    "10-week-light-wide.png",
    "11-month-light-wide.png",
    "12-compact-860x700-dark.png",
    "13-micro-520x640-dark.png",
    "14-caldav-sync-dark-wide.png",
    "15-tasks-vtodo-dark-wide.png",
    "16-freebusy-modal-dark-wide.png",
    "17-zh-cn-week-dark-wide.png",
    "18-year-heatmap-dark-wide.png",
    "19-go-to-date-modal-dark-wide.png",
    "20-caldav-conflict-dark-wide.png",
    "21-year-heatmap-light-wide.png",
    "22-dual-tz-gutter-dark-wide.png",
    "23-context-menu-dark-wide.png",
    "24-quick-peek-popover-dark-wide.png",
    "25-command-palette-dark-wide.png",
    "26-big-year-dark-wide.png",
    "27-tasks-dock-dark-wide.png",
    "28-sidebar-collapsed-dark-wide.png",
    "29-goto-month-modal-dark-wide.png",
    "30-off-period-zh-rpane-dark-wide.png",
    "31-datepicker-open-dark-wide.png",
    "32-datepicker-year-dropdown-dark-wide.png",
    "33-timepicker-open-dark-wide.png",
    "34-week-rpane-aligned-dark-wide.png",
]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--mode",
        choices=["driven", "gallery"],
        default="driven",
        help="E2E harness mode (default: driven)",
    )
    parser.add_argument(
        "--out",
        default="target/calendar-e2e",
        help="Output directory for rendered PNG screenshots",
    )
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parents[3]
    out_dir = Path(args.out)
    if not out_dir.is_absolute():
        out_dir = repo_root / out_dir
    out_dir.mkdir(parents=True, exist_ok=True)

    env = os.environ.copy()
    env["GDS_E2E_MODE"] = args.mode
    env["GDS_E2E_ARTIFACTS"] = str(out_dir)

    cmd = [
        "nix",
        "develop",
        "--impure",
        "--expr",
        "import ./shell.nix",
        "--command",
        "cargo",
        "run",
        "--locked",
        "--bin",
        "gds-calendar",
        "--features",
        "calendar,calendar-e2e",
    ]
    print(f"[calendar-e2e] running mode={args.mode} -> {out_dir}", flush=True)
    result = subprocess.run(cmd, cwd=repo_root, env=env, check=False)
    if result.returncode != 0:
        return result.returncode

    missing = [name for name in EXPECTED_CAPTURES if not (out_dir / name).is_file()]
    if missing:
        print(f"[calendar-e2e] missing screenshots: {', '.join(missing)}", file=sys.stderr)
        return 1

    print(
        f"[calendar-e2e] PASS: verified {len(EXPECTED_CAPTURES)} PNG captures in {out_dir}",
        flush=True,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
