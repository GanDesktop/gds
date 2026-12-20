# Changelog

All notable changes to officially released GDS packages (**GDS Files**, **GDS Images**, and **GDS Portal**) are documented in this file. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.0.9] - 2026-12-21

### Added

- **GDS Files**:
  - Added streaming **Recursive Subfolder Search** (`Ctrl+Shift+F`, or switching scope directly in the filter bar) powered by `ignore` and `nucleo-matcher`, featuring a continuous scope bar with `Folder` / `FolderTree` icon-and-count segmented toggles, fuzzy/glob matching, a path-compressed **Compact Folder Tree** with per-folder and expand/collapse-all folding, `Enter` jump to the first matched item, match-only `Ctrl+A` selection, **Show in containing folder** context-menu navigation, and single-`Esc` restoration to the original directory.
  - Added mainstream **Remote Move** (`Ctrl+X` / `Ctrl+V` and context menu) across SFTP (`sftp://`), SMB (`smb://`), and local folders: same-connection/same-share remote moves execute as server-side atomic renames (including replace-on-conflict without round-tripping file bytes), cross-share/cross-server/cross-end moves stage, flush, commit, and then directly unlink the source (never routing remote items to local Trash and never deleting a committed destination if source removal fails), all remote copy/move/upload/download transfers now reuse the interactive conflict dialog (`Skip`, `Rename` / `Keep both`, `Replace`, `Merge`, `Apply to all`), and cut remote items show dimmed rows with scissors badges in List & Grid views, `Esc` cut cancellation, and remote URI entries in the footer clipboard status popover with strict CAS cleanup.
- **GDS Images**:
  - Added an interactive **Edit Metadata…** modal dialog (`Ctrl+I`, also accessible from the Inspector Metadata panel and Application Menu) to edit the 7 supported EXIF/PNG fields (`Title`, `Description`, `Artist`, `Copyright`, `0–5` star `Rating`, EXIF `YYYY:MM:DD HH:MM:SS` `Captured` timestamp, and decimal `GPS` coordinates with one-click coordinate clear) alongside desktop `user.xdg.tags` on local files, with inline validation, draft-staged apply semantics, live Inspector summary updates, and bilingual `en-US`/`zh-CN` UI copy.
  - Added borderless **Fullscreen** toggle (`F11`, exiting cleanly via `F11` or `Esc`) and a built-in **Keyboard Shortcuts** reference page (`F1`, reusing shared `gds::ui::help` components).

### Changed

- **Watchers & UI runtime**:
  - Consolidated filesystem watching across **GDS Files**, **GDS Images**, recycle-bin monitoring, and the Calendar demo onto a single process-wide shared `notify` watcher hub to cut duplicate OS watcher usage.
  - Upgraded `zgui` (`c774dd9e` → `908c79fc`, syncing upstream `6fabe3ba` including COLR v1 colour glyphs, scroll anchoring, selectable text, overlay scrollbars, and style-sharing improvements alongside parallel/lazy wgpu pipeline compilation, hybrid-GPU preference, and native Wayland drag-and-drop).

### Fixed

- **GDS Files & UI runtime**:
  - Fixed a `zgui` text brush slot race when newly mounted elements adopted a shared cascade result in the same restyle batch that re-coloured the slot's existing owners (preventing wrong text colours and breadcrumb navigation brush-slot assertion failures).
  - Fixed English singular/plural grammar across file counts, operation summaries, Trash actions, and task labels (e.g., `"Delete permanently (1 item)"`, `"Copied 1 item"`, `"1 task"` instead of `"1 items"` / `"1 tasks"`).
- **GDS Images & image engine**:
  - Refused destructive EXIF metadata edits when existing EXIF payloads are malformed, truncated past the 512-entry IFD limit, or exceed the 4 MiB parse budget, while passing raw EXIF TIFF payloads through verbatim on lossless rewrites without metadata edits.
  - Preserved non-coordinate GPS IFD subtags (`GPSAltitude`, `GPSDateStamp`, `GPSTimeStamp`, `GPSImgDirection`, etc.) when editing or clearing latitude/longitude, while keeping `Clear Metadata` (`StripPrivacy`) full GPS wiping intact.
  - Preserved embedded XMP blocks across JPEG, PNG, and WebP during lossless saves when no editable metadata fields were modified.
  - Fixed CLI `--output <PATH>` routing so pressing `Ctrl+S` on a local input file writes to `--output` instead of silently overwriting the input file.
  - Fixed animated image playback inspector getting stuck on `"Decoding image..."` when animation decoding falls back to a single frame, exceeds memory budgets, or opens an unsupported multi-frame format; fixed oversized SVG `decode_preview` direct rasterization and removed the redundant raster preview retry.
  - Distinguished window-close unsaved-changes confirmation copy (*"Discard unsaved changes and close?"*) from image-switching confirmation copy (*"Discard unsaved changes and switch image?"*).

