{ callPackage, rustPlatform, buildTag ? "unknown", doCheck ? false }:
let
  mimeTypes = (builtins.fromTOML (builtins.readFile ../../../../assets/files/mime-types.toml)).mime_types;
in
callPackage ../../package.nix {
  inherit buildTag doCheck rustPlatform;
  application = "files";
  description = "Native Wayland file manager and file chooser";
  # Nix's Linux sandbox rejects chmod with setuid/setgid bits and mounts /build on
  # tmpfs, which does not support user.* extended attributes (EOPNOTSUPP).
  checkFlags = [
    "--skip=directory::tests::user_mime_type_xattr_overrides_filename_detection"
    "--skip=watching::changes::tests::external_xattr_change_updates_metadata_and_keeps_canonical_entry_order"
    "--skip=templates::tests::create_from_template_preserves_tags_even_on_readonly_template"
    "--skip=transfer::tests::copies_file_and_directory_tags_before_restoring_readonly_permissions"
    "--skip=transfer::tests::cross_device_cleanup_preserves_tags_changed_after_copy"
  ];
  desktopItem = {
    name = "io.github.GanDesktop.GdsFiles";
    exec = "gds-files -- %U";
    icon = "io.github.GanDesktop.GdsFiles";
    categories = [ "System" "FileTools" "FileManager" ];
    inherit mimeTypes;
    startupNotify = true;
    extraConfig = {
      DBusActivatable = "true";
    };
    actions = {
      "new-window" = {
        name = "New Window";
        exec = "gds-files --new-window";
      };
    };
  };
  postInstall = ''
    install -Dm644 assets/files/io.github.GanDesktop.GdsFiles.metainfo.xml "$out/share/metainfo/io.github.GanDesktop.GdsFiles.metainfo.xml"
    install -Dm644 ${./niri.kdl} "$out/share/gds-files/niri.kdl"
    mkdir -p "$out/share/dbus-1/services"
    cat > "$out/share/dbus-1/services/io.github.GanDesktop.GdsFiles.service" <<EOF
    [D-BUS Service]
    Name=io.github.GanDesktop.GdsFiles
    Exec=$out/bin/gds-files --dbus-service
    EOF
  '';
}
