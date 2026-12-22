# GDS Calendar (`bin/calendar`)

Native Linux & Wayland calendar backed by local `vdir` storage (`vdirsyncer` / `khal` compatible) and CalDAV / `webcal://` sync.

## Quick Start

```bash
# Interactive desktop app (accepts --view, --date, --vdir, --new-event, --today, --demo-seed, and .ics files)
nix develop --impure --expr 'import ./shell.nix' --command \
  cargo run --locked --bin gds-calendar --features calendar

# Launch with bundled December 2026 sample data and the loopback CalDAV + webcal:// sync server
nix develop --impure --expr 'import ./shell.nix' --command \
  cargo run --locked --bin gds-calendar --features calendar -- --demo-seed --caldav-demo

# Headless Wayland bar JSON output (Waybar / DankMaterialShell / Noctalia)
nix develop --impure --expr 'import ./shell.nix' --command \
  cargo run --locked --bin gds-calendar --features calendar -- --status-json --demo-seed --date 2026-12-13
nix develop --impure --expr 'import ./shell.nix' --command \
  cargo run --locked --bin gds-calendar --features calendar -- --status-json-pretty --demo-seed --date 2026-12-13
```

## Verification & E2E

```bash
# Headless GPU visual E2E (writes 24 PNGs to target/calendar-e2e/)
nix develop --impure --expr 'import ./shell.nix' --command \
  python3 bin/calendar/tests/e2e_run.py --mode driven

# Unit tests & Clippy lints
nix develop --impure --expr 'import ./shell.nix' --command \
  cargo test --locked --bin gds-calendar --features calendar

nix develop --impure --expr 'import ./shell.nix' --command \
  cargo clippy --locked --bin gds-calendar --features calendar,calendar-e2e -- -D clippy::disallowed_methods -D warnings
```