## [0.0.8] - 2026-12-13

### Added

- **GDS Files — JavaScript plugins (`plugins/`) & drop-in `scripts/`**:
  - Added an embedded **QuickJS-NG** (ES2023+ ES modules) context-menu plugin runtime under `$XDG_CONFIG_HOME/gds/app/files/plugins/` (with `$XDG_CONFIG_DIRS` fallback and user shadowing), supporting single-file and directory modules, sync/async `when(ctx, probe)` predicates, `resolve` patches, dynamic `providers` submenus, and live hot-reload (automatically hidden in file-picker mode).
  - Exposed native host APIs (`api.ui.{notify,confirm,prompt,terminal}`, `api.task.{exec,spawnDetached,setProgress,onAbort}`, `api.files`, `api.fs`, `api.clipboard`, `api.log`) backed by a native plugin input/password prompt dialog, isolated per-run runtimes, and cancellable footer tasks.
  - Added `gds-files --print-plugin-types` to export the bundled `gds-files.d.ts` TypeScript declaration file for editor IntelliSense.
  - Added a zero-config drop-in `$XDG_CONFIG_HOME/gds/app/files/scripts/` directory with nested submenu discovery, world-writable rejection, live hot-reload, and process-group supervised execution.
- **GDS Images**:
  - Added a **Viewer** preference (`confirm_discard_clipboard_on_exit`, off by default) to control whether exiting an edited clipboard image prompts for discard confirmation, allowing quick screenshot and clipboard previews to close smoothly without interruption.
- **Nix / NixOS & Home Manager**:
  - Added one-click curated external thumbnailer bundles for GDS Files via `programs.gds-files.thumbnailers.preset` (`"recommended"` default covering video/audio covers, HEIF/HEIC, AVIF, JPEG XL, Office docs, EPUB/MOBI, fonts, and PDF/DjVu/comics; `"full"` adding Windows `.exe`/`.dll`/`.msi` icons via `icoextract`; `"minimal"`; and `"none"`), `thumbnailers.extraPackages`, and standalone `#gds-thumbnailers` / `#gds-thumbnailers-full` packages (also exported in NUR). Bundles link only `/share/thumbnailers` (plus `bin/bwrap` in standalone packages) so helper apps like `papers` and `gnome-font-viewer` never clutter application launchers or override MIME associations.

### Changed

- **Nix packaging & checks**:
  - Defaulted `doCheck = false` on release package derivations (`gds-files`, `gds-images`, `xdg-desktop-portal-gds`) so end-user installs skip compiling Rust dev-dependencies and running unit tests locally, while `flake.nix` `checks` executes `files`, `images`, and `portal` with `.override { doCheck = true; }` alongside `thumbnailers`.
- **Shared UI & styling**:
  - Extracted component stylesheets across shared UI, Files, and Images into compile-time checked `.css` files (`zgui::include_css!`), updated `zgui` for scrollport scrollbar-gutter clipping and `--zgui-scrollbar-width`, and removed legacy unused `ConfigEditor` derive and `DirectoryPicker` UI helpers.
  - Clamped Files transfer buffer preferences within `4 KiB – 1 MiB` bounds and consolidated shared image container and SVG helpers.

### Fixed

- **GDS Files**:
  - Retained `PointMenu` anchor coordinates during exit animations so closing context menus no longer jumps toward the top-left corner while fading out.
  - Updated `zgui` so `PaintCache` requires whole-pixel offsets for text and nearest-sampled coverage sprites, preventing Grid tile label glyph distortion after startup and odd-width resizes.
- **GDS Images**:
  - Aligned newly placed Text annotations vertically with the click position and updated `zgui` so IME caret coordinates remain accurate across blink-off phases.
  - Fixed FreeBSD `kqueue` directory watching (`I30`) to treat directory `Modify(Data|Any)` events as rescans and watch the currently open image file so in-place overwrites trigger the external-modification reload banner.
- **FreeBSD portability**:
  - Enabled `rquickjs-sys`'s `bindgen` feature on `target_os = "freebsd"` so `gds-files` (including JS plugins) compiles cleanly on FreeBSD without affecting Linux/Nix builds.

