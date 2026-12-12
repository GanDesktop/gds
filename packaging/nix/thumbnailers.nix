{ lib, pkgs }:
let
  minimal = [
    pkgs.ffmpegthumbnailer
  ];

  # Everyday formats with 100% cache.nixos.org binary hits (no local compilation, no 3D/GIMP bloat):
  # videos, HEIF/HEIC, AVIF, JPEG XL, Office docs, EPUB/MOBI ebooks, fonts, and PDF/DjVu/comics.
  # Note: `libheif` and `libjxl` set `meta.outputsToInstall = [ "bin" ... ]`, whereas their
  # `share/thumbnailers/*.thumbnailer` files live in `.out`.
  recommended = minimal ++ [
    pkgs.libheif.out
    pkgs.libavif
    pkgs.libjxl.out
    pkgs.libgsf
    pkgs.gnome-epub-thumbnailer
    pkgs.gnome-font-viewer
    (if pkgs ? papers then pkgs.papers else pkgs.evince)
  ];

  # Adds Windows executable (.exe/.dll/.msi) icon thumbnails while keeping cache hits intact.
  full = recommended ++ [
    pkgs.icoextract
  ];

  presets = {
    none = [ ];
    inherit minimal recommended full;
  };

  # Expose only `/share/thumbnailers` (and optionally `bin/bwrap`) so thumbnailer providers
  # such as `papers` or `gnome-font-viewer` do not add unwanted GUI entries to the app launcher
  # or alter MIME associations.
  mkBundle =
    { name ? "gds-thumbnailers"
    , description ? "Curated FreeDesktop thumbnailers for GDS Files"
    , packages
    , includeBubblewrap ? false
    , bubblewrap ? pkgs.bubblewrap
    }:
    pkgs.buildEnv {
      inherit name;
      paths = packages;
      pathsToLink = [ "/share/thumbnailers" ];
      postBuild = lib.optionalString (includeBubblewrap && bubblewrap != null) ''
        mkdir -p "$out/bin"
        ln -s "${bubblewrap}/bin/bwrap" "$out/bin/bwrap"
      '';
      meta = {
        inherit description;
        homepage = "https://github.com/GanDesktop/gds";
        license = lib.licenses.asl20;
        platforms = lib.platforms.linux;
      };
    };

  resolveModulePackages = cfg:
    let
      presetList = presets.${cfg.preset};
      base =
        if cfg.packages != null then
          cfg.packages
        else if presetList == [ ] then
          [ ]
        else
          [
            (mkBundle {
              name = "gds-files-thumbnailers-${cfg.preset}";
              packages = presetList;
            })
          ];
    in
    lib.optional (cfg.bubblewrap != null) cfg.bubblewrap
    ++ base
    ++ cfg.extraPackages;
in
{
  inherit presets mkBundle resolveModulePackages;

  gds-thumbnailers = mkBundle {
    name = "gds-thumbnailers";
    description = "Recommended FreeDesktop thumbnailers and Bubblewrap sandbox for GDS Files";
    packages = recommended;
    includeBubblewrap = true;
  };

  gds-thumbnailers-full = mkBundle {
    name = "gds-thumbnailers-full";
    description = "Full FreeDesktop thumbnailers bundle and Bubblewrap sandbox for GDS Files";
    packages = full;
    includeBubblewrap = true;
  };
}
