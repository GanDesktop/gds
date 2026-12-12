# Files desktop integration on NixOS

Install Files with `programs.gds-files.enable = true` after importing its module. See [suite installation](../../nixos.md) for the complete flake example.

Directory MIME association, FileManager1 activation and FileChooser Portal routing are separate settings:

```nix
{
  imports = [
    inputs.gds.nixosModules.gds-files
    inputs.gds.nixosModules.gds-portal
  ];

  programs.gds-files = {
    enable = true;
    defaultFileManager = true;
    fileManager1.enable = true;
    thumbnailers.enable = true;
  };
  services.gds-portal = {
    enable = true;
    desktops = [ "niri" ];
  };
}
```

The Files module enables UDisks2 by default. Interactive device authorization also needs the session's polkit agent. Installing only the package requires enabling UDisks2 separately. Missing device services do not prevent ordinary folder browsing. Inserting a device does not automatically open a window or mount it.

## Default folder application

The package installs `io.github.GanDesktop.GdsFiles.desktop`, with `gds-files -- %U` as its launch entry. `defaultFileManager` defaults to true and associates only `inode/directory`.

User MIME settings take priority over system settings. With Home Manager:

```nix
xdg.mimeApps = {
  enable = true;
  defaultApplications."inode/directory" = [ "io.github.GanDesktop.GdsFiles.desktop" ];
  associations.added."inode/directory" = [ "io.github.GanDesktop.GdsFiles.desktop" ];
};
```

Alternatively, configure and check the association in a graphical session:

```sh
xdg-mime default io.github.GanDesktop.GdsFiles.desktop inode/directory
xdg-mime query default inode/directory
xdg-open "$HOME"
```

## FileManager1

`programs.gds-files.fileManager1.enable` defaults to false. Enabling it installs D-Bus activation for `org.freedesktop.FileManager1` using `gds-files --dbus-service`.

Files supports `ShowFolders`, `ShowItems` and `ShowItemProperties`. Ordinary launches reuse the file-manager instance and existing directory tabs; pickers run independently and do not own the bus name. Files reports an existing provider instead of taking its name.

Requests accept local `file://` URIs. Remote URIs return an explicit argument error. Revealing several items in one directory combines their selection; different directories open separate tabs. Property requests open a native properties window. Activation identifiers are passed to the platform's Wayland/X11 startup mechanism.

```sh
busctl --user status org.freedesktop.FileManager1
busctl --user introspect org.freedesktop.FileManager1 /org/freedesktop/FileManager1
```

## File chooser Portal

GDS Portal is the independent `xdg-desktop-portal-gds` executable. Its module registers D-Bus activation and selects `gds` for `org.freedesktop.impl.portal.FileChooser`. The package does not depend on Files: its default handler is `gds-files` from PATH. A handler implementing the native protocol can be selected with `--file-chooser /path/to/executable`.

The module installs only the GDS backend and configures only FileChooser. Manage other backends and interface routing in your desktop configuration; Files' “Open with…” flow uses the desktop's AppChooser provider.

| Request | Behavior |
| --- | --- |
| Single/multiple files or directories | Native Files picker |
| SaveFile | Filename input and overwrite confirmation |
| SaveFiles | Directory choice and unique names for conflicts, preserving request order |
| Filename/MIME filters and choices | Passed through the native request protocol |
| User cancellation or caller Close | Cancels and reaps the corresponding picker |
| Invalid request/result or launch failure | Error response with stderr diagnostics |

Requests carry titles, button labels/mnemonics, initial locations, filters, choices, external parent handles and modality through stdin JSON. Unix paths preserve raw bytes. Results use local `file://` URIs, including non-UTF-8 names. Remote files must be downloaded first. See [picker protocol](picker.md).

The `zgui` platform backends support Wayland `xdg-foreign-v2` parent relationships and `xdg-dialog-v1` hints, plus X11 `WM_TRANSIENT_FOR` and modal hints. Modality defaults to true. If a parent is absent, invalid or unsupported, the picker remains usable independently and reports why the relationship could not be established. Desktop adoption of these hints depends on the session.

Only applications using the desktop Portal follow this routing; applications drawing their own chooser retain it. Existing system or user Portal preferences may override module defaults. `services.gds-portal.desktops` selects additional desktop-specific configurations; the common configuration is always included. Other interfaces such as screen capture keep their configured providers.

## External thumbnailers

Built-in thumbnails cover common raster images, SVG, and embedded audio cover art in-process in pure Rust. By default, Files also uses installed FreeDesktop `.thumbnailer` entries (sandboxed via `bwrap`) to preview videos, modern image formats, PDFs, Office documents, ebooks, fonts, 3D models, and other supported formats. You can inspect or disable external thumbnailers in **Settings → Extensions**.

