#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
exec nix develop --impure --expr 'import ./bin/mail/shell.nix' -c \
    cargo run --locked --example mail-reader --features mail-reader-demo -- "$@"
