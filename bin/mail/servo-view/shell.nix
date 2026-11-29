let
  lock = (builtins.fromJSON (builtins.readFile ../../../flake.lock)).nodes.nixpkgs.locked;
  pkgs = import (builtins.fetchTree { inherit (lock) type owner repo rev narHash; }).outPath {};
  base = import ../../../shell.nix;
  fixturePython = pkgs.python3.withPackages (p: [ p.aiosmtpd ]);
  authPython = pkgs.python3.withPackages (p: [ p.dkimpy p.authres ]);
in base.overrideAttrs (old: {
  nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.llvmPackages.llvm pkgs.perl pkgs.m4 pkgs.poppler-utils pkgs.bubblewrap pkgs.util-linux pkgs.jre_headless pkgs.enchant ];
  LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
  shellHook = old.shellHook + ''
    export XDG_DATA_DIRS="''${XDG_DATA_DIRS:-/usr/local/share:/usr/share}:${pkgs.lib.makeSearchPath "share" [ pkgs.hunspellDicts.en_US pkgs.hunspellDicts.de_DE ]}"
    export GDS_MAIL_FIXTURE_PYTHON="${fixturePython}/bin/python3"
    export GDS_MAIL_AUTH_PYTHON="${authPython}/bin/python3"
    export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.libGL pkgs.libglvnd ]}:$LD_LIBRARY_PATH"
  '';
})
