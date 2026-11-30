let
  lock = (builtins.fromJSON (builtins.readFile ../../../flake.lock)).nodes.nixpkgs.locked;
  pkgs = import (builtins.fetchTree { inherit (lock) type owner repo rev narHash; }).outPath {};
  mail = import ../servo-view/shell.nix;
  pointer = pkgs.runCommand "gds-mail-test-pointer" {
    nativeBuildInputs = [ pkgs.stdenv.cc pkgs.pkg-config pkgs.wayland-scanner ];
    buildInputs = [ pkgs.wayland ];
  } ''
    protocol=$(find ${pkgs.wlr-protocols} -name wlr-virtual-pointer-unstable-v1.xml -print -quit)
    wayland-scanner client-header "$protocol" pointer.h
    wayland-scanner private-code "$protocol" pointer.c
    cc -I. ${./desktop_pointer.c} pointer.c $(pkg-config --cflags --libs wayland-client) -o "$out"
  '';
in mail.overrideAttrs (old: {
  nativeBuildInputs = old.nativeBuildInputs ++ [
    pkgs.radicale pkgs.sway-unwrapped pkgs.thunar pkgs.gnome-keyring pkgs.glib pkgs.dbus pkgs.grim pkgs.wtype
  ];
  GDS_MAIL_TEST_POINTER = pointer;
  GDS_MAIL_ATSPI_LAUNCHER = "${pkgs.at-spi2-core}/libexec/at-spi-bus-launcher";
})
