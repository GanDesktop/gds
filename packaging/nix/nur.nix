{ pkgs ? import <nixpkgs> { }
, buildTag ? "unknown"
}:
let
  inherit (pkgs.callPackage ./rust.nix { }) rustPlatform;
  thumbnailers = import ./thumbnailers.nix {
    inherit (pkgs) lib;
    inherit pkgs;
  };
in
{
  gds-files = pkgs.callPackage ./apps/files/package.nix { inherit buildTag rustPlatform; };
  gds-images = pkgs.callPackage ./apps/images/package.nix { inherit buildTag rustPlatform; };
  xdg-desktop-portal-gds = pkgs.callPackage ./portal/package.nix { inherit buildTag rustPlatform; };
  inherit (thumbnailers) gds-thumbnailers gds-thumbnailers-full;
}
