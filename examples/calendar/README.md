# GDS Calendar Demo (`examples/calendar`)

Prototype native Linux & Wayland calendar backed by local `vdir` storage (`vdirsyncer` / `khal` compatible) and a loopback CalDAV / `webcal://` sync demo.

## Quick Start

```bash
# Interactive desktop demo (accepts --view, --date, --vdir, and .ics files)
./examples/calendar/run.sh

# Launch with the built-in loopback CalDAV + webcal:// sync server
./examples/calendar/caldav-demo.sh

# Headless Wayland bar JSON output (Waybar / DankMaterialShell / Noctalia)
./examples/calendar/run.sh --status-json --date 2026-12-13
./examples/calendar/run.sh --status-json-pretty --date 2026-12-13
```

## Verification & E2E

```bash
# Headless GPU visual E2E (writes 24 PNGs to target/calendar-e2e/)
nix develop --impure --expr 'import ./shell.nix' --command \
  python3 examples/calendar/e2e_run.py --mode driven

# Unit tests & Clippy lints
nix develop --impure --expr 'import ./shell.nix' --command \
  cargo test --locked --example calendar --features calendar-demo

nix develop --impure --expr 'import ./shell.nix' --command \
  cargo clippy --locked --example calendar --features calendar-demo,calendar-demo-e2e -- -D clippy::disallowed_methods -D warnings
```
