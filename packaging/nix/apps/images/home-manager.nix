flake:
{ config, lib, pkgs, ... }:
let
  cfg = config.programs.gds-images;
  desktopFile = "io.github.GanDesktop.GdsImages.desktop";
  mimeTypes = (builtins.fromTOML (builtins.readFile ../../../../assets/images/mime-types.toml)).mime_types;
in {
  options.programs.gds-images = import ./options.nix flake { inherit lib pkgs; };

  config = lib.mkIf cfg.enable (lib.mkMerge [
    {
      home.packages = [ cfg.package ];
    }
    (lib.mkIf cfg.defaultImageViewer {
      xdg.mimeApps = {
        enable = true;
        defaultApplications = lib.genAttrs mimeTypes (_: lib.mkDefault [ desktopFile ]);
        associations.added = lib.genAttrs mimeTypes (_: [ desktopFile ]);
      };
    })
  ]);
}
