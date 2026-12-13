#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
echo "[gds-calendar] Launching with local Loopback CalDAV (RFC 4791/6578) + webcal:// feed demo..."
echo "[gds-calendar] Tip: run '--status-json --date 2026-12-13' for Waybar / DMS / Noctalia JSON output."
exec nix develop --impure --expr 'import ./shell.nix' --command \
    cargo run --locked --example calendar --features calendar-demo -- --caldav-demo "$@"
