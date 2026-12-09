# Custom Context Menu Actions & Scripts

> [简体中文](i18n/zh-CN/context-menu-actions.md)

GDS Files lets you extend right-click menus with two zero-UI, hot-reloading mechanisms:

1. **TOML action manifests** (`actions/*.toml`): Declarative rules with MIME/extension/glob/capability filters, localized labels, submenus, icons, and multiple execution modes.
2. **Drop-in executable scripts** (`scripts/`): Executable scripts automatically appear under a **Scripts** submenu (nested folders become nested submenus).

Changes in either directory reload automatically without restarting Files. Custom actions are hidden inside file-picker dialogs.

## Configuration Paths & Precedence

Files scans XDG configuration directories in descending priority (same root as `settings.toml`):

| Priority | Actions (`*.toml`) | Drop-in Scripts |
| --- | --- | --- |
| User (highest) | `$XDG_CONFIG_HOME/gds/app/files/actions/` (`~/.config/gds/app/files/actions/`) | `$XDG_CONFIG_HOME/gds/app/files/scripts/` |
| System | `<dir>/gds/app/files/actions/` for each entry in `$XDG_CONFIG_DIRS` (default `/etc/xdg`) | `<dir>/gds/app/files/scripts/` |

- Within a directory, `*.toml` files load in lexicographical order (prefix with `10-`, `20-`, … when ordering matters).
- A user file with the same filename shadows a system file. An empty user `.toml` file disables a shadowed system file cleanly.
- World-writable `.toml` files and scripts (`o+w`) are ignored with a warning.

## Quick Example

Create `~/.config/gds/app/files/actions/10-dev.toml`:

```toml
version = 1

[[menus]]
id = "images"
label = { default = "Image Tools", "zh-CN" = "图像工具" }
icon = "image"
placement = "top_level"
order = 10

[[actions]]
id = "convert-webp"
label = { default = "Convert to WebP", "zh-CN" = "转换为 WebP" }
tooltip = { default = "Encode selected PNG/JPEG images to WebP", "zh-CN" = "将所选图片批量转为 WebP" }
icon = { theme = "image-x-generic", fallback = "image" }
submenu = "images"

[actions.when]
mime_types = ["image/png", "image/jpeg"]
selection = { min = 1 }
try_exec = ["cwebp"]

[actions.run]
argv = ["sh", "-c", "for f in \"$@\"; do cwebp -quiet \"$f\" -o \"${f%.*}.webp\"; done", "_", "%F"]
mode = "background"
notify = "always"
timeout_secs = 120

[[actions]]
id = "git-status"
label = { default = "Git Status (Terminal)", "zh-CN" = "Git 状态（内置终端）" }
icon = "terminal"
placement = "top_level"

[actions.when]
surface = "background"
try_exec = ["git"]

[actions.run]
argv = ["git", "status", "-sb"]
cwd = "current"
mode = "embedded_terminal"
close_on_exit = "never"
```

## TOML Schema Reference (`version = 1`)

### `[[menus]]`

