# GDS Images

GDS Images is a native [`zgui`](https://github.com/GanDesktop/zgui/tree/gds-0.1.0) image viewer, screenshot annotator, and metadata editor sharing GDS's visual language, theme engine, and Fluent translations.

> **Release status**: Official `0.0.7` release packages ship **GDS Files**, **GDS Images** (`gds-images`), and **GDS Portal** across Nix flake `packages`, NUR, Arch/AUR, Debian 13, Ubuntu 24.04/26.04 LTS, Fedora 43/44, and `install.sh`. For end-user installation and feature overview, see the [Images User Guide](../../../bin/images/README.md) ([简体中文](../../../bin/images/docs/i18n/zh-CN/README.md)).

## Installation

### Native Linux packages

Prebuilt `x86_64` packages cover Arch Linux, Debian 13, Ubuntu 24.04 & 26.04 LTS, and Fedora 43 & 44 (plus compatible derivatives):

```sh
curl -fsSL https://gds.gandesktop.dev/install.sh | bash -s -- --enable images
# Or interactively choose Files, Images, and optional Portal:
curl -fsSL https://gds.gandesktop.dev/install.sh | bash
```

You can also download `.deb`, `.rpm`, and `.pkg.tar.zst` packages directly from [GitHub Releases](https://github.com/GanDesktop/gds/releases).

### Nix, NixOS & Home Manager

```sh
nix profile add github:GanDesktop/gds#gds-images
```

For NixOS and Home Manager desktop integration—including registering GDS Images as the default viewer for its supported MIME types in [`assets/images/mime-types.toml`](../../../assets/images/mime-types.toml) via `programs.gds-images.enable = true` and `programs.gds-images.defaultImageViewer`—see [Nix Installation](../../nixos.md).

### From source

```sh
just dev images /path/to/photo.png          # Open a photo and its sibling filmstrip
just dev images /path/to/folder             # Open the first image in a directory
just dev images "file:///path/to/photo.png" # Open a local file:// URI
just build images                           # Incremental debug build
just release images                         # Optimized release build
just install images                         # Install Nix packages.<system>.gds-images
just install-dev images                     # Install local debug desktop launcher
```

## CLI & Capture Workflows

`gds-images` supports both standard gallery browsing and screenshot capture pipelines (such as `grim` / `slurp`):

| Invocation / Flag | Behavior |
| --- | --- |
| `<file\|dir\|file://…>` | Opens a local image, local `file://` URI, or directory; without arguments opens an empty smart start surface with clipboard probe |
| `--stdin` or `-` | Reads up to 256 MiB of image bytes from standard input; exits cleanly with status 0 on empty EOF (e.g., cancelled region capture) |
| `--clipboard` | Loads an image or copied image file directly from the Wayland/X11 clipboard |
| `-o, --output <PATH>` | Sets the target output path for immediate or capture-mode saving |
| `--copy-on-save` | Also copies the rendered PNG to the clipboard whenever saving to disk |
| `--early-exit` | Exits automatically once the image is copied or saved in capture workflows |
| `--enable-logs` | Enables opt-in in-memory logging and the `Ctrl+Shift+L` Debug/Tasks window |

- **Dual Wayland App IDs**: Standard browsing uses `io.github.GanDesktop.GdsImages`, while capture flags (`--stdin`, `--clipboard`, `--output`, `--copy-on-save`, `--early-exit`) switch to `io.github.GanDesktop.GdsImages.Capture` so compositors can apply distinct floating/tiling window rules.

## Formats & Capabilities

Format probing, decoding, raster/vector compositing, and metadata rewriting live in the UI-free [`src/service/image/`](../../../src/service/image/) crate feature (`image-engine`), aligned with [`assets/images/mime-types.toml`](../../../assets/images/mime-types.toml):

| Format | Decode / View | Animation | Export (`Save As`) | Lossless Metadata Rewrite |
| --- | --- | --- | --- | --- |
| PNG / APNG | Yes | Yes (APNG) | Yes | Yes |
| JPEG | Yes | — | Yes (quality 10–100) | Yes |
| WebP | Yes | Yes | Yes | Yes |
| GIF | Yes | Yes | — | — |
| AVIF (`.avif`, `.avis`) | Yes (pure-Rust AV1) | — | — | — |
| HEIF / HEIC (`.heic`, `.heif`, `.hif`) | Yes (pure-Rust HEVC) | — | — | — |
| JPEG XL (`.jxl`) | Yes (pure-Rust + CMS) | — | — | — |
| SVG / `.svgz` | Yes (bounded 32 MiB XML) | — | — | — |
| BMP, TIFF, QOI | Yes | — | Yes | — |
| ICO/CUR, TGA, PNM | Yes | — | — | — |

## Animated Image Playback

- **Supported containers**: Bounded multi-frame decoding and drift-free playback for **GIF**, **Animated WebP**, and **APNG** (`256 MiB` decoded-frame memory budget, `600`-frame default cap, container loop counts, and web-standard delay normalization).
- **Inspector playback & frame selector**: Opening an animated image replaces the Inspector's editing/annotation tool area with a dedicated **Playback** and **Frames** panel featuring **Previous Frame** (`,`), **Play / Pause** (`Space`), **Next Frame** (`.`), a live `current / total` counter, a timeline scrubber slider, playback speed presets (`0.25×`, `0.5×`, `1×`, `1.5×`, `2×`), and a clickable per-frame thumbnail grid. Unedited frames up to `4096 px` swap directly onto the active GPU tile without re-compositing.
- **View-only editing guard & active-frame export**: Pixel editing, spatial transforms, Eyedropper, and canvas annotations are disabled while viewing animated images (switching automatically to **Pan**; **Copy**, **Export Image**, and lossless metadata operations remain available and target the currently displayed frame).

## Gallery Browsing & Live Watching

- **Sibling filmstrip (`Ctrl+B`)**: Lists sibling images in the current directory with asynchronous thumbnail prefetching, wheel stepping, and keyboard traversal (`Up`/`Down`/`Left`/`Right`, `Home`/`End`).
- **Persistent gallery sorting**: Sort siblings by **Name**, **Date Modified**, or **Size** in ascending or descending order; the active sort is stored in user preferences.
- **Live directory watcher**: A debounced non-recursive watcher ([`catalog/watch.rs`](../../../bin/images/src/entities/catalog/watch.rs)) updates the sibling list in place as files arrive or disappear, and surfaces a top banner when the open image is modified externally (with one-click **Reload**) or removed from disk.

## Editing, Annotations, Metadata & Export

- **Spatial transforms & resize**: Non-destructive 90° clockwise/counter-clockwise rotation, horizontal/vertical flip, **Resize Image** dialog (pixel dimensions or scale percentage up to 32,768 px with aspect-ratio lock), and **Crop** (`C`) with aspect-ratio presets (`Free`, `Original`, `1:1`, `16:9`, `4:3`, `3:2`), direct crop bounds entry, and **Copy Region** to copy the selected crop to the clipboard without mutating the document.
- **Annotation tools**: Full undo/redo history with selection, drag/resize handles, layer reordering (`[` / `]` / `Ctrl+[` / `Ctrl+]`), duplication (`Ctrl+D`), and keyboard nudging (1 px / 10 px with `Shift`):
  - **Shapes & strokes**: Rectangle (`R`, fill modes `Outline`/`Tint`/`Solid`, corner radius, solid/dashed/dotted stroke), Ellipse (`O`), Arrow (`A`), Line (`L`), Brush (`P`), and translucent Highlighter (`K`).
  - **Text & callouts**: Inline Text editor (`T`, searchable system font picker, `None`/`Pill`/`Outline` backdrop) and auto-incrementing Numbered Markers (`N`, adjustable/resettable sequence).
  - **Redaction & emphasis**: Mosaic (`M`), Gaussian Blur (`B`), and Spotlight (`S`, rectangular or oval cutout with `Light`/`Med`/`Dark` dimming).
  - **Eyedropper (`E`)**: Live pixel loupe that samples the canvas color, updates the active annotation color, and copies `#RRGGBB` to the clipboard.
- **Metadata & privacy inspector (`Ctrl+P`)**: Displays container/EXIF facts, edits 7 EXIF/PNG fields plus `user.xdg.tags` extended attributes, and stages **Clear Metadata** into the dirty draft so changes commit only on Save / Save As rather than mutating files on disk immediately.
- **Atomic save & Export dialog (`Ctrl+Shift+S`)**: Overwrites check `FileStamp` before atomic replacement to guard against external edits; lossless container rewrite is used automatically when only metadata changed. The interactive **Export Image** dialog lets you choose format (PNG, JPEG, WebP, BMP, TIFF, QOI), JPEG quality, output dimensions/scale, EXIF stripping, and previews a debounced estimated output size before saving.

## Settings & Storage

Preferences are stored at `$XDG_CONFIG_HOME/gds/app/images/settings.toml` via `gds::persistence::SettingsStore` and edited in the in-window Settings view (`Ctrl+,`):

- **Appearance**: Shared suite theme source (`System` / `Built-in` / `Custom`), light/dark mode, font, surface opacity, rounded corners, and interface animations.
- **Viewer**: Checkerboard transparency backdrop toggle.
- **Export**: Strip privacy metadata on clipboard copy and default JPEG quality (`10–100`, default `92`).

## Keyboard Shortcuts

| Action | Shortcut | Action | Shortcut |
| --- | --- | --- | --- |
| Open image / folder | `Ctrl+O` / `Ctrl+Shift+O` | Rotate CW / CCW | `Ctrl+R` / `Ctrl+Shift+R` |
| Paste from clipboard | `Ctrl+Shift+V` | Flip horizontal / vertical | `Ctrl+M` / `Ctrl+Shift+M` |
| Save / Export (`Save As`) | `Ctrl+S` / `Ctrl+Shift+S` | Undo / Redo | `Ctrl+Z` / `Ctrl+Shift+Z` (`Ctrl+Y`) |
| Copy image or crop region | `Ctrl+C` | Duplicate / Delete selection | `Ctrl+D` / `Delete` |
| Previous / Next image | `Up`/`Left` · `Down`/`Right` | First / Last image | `Home` / `End` |
| Play / Pause animation | `Space` | Previous / Next frame | `,` / `.` |
| Toggle filmstrip / inspector | `Ctrl+B` / `Ctrl+P` | Rename / Move to Trash | `Ctrl+L` / `Ctrl+Delete` |
| Zoom in / out / fit / 100% | `+` / `-` / `F` (`Ctrl+0`) / `Ctrl+1` | Layer order (step / extreme) | `[` `]` / `Ctrl+[` `Ctrl+]` |
| Apply staged crop | `Enter` | Cancel tool / overlay | `Esc` |
| Settings / Debug logs / Quit | `Ctrl+,` / `Ctrl+Shift+L` / `Ctrl+Q` | Tool modes | `V` Pointer, `H` Pan, `E` Eyedropper, `C` Crop, `R` Rect, `O` Ellipse, `A` Arrow, `L` Line, `P` Brush, `K` Highlighter, `T` Text, `N` Number, `M` Mosaic, `B` Blur, `S` Spotlight |

## Architecture & Testing

Source lives in [`bin/images/src/`](../../../bin/images/src/) following FSD (`app → pages → widgets → features → entities → shared`), backed by the pure-Rust `image-engine` module in [`src/service/image/`](../../../src/service/image/) (zero `desktop` dependency).

```sh
just test --bin gds-images
just test --test image_compositor_perf_and_parity
just test-images --vm ubuntu
```

See [Desktop VM Workflows](../../development/vm-e2e.md) for VM E2E coverage and [Static-State Audit](../../reviews/statics-and-constants.md#high--exif-preservation-writes-back-a-partial-parse) for the tracked EXIF parser-budget preservation item.
