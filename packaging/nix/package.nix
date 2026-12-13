{ lib, pkgs, rustPlatform, makeWrapper, makeDesktopItem, copyDesktopItems, pkg-config, python3
, application, desktopItem, description, postInstall ? "", checkFlags ? [ ]
, extraNativeBuildInputs ? [ ], extraBuildInputs ? [ ], extraNativeCheckInputs ? [ ]
, buildTag ? "unknown"
, doCheck ? false
}:
let
  binary = "gds-${application}";
  manifest = builtins.fromTOML (builtins.readFile ../../Cargo.toml);
  target = lib.findFirst (target: target.name == binary)
    (throw "Cargo.toml does not declare ${binary}") manifest.bin;
  features = target.required-features or [ ];
  labels = builtins.fromTOML (builtins.readFile (../../assets + "/${application}/desktop.toml"));
  translations = lib.concatMapAttrs (locale: entries:
    lib.mapAttrs' (key: value: lib.nameValuePair "${key}[${locale}]" value) entries
  ) (builtins.removeAttrs labels [ "default" ]);
  libraries = with pkgs; [
    wayland libxkbcommon libx11 libxcursor libxi libxrandr fontconfig freetype libGL vulkan-loader libxcb sqlite
  ] ++ extraBuildInputs;
in
rustPlatform.buildRustPackage {
  pname = binary;
  version = manifest.package.version;
  GDS_BUILD_TAG = buildTag;

  src = lib.fileset.toSource {
    root = ../../.;
    fileset = lib.fileset.unions [
      ../../Cargo.toml
      ../../Cargo.lock
      ../../build.rs
      ../../LICENSE
      ../../assets
      ../../bin
      ../../examples/calendar/assets
      ../../src
    ];
  };

  cargoLock = import ./cargo-lock.nix;

  nativeBuildInputs = [ pkg-config python3 makeWrapper copyDesktopItems ] ++ extraNativeBuildInputs;
  nativeCheckInputs = [ pkgs.dbus pkgs.util-linux ] ++ extraNativeCheckInputs;
  buildInputs = libraries;
  dontUseCmakeConfigure = true;
  cargoBuildFlags = [ "--bin" binary ];
  buildFeatures = features;
  checkFeatures = features;
  cargoTestFlags = [ "--bin" binary "--lib" ];
  inherit doCheck;

  desktopItems = [ (makeDesktopItem (desktopItem // {
    desktopName = labels.default.Name;
    genericName = labels.default.GenericName;
    comment = labels.default.Comment;
    extraConfig = (desktopItem.extraConfig or { })
      // (lib.optionalAttrs (labels.default ? Keywords) { Keywords = labels.default.Keywords; })
      // translations;
    terminal = false;
    startupWMClass = desktopItem.name;
  })) ];

  # The Nix build filesystem rejects user.* xattrs. Host tests exercise these on a supporting filesystem.
  checkFlags = [
    "--skip=service::file_tags::tests::write_round_trip_and_clear_removes_attribute"
    "--skip=service::file_tags::tests::comment_round_trip_clears_validates_and_rejects_symlinks_and_fifos"
    "--skip=service::file_tags::tests::copy_from_preserves_portable_user_xattrs_and_reads_origin_and_mime"
    "--skip=service::file_tags::tests::editor_delta_retains_unrelated_external_changes"
    "--skip=service::file_tags::tests::apply_edit_works_on_directories_and_clears_removed_tags"
    "--skip=service::file_tags::tests::apply_edit_rejects_symlinks_and_fifos_without_blocking_or_following"
    "--skip=service::file_tags::tests::copy_from_writes_files_and_dirs_and_rejects_symlink_or_fifo_destinations"
    "--skip=service::file_tags::tests::extended_metadata_reads_referrer_email_and_charset_and_filters_invalid_values"
    "--skip=service::file_tags::tests::xattr_probes_distinguish_absence_malformed_values_and_io_failures"
    "--skip=service::image::io::tests::atomic_save_preserves_unix_permissions_and_xdg_tags"
  ] ++ checkFlags;
  preCheck = ''
    export LD_LIBRARY_PATH="${lib.makeLibraryPath libraries}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    ${lib.optionalString (application == "files") ''
      export XDG_DATA_DIRS="${pkgs.shared-mime-info}/share''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
    ''}
  '';
  postInstall = ''
    install -Dm644 LICENSE "$out/share/licenses/${binary}/LICENSE"
    install -Dm644 assets/${application}/icon-desktop.svg "$out/share/icons/hicolor/scalable/apps/${desktopItem.name}.svg"
    install -Dm644 src/appearance/theme/provider/system/noctalia/assets/gds.json "$out/share/${binary}/noctalia/gds.json"
    ${postInstall}
  '';

  postFixup = ''
    wrapProgram "$out/bin/${binary}" \
      --suffix TERMINFO_DIRS : ${pkgs.ncurses}/share/terminfo \
      ${lib.optionalString (application == "files") "--suffix XDG_DATA_DIRS : ${pkgs.shared-mime-info}/share"} \
      --prefix LD_LIBRARY_PATH : "/run/opengl-driver/lib:${lib.makeLibraryPath libraries}"
  '';

  meta = {
    inherit description;
    homepage = "https://github.com/GanDesktop/gds";
    mainProgram = binary;
    license = lib.licenses.asl20;
    platforms = lib.platforms.linux;
  };
}
