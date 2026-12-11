let
  lock = (builtins.fromJSON (builtins.readFile ../../../flake.lock)).nodes.nixpkgs.locked;
  pkgs = import (builtins.fetchTree { inherit (lock) type owner repo rev narHash; }).outPath {};
  # Build the Python client together with the daemon used by Orca.
  speechd = (pkgs.speechd.override { withPulse = true; }).overrideAttrs (old: {
    nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.python3 ];
    configureFlags = old.configureFlags ++ [ "--enable-python" ];
  });
  desktop = import ./desktop-shell.nix;
in desktop.overrideAttrs (old: {
  nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.orca pkgs.at-spi2-core pkgs.pulseaudio speechd ];
  GDS_MAIL_SPEECHD = speechd;
  GDS_MAIL_SPEECHD_PYTHON = "${speechd}/${pkgs.python3.sitePackages}";
  GDS_MAIL_ACCESSIBILITY_PYTHON = "${pkgs.python3.withPackages (p: [ p.pygobject3 ])}/bin/python3";
  GDS_MAIL_ATSPI_TYPELIB = pkgs.lib.makeSearchPath "lib/girepository-1.0" [ pkgs.at-spi2-core pkgs.gobject-introspection pkgs.glib ];
  GDS_MAIL_ATSPI_LAUNCHER = "${pkgs.at-spi2-core}/libexec/at-spi-bus-launcher";
})
