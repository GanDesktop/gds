English | [简体中文](i18n/zh-CN/install.md)

# Installation, Data & Debug

This guide covers installation, configuration paths, runtime logging, and local development commands for all GDS applications.

## Components & Package Managers

Only **Linux + Wayland** is supported.

### Components

| Component | Binary | Wayland App ID | Nix package | `install.sh --enable` |
| --- | --- | --- | --- | --- |
| **GDS Files** | `gds-files` | `io.github.GanDesktop.GdsFiles` | `#gds-files` | `files` |
| **GDS Images** | `gds-images` | `io.github.GanDesktop.GdsImages` (`*.Capture` in capture mode) | `#gds-images` | `images` |
| **GDS Portal** | `xdg-desktop-portal-gds` | — | `#xdg-desktop-portal-gds` | `portal` |

### Package Manager Support

| Package manager | Status | Architectures | Notes |
| --- | --- | --- | --- |
| **Nix** (`nix profile` / NixOS / Home Manager) | Supported (recommended) | `x86_64`, `aarch64` | Flake packages and NixOS / Home Manager modules (`github:GanDesktop/gds`). |
| **pacman** (Arch Linux, CachyOS, etc.) | Supported | `x86_64` | Prebuilt `.pkg.tar.zst` via `install.sh` or GitHub Releases; AUR `PKGBUILD` recipe in repo. |
| **apt** (Debian 13, Ubuntu 24.04 / 26.04 LTS, derivatives) | Supported | `x86_64` | Prebuilt `.deb` via `install.sh` or GitHub Releases. |
| **dnf** (Fedora 43 / 44, Nobara, etc.) | Supported | `x86_64` | Prebuilt `.rpm` via `install.sh` or GitHub Releases. |
| **Flatpak / Snap / AppImage** | Not supported | — | No packages provided. |
| **zypper / apk / xbps / portage / brew** | Not supported | — | No prebuilt packages; use Nix or build from source. |

## Install via an Agent

```text
Install GDS apps for me using: https://github.com/GanDesktop/gds/blob/main/docs/install.md
```

## Nix Installation (Recommended)

The flake exports `gds-files`, `gds-images`, `xdg-desktop-portal-gds`, and curated external thumbnailer bundles (`gds-thumbnailers`, `gds-thumbnailers-full`) for `x86_64-linux` and `aarch64-linux`.

| Component | Profile package | NixOS module | Home Manager module | Enable option |
| --- | --- | --- | --- | --- |
| **GDS Files** | `github:GanDesktop/gds#gds-files` | `nixosModules.gds-files` | `homeManagerModules.gds-files` | `programs.gds-files.enable` |
| **GDS Images** | `github:GanDesktop/gds#gds-images` | `nixosModules.gds-images` | `homeManagerModules.gds-images` | `programs.gds-images.enable` |
| **GDS Portal** | `github:GanDesktop/gds#xdg-desktop-portal-gds` | `nixosModules.gds-portal` | `homeManagerModules.gds-portal` | `services.gds-portal.enable` |
| **GDS Thumbnailers** | `github:GanDesktop/gds#gds-thumbnailers` (`#gds-thumbnailers-full`) | `nixosModules.gds-files` | `homeManagerModules.gds-files` | `programs.gds-files.thumbnailers.enable` |

### Nix Profile

```sh
nix profile add github:GanDesktop/gds#gds-files
nix profile add github:GanDesktop/gds#gds-images
nix profile add github:GanDesktop/gds#xdg-desktop-portal-gds
nix profile add github:GanDesktop/gds#gds-thumbnailers
```

### Home Manager

Add `inputs.gds.url = "github:GanDesktop/gds";` to `flake.nix`, pass `gds` into `outputs`, and add the modules you need to your Home Manager `modules` (or `home-manager.sharedModules` on NixOS):

```nix
gds.homeManagerModules.default
{
  programs.gds-files = {
    enable = true;              # Sets Files as default folder handler (defaultFileManager = false to skip)
    fileManager1.enable = true; # Handles "Show in Folder" requests over D-Bus
    thumbnailers.enable = true; # Recommended: installs bubblewrap + curated thumbnailers (video, PDF, Office, EPUB, fonts, HEIF/AVIF/JXL)
  };
  programs.gds-images = {
    enable = true;              # Sets Images as default image viewer (defaultImageViewer = false to skip)
  };
  services.gds-portal.enable = true; # Optional: native FileChooser portal backend (requires gds-files)
}
```