Enable `programs.gds-files.thumbnailers.enable` (recommended, off by default) to install `bubblewrap` and a curated preset of external thumbnailer providers in one line through either the NixOS or Home Manager module, and automatically link `/share/thumbnailers` on NixOS:

```nix
programs.gds-files.thumbnailers = {
  enable = true;
  # Optional customization (defaults shown):
  preset = "recommended";
  bubblewrap = pkgs.bubblewrap; # Set to null to omit bwrap
  extraPackages = [ ];          # e.g. [ pkgs.f3d ] for 3D models (large closure)
  # packages = [ pkgs.ffmpegthumbnailer ]; # Explicit override replaces `preset`
};
```

| Preset | Included packages | Formats covered | Notes |
| --- | --- | --- | --- |
| `"recommended"` (default) | `ffmpegthumbnailer`, `libheif.out`, `libavif`, `libjxl.out`, `libgsf`, `gnome-epub-thumbnailer`, `gnome-font-viewer`, `papers` | Videos & audio covers, HEIF/HEIC, AVIF, JPEG XL, Office (`docx`/`xlsx`/`pptx`/`odt`/`ods`/`odp`), EPUB/MOBI, TTF/OTF/WOFF fonts, PDF/DjVu/comics (`cbz`/`cbr`/`cb7`/`cbt`) | 100% `cache.nixos.org` binary hits; links only `/share/thumbnailers` so GUI apps like `papers` or `gnome-font-viewer` do not appear in your launcher or alter MIME defaults. |
| `"full"` | Everything in `"recommended"` + `icoextract` | Adds Windows `.exe`/`.dll`/`.msi` icons | 100% `cache.nixos.org` binary hits; links only `/share/thumbnailers`. |
| `"minimal"` | `ffmpegthumbnailer` | Video & audio cover thumbnails only | Smallest closure. |
| `"none"` | *(none)* | Only `extraPackages` (or `packages`) | Use when managing providers completely manually. |

Heavier optional providers such as `pkgs.f3d` (3D models, pulls Qt6/VTK) are intentionally omitted from the presets; add them via `extraPackages` when needed.

If you install `gds-files` without the module, you can install the standalone curated bundle (`#gds-thumbnailers` or `#gds-thumbnailers-full`, which includes `bwrap` and `/share/thumbnailers` only):

```sh
nix profile add github:GanDesktop/gds#gds-files github:GanDesktop/gds#gds-thumbnailers
```

Or in `environment.systemPackages` without the Files module:

```nix
environment.systemPackages = [
  inputs.gds.packages.${pkgs.stdenv.hostPlatform.system}.gds-files
  inputs.gds.packages.${pkgs.stdenv.hostPlatform.system}.gds-thumbnailers
];
environment.pathsToLink = [ "/share/thumbnailers" ];
```

## Picker window rules

The picker uses `io.github.GanDesktop.GdsFiles.Picker`. For a floating picker in Niri:

```kdl
window-rule {
    match app-id=r#"^io\.github\.GanDesktop\.GdsFiles\.Picker$"#
    open-floating true
}
```

The package also provides this rule at `share/gds-files/niri.kdl`. Ordinary browser windows retain their own identity and layout.

## Troubleshooting

```sh
systemctl --user status xdg-desktop-portal.service
systemctl --user status xdg-desktop-portal-gds.service
journalctl --user -b -u xdg-desktop-portal -u xdg-desktop-portal-gds
```

The GDS service activates on demand, so it may be inactive before the first request. After changing session configuration, log in again or update the activation environment from a graphical-session terminal:

```sh
dbus-update-activation-environment --systemd WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP
systemctl --user restart xdg-desktop-portal-gds.service xdg-desktop-portal.service
```

Check `~/.config/xdg-desktop-portal/*portals.conf` for user overrides. The FileChooser backend entry is `org.freedesktop.impl.portal.FileChooser=gds`; writing a picker CLI command there does not register a Portal backend.

Manual picker check:

```sh
gds-files --pick-file "$HOME" --filter 'Text:*.txt,*.md'
```

Build and protocol checks:

```sh
nix build .#gds-files
nix build .#xdg-desktop-portal-gds
nix build .#gds-thumbnailers
nix flake check
```

Regular package builds default to `doCheck = false` to skip compiling Rust dev-dependencies and running tests on user installs. `nix flake check` runs the sandbox test suites (`doCheck = true`) for `files`, `images`, and `portal` (skipping only tests that require `user.*` xattrs or `setuid`/`setgid` bits unsupported in the Linux build sandbox) and verifies `thumbnailers`.
