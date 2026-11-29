let
  lock = (builtins.fromJSON (builtins.readFile ../../../flake.lock)).nodes.nixpkgs.locked;
  pkgs = import (builtins.fetchTree { inherit (lock) type owner repo rev narHash; }).outPath {};
  desktop = import ./desktop-shell.nix;
in desktop.overrideAttrs (old: {
  nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.bubblewrap pkgs.openssl ];
  GDS_SIEVE_DOVECOT = pkgs.dovecot_2_3;
  GDS_SIEVE_PIGEONHOLE = pkgs.dovecot_pigeonhole_0_5;
})
