#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
exec nix develop --impure --expr 'import ./shell.nix' --command \
    cargo run --locked --example calendar --features calendar-demo -- "$@"
