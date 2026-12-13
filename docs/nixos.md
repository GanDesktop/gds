# Install GDS with Nix

The release flake exports `gds-files`, `gds-images`, `xdg-desktop-portal-gds`, and curated external thumbnailer bundles (`gds-thumbnailers`, `gds-thumbnailers-full`) for `x86_64-linux` and `aarch64-linux`.

| Component | Package | NixOS module | Home Manager module | Enable option |
| --- | --- | --- | --- | --- |
| GDS Files | `gds-files` | `nixosModules.gds-files` | `homeManagerModules.gds-files` | `programs.gds-files.enable` |
| GDS Images | `gds-images` | `nixosModules.gds-images` | `homeManagerModules.gds-images` | `programs.gds-images.enable` |
| GDS Portal | `xdg-desktop-portal-gds` | `nixosModules.gds-portal` | `homeManagerModules.gds-portal` | `services.gds-portal.enable` |
| GDS Thumbnailers | `gds-thumbnailers` / `gds-thumbnailers-full` | `nixosModules.gds-files` | `homeManagerModules.gds-files` | `programs.gds-files.thumbnailers.enable` |

## Build, install and run

From the repository:

```sh
nix build .#gds-files
nix build .#gds-images
nix build .#xdg-desktop-portal-gds
nix build .#gds-thumbnailers

nix profile add .#gds-files .#gds-images .#gds-thumbnailers
nix run .#gds-files -- "$HOME"
nix run .#gds-images -- /path/to/photo.png
```

`nix build` and `nix run` default to `gds-files`. Release package builds default to `doCheck = false` so end-user installs do not compile Rust dev-dependencies or run the test suite locally; run `nix flake check` to execute the sandbox test suites (`doCheck = true`) for Files, Images, and Portal. Use `just install files`, `just install images`, `just install portal`, `just install thumbnailers`, or `just install all` to install release components from a checkout. Packaged executables include their library wrappers; optional runtime helpers such as `xdg-terminal-exec`, `xdg-utils`, `bubblewrap`, and external `.thumbnailer` providers are resolved from your environment `PATH` and XDG data directories when needed.

## Home Manager

With `inputs.gds.url = "github:GanDesktop/gds"` and `gds` in scope, add to your
Home Manager configuration:

```nix
imports = [ gds.homeManagerModules.default ];
programs.gds-files = {
  enable = true;
  fileManager1.enable = true;
  thumbnailers.enable = true;
};
programs.gds-images.enable = true;
services.gds-portal.enable = true;
```

Enable only the components you need. The individual modules are listed above;
`homeManagerModules.default` registers options for Files, Images, and Portal.

- Files becomes the default folder application. Set
  `programs.gds-files.defaultFileManager = false` to leave directory associations
  unchanged. `fileManager1.enable` is off by default; enable it to handle
  requests such as "Show in Folder" when Files is not running.
- `programs.gds-files.thumbnailers.enable` is off by default and recommended;
  enabling it installs `pkgs.bubblewrap` (override or set
  `thumbnailers.bubblewrap = null` to omit) and a curated preset of external
  `.thumbnailer` providers (`thumbnailers.preset`, default `"recommended"` —
  videos, HEIF/HEIC, AVIF, JPEG XL, Office documents, EPUB/MOBI ebooks, fonts,
  and PDF/DjVu/comics; also supports `"full"`, `"minimal"`, and `"none"`),
  linking `/share/thumbnailers` only so helper apps like `papers` or
  `gnome-font-viewer` do not clutter your launcher or alter MIME associations.
  Use `thumbnailers.extraPackages` to append extra providers (such as
  `[ pkgs.f3d ]`), or set `thumbnailers.packages` to replace the preset list
  explicitly. See [Files desktop integration](apps/files/nixos.md#external-thumbnailers).
- When enabling `programs.gds-images.enable = true`, Images becomes the default
  viewer for its supported MIME types in `assets/images/mime-types.toml`
  (including PNG/APNG, JPEG, WebP, GIF, AVIF, HEIF/HEIC, JPEG XL, SVG, and
  classic raster formats). Set
  `programs.gds-images.defaultImageViewer = false` to keep existing image
  associations, or override the package with `programs.gds-images.package`.
- Portal installs the GDS backend and routes FileChooser to it. Other backends
  and interface routing belong in your desktop configuration. Files is installed
  separately. `services.gds-portal.desktops` defaults to `[ "niri" ]` alongside
  the common configuration; add compositors such as `"hyprland"` or `"sway"`
  when needed (full desktop modules like NixOS Plasma or GNOME define their own
  desktop portal config, so override `xdg.portal.config.<desktop>` explicitly if
  you want GDS to replace their file chooser).
- Override packages with `programs.gds-files.package`, `programs.gds-images.package`,
  or `services.gds-portal.package`.
- Removable-drive support requires UDisks2 and a polkit agent. The Home Manager
  module does not enable system services.

When using Portal or external thumbnailers with NixOS-integrated Home Manager
and `home-manager.useUserPackages = true`, add this to the NixOS configuration:

```nix
environment.pathsToLink = [
  "/share/applications"
  "/share/xdg-desktop-portal"
  "/share/thumbnailers"
];
```

## System flake

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    gds.url = "github:GanDesktop/gds";
  };

  outputs = { nixpkgs, gds, ... }: {
    nixosConfigurations.myhost = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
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
      ];
    };
  };
}
```

`nixosModules.default` registers options for Files, Images, and Portal without enabling them. Import individual modules when only some components are needed. Packages use the project's locked nixpkgs; setting `gds.inputs.nixpkgs.follows` is unnecessary. Override a component with its corresponding `package` option (such as `programs.gds-files.package`, `programs.gds-images.package`, or `services.gds-portal.package`).

Run in the system configuration repository, replacing `myhost`:

```sh
nix flake update gds
sudo nixos-rebuild switch --flake .#myhost
```

For a local checkout, use `git+file:///absolute/path/to/gds`. Git flakes include tracked files, so required new source and packaging files must be added to Git before building through a flake.

