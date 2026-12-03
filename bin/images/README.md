English | [简体中文](docs/i18n/zh-CN/README.md)

> This project is still in early development. Features and the interface will keep changing.
> **Linux + Wayland** is the primary support target. Support for X11, Windows, and macOS is still a work in progress.

# <img src="../../assets/images/icon-desktop.svg" alt="GDS Images icon" width="32" height="32" align="middle"> GDS Images

GDS Images is a native image viewer and screenshot editor built with zgui, focused on making viewing, annotating, and exporting images on Wayland fast, beautiful, and effortless.

## Install and launch

### Let your agent install it for you

```text
Install this image viewer for me: https://github.com/GanDesktop/gds/blob/main/bin/images/README.md
```

### Nix installation (recommended)

**Install into your profile:**

```sh
nix profile add github:GanDesktop/gds#gds-images
```

**Home Manager:** Add this input to `flake.nix` and include `gds` in your `outputs` arguments:

```nix
inputs.gds.url = "github:GanDesktop/gds";
```

Add these entries to your Home Manager `modules` list (or `home-manager.sharedModules` on NixOS):

```nix
gds.homeManagerModules.gds-images
{
  programs.gds-images.enable = true;
}
```

Images becomes the default viewer for its supported image MIME types (set `programs.gds-images.defaultImageViewer = false` if you prefer to keep your existing image associations).

**Install on NixOS:** Add this input to `flake.nix` and include `gds` in your `outputs` arguments:

```nix
inputs.gds.url = "github:GanDesktop/gds";
```

Add the following to your system's `modules` list:

```nix
gds.nixosModules.gds-images
{
  programs.gds-images = {
    enable = true; # Install Images and make it the default image viewer
  };
}
```

Rebuild from your system configuration directory:

```sh
sudo nixos-rebuild switch --flake .
```

### Native packages

Prebuilt `x86_64` packages cover Arch Linux, Debian 13, Ubuntu 24.04 & 26.04 LTS, and Fedora 43 & 44 (as well as compatible rolling, interim Ubuntu, and derivative distributions such as CachyOS, Linux Mint, and Nobara). Run:

```sh
curl -fsSL https://gds.gandesktop.dev/install.sh | bash -s -- --enable images
```

Interactive terminals let you review install/upgrade state and toggle GDS Files, GDS Images, and optional GDS Portal (`curl -fsSL https://gds.gandesktop.dev/install.sh | bash` starts with all components unchecked on fresh installs); pass `-y --enable images` (or `-y --enable files,images` / `-y --enable all`) for non-interactive runs, or `--dry-run` to preview the resolved target without modifying the system. Re-running `install.sh` without `--enable` upgrades already-installed components in place. To remove GDS Images later, pass `bash -s -- --uninstall --enable images` (or `--uninstall` for all GDS components; add `--purge` to also delete GDS user data directories). You can also download packages directly from [GitHub Releases](https://github.com/GanDesktop/gds/releases).

After installation, open **GDS Images** from the application menu or run `gds-images /path/to/photo.png`.

## Customize the appearance

### Themes

Follow your system theme, choose a built-in theme, or use a custom theme.

| Desktop environment | System appearance followed |
| --- | --- |
| Noctalia | System colors and light/dark mode, including colors generated from the wallpaper |
| DankMaterialShell | System colors and light/dark mode, including colors generated from the wallpaper |
| KDE Plasma | System color scheme |
| GNOME | System light/dark preference and GTK appearance |

### Window, viewer & export preferences

In **Settings** (`Ctrl+,`), you can customize surface opacity, rounded corners, font and text size, interface animations, the checkerboard transparency backdrop for transparent images, whether clipboard copies strip privacy metadata, and the default JPEG export quality (`10–100`).

## Settings and data

Open **Settings** from the main menu (`Ctrl+,`). Changes take effect immediately and are saved automatically.

On Linux, data lives in the following locations. If you set XDG environment variables, their directories are used instead:

| Data | Default location |
| --- | --- |
| Application settings | `~/.config/gds/app/images/settings.toml` |
| Standard thumbnail cache | `~/.cache/thumbnails/` |

## Screenshot capture workflow

GDS Images integrates directly with Wayland screenshot tools such as `grim` and `slurp`:

```sh
# Capture a region, annotate, copy on save, and exit automatically
grim -g "$(slurp)" - | gds-images --stdin --copy-on-save --early-exit

# Open an image currently in your clipboard
gds-images --clipboard

# Save directly to a predetermined output path when pressing Ctrl+S
grim -g "$(slurp)" - | gds-images --stdin -o "$HOME/Pictures/capture.png" --early-exit
```

If you cancel region selection (`slurp` produces empty EOF), `gds-images --stdin` exits cleanly without opening a window. Capture invocations use a dedicated Wayland App ID (`io.github.GanDesktop.GdsImages.Capture`) separate from regular browsing (`io.github.GanDesktop.GdsImages`), so your compositor can apply floating or centered window rules specifically to screenshot captures.

## Debug

Run the following command to enable in-memory logs and the log panel (`Ctrl+Shift+L`) for this process. This feature is off by default:

```sh
gds-images --enable-logs
```

## License

GDS Images' own code is licensed under [Apache-2.0](../../LICENSE). Third-party dependencies keep their respective licenses.

## Development and integration

From the repository root, build the development version or launch it with logging enabled:

```sh
just build images
just dev images /path/to/photo.png --enable-logs
```

See the [development guide](../../docs/development.md) for the development environment and build instructions, and the [GDS Images feature reference](../../docs/apps/images/README.md) for the full format matrix, CLI flags, and keyboard shortcut table.