## [0.0.7] - 2026-12-04

### Added

- **GDS Files & shared suite**:
  - Built-in thumbnail rendering now supports compressed `.svgz` files through the shared bounded SVG renderer.
  - Added a unified `Spinner` loading indicator across Files loading states, properties windows, sidebar volumes, network connections, and Images dialogs, respecting reduced-motion preferences.
- **GDS Images**:
  - Promoted **GDS Images** (`gds-images`) to an official release package across Nix flake `packages`, NUR, Arch/AUR split packages, Debian 13, Ubuntu 24.04/26.04, Fedora 43/44, GitHub Releases, and `install.sh`, complete with AppStream metainfo (`io.github.GanDesktop.GdsImages.metainfo.xml`).
  - Added desktop MIME registration (`assets/images/mime-types.toml`), NixOS and Home Manager default image viewer configuration (`programs.gds-images.defaultImageViewer`), and local `file://` URI launch support.
  - Added live directory watching for the sibling filmstrip with external-modification (one-click reload) and external-deletion banners.
  - Added an interactive **Resize Image** dialog (pixel dimensions or scale percentage with aspect-ratio lock), crop aspect-ratio presets (`Free`, `Original`, `1:1`, `16:9`, `4:3`, `3:2`) with direct crop bounds input, and **Copy Region** to copy a selected crop directly to the clipboard without altering the image.
  - Expanded canvas annotation tools with **Highlighter** (`K`), **Spotlight** (`S`, rectangular or oval cutout with configurable dimming), shape fill modes (`Outline`, `Tint`, `Solid`), rectangle corner radius, solid/dashed/dotted stroke styles, text backdrop styles (`None`, `Pill`, `Outline`), and auto-numbering controls.
  - Added an **Eyedropper** tool (`E`) with a live pixel loupe that picks the active annotation color and copies its `#RRGGBB` hex value to the clipboard.
  - Added an interactive **Export Image** (`Ctrl+Shift+S`) dialog supporting PNG, JPEG, WebP, BMP, TIFF, and QOI output, quality and resize controls, optional EXIF stripping, and debounced estimated file-size previews.
  - Added pure-Rust decoding, header inspection, thumbnailing, and desktop MIME registration for **AVIF**, **HEIF/HEIC**, and **JPEG XL (JXL)** with ICC color management, container orientation handling, and premultiplied-alpha normalization.
  - Added multi-frame animated image playback for **GIF**, **Animated WebP**, and **APNG** with a dedicated Inspector **Playback & Frames** panel (`Space` Play/Pause, `,` / `.` frame stepping, live frame counter, timeline scrubber, `0.25×–2×` playback speed controls, and a clickable per-frame thumbnail grid), active-frame copy/export, and automatic editing/annotation/eyedropper gating on animated documents.

### Changed

- **GDS Files & shared suite**:
  - Closing a tab with an active SFTP or SMB transfer now detaches the task into the footer task popover (keeping progress visible and cancellable) and blocks disconnecting the underlying server until the transfer finishes or is cancelled.
  - Unified shared application bootstrap, settings persistence (`SettingsStore`), desktop URI and `mountinfo` parsing, `oo7` Secret Service keyring access, and shared Fluent settings catalogs across the suite; decoupled `image-engine` from `desktop` dependencies and decomposed oversized workspace, UI, and service modules without altering external behavior.
  - Updated `scripts/install.sh` to support installing, upgrading, and uninstalling `files`, `images`, and `portal` via `--enable <components>` (or `all`); fresh installs now start with all components unchecked by default, while re-running without `--enable` upgrades already-installed components in place.
- **GDS Images**:
  - **Clear Metadata** now stages privacy stripping into the dirty-tracked draft state and applies on Save / Save As instead of mutating files on disk immediately.
  - Updated application icons and unified spatial transforms onto a canonical D4 transform model.

### Fixed

- **GDS Files & shared services**:
  - Hardened SMB authentication, session pooling, rotation, and timeout handling, and scoped SSH timeouts cleanly.
  - Fixed Files device-observer spin loops, Trash live local-path resolution, concurrent Places save serialization, modal generation guards, `EINTR` file-copy retries, thumbnail invalidation after transfers, and unified IME composition handling.
  - Hardened core desktop and file-service boundaries: `mime.cache` recursion depth limits, D-Bus URI validation and rollback, symlink-safe `user.xdg.tags` writes, executable checks (`X_OK`) and task-scope binding for external thumbnailers, EXIF field normalization, and `InhibitGuard` lifecycle cleanup.
  - Fixed shared UI lifecycle and interaction issues, including `TerminalView` re-entrant borrows, `DirectoryPicker` reference cycles, non-polling modifier keytips, per-key `ThemedIcon` invalidation, `LogViewer` selection behavior, tooltip transient cleanup, and destructive button focus rings.
