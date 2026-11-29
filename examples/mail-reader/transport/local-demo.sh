#!/usr/bin/env bash
set -euo pipefail

fixture_dir="$(cd -- "$(dirname -- "$0")" && pwd)"
project_root="$(cd "$fixture_dir/../../.." && pwd)"
cd "$project_root"

requirements=(python3 java)
export GDS_MAIL_FIXTURE_CHECK=0
if [[ ${1:-} == --check ]]; then
    requirements+=(openssl maddy)
    export GDS_MAIL_FIXTURE_CHECK=1
fi
for program in "${requirements[@]}"; do
    command -v "$program" >/dev/null && continue
    # Reuse the project's pinned nixpkgs without copying build artifacts into the store.
    runtime="$(nix build --no-link --print-out-paths --impure --expr '
        let lock = (builtins.fromJSON (builtins.readFile ./flake.lock)).nodes.nixpkgs.locked;
            pkgs = import (builtins.fetchTree { inherit (lock) type owner repo rev narHash; }).outPath {};
        in pkgs.buildEnv {
            name = "gds-mail-fixture";
            paths = [pkgs.python3 pkgs.temurin-jre-bin-21]
                ++ pkgs.lib.optionals (builtins.getEnv "GDS_MAIL_FIXTURE_CHECK" == "1")
                    [(pkgs.lib.getBin pkgs.openssl) pkgs.maddy];
        }
    ')"
    export PATH="$runtime/bin:$PATH"
    break
done
exec python3 -B "$fixture_dir/local_demo.py" "$@"
