English | [简体中文](docs/i18n/zh-CN/README.md)

> Early development: features and UI continue to evolve. Only **Linux + Wayland** is supported.
> For installation, data paths, and `--enable-logs` debugging, see [Installation, Data & Debug](../../docs/install.md).

# <img src="../../assets/files/icon-desktop.svg" alt="GDS Files icon" width="32" height="32" align="middle"> GDS Files

Native file manager and desktop file picker built with `zgui`.

![GDS Files overview](docs/assets/overview.png)

## Features

| Area | Current capabilities |
| --- | --- |
| **Browsing & views** | List and grid views (`Ctrl+G`), per-folder saved view/sort/column settings, instant current-folder filtering (`Ctrl+F`), live directory watching that preserves selection and scroll position. |
| **Navigation & tabs** | Vertical tab list, pinned tabs persisted across launches, per-tab back/forward history (`Alt+Left` / `Alt+Right`), editable breadcrumb/address bar (`Ctrl+L`), quick access, favorites, and recent locations. |
| **File operations** | Copy, cut, paste, undo/redo, rename (`F2`), new folder (`Ctrl+Shift+N`), copy paths (`Ctrl+Shift+C`), non-destructive paste conflict prompts (never silently overwrites), FreeDesktop Trash 1.0 + permanent delete confirmation (`Shift+Delete`). |
| **Preview & inspection** | Toggleable details pane (`Ctrl+P`) with image (including SVG/SVGZ), video, audio (tags & cover art), and text header previews plus standard `~/.cache/thumbnails/` caching. |
| **Keyboard navigation** | Full keyboard traversal across sidebar, tabs, content view, menus, and dialogs, with shortcut hints and `Alt` mnemonics. |
| **Built-in terminal** | Window-owned bottom terminal dock (`Ctrl+\``) tracking the active directory, with configurable shell and font. |
| **Plugins & scripts** | Embedded QuickJS-NG ES-module context-menu plugins (`plugins/`) with async probes, dynamic submenus, and native workspace/UI APIs, plus zero-config drop-in `scripts/` with live hot-reload. |
| **Volumes & network** | Removable volumes via UDisks2 (mount/unmount/unlock), native SFTP (`sftp://`) and SMB (`smb://`) browsing and file copy, optional `user.xdg.tags` / Baloo tags. |
| **Desktop integration** | `org.freedesktop.FileManager1` ("Show in Folder"), Wayland drag-and-drop and multi-MIME clipboard, native CLI picker (`--pick-file` / `--pick-directory`), and system file dialogs via **GDS Portal**. |

## Workflows in Action

### Browsing, views, filtering, and preview

![Browse folders, switch views, and filter files](docs/assets/file-browsing.gif)

### Keyboard workflow

![Open tabs, select files, and preview images using the keyboard](docs/assets/keyboard-navigation.gif)

### Copy path

![Copy path in the context menu](docs/assets/copy-path.png)

[Watch copy path pasted into the address bar](docs/assets/copy-path.gif).

### Built-in terminal

![Fastfetch running in the built-in terminal](docs/assets/terminal.png)

### Native file picker (with GDS Portal or CLI)

![The native image picker with multiple files selected](docs/assets/file-picker.png)

```sh
gds-files --pick-file --multiple --filter 'Images:*.png,*.jpg,*.webp'
gds-files --pick-directory "$HOME/Documents"
```

Confirming writes JSON to stdout and exits; canceling outputs no selection. See [File Picker Reference](../../docs/apps/files/picker.md).

## Appearance & Themes

| Setting | Behavior |
| --- | --- |
| **System theme sync** | Follows **Noctalia** (colors, terminal palette, light/dark, wallpaper palette), **DankMaterialShell** (colors, light/dark, wallpaper palette), **KDE Plasma** (color scheme), and **GNOME** (light/dark & GTK appearance). |
| **Built-in & custom themes** | Switch between system theme, built-in presets, or custom TOML palettes in **Settings** (`Ctrl+,`). |
| **Surface opacity** | Adjust main area and sidebar translucency independently. |
| **Layout & typography** | Toggle rounded corners, choose font family and text size, and enable/disable sidebar and details-pane animations. |

![GDS Files follows the colors of 16 classic wallpapers in light mode](docs/assets/theme-sync.gif)

![Appearance settings: theme, corners, animations, opacity, and fonts](docs/assets/appearance-settings.png)

| Opaque | Translucent |
| --- | --- |
| ![Main area and sidebar at 100% opacity](docs/assets/opacity-opaque.png) | ![Main area at 65% and sidebar at 35% opacity](docs/assets/opacity-translucent.png) |

| Rounded corners off | Rounded corners on |
| --- | --- |
| ![Square window corner](docs/assets/corners-square.png) | ![Rounded window corner](docs/assets/corners-rounded.png) |