When using **GDS Portal** or **external thumbnailers** with NixOS-integrated Home Manager and `home-manager.useUserPackages = true`, also add this to your **NixOS configuration** so `xdg-desktop-portal` and GDS Files can discover user-profile backends and `.thumbnailer` files:

```nix
environment.pathsToLink = [
  "/share/applications"
  "/share/xdg-desktop-portal"
  "/share/thumbnailers"
];
```

### NixOS System Configuration

Add `inputs.gds.url = "github:GanDesktop/gds";` and include the modules you need in your system `modules`:

```nix
gds.nixosModules.default
{
  programs.gds-files = {
    enable = true;
    fileManager1.enable = true;
    thumbnailers.enable = true;
  };
  programs.gds-images.enable = true;
  services.gds-portal.enable = true;
}
```

Rebuild from your system configuration directory:

```sh
sudo nixos-rebuild switch --flake .
```

See [Nix, NixOS, Home Manager & NUR](nixos.md) for package overrides, NUR setup, and desktop-specific portal routing.

## Native Linux Packages

Prebuilt `x86_64` packages cover **Arch Linux**, **Debian 13**, **Ubuntu 24.04 & 26.04 LTS**, and **Fedora 43 & 44** (plus compatible rolling/interim/derivative distros such as CachyOS, Linux Mint, and Nobara).

| Action | Command |
| --- | --- |
| Interactive install / upgrade | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash` |
| Install specific components | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --enable files,images` |
| Non-interactive install | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- -y --enable all` |
| Preview without modifying system | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --dry-run` |
| Upgrade installed components | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash` |
| Uninstall (keep user data) | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --uninstall` |
| Uninstall one component | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --uninstall --enable portal` |
| Uninstall and remove user data | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --uninstall --purge` |

- Fresh interactive runs start with all components unchecked so you only install what you select.
- Manual downloads are available on [GitHub Releases](https://github.com/GanDesktop/gds/releases).
- Per-distro packaging and manual Portal notes: [Arch / AUR](apps/files/arch.md) · [Debian / Ubuntu](apps/files/debian.md) · [Fedora](apps/files/fedora.md).

## Settings & Data Locations

Settings take effect immediately and save automatically (`Ctrl+,` in Files or Images). When XDG environment variables are set, those base directories are used instead.

| Application | Data | Default path |
| --- | --- | --- |
| **GDS Files** | Application settings | `~/.config/gds/app/files/settings.toml` |
| **GDS Files** | JS context-menu plugins & drop-in scripts | `~/.config/gds/app/files/plugins/` · `~/.config/gds/app/files/scripts/` |
| **GDS Files** | Favorites, recent locations, per-folder view state | `~/.local/state/gds/files/state.sqlite` |
| **GDS Images** | Application settings | `~/.config/gds/app/images/settings.toml` |
| **Shared** | Standard thumbnail cache | `~/.cache/thumbnails/` |

## Debug & Logging

In-memory logging and the built-in log panel (`Ctrl+Shift+L`) are **off by default** and opt-in per process:

| Application | Enable logging & log panel |
| --- | --- |
| **GDS Files** | `gds-files --enable-logs` |
| **GDS Images** | `gds-images --enable-logs /path/to/photo.png` |

## Build & Run from Source

From the repository root (requires Nix + `just`):

| Task | Command |
| --- | --- |
| Build debug binary | `just build files` · `just build images` · `just build all` |
| Run debug build with logs | `just dev files --enable-logs` · `just dev images /path/to/photo.png --enable-logs` |
| Build optimized release | `just release files` · `just release images` · `just release all` |
| Install release build to Nix profile | `just install files` · `just install images` · `just install portal` · `just install thumbnailers` |
| Install mutable debug launcher | `just install-dev files` · `just install-dev images` |
| Run lint & tests | `just lint` · `just test` |

Run `just --list` in the repository root for all build, packaging, and uninstall (`just uninstall`) recipes.

## License

GDS's own source code is licensed under [Apache-2.0](../LICENSE). Third-party dependencies retain their respective licenses.
