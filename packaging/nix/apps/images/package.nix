{ callPackage, rustPlatform, buildTag ? "unknown" }:
callPackage ../../package.nix {
  inherit buildTag rustPlatform;
  application = "images";
  description = "Native image viewer and annotation editor for Wayland and X11";
  desktopItem = {
    name = "io.github.GanDesktop.GdsImages";
    exec = "gds-images -- %f";
    icon = "io.github.GanDesktop.GdsImages";
    categories = [ "Graphics" "2DGraphics" "RasterGraphics" "Viewer" ];
    mimeTypes = [ "image/png" "image/jpeg" "image/webp" "image/gif" "image/svg+xml"
      "image/svg+xml-compressed" "image/bmp" "image/tiff" "image/x-icon" "image/x-tga"
      "image/x-portable-anymap" "image/qoi" ];
    startupNotify = true;
  };
  postInstall = ''
    install -Dm644 ${./niri.kdl} "$out/share/gds-images/niri.kdl"
  '';
}
