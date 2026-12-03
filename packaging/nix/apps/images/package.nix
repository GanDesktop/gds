{ callPackage, rustPlatform, buildTag ? "unknown" }:
let
  mimeTypes = (builtins.fromTOML (builtins.readFile ../../../../assets/images/mime-types.toml)).mime_types;
in
callPackage ../../package.nix {
  inherit buildTag rustPlatform;
  application = "images";
  description = "Native image viewer and annotation editor for Wayland and X11";
  desktopItem = {
    name = "io.github.GanDesktop.GdsImages";
    exec = "gds-images -- %f";
    icon = "io.github.GanDesktop.GdsImages";
    categories = [ "Graphics" "2DGraphics" "RasterGraphics" "Viewer" ];
    inherit mimeTypes;
    startupNotify = true;
  };
  postInstall = ''
    install -Dm644 assets/images/io.github.GanDesktop.GdsImages.metainfo.xml "$out/share/metainfo/io.github.GanDesktop.GdsImages.metainfo.xml"
    install -Dm644 ${./niri.kdl} "$out/share/gds-images/niri.kdl"
  '';
}
