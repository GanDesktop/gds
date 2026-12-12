{ callPackage, rustPlatform, buildTag ? "unknown", doCheck ? false }:
let
  mimeTypes = (builtins.fromTOML (builtins.readFile ../../../../assets/images/mime-types.toml)).mime_types;
in
callPackage ../../package.nix {
  inherit buildTag doCheck rustPlatform;
  application = "images";
  description = "Native Wayland image viewer and annotation editor";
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
