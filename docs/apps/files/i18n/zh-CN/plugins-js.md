# JavaScript 插件（`plugins/`）与脚本（`scripts/`）

> [English](../../plugins-js.md)

GDS Files 内置了 **QuickJS-NG**（ES2023+ ES 模块），提供真正脚本化、动态、可交互的右键菜单插件能力；同时也支持零配置即放即用的 `scripts/` 可执行脚本目录。

JavaScript 插件可以完成静态配置无法表达的场景：

- **函数式 `when(ctx, probe)`**（同步或异步）——在菜单弹出前检查父目录特征文件、读取配置、判断 MIME 继承关系（`probe.mime.isSubclass`）或外部工具是否存在。
- **动态菜单提供器 `providers`**——按当前上下文即时生成子菜单与菜单项（例如 `package.json` 脚本、`justfile` 任务、Git 快捷操作），并直接通过闭包进入 `run(ctx, api)`。
- **原生 UI 与工作区 API**——通知、确认对话框、文本/密码输入框、嵌入式终端执行、可取消的后台任务进度与子进程执行、文件系统读写、文件标签、剪贴板、标签页导航、高亮定位与回收站。
- **保存即热重载**——修改 `.js` / `.mjs` 文件后自动重载，无需重启 Files。在文件选择对话框（Picker）模式下，插件菜单自动隐藏。

## 插件路径与目录结构

Files 按 XDG 配置目录优先级扫描：

| 优先级 | 目录 |
| --- | --- |
| 用户级（最高） | `$XDG_CONFIG_HOME/gds/app/files/plugins/`（默认 `~/.config/gds/app/files/plugins/`） |
| 系统级 | `$XDG_CONFIG_DIRS` 下各目录的 `gds/app/files/plugins/`（默认 `/etc/xdg`） |

支持两种组织形式：

1. **单文件插件**：`<plugins>/<name>.js` 或 `<plugins>/<name>.mjs`。
2. **目录插件**：`<plugins>/<name>/index.js` 或 `<plugins>/<name>/index.mjs`（可通过相对路径 `./` 或 `../` 导入同一插件目录内的辅助模块，严格禁止越界导入外部路径）。

用户目录中的同名文件或目录会覆盖系统目录中的对应插件。

## TypeScript 类型提示（`gds-files.d.ts`）

可直接通过命令行导出内置的类型声明文件：

```bash
mkdir -p ~/.config/gds/app/files/plugins
gds-files --print-plugin-types > ~/.config/gds/app/files/plugins/gds-files.d.ts
```

随后在插件顶部开启编辑器检查与补全：

```js
// @ts-check
/// <reference path="./gds-files.d.ts" />
```

## 快速示例