- **GDS Images**:
  - Fixed startup notification queueing, unreadable baseline state handling, zero-pixel clipboard probes, popover transient registration, and XDG portal `WindowIdentifier` forwarding.

## [0.0.6] - 2026-11-30

### Changed

- GDS Files and the shared GDS interface moved from GPUI and gpui-kit to zgui. The file picker opened by GDS Portal uses the same new interface. The Portal service remains a separate, UI-independent executable.
- Video previews now use installed FreeDesktop `.thumbnailer` providers such as `ffmpegthumbnailer`. In 0.0.5, Files called `ffmpeg` directly. Providers are enabled by default, also support formats such as PDF, and run in a Bubblewrap sandbox by default on Linux. Common images and embedded audio covers still use built-in decoders.
- The Recent view now reads desktop history from `recently-used.xbel`. Files uses the desktop MIME database for localized type descriptions and icon hints, and refreshing a folder reloads its rules for open Files windows.
- Properties brings tag and permission editing into one window and adds editable file comments. Copy and move conflicts offer Skip, Replace, and Keep both, with recursive merging for folders.
- Files now groups process-wide services under the application and releases window-owned resources when their window closes. Startup logs show the resource hierarchy.

### Added

- A Quick access sidebar group lets you pin folders separately from open tabs and volumes. Enable it in **Settings → File browsing** or reveal it in the current window with `Alt+Q`. On first use, Files pins existing Desktop, Downloads, Pictures, and Videos directories from the user's XDG configuration.
- Files can exchange files with other Wayland applications through drag and drop, including clipboard and drag transfers through the XDG FileTransfer portal for sandboxed applications.
- Files can unlock LUKS volumes and optionally remember passphrases in the desktop keyring. SFTP and SMB connections can also save credentials through the desktop Secret Service.
- Files can use an installed FreeDesktop icon theme. The desktop Settings portal's high-contrast preference now applies across themes.

### Fixed

- When another file manager already owns `org.freedesktop.FileManager1`, Files logs a warning and continues startup without displaying an error to the user.
- Fixed an intermittent permission error when Files reopened its saved locations and view settings while another connection was closing the state database.

## [0.0.5] - 2026-11-17

### Changed

- **GDS Files cold-start performance**: Significantly reduced startup overhead with targeted Wayland Vulkan initialization and cached Fontconfig font matching.

### Fixed

- Fixed fatal panics in GDS Files caused by re-entrant UI entity borrows, including table selection and navigation callbacks.

## [0.0.4] - 2026-11-15

### Fixed

- **Noctalia v5 Out-of-the-Box Theme Synchronization**:
  - Automatically stage `$XDG_CACHE_HOME/gds/theme/noctalia-template.json`, provision the managed `${NOCTALIA_CONFIG_HOME:-$XDG_CONFIG_HOME}/noctalia/gds.toml` drop-in (preserving user edits and symlinks), and trigger `"config-reload"` / `"templates-apply"` over Noctalia's live IPC socket so System theme following is available and synchronized on first launch without manual registration.
  - Excluded `noctalia-dmenu-*.sock` helper sockets during fallback Noctalia IPC socket discovery when `WAYLAND_DISPLAY` is unset.

## [0.0.3] - 2026-11-15

### Added

- **File Tags & Audio Previews**:
  - File tagging via `user.xdg.tags` extended attributes and hierarchical `tags:/` catalog browsing backed by KDE Baloo/KIO (`Settings → Extensions → Tags`).
  - Audio tag metadata and embedded cover art previews in the details panel alongside image and video thumbnails.
- **Browsing & Interaction**:
  - Type-to-search directory filtering with keyboard result navigation.
  - Compact multi-item drag preview cards and middle-click tab closing.
  - Dedicated **Performance** settings page (behind a confirmation gate) for progressive directory loading, metadata probing, preview caching, and transfer tuning.
