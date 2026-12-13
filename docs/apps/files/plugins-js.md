# JavaScript Plugins (`plugins/`) & Scripts (`scripts/`)

> [简体中文](i18n/zh-CN/plugins-js.md)

GDS Files embeds **QuickJS-NG** (ES2023+ ES modules) for dynamic, stateful, interactive context-menu plugins, plus a zero-config drop-in `scripts/` directory for quick shell/Python scripts.

JavaScript plugins unlock capabilities that static configuration cannot express:

- **Programmatic `when(ctx, probe)` predicates** (sync or async) — inspect parent directories, config files, filenames, MIME inheritance (`probe.mime.isSubclass`), or available tools before showing an item.
- **Dynamic menu `providers`** — generate submenus and items on the fly (e.g., `package.json` scripts, `justfile` recipes, Git actions) with closures carried straight into `run(ctx, api)`.
- **Native UI & workspace APIs** — notifications, confirm dialogs, text/password prompts, embedded terminal commands, cancellable background task progress + subprocess execution, filesystem helpers, file tags, clipboard, tab navigation, selection reveal, and FreeDesktop Trash.
- **Instant hot-reload** — save any `.js` / `.mjs` file and Files reloads it automatically without restarting. Plugins are hidden inside file-picker dialogs.

## Plugin Paths & Module Layout

Files scans XDG configuration directories in descending priority:

| Priority | Directory |
| --- | --- |
| User (highest) | `$XDG_CONFIG_HOME/gds/app/files/plugins/` (default `~/.config/gds/app/files/plugins/`) |
| System | `<dir>/gds/app/files/plugins/` for each entry in `$XDG_CONFIG_DIRS` (default `/etc/xdg`) |

Two layouts are supported:

1. **Single-file plugin**: `<plugins>/<name>.js` or `<plugins>/<name>.mjs`.
2. **Directory plugin**: `<plugins>/<name>/index.js` or `<plugins>/<name>/index.mjs` (may import sibling helper modules using relative `./` or `../` paths confined strictly inside `<plugins>/<name>/`).

A user plugin with the same stem/directory name shadows a system plugin.

## TypeScript IntelliSense (`gds-files.d.ts`)

Export the bundled declaration file directly from the binary:

```bash
mkdir -p ~/.config/gds/app/files/plugins
gds-files --print-plugin-types > ~/.config/gds/app/files/plugins/gds-files.d.ts
```

Then enable editor checking at the top of any plugin:

```js
// @ts-check
/// <reference path="./gds-files.d.ts" />
```

## Quick Example

Create `~/.config/gds/app/files/plugins/dev-tools.js`:

```js
// @ts-check
/// <reference path="./gds-files.d.ts" />

/** @type {import("./gds-files").Plugin} */
export default {
  apiVersion: 1,
  id: "dev-tools",
  name: { default: "Dev Tools", "zh-CN": "开发工具" },

  actions: [
    {
      id: "sha256",
      label: { default: "Copy SHA-256", "zh-CN": "复制 SHA-256" },
      icon: "hash",
      placement: "top_level",
      // Declarative `when` runs in Rust with zero JS invocation overhead
      when: { kinds: ["file"], selection: "single" },
      async run(ctx, api) {
        const file = ctx.items[0];
        if (!file?.path) return;
        api.task.setDetail(file.name);
        const res = await api.task.exec(["sha256sum", file.path]);
        if (!res.ok) throw new Error(res.stderr || `sha256sum failed (${res.code})`);
        const hash = res.stdout.trim().split(/\s+/)[0];
        await api.clipboard.writeText(hash);
        api.ui.notify(
          { default: `Copied SHA-256: ${hash.slice(0, 12)}…`, "zh-CN": `已复制 SHA-256：${hash.slice(0, 12)}…` },
          { level: "success" },
        );
      },
    },
    {
      id: "new-dated-note",
      label: (ctx) => ({
        default: `New Note in ${apiBasename(ctx.currentDir)}`,
        "zh-CN": `在 ${apiBasename(ctx.currentDir)} 中新建笔记`,
      }),
      icon: "file-plus",
      placement: "top_level",
      // Async function `when(ctx, probe)` decides visibility dynamically
      async when(ctx, probe) {
        return ctx.surface === "background" && ctx.currentDir !== null && await probe.fs.exists(ctx.currentDir);
      },
      async run(ctx, api) {
        if (!ctx.currentDir) return;
        const name = await api.ui.prompt({
          title: { default: "New Note", "zh-CN": "新建笔记" },
          placeholder: "todo.md",
          defaultValue: `${new Date().toISOString().slice(0, 10)}.md`,
        });
        if (!name) return;
        const target = api.path.join(ctx.currentDir, name);
        await api.fs.writeText(target, `# ${name}\n`);
        await api.files.select([target]);
      },
    },
  ],

  providers: [
    {
      id: "npm-scripts",
      placement: "top_level",
      when: (ctx) => ctx.currentDir !== null,
      async resolve(ctx, probe) {
        if (!ctx.currentDir) return null;
        const pkgPath = await probe.fs.findUp(ctx.currentDir, "package.json", { maxDepth: 4 });
        if (!pkgPath) return null;
        const raw = await probe.fs.readText(pkgPath);
        if (!raw) return null;
        const scripts = JSON.parse(raw)?.scripts;
        if (!scripts || typeof scripts !== "object") return null;
        const projectDir = probe.path.dirname(pkgPath);
        const entries = Object.keys(scripts);
        if (entries.length === 0) return null;

        return [
          {
            type: "submenu",
            id: "npm-scripts",
            label: "NPM Scripts",
            icon: "play",
            items: entries.map((script) => ({
              id: `npm-${script}`,
              label: script,
              tooltip: String(scripts[script]),
              async run(_runCtx, api) {
                await api.ui.terminal(["npm", "run", script], {
                  title: `npm run ${script}`,
                  cwd: projectDir,
                  closeOnExit: "on_success",
                });
              },
            })),
          },
        ];
      },
    },
  ],
};