| Font size (`14 px` vs `20 px`) | Interface animations |
| --- | --- |
| ![The same interface at two text sizes](docs/assets/font-size.gif) | ![Expanding and collapsing the sidebar and details panel](docs/assets/interface-animations.gif) |

## FreeDesktop / XDG Compliance

| Specification | Status | Notes |
| --- | --- | --- |
| **XDG Base Directory & User Dirs (`user-dirs.dirs`)** | Supported | Standard XDG config/state/cache paths; live-synced `user-dirs.dirs` Quick Access and `XDG_TEMPLATES_DIR`. |
| **Shared MIME-Info (`mime.cache` v1.2)** | Supported | Binary `mime.cache` + plain-text fallback, XML namespace refinement, `application/x-zerosize`, and `<glob-deleteall/>`. |
| **FreeDesktop Trash 1.0** | Supported | Home and per-volume `.Trash-$uid` / `.Trash/$uid`, `directorysizes`, and live trash watching. |
| **Thumbnail Managing Standard** | Supported | Standard `~/.cache/thumbnails/` (`x-large` + `large`/`normal` fallback), external `.thumbnailer` providers, read-only `.sh_thumbnails/`, cascade invalidation. |
| **Icon Theme 0.13 & Icon Naming** | Supported | Pure-Rust system icon theme lookup (`index.theme`, `Inherits=`, `*-symbolic.svg`) alongside built-in Lucide default. |
| **Desktop Entry 1.5 & `org.freedesktop.Application`** | Supported | `.desktop` launcher parsing & trust gate (`Type=Application`/`Link`), `DBusActivatable=true` (`Activate`, `Open`, `new-window`). |
| **`org.freedesktop.FileManager1`** | Supported | `ShowFolders`, `ShowItems`, and standalone `ShowItemProperties` window. |
| **XDG Desktop Portals (`FileChooser`, `OpenURI`, `Inhibit`, `FileTransfer`)** | Partial | **GDS Portal** provides `FileChooser`; bidirectional `FileTransfer` works for sandboxed clipboard/DnD. Wayland DnD `ASK` prompt and live parent-window handle export await upstream `zgui`. |
| **Desktop Bookmark 1.0 (`recently-used.xbel`)** | Supported | Preserves foreign XML nodes and `<bookmark:private/>` with cross-process `flock`. |
| **Secret Service 0.2 (`org.freedesktop.secrets`)** | Supported | Stores and unlocks SFTP, SMB, and LUKS credentials across GNOME Keyring, KWallet, and KeePassXC. |
| **UDisks2 (`Filesystem` / `Encrypted`)** | Supported | Removable drive discovery, mount/unmount, LUKS unlock/lock, and `HintIconName`. |
| **Common Extended Attributes (`user.xdg.*`, `user.mime_type`)** | Supported | Reads `user.mime_type`, `user.xdg.tags`, `comment`, `origin.url`, `referrer.url`, `origin.email.*`, and `user.charset`. |
| **DE-specific dialects (`.directory`, GTK/KDE shared bookmarks, `x-gvfs-*`)** | Not implemented | Kept out of core; `.hidden` lists and GNOME/KDE clipboard cut/copy MIME types are supported for interoperability. |

See the full [FreeDesktop / XDG Compliance Review](../../docs/apps/files/freedesktop-compliance.md) for item-by-item details.

## Current Scope & Limitations

| Area | Current status |
| --- | --- |
| **Archives** | `.zip`, `.7z`, `.tar`, and `.tar.gz` open in external archive managers; inline archive browsing and extraction are not built in yet. |
| **Search & batch rename** | `Ctrl+F` filters the current folder only; recursive directory search and multi-file batch rename are not built in yet (`F2` renames one item at a time). |
| **Remote SFTP / SMB** | Browsing and copying work; remote cut/move, drag-and-drop transfers, SMB server-root share listing, and `~/.ssh/config` `ProxyJump` are not implemented yet. |
| **Removable volumes** | Requires UDisks2 and a polkit agent running in the session. |

## Related Documentation

- [Installation, Data & Debug](../../docs/install.md) — Nix, `install.sh`, XDG paths, `--enable-logs`, and source builds
- [Files Technical Overview](../../docs/apps/files/README.md) — URI model, inspection pipeline, clipboard/D&D, and subsystem docs
- [JavaScript Plugins & Scripts](../../docs/apps/files/plugins-js.md) — QuickJS-NG `plugins/` API, TypeScript declarations (`--print-plugin-types`), and drop-in `scripts/`
- [Capture Guide](docs/assets/capture.md) — reproducing screenshots and GIFs
- [License (Apache-2.0)](../../LICENSE)
