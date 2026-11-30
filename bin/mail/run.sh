#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
# Only the optional Servo backend needs a separate viewer.
exec nix develop --impure --expr 'import ./bin/mail/servo-view/shell.nix' -c bash -c '
  set -euo pipefail
  if [[ ${GDS_MAIL_RENDERER:-blitz} == servo && -z ${GDS_MAIL_SERVO_VIEW:-} ]]; then
    view_target="$PWD/target/servo-view"
    CARGO_TARGET_DIR="$view_target" cargo build --locked --manifest-path bin/mail/servo-view/Cargo.toml
    export GDS_MAIL_SERVO_VIEW="$view_target/debug/gds-mail-servo-view"
  fi
  exec cargo run --locked --bin gds-mail --features mail -- "$@"
' bash "$@"