| Field | Type | Default | Description |
| --- | --- | --- | --- |
| `id` | string | required | Unique submenu identifier |
| `label` | string or `{ default = "...", "zh-CN" = "..." }` | required | Display title |
| `icon` | icon spec | none | Optional icon (see [Icons](#icons)) |
| `parent` | string | none | Parent `[[menus]].id` for nested submenus (cycles are broken automatically) |
| `placement` | `"actions"` \| `"top_level"` | `"actions"` | Place under the **Actions** submenu or directly on the root context menu |
| `order` | integer | `0` | Sort weight (lower appears first; ties sort by label) |

Empty submenus are pruned automatically.

### `[[actions]]`

| Field | Type | Default | Description |
| --- | --- | --- | --- |
| `id` | string | required | Unique action identifier (earlier definition wins on conflict) |
| `label` | string or localized table | required | Menu item title |
| `tooltip` | string or localized table | none | Hover tooltip |
| `icon` | icon spec | none | Optional icon |
| `submenu` | string | none | Target `[[menus]].id` |
| `placement` | `"actions"` \| `"top_level"` | `"actions"` | Used when `submenu` is omitted |
| `order` | integer | `0` | Sort weight |
| `destructive` | bool | `false` | Renders the item with destructive styling |
| `when` | table | defaults | Visibility rules (evaluated purely in memory with zero disk I/O) |
| `run` | table | required | Command and execution settings |

### `[actions.when]`

All specified rules must match every selected item. Prefix a pattern with `!` to negate it.

| Field | Values | Default | Notes |
| --- | --- | --- | --- |
| `surface` | `"selection"` \| `"background"` \| `"both"` | `"selection"` | Right-click target surface |
| `selection` | `"single"` \| `"multiple"` \| `"any"` \| `"none"` \| integer \| `{ min, max }` \| `{ exact = [...] }` | `min = 1` on selection, `"any"` otherwise | Selected item count rule |
| `schemes` | list of schemes (e.g. `["file"]`, `["sftp", "smb"]`, `["*"]`) | `["file"]` | URI schemes; remote actions must opt in |
| `kinds` | `["file", "directory", "symlink", "any"]` | any | Filesystem entry kind |
| `mime_types` | MIME types (supports `shared-mime-info` inheritance, `all/all`, `all/allfiles`, `!negation`) | any | Example: `["image/*", "!image/svg+xml"]` |
| `extensions` | list of extensions (case-insensitive, leading `.` optional, `!negation`) | any | Example: `["png", "jpg"]` |
| `basenames` | glob patterns (`!negation`) | any | Matched against filename |
| `case_sensitive` | bool | `false` | Applies to `basenames` and `folders` globs |
| `folders` | glob patterns (`!negation`) | any | Matched against parent directory (or current directory on background) |
| `capabilities` | `readable`, `writable`, `executable`, `owner`, `local` (supports `!negation`) | any | Evaluated from cached entry metadata |
| `try_exec` | list of executable names or absolute paths | none | Action is hidden if any listed binary is unavailable at load time |

### `[actions.run]`

Commands run via direct `execve` (`argv` array — never implicit shell parsing). Use `["sh", "-c", "...", "_"]` explicitly when shell syntax is needed.

| Field | Values | Default | Notes |
| --- | --- | --- | --- |
| `argv` | non-empty string array | required | Program and arguments with placeholder expansion |
| `cwd` | `"parent"` \| `"current"` \| `"home"` \| `"/abs/path"` | `"parent"` | Working directory |
| `mode` | `"detached"` \| `"external_terminal"` \| `"embedded_terminal"` \| `"background"` | `"detached"` | Execution mode |
| `close_on_exit` | `"never"` \| `"on_success"` \| `"always"` | `"never"` | Tab lifetime for `embedded_terminal` |
| `notify` | `"always"` \| `"on_error"` \| `"never"` | `"always"` | Completion/error notice policy for `background` |
| `timeout_secs` | positive integer | none | Optional timeout for `background` |
| `max_spawns` | `1..=64` | `16` | Guardrail when multi-selecting with singular placeholders (`%f`, `%u`, …) |
| `env` | `{ KEY = "VALUE" }` | `{}` | Extra environment variables appended to the process |

#### Execution Modes

- `detached`: Launches the process detached from Files (ideal for GUI tools).
- `external_terminal`: Runs inside the system external terminal (`$GDS_TERMINAL` or `xdg-terminal-exec`).
- `embedded_terminal`: Opens a new tab in Files' bottom Terminal Dock running the command directly; output stays readable according to `close_on_exit`.
- `background`: Runs in an isolated process group shown in Files' footer Background Tasks popover with live output preview, optional timeout, and a Cancel button (`SIGTERM` → `SIGKILL` to the full process group).

## Icons

`icon` supports four forms:

- **Shorthand name**: `icon = "terminal"` — matches a bundled Lucide icon name first, otherwise falls back to the active FreeDesktop Icon Theme.
- **Shorthand absolute path**: `icon = "/home/user/.config/gds/icons/tool.svg"` — loads a local PNG/SVG/raster file (up to 2 MiB; `*-symbolic.svg` adapts to theme text color).
- **Explicit bundled icon**: `icon = { builtin = "sparkles" }`.
- **Explicit theme or file icon with fallback**:
  - `icon = { theme = "utilities-terminal", fallback = "terminal" }`
  - `icon = { path = "/abs/path/to/icon.png", fallback = "zap" }`

## Placeholders & Environment Variables

Placeholders expand losslessly as raw `OsString` bytes (safe for spaces, quotes, and non-UTF-8 filenames). Plural placeholders (`%F`, `%U`, `%B`, `%D`, `%W`, `%X`) must occupy their own `argv` element. Unknown `%?` tokens are rejected; use `%%` for a literal `%`.

| Token | Meaning |
| --- | --- |
| `%f` / `%F` | First / all selected local paths |
| `%u` / `%U` | First / all selected URIs (`file://`, `sftp://`, `smb://`) |
| `%b` / `%B` | First / all basenames |
| `%d` / `%D` | First / all parent directories |
| `%w` / `%W` | First / all filename stems (without final extension) |
| `%x` / `%X` | First / all filename extensions (without `.`) |
| `%C` | Current directory path |
| `%c` | Number of selected items |
| `%%` | Literal `%` |

When multiple items are selected and `argv` uses only singular placeholders (e.g. `%f`), Files spawns one command per selected item up to `max_spawns`.

Every action and script also receives:

- `GDS_FILES_SURFACE` (`"selection"` or `"background"`)
- `GDS_FILES_CURRENT_DIR` (when browsing a local folder)
- `GDS_FILES_SELECTED_COUNT`
- `GDS_FILES_SELECTED_PATHS` (newline-separated local paths)
- `GDS_FILES_SELECTED_URIS` (newline-separated URIs)

## Drop-in `scripts/` Directory

Any executable non-hidden file (`chmod +x`, not world-writable) placed in `$XDG_CONFIG_HOME/gds/app/files/scripts/` appears under **Scripts** for local selections and directory backgrounds:

- Subdirectories become nested submenus (up to depth 4, capped at 128 scripts).
- Scripts run in `background` mode with `cwd = "current"` and `notify = "always"`, receiving selected local paths (or the current directory on background clicks) as `"$@"` plus the `GDS_FILES_*` environment variables.
- If you need MIME filtering, custom icons, or `embedded_terminal` mode, define the action in `actions/*.toml` instead.
