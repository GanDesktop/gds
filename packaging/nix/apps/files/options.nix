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
    preset = lib.mkOption {
      type = lib.types.enum [ "none" "minimal" "recommended" "full" ];
      default = "recommended";
      description = ''
        Curated bundle of FreeDesktop thumbnailer packages to install when `packages` is null:
        - `recommended`: videos (`ffmpegthumbnailer`), HEIF/HEIC (`libheif`), AVIF (`libavif`), JPEG XL (`libjxl`), Office documents (`libgsf`), EPUB/MOBI ebooks (`gnome-epub-thumbnailer`), fonts (`gnome-font-viewer`), and PDF/DjVu/comics (`papers`).
        - `full`: everything in `recommended` plus Windows executable icons (`icoextract`).
        - `minimal`: video and audio cover thumbnails only (`ffmpegthumbnailer`).
        - `none`: no preset bundle (use `extraPackages` or `packages` to pick your own).

        Preset packages are linked with `/share/thumbnailers` only so helper apps like `papers` or `gnome-font-viewer` do not clutter your application launcher or alter MIME associations.
      '';
    };
    bubblewrap = lib.mkOption {
      type = lib.types.nullOr lib.types.package;
      default = pkgs.bubblewrap;
      defaultText = lib.literalExpression "pkgs.bubblewrap";
      description = "Bubblewrap package used to sandbox external thumbnailers. Set to null to omit it.";
    };
    packages = lib.mkOption {
      type = lib.types.nullOr (lib.types.listOf lib.types.package);
      default = null;
      description = "Explicit list of external FreeDesktop .thumbnailer packages to install instead of `preset`. When null, `preset` is used.";
    };
    extraPackages = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = [ ];
      description = "Additional external FreeDesktop .thumbnailer packages to install alongside `preset` (or `packages`), such as `[ pkgs.f3d ]`.";
    };
  };
}
