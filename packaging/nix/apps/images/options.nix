flake:
{ lib, pkgs, ... }:
{
  enable = lib.mkEnableOption "GDS Images";
  package = lib.mkOption {
    type = lib.types.package;
    default = flake.devPackages.${pkgs.stdenv.hostPlatform.system}.gds-images;
    defaultText = lib.literalExpression "inputs.gds.devPackages.\${pkgs.stdenv.hostPlatform.system}.gds-images";
    description = "GDS Images package to install.";
  };
  defaultImageViewer = lib.mkOption {
    type = lib.types.bool;
    default = true;
    description = "Set the default handler for supported image MIME types.";
  };
}
