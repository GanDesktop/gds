#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
if [[ -z ${GDS_MAIL_SERVO:-} ]]; then
  mkdir -p target/demo
  nix build --impure --file examples/mail-reader/servo.nix --out-link target/demo/servo-0.8
  export GDS_MAIL_SERVO="$PWD/target/demo/servo-0.8/bin/servoshell"
fi
exec nix develop --impure --expr 'import ./shell.nix' -c cargo run --locked --example mail-reader --features mail-reader-demo -- "$@"