## Integration

- [Files desktop integration](apps/files/nixos.md) covers directory associations, FileManager1, volumes and FileChooser routing.
- Portal uses `gds-files` from PATH for FileChooser requests. Install Files separately or supply another handler with `--file-chooser`.

Application packages, NixOS modules (`module.nix`) and Home Manager modules (`home-manager.nix`) live in `packaging/nix/apps/<application>/`, sharing `packaging/nix/package.nix`. Portal definitions live in `packaging/nix/portal/`; its module uses the shared `xdg.portal` interface for both NixOS and Home Manager and does not depend on a graphical application package.

## NUR releases

The NUR release exports `gds-files`, `gds-images`, `xdg-desktop-portal-gds`, `gds-thumbnailers`, and `gds-thumbnailers-full`, using
the caller's `pkgs`. NUR does not provide a binary cache for compiled Rust binaries; users
may need to compile `gds-files`, `gds-images`, and `xdg-desktop-portal-gds` locally (`gds-thumbnailers*` reuse prebuilt packages from `cache.nixos.org`).

NUR registration is a separate, one-time step. The presence of this entry point
does not mean that GDS has already been accepted into NUR. After registration
under `gandesktop`, users with the NUR overlay configured can install:

```nix
environment.systemPackages = [
  pkgs.nur.repos.gandesktop.gds-files
  pkgs.nur.repos.gandesktop.gds-images
  pkgs.nur.repos.gandesktop.gds-thumbnailers
];
```

Modules remain available through the GDS flake. To use a NUR-built package with
an imported module, set `programs.gds-files.package` (or the equivalent Images /
Portal package option) to the corresponding NUR package.

### Publication and first registration

The release workflow checks NUR's restricted evaluation and builds Files, Images,
Portal, and the thumbnailer bundles (`gds-thumbnailers`, `gds-thumbnailers-full`)
on `x86_64-linux` against `nixpkgs-unstable`. After those checks and native
release uploads succeed, it advances the `nur` and `stable` branches to the
release tag's commit. This push uses the workflow's built-in `GITHUB_TOKEN` with
`contents: write`; repository rules must permit those branch updates. It never
force-pushes, and an older release cannot rewind the branches.

NUR must track `nur`, not `main`, so development commits and prereleases do not
become NUR releases. The existing flake also exports `aarch64-linux`; the release
workflow's NUR build currently covers x86_64 only.

For first registration:

1. Publish a stable GitHub Release containing the NUR entry point and workflow,
   and wait for the `Publish stable revision for NUR and stable branch` job to create `nur`.
2. Merge the entry in `packaging/nix/nur-registration.json` into the upstream
   [NUR `repos.json`](https://github.com/nix-community/NUR/blob/main/repos.json).
   Confirm the `gandesktop` name and the `4t145` maintainer contact, run NUR's
   manifest checks, and submit the registration PR. Do not replace the upstream
   manifest or commit its generated lock file.
3. After acceptance, set the GitHub repository Actions variable
   `NUR_REPOSITORY=gandesktop`. The release job will then notify NUR's update
   service after advancing the branch. Before that variable is set, publication
   still updates the branch but skips notification.

NUR indexes updates asynchronously; a successful notification does not mean the
new version is already indexed. See the
[NUR contribution instructions](https://github.com/nix-community/NUR#how-to-add-your-own-repository).

To build the same package set locally with your selected nixpkgs:

```sh
nix-build packaging/nix/nur.nix -A gds-files -A gds-images -A xdg-desktop-portal-gds -A gds-thumbnailers -A gds-thumbnailers-full --no-out-link
```