function apiBasename(p) {
  if (!p) return "";
  return p.split("/").filter(Boolean).pop() ?? p;
}
```

## Plugin Schema (`apiVersion: 1`)

Every plugin must `export default { apiVersion: 1, ... }`:

- `id?: string` — Unique plugin identifier (defaults to the filename stem or directory name).
- `name?: LocalizedText` — Plain string or `{ default: "...", "zh-CN": "..." }`.
- `menus?: MenuDecl[]` — Named submenus (`id`, `label`, `icon?`, `parent?`, `placement?`, `order?`).
- `actions?: ActionDecl[]` — Static or dynamic menu items:
  - `label`, `tooltip`, `icon`, `disabled` accept either static values or `(ctx) => value` functions.
  - `when` accepts either a **function** `(ctx, probe) => boolean | Promise<boolean>` or a declarative **`WhenPredicate`** object (`surface`, `selection`, `schemes`, `kinds`, `mimeTypes`, `extensions`, `basenames`, `caseSensitive`, `folders`, `capabilities`, `tryExec`). Pure declarative actions are matched in Rust with zero JS calls.
  - `resolve?(ctx, probe)` — Optional async hook returning `false`/`null` to hide or a `{ label?, tooltip?, icon?, disabled?, destructive? }` patch.
  - `run(ctx, api)` — Async handler executed in an isolated runtime with a cancellable footer task entry.
- `providers?: MenuProviderDecl[]` — Dynamic submenu/item generators returning `DynamicMenuNode[]` (`item`, `submenu`, `separator`) or `null`.

## Context & Host API Summary

### `ctx` (`ActionContext`)

- `surface`: `"selection" | "background"`
- `currentDir`, `currentDirUri`, `currentDirScheme`, `homeDir`, `locale`
- `items`: `readonly TargetItem[]` with `path`, `uri`, `scheme`, `name`, `stem`, `ext`, `parentDir`, `kind`, `mime`, `size`, `modifiedMs`, `capabilities`

### `probe` (`ProbeApi`, available in `when` and `resolve`)

Read-only, non-blocking helpers safe to run while opening a context menu:

- `probe.fs`: `exists`, `stat`, `readText(path, { maxBytes })`, `readDir(path, { limit })`, `findUp(startDir, names, { maxDepth })`
- `probe.mime`: `isSubclass(mime, supertype)` (XDG shared-mime-info inheritance)
- `probe.env`: `which(program)`, `get(name)`
- `probe.path`: `join`, `dirname`, `basename`, `extname`, `stem`, `relative`, `isAbsolute`
- `probe.i18n`: `resolve(localizedText)`

### `api` (`ActionApi`, available in `run`)

Extends `ProbeApi` with full workspace & OS operations:

- `api.ui`: `notify(msg, { level, desktop })`, `confirm({ title, message, confirmLabel, cancelLabel, destructive })`, `prompt({ title, message, placeholder, defaultValue, password, confirmLabel })`, `terminal(argv, { title, cwd, env, closeOnExit })`
- `api.task`: `aborted`, `onAbort(cb)`, `setLabel(text)`, `setDetail(text | null)`, `setProgress(current, total, detail?)`, `exec(argv, { cwd, env, timeoutMs, streamDetail })`, `spawnDetached(argv, { cwd, env, externalTerminal })`
- `api.files`: `refresh()`, `navigate(location)`, `openTab(location, { activate })`, `select(paths, { revealHidden })`, `open(path, { chooseApp })`, `openUri(uri)`, `trash(paths)`, `tags.{ get, set, add, remove }`
- `api.fs`: all `ReadOnlyFsApi` methods plus `readBytes`, `writeText(path, text, { overwrite })`, `writeBytes(path, uint8Array, { overwrite })`, `mkdir(path, { recursive })` (non-destructive by default: `overwrite` defaults to `false`)
- `api.clipboard`: `readText()`, `writeText(text)`, `writeFiles(paths, "copy" | "cut")`
- `api.log`: `debug`, `info`, `warn`, `error` (routed to Files logs / `--enable-logs`)

## Dynamic Menu Timing & Debugging

Right-clicking never blocks the UI thread:

1. Drop-in `scripts/` and purely declarative JS actions match synchronously in Rust.
2. When a plugin needs JS probing (`when` function, `resolve`, or `providers`), Files runs probes concurrently off the UI thread with a **hybrid grace window** (default **16 ms**):
   - Fast probes finishing within the grace window open the menu once with all items present (zero visual jump).
   - Slower probes let the static menu appear after 16 ms and patch dynamic entries in place once resolved (up to the hard per-plugin timeout, default **300 ms**).
   - Closing the menu immediately cancels all in-flight probes via QuickJS interrupts.

You can tune runtime limits with environment variables when debugging plugins:

| Variable | Default | Purpose |
| --- | --- | --- |
| `GDS_FILES_PLUGIN_GRACE_MS` | `16` | Grace window before showing static menu (`0` shows static immediately and always patches) |
| `GDS_FILES_PLUGIN_RESOLVE_TIMEOUT_MS` | `300` | Per-plugin hard timeout for `when`/`resolve` probes |
| `GDS_FILES_PLUGIN_MEMORY_MIB` | `16` | Per-runtime QuickJS heap cap in MiB |

## Safety & Hygiene Guards

Plugins run with user-trusted local access while enforcing basic hygiene limits:

- World-writable plugin files or directories (`o+w`) are ignored with a warning.
- Individual JS modules are capped at 512 KiB; relative ESM imports cannot escape their plugin directory; single-file plugins cannot import external files.
- Each running action executes in an isolated QuickJS runtime with memory and stack limits; clicking Cancel in the Files footer aborts JS execution, terminates active `api.task.exec` subprocesses (`SIGTERM` -> `SIGKILL`), closes pending plugin prompts, and runs `api.task.onAbort` callbacks.

## Drop-in `scripts/` Directory

For quick shell, Python, or binary helpers that need no custom icons, MIME filtering, or UI prompts, place any executable file (`chmod +x`) under:

- User (highest priority): `$XDG_CONFIG_HOME/gds/app/files/scripts/` (default `~/.config/gds/app/files/scripts/`)
- System: `<dir>/gds/app/files/scripts/` for each entry in `$XDG_CONFIG_DIRS`

Behavior:

- Subdirectories (up to 4 levels deep, 128 scripts total) appear as nested submenus under **Scripts** on local file selections and local directory backgrounds (hidden on remote SFTP/SMB locations and inside file pickers).
- Hidden files (`.` prefix), backup files (`~` suffix), and non-executable files are skipped; world-writable scripts (`o+w`) are rejected with a warning.
- Changes reload live without restarting Files.
- Scripts run in an isolated background process group with progress & cancel support in the Files footer. Selected local paths (or the current directory on background click) are passed as positional arguments (`"$@"`), along with these environment variables:
  - `GDS_FILES_SURFACE` (`selection` or `background`)
  - `GDS_FILES_CURRENT_DIR`
  - `GDS_FILES_SELECTED_COUNT`
  - `GDS_FILES_SELECTED_PATHS` (newline-separated)
  - `GDS_FILES_SELECTED_URIS` (newline-separated)
