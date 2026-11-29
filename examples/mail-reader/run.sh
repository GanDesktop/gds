#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
# Both builds use the project's pinned toolchain. Keep Servo's build out of
# the desktop workspace so other GDS binaries keep their existing dependency graph.
exec nix develop --impure --expr 'import ./examples/mail-reader/servo-view/shell.nix' -c bash -c '
  set -euo pipefail
  if [[ -z ${GDS_MAIL_SERVO_VIEW:-} ]]; then
    view_target="$PWD/target/servo-view"
    CARGO_TARGET_DIR="$view_target" cargo build --locked --manifest-path examples/mail-reader/servo-view/Cargo.toml
    export GDS_MAIL_SERVO_VIEW="$view_target/debug/gds-mail-servo-view"
  fi
  exec cargo run --locked --example mail-reader --features mail-reader-demo -- "$@"
' bash "$@"
