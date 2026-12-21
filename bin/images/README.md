English | [简体中文](docs/i18n/zh-CN/README.md)

> Early development: features and UI continue to evolve. Only **Linux + Wayland** is supported.
> For installation, data paths, and `--enable-logs` debugging, see [Installation, Data & Debug](../../docs/install.md).

# <img src="../../assets/images/icon-desktop.svg" alt="GDS Images icon" width="32" height="32" align="middle"> GDS Images

Native image viewer, screenshot annotator, and metadata editor built with `zgui`.

![Browse images, annotate on canvas, and export](docs/assets/image-editing.gif)

## Features

| Area | Current capabilities |
| --- | --- |
| **Viewing & gallery** | Sibling filmstrip (`Ctrl+B`) sorted naturally by filename, asynchronous thumbnail prefetch, keyboard & wheel stepping (`Left`/`Right`/`Up`/`Down`, `Home`/`End`), zoom/fit (`+`/`-`/`F`/`Ctrl+1`), borderless fullscreen (`F11`, `Esc` to exit), built-in keyboard shortcuts reference (`F1`), transparency checkerboard backdrop, live directory watch with external modify/delete banners. |
| **Animated playback** | Bounded multi-frame playback for **GIF**, **Animated WebP**, and **APNG** with Play/Pause (`Space`), frame step (`,` / `.`), timeline scrubber, speed presets (`0.25×`–`2×`), and clickable per-frame thumbnail grid. |
| **Spatial transforms & crop** | Non-destructive 90° rotate (`Ctrl+R` / `Ctrl+Shift+R`), horizontal/vertical flip (`Ctrl+M` / `Ctrl+Shift+M`), **Resize Image** dialog (pixel dimensions or scale % with aspect-ratio lock), and **Crop** (`C`) with aspect presets (`Free`, `Original`, `1:1`, `16:9`, `4:3`, `3:2`), exact bounds entry, and non-destructive **Copy Region**. |
| **Canvas annotations** | Rectangle (`R`, `Outline`/`Tint`/`Solid`, corner radius, solid/dashed/dotted stroke), Ellipse (`O`), Arrow (`A`), Line (`L`), Brush (`P`), Highlighter (`K`), inline Text (`T`, font picker, `None`/`Pill`/`Outline` backdrop), auto-incrementing Number markers (`N`), Mosaic (`M`), Gaussian Blur (`B`), Spotlight (`S`), and Eyedropper (`E`, samples color and copies `#RRGGBB`). Full undo/redo, selection, resize, duplicate (`Ctrl+D`), and layer reordering (`[` / `]`). |
| **Metadata & privacy** | Inspector panel (`Ctrl+P`) displaying format/EXIF facts, interactive **Edit Metadata…** modal (`Ctrl+I`) for the 7 editable EXIF/PNG fields (Title, Description, Artist, Copyright, Rating, Captured At, GPS coordinates) and `user.xdg.tags` desktop tags, non-destructive preservation of XMP and non-coordinate GPS subtags, safe refusal on incomplete/oversized EXIF edits, and draft-staged **Clear Metadata** (committed only on save). |
| **Save & export** | Atomic overwrite with external-modification guard (`Ctrl+S`), automatic lossless container rewrite when only metadata changed, CLI `--output <PATH>` routing without overwriting the source file, and interactive **Export Image** dialog (`Ctrl+Shift+S`) with format selection, JPEG quality (`10–100`), resize/scale, EXIF stripping, and live estimated file size. |
| **Wayland capture CLI** | Direct integration with `grim` / `slurp` via `--stdin`, `--clipboard`, `-o <PATH>`, `--copy-on-save`, and `--early-exit`, using a separate Wayland App ID (`io.github.GanDesktop.GdsImages.Capture`) for compositor floating rules. |

## Supported Formats

| Format | Decode / View | Animation | Export (`Save As`) | Lossless Metadata Rewrite |
| --- | --- | --- | --- | --- |
| PNG / APNG | Yes | Yes (APNG) | Yes | Yes |
| JPEG | Yes | — | Yes (quality 10–100) | Yes |
| WebP | Yes | Yes | Yes | Yes |
| GIF | Yes | Yes | — | — |
| AVIF (`.avif`, `.avis`) | Yes | — | — | — |
| HEIF / HEIC (`.heic`, `.heif`, `.hif`) | Yes | — | — | — |
| JPEG XL (`.jxl`) | Yes | — | — | — |
| SVG / `.svgz` | Yes (up to 32 MiB XML) | — | — | — |
| BMP, TIFF, QOI | Yes | — | Yes | — |
| ICO / CUR, TGA, PNM | Yes | — | — | — |

## Screenshot Capture Workflows

| Workflow | Command |
| --- | --- |
| Capture region, annotate, copy on save, and exit | `grim -g "$(slurp)" - \| gds-images --stdin --copy-on-save --early-exit` |
| Open image currently in clipboard | `gds-images --clipboard` |
| Capture region with preset output path (`Ctrl+S` saves and exits) | `grim -g "$(slurp)" - \| gds-images --stdin -o "$HOME/Pictures/capture.png" --early-exit` |

Canceling `slurp` (empty EOF on stdin) exits cleanly with status 0 without opening a window.

## Appearance & Preferences

| Setting (`Ctrl+,`) | Behavior |
| --- | --- |
| **System theme sync** | Follows **Noctalia** (colors, light/dark, wallpaper palette), **DankMaterialShell** (colors, light/dark, wallpaper palette), **KDE Plasma** (color scheme), and **GNOME** (light/dark & GTK appearance). |
| **Window appearance** | Built-in or custom TOML themes, separate content/sidebar opacity, rounded corners, font family/size, and animation toggle. |
| **Viewer & export defaults** | Transparency checkerboard toggle, optional discard confirmation when exiting an edited clipboard image (off by default), strip privacy metadata on clipboard copy, and default JPEG export quality (`10–100`). |

## Current Scope & Limitations

| Area | Current status |
| --- | --- |
| **Editing animated images** | Pixel editing, transforms, Eyedropper, and annotations are disabled while viewing GIF/APNG/animated WebP; Copy, Export Image, and metadata actions operate on the currently displayed frame. |
| **Export formats** | Saving/exporting supports PNG, JPEG, WebP, BMP, TIFF, and QOI; AVIF, HEIF/HEIC, JPEG XL, GIF, SVG, ICO, TGA, and PNM are decode/view-only. |
| **Filmstrip ordering** | Sibling images are ordered naturally by filename only; custom date/size sorting is not included. |
| **Animation decode limits** | Multi-frame decoding is bounded (`256 MiB` decoded-frame budget, `600`-frame default cap). |

## Related Documentation

- [Installation, Data & Debug](../../docs/install.md) — Nix, `install.sh`, XDG paths, `--enable-logs`, and source builds
- [Changelog](../../CHANGELOG.md) — release history
- [License (Apache-2.0)](../../LICENSE)
