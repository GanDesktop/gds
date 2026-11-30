let
  lock = (builtins.fromJSON (builtins.readFile ../../../flake.lock)).nodes.nixpkgs.locked;
  pkgs = import (builtins.fetchTree { inherit (lock) type owner repo rev narHash; }).outPath {};
  base = import ../../../shell.nix;
  fixturePython = pkgs.python3.withPackages (p: [ p.aiosmtpd p.jeepney ]);
  authPython = pkgs.python3.withPackages (p: [ p.dkimpy p.authres ]);
  smimePython = pkgs.python3.withPackages (p: [ p.cryptography p.asn1crypto ]);
  calendarPython = pkgs.python3.withPackages (p: [ p.icalendar p.recurring-ical-events ]);
  networkEnv = ''
    export GDS_MAIL_GIO_LIBRARY="${pkgs.glib.out}/lib/libgio-2.0.so.0"
    export GIO_EXTRA_MODULES="${pkgs.glib-networking}/lib/gio/modules''${GIO_EXTRA_MODULES:+:$GIO_EXTRA_MODULES}"
    export XDG_DATA_DIRS="${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}:''${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
  '';
  mailRuntime = pkgs.writeShellScript "gds-mail-development-runtime" ''
    ${networkEnv}
    export PATH="${pkgs.lib.makeBinPath [ pkgs.python3 pkgs.gnupg pkgs.poppler-utils pkgs.python3Packages.weasyprint pkgs.bubblewrap pkgs.util-linux pkgs.enchant ]}''${PATH:+:$PATH}"
    export GDS_MAIL_AUTH_PYTHON="${authPython}/bin/python3"
    export GDS_MAIL_SMIME_PYTHON="${smimePython}/bin/python3"
    export GDS_MAIL_OPENSSL="${pkgs.openssl}/bin/openssl"
    export GDS_MAIL_CALENDAR_PYTHON="${calendarPython}/bin/python3"
    export XDG_DATA_DIRS="''${XDG_DATA_DIRS:-/usr/local/share:/usr/share}:${pkgs.lib.makeSearchPath "share" [ pkgs.shared-mime-info pkgs.hunspellDicts.en_US pkgs.hunspellDicts.de_DE ]}"
    export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.libGL pkgs.libglvnd ]}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    exec ${base.GDS_DEV_RUNTIME} "$@"
  '';
in base.overrideAttrs (old: {
  GDS_MAIL_DEV_RUNTIME = mailRuntime;
  nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.gnupg pkgs.llvmPackages.llvm pkgs.perl pkgs.m4 pkgs.poppler-utils pkgs.python3Packages.weasyprint pkgs.bubblewrap pkgs.util-linux pkgs.jre_headless pkgs.enchant pkgs.desktop-file-utils ];
  LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
  shellHook = old.shellHook + ''
    ${networkEnv}
    export XDG_DATA_DIRS="''${XDG_DATA_DIRS:-/usr/local/share:/usr/share}:${pkgs.lib.makeSearchPath "share" [ pkgs.shared-mime-info pkgs.hunspellDicts.en_US pkgs.hunspellDicts.de_DE ]}"
    export GDS_MAIL_FIXTURE_PYTHON="${fixturePython}/bin/python3"
    export GDS_MAIL_AUTH_PYTHON="${authPython}/bin/python3"
    export GDS_MAIL_SMIME_PYTHON="${smimePython}/bin/python3"
    export GDS_MAIL_OPENSSL="${pkgs.openssl}/bin/openssl"
    export GDS_MAIL_CALENDAR_PYTHON="${calendarPython}/bin/python3"
    export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.libGL pkgs.libglvnd ]}:$LD_LIBRARY_PATH"
  '';
})
