let
  lock = (builtins.fromJSON (builtins.readFile ../../../flake.lock)).nodes.nixpkgs.locked;
  pkgs = import (builtins.fetchTree { inherit (lock) type owner repo rev narHash; }).outPath {};
  shell = import ./desktop-shell.nix;
  php = pkgs.php.buildEnv { extensions = { enabled, all }: enabled ++ [ all.gd all.intl all.sodium ]; };
in shell.overrideAttrs (old: {
  nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.at-spi2-core ];
  GDS_TEST_CLOUD_A11Y = "${pkgs.at-spi2-core}/libexec/at-spi-bus-launcher";
  GDS_TEST_NEXTCLOUD = pkgs.nextcloud34;
  GDS_TEST_NEXTCLOUD_PHP = "${php}/bin/php";
})