新建 `~/.config/gds/app/files/plugins/dev-tools.js`：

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
      // 声明式 `when` 直接在 Rust 侧匹配，零 JS 调用开销
      when: { kinds: ["file"], selection: "single" },
      async run(ctx, api) {
        const file = ctx.items[0];
        if (!file?.path) return;
        api.task.setDetail(file.name);
        const res = await api.task.exec(["sha256sum", file.path]);
        if (!res.ok) throw new Error(res.stderr || `sha256sum 失败 (${res.code})`);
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
      // 异步函数式 `when(ctx, probe)` 动态决定菜单项是否显示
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

## 插件导出结构（`apiVersion: 1`）

插件通过 `export default { apiVersion: 1, ... }` 声明：

- `id?: string` — 插件唯一 ID（省略时默认取文件名或目录名）。
- `name?: LocalizedText` — 字符串或 `{ default: "...", "zh-CN": "..." }` 多语言字典。
- `menus?: MenuDecl[]` — 静态子菜单定义（`id`、`label`、`icon?`、`parent?`、`placement?`、`order?`）。
- `actions?: ActionDecl[]` — 菜单操作项：
  - `label`、`tooltip`、`icon`、`disabled` 均支持静态值或 `(ctx) => value` 函数。
  - `when` 支持 **函数** `(ctx, probe) => boolean | Promise<boolean>` 或声明式 **`WhenPredicate`** 对象（`surface`、`selection`、`schemes`、`kinds`、`mimeTypes`、`extensions`、`basenames`、`caseSensitive`、`folders`、`capabilities`、`tryExec`）。纯声明式项完全在 Rust 侧零开销匹配。
  - `resolve?(ctx, probe)` — 可选异步钩子，返回 `false`/`null` 隐藏或返回 `{ label?, tooltip?, icon?, disabled?, destructive? }` 覆盖属性。
  - `run(ctx, api)` — 在独立 QuickJS 实例中执行的异步处理函数，自动注册底部可取消后台任务。
- `providers?: MenuProviderDecl[]` — 动态菜单生成器，返回 `DynamicMenuNode[]`（`item`、`submenu`、`separator`）或 `null`。

## 上下文与宿主 API 概览

### `ctx`（`ActionContext`）

- `surface`：`"selection" | "background"`
- `currentDir`、`currentDirUri`、`currentDirScheme`、`homeDir`、`locale`
- `items`：`readonly TargetItem[]`，包含 `path`、`uri`、`scheme`、`name`、`stem`、`ext`、`parentDir`、`kind`、`mime`、`size`、`modifiedMs`、`capabilities`

### `probe`（`ProbeApi`，用于 `when` 与 `resolve`）

只读、非阻塞探测接口，适合在打开右键菜单时快速执行：

- `probe.fs`：`exists`、`stat`、`readText(path, { maxBytes })`、`readDir(path, { limit })`、`findUp(startDir, names, { maxDepth })`
- `probe.mime`：`isSubclass(mime, supertype)`（XDG shared-mime-info 继承判断）
- `probe.env`：`which(program)`、`get(name)`
- `probe.path`：`join`、`dirname`、`basename`、`extname`、`stem`、`relative`、`isAbsolute`
- `probe.i18n`：`resolve(localizedText)`

### `api`（`ActionApi`，用于 `run`）

在 `ProbeApi` 基础上提供完整工作区与系统交互能力：

- `api.ui`：`notify(msg, { level, desktop })`、`confirm({ title, message, confirmLabel, cancelLabel, destructive })`、`prompt({ title, message, placeholder, defaultValue, password, confirmLabel })`、`terminal(argv, { title, cwd, env, closeOnExit })`
- `api.task`：`aborted`、`onAbort(cb)`、`setLabel(text)`、`setDetail(text | null)`、`setProgress(current, total, detail?)`、`exec(argv, { cwd, env, timeoutMs, streamDetail })`、`spawnDetached(argv, { cwd, env, externalTerminal })`
- `api.files`：`refresh()`、`navigate(location)`、`openTab(location, { activate })`、`select(paths, { revealHidden })`、`open(path, { chooseApp })`、`openUri(uri)`、`trash(paths)`、`tags.{ get, set, add, remove }`
- `api.fs`：全部只读方法 + `readBytes`、`writeText(path, text, { overwrite })`、`writeBytes(path, uint8Array, { overwrite })`、`mkdir(path, { recursive })`（默认遵循不静默覆盖策略，`overwrite` 默认为 `false`）
- `api.clipboard`：`readText()`、`writeText(text)`、`writeFiles(paths, "copy" | "cut")`
- `api.log`：`debug`、`info`、`warn`、`error`（输出到 Files 日志与 `--enable-logs`）

## 动态菜单响应策略与调试配置

右键弹出绝不阻塞 UI 线程：

1. `scripts/` 与纯声明式 JS 操作在 Rust 侧同步完成匹配。
2. 当存在函数式 `when`、`resolve` 或 `providers` 时，Files 在后台并发探测，并采用 **混合宽限期**（默认 **16 ms**）：
   - 本地探测通常在 1 ms 内完成，菜单一次性带全量结果弹出（零跳动）。
   - 较慢的探测会在宽限期结束后先显示静态菜单，随后在硬超时（默认 **300 ms**）内完成时原地补入动态菜单项。
   - 关闭菜单会立即通过 QuickJS 中断取消所有未完成的探测任务。

调试插件时可通过环境变量调整参数：

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `GDS_FILES_PLUGIN_GRACE_MS` | `16` | 弹出前的宽限期毫秒数（设为 `0` 表示立即显示静态菜单并总是异步补丁） |
| `GDS_FILES_PLUGIN_RESOLVE_TIMEOUT_MS` | `300` | 单个插件 `when`/`resolve` 探测的硬超时毫秒数 |
| `GDS_FILES_PLUGIN_MEMORY_MIB` | `16` | 单个 QuickJS 运行时的内存上限（MiB） |

## 安全与稳定性保护

用户级插件默认信任开放全部宿主能力，同时保留基础防护：

- 全局可写（`o+w`）的插件文件或目录会被忽略并产生警告通知。
- 单模块源码大小上限 512 KiB；目录插件的相对导入不可越出插件自身目录，单文件插件禁止外部导入。
- 每次点击执行均在独立的 QuickJS 实例中运行并受内存与调用栈上限保护；在底部任务栏点击取消时，将中断 JS 执行、向运行中的 `api.task.exec` 子进程发送 `SIGTERM`（超时后 `SIGKILL`）、自动关闭等待中的插件对话框并触发 `api.task.onAbort` 回调。

## 即放即用的 `scripts/` 目录

对于不需要 MIME 过滤、自定义图标或交互式对话框的轻量 Shell / Python / 二进制脚本，可直接将具备可执行权限（`chmod +x`）的文件放入：

- 用户级（最高优先级）：`$XDG_CONFIG_HOME/gds/app/files/scripts/`（默认 `~/.config/gds/app/files/scripts/`）
- 系统级：`$XDG_CONFIG_DIRS` 下各目录的 `gds/app/files/scripts/`

行为说明：

- 子目录（最多 4 层，总计最多 128 个脚本）会自动映射为本地文件与本地目录空白右键菜单下 **脚本** 子菜单中的嵌套目录（远程 SFTP/SMB 与文件选择器模式下隐藏）。
- 自动忽略隐藏文件（`.` 开头）、备份文件（`~` 结尾）与无可执行权限的文件；全局可写（`o+w`）脚本会被拒绝并给出警告。
- 文件变更自动热重载，无需重启 Files。
- 脚本在独立后台进程组中运行，支持底部任务栏状态显示与一键取消。选中的本地路径（或在目录空白处右键时的当前目录路径）会作为位置参数（`"$@"`）传入，并同时注入以下环境变量：
  - `GDS_FILES_SURFACE`（`selection` 或 `background`）
  - `GDS_FILES_CURRENT_DIR`
  - `GDS_FILES_SELECTED_COUNT`
  - `GDS_FILES_SELECTED_PATHS`（按换行符分隔）
  - `GDS_FILES_SELECTED_URIS`（按换行符分隔）
