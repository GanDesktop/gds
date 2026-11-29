let
  lock = (builtins.fromJSON (builtins.readFile ../../../flake.lock)).nodes.nixpkgs.locked;
  pkgs = import (builtins.fetchTree { inherit (lock) type owner repo rev narHash; }).outPath {};
  base = import ../../../shell.nix;
in base.overrideAttrs (old: {
  nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.llvmPackages.llvm pkgs.perl pkgs.m4 pkgs.poppler-utils pkgs.bubblewrap pkgs.util-linux ];
  LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
  shellHook = old.shellHook + ''
    export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.libGL pkgs.libglvnd ]}:$LD_LIBRARY_PATH"
  '';
})
