# Use the same Servo release as the layout comparison. Keep it outside GDS's default closure.
let
  lock = (builtins.fromJSON (builtins.readFile ../../flake.lock)).nodes.nixpkgs.locked;
  source = builtins.fetchTree { inherit (lock) type owner repo rev narHash; };
  pkgs = import source.outPath {};
  graphics = with pkgs; [ libGL vulkan-loader wayland libxkbcommon libx11 libxi libxcursor libxrandr ];
in
assert pkgs.stdenv.hostPlatform.system == "x86_64-linux";
pkgs.stdenv.mkDerivation {
  pname = "gds-mail-servo";
  version = "0.8.0";
  src = pkgs.fetchurl {
    url = "https://github.com/servo/servo/releases/download/v0.8.0/servo-x86_64-linux-gnu.tar.gz";
    hash = "sha256-AqeIknRuabw51HHaK7AS/YziKORkzaWgFzNNDojGHeE=";
  };
  nativeBuildInputs = with pkgs; [ autoPatchelfHook makeWrapper ];
  buildInputs = with pkgs; [
    stdenv.cc.cc.lib systemd glib zlib fontconfig gst_all_1.gstreamer
    gst_all_1.gst-plugins-base gst_all_1.gst-plugins-bad
  ];
  dontBuild = true;
  dontStrip = true;
  installPhase = ''
    install -Dm755 servoshell "$out/libexec/gds-mail/servoshell"
    cp -r resources "$out/libexec/gds-mail/"
    makeWrapper "$out/libexec/gds-mail/servoshell" "$out/bin/servoshell" \
      --prefix LD_LIBRARY_PATH : "/run/opengl-driver/lib:${pkgs.lib.makeLibraryPath graphics}"
  '';
}
