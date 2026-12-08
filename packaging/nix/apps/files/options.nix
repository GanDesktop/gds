flake:
{ lib, pkgs, ... }:
{
  enable = lib.mkEnableOption "GDS Files";
  package = lib.mkOption {
    type = lib.types.package;
    default = flake.packages.${pkgs.stdenv.hostPlatform.system}.gds-files;
    defaultText = lib.literalExpression "inputs.gds.packages.\${pkgs.stdenv.hostPlatform.system}.gds-files";
    description = "GDS Files package to install.";
  };
  defaultFileManager = lib.mkOption {
    type = lib.types.bool;
    default = true;
    description = "Set the default handler for inode/directory.";
  };
  fileManager1.enable = lib.mkEnableOption "GDS Files FileManager1 D-Bus activation";
  thumbnailers = {
    enable = lib.mkEnableOption "external thumbnailer helpers (Bubblewrap and FreeDesktop thumbnailer packages) for GDS Files";
    bubblewrap = lib.mkOption {
      type = lib.types.nullOr lib.types.package;
      default = pkgs.bubblewrap;
      defaultText = lib.literalExpression "pkgs.bubblewrap";
      description = "Bubblewrap package used to sandbox external thumbnailers. Set to null to omit it.";
    };
    packages = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = [ pkgs.ffmpegthumbnailer ];
      defaultText = lib.literalExpression "[ pkgs.ffmpegthumbnailer ]";
      description = "External FreeDesktop .thumbnailer packages to install alongside GDS Files.";
    };
  };
}
