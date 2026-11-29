let
  lock = (builtins.fromJSON (builtins.readFile ../../../flake.lock)).nodes.nixpkgs.locked;
  pkgs = import (builtins.fetchTree {inherit (lock) type owner repo rev narHash;}).outPath {};
  python = pkgs.python3.withPackages (p:[p.jeepney]);
  desktop = import ./desktop-shell.nix;
in desktop.overrideAttrs (old:{
  GDS_MAIL_NOTIFICATION_PYTHON = "${python}/bin/python3";
  nativeBuildInputs=old.nativeBuildInputs ++ [pkgs.mako pkgs.jdk_headless python];
})