- **Themes**:
  - Noctalia v5 system theme, light/dark mode, and 22-color terminal palette synchronization via the bundled `share/gds-files/noctalia/gds.json` template, alongside live IPC socket detection for Noctalia and DankMaterialShell in standalone Wayland sessions.
  - Custom user theme `[metadata]` support with localized `i18n` display names in `$XDG_CONFIG_HOME/gds/themes/`.
- **Installation & Packaging**:
  - Interactive multi-distro installer (`https://gds.gandesktop.dev/install.sh`) backed by Cloudflare R2 (`pkgs.gandesktop.dev`) with `MANIFEST`/`SHA256SUMS` verification, `--with-portal`, selective `--uninstall` (`--portal-only`, `--purge`), and legacy package migration.
  - Home Manager modules (`homeManagerModules.{default,gds-files,gds-portal}`) and automated release publishing across Arch, Debian 13, Ubuntu 24.04/26.04, Fedora 43/44, and NUR/AUR.

### Changed

- **Cold-Start & Directory Performance**:
  - Replaced the external Python/GTK GNOME theme helper with a pure in-process Rust reader (XDG Settings Portal, Adwaita baselines, and GTK 3/4 CSS) and deferred non-critical startup services.
  - Added streaming directory snapshots, progressive metadata enrichment, `O(1)` range selection, and cached sort projections for large folders.
- **UX & Packaging**:
  - Shared SQLite location and view-state storage across multiple Files windows, auto-closed exited embedded terminal tabs, skipped Recent-history writes when restoring pinned tabs on launch, removed the inline play button overlay from video grid tiles, and consolidated hidden-file toggling to view-level `Ctrl+H`.
  - Coordinated background task supervision and graceful service draining before application exit.
  - Trimmed native package runtime dependencies and scoped `services.gds-portal` strictly to `FileChooser` routing.

### Removed

- Legacy `qt5ct` and `qt6ct` theme sources, superseded by unified desktop system providers (`Noctalia`, `DankMaterialShell`, `KDE Plasma`, and `GNOME`) and shared TOML user themes.

### Fixed

- Preserved configured window and sidebar surface opacity when external system themes are unavailable or fail validation.
- Restored external modal parent-window associations across picker and dialog teardown, and aligned multiline tooltip hint spacing.
- Validated undo target identities before mutation, hardened MP4 header seeking, preserved modification times (`mtime`) during file transfers, and rebound directory watchers when watched paths are replaced.

## [0.0.2] - 2026-11-07

### Added

- Recursive Unix permission editing and context-sensitive action menus in GDS Files.
- Custom user TOML theme loading from `$XDG_CONFIG_HOME/gds/themes/` with live hot-reload.
- Isolated headless Wayland end-to-end workflow test runner (`just test-files`).

### Fixed

- Scaled thumbnails using decoder target dimensions and added retry handling for resource-limited preview tasks.

## [0.0.1] - 2026-11-04

### Added

- Initial preview release of **GDS Files** and **GDS Portal** (`xdg-desktop-portal-gds`) for Linux + Wayland:
  - Multi-tab local file browser with virtualized table/grid views, breadcrumbs, undo history, FreeDesktop Trash 1.0, UDisks2 volume management, and native SFTP/SMB client support.
  - Native CLI file picker and `org.freedesktop.impl.portal.FileChooser` D-Bus portal backend with Wayland/X11 parent-window modality.
  - Embedded local PTY terminal dock with live theme palette synchronization.
  - Shared visual language supporting System (DMS, KDE Plasma, GNOME) and 6 built-in light/dark palettes, configurable surface opacity, rounded corners, interface motion controls, and English / Simplified Chinese localization.
  - Native packaging for Nix / NixOS, Fedora RPM, Debian / Ubuntu DEB, and Arch Linux.

[0.0.9]: https://github.com/GanDesktop/gds/compare/v0.0.8...v0.0.9
[0.0.8]: https://github.com/GanDesktop/gds/compare/v0.0.7...v0.0.8
[0.0.7]: https://github.com/GanDesktop/gds/compare/v0.0.6...v0.0.7
[0.0.6]: https://github.com/GanDesktop/gds/compare/v0.0.5...v0.0.6
[0.0.5]: https://github.com/GanDesktop/gds/compare/v0.0.4...v0.0.5
[0.0.4]: https://github.com/GanDesktop/gds/compare/v0.0.3...v0.0.4
[0.0.3]: https://github.com/GanDesktop/gds/compare/v0.0.2...v0.0.3
[0.0.2]: https://github.com/GanDesktop/gds/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/GanDesktop/gds/releases/tag/v0.0.1
