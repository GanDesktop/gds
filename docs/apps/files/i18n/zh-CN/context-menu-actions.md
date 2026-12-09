# 自定义右键菜单操作与脚本

> [English](../context-menu-actions.md)

GDS Files 支持两种无需界面配置、保存即热重载的右键菜单扩展方式：

1. **TOML 操作清单**（`actions/*.toml`）：声明式配置 MIME、扩展名、通配符、权限能力过滤、多语言标签、自定义子菜单、图标以及多种执行模式。
2. **零配置脚本目录**（`scripts/`）：放入可执行脚本即可自动出现在右键 **脚本** 子菜单中（子目录自动映射为多级子菜单）。

任一目录中的增删改都会自动生效，无需重启 Files。在文件选择对话框（Picker）模式下，自定义操作与脚本会自动隐藏。

## 配置路径与优先级

Files 按 XDG 配置目录优先级扫描（与 `settings.toml` 位于同一配置根目录下）：

| 优先级 | 操作配置（`*.toml`） | 即放即用脚本 |
| --- | --- | --- |
| 用户级（最高） | `$XDG_CONFIG_HOME/gds/app/files/actions/`（默认 `~/.config/gds/app/files/actions/`） | `$XDG_CONFIG_HOME/gds/app/files/scripts/` |
| 系统级 | `$XDG_CONFIG_DIRS` 下各目录的 `gds/app/files/actions/`（默认 `/etc/xdg`） | `$XDG_CONFIG_DIRS` 下各目录的 `gds/app/files/scripts/` |

- 同一目录内 `*.toml` 按文件名字典序加载（建议用 `10-`、`20-` 等前缀控制顺序）。
- 用户目录中的同名文件会覆盖系统目录中的对应文件；放置空 `.toml` 文件即可禁用系统预置项。
- 具有全局可写权限（`o+w`）的配置文件或脚本会被安全忽略并给出警告。

## 快速示例

新建 `~/.config/gds/app/files/actions/10-dev.toml`：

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

## TOML 配置参考（`version = 1`）

### `[[menus]]`

| 字段 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `id` | 字符串 | 必填 | 子菜单唯一标识 |
| `label` | 字符串或 `{ default = "...", "zh-CN" = "..." }` | 必填 | 显示名称 |
| `icon` | 图标配置 | 无 | 可选图标（见 [图标配置](#图标配置)） |
| `parent` | 字符串 | 无 | 父级 `[[menus]].id`，支持嵌套子菜单（自动断开循环引用） |
| `placement` | `"actions"` \| `"top_level"` | `"actions"` | 归入 **操作** 子菜单，或直接展示在一级右键菜单 |
| `order` | 整数 | `0` | 排序权重（数值越小越靠前；同权重按名称排序） |

不包含任何匹配项的空子菜单会自动隐藏。

### `[[actions]]`

| 字段 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `id` | 字符串 | 必填 | 操作唯一标识（重名时保留先加载的定义） |
| `label` | 字符串或多语言表 | 必填 | 菜单项标题 |
| `tooltip` | 字符串或多语言表 | 无 | 鼠标悬停提示 |
| `icon` | 图标配置 | 无 | 可选图标 |
| `submenu` | 字符串 | 无 | 归属的 `[[menus]].id` |
| `placement` | `"actions"` \| `"top_level"` | `"actions"` | 未指定 `submenu` 时的展示位置 |
| `order` | 整数 | `0` | 排序权重 |
| `destructive` | 布尔值 | `false` | 以危险操作样式高亮显示 |
| `when` | 表 | 默认匹配本地选中项 | 显示过滤条件（纯内存零 I/O 匹配） |
| `run` | 表 | 必填 | 命令与执行方式配置 |

### `[actions.when]`

所有已声明条件均需对每个选中项成立；模式前加 `!` 表示取反排除。

| 字段 | 可选值 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `surface` | `"selection"` \| `"background"` \| `"both"` | `"selection"` | 右键触发位置（选中项、目录空白处或两者） |
| `selection` | `"single"` \| `"multiple"` \| `"any"` \| `"none"` \| 整数 \| `{ min, max }` \| `{ exact = [...] }` | 选中项默认 `min = 1`，其余默认 `"any"` | 选中数量规则 |
| `schemes` | URI 协议列表（如 `["file"]`、`["sftp", "smb"]`、`["*"]`） | `["file"]` | 远程 SFTP/SMB 操作需显式声明协议 |
| `kinds` | `["file", "directory", "symlink", "any"]` | 不限 | 文件系统条目类型 |
| `mime_types` | MIME 类型列表（支持 `shared-mime-info` 继承、`all/all`、`all/allfiles`、`!` 排除） | 不限 | 例如 `["image/*", "!image/svg+xml"]` |
| `extensions` | 扩展名列表（忽略大小写，前导 `.` 可省略，支持 `!` 排除） | 不限 | 例如 `["png", "jpg"]` |
| `basenames` | 文件名 glob 模式（支持 `!` 排除） | 不限 | 按文件名匹配 |
| `case_sensitive` | 布尔值 | `false` | 控制 `basenames` 与 `folders` 的大小写敏感性 |
| `folders` | 路径 glob 模式（支持 `!` 排除） | 不限 | 按父目录（空白处为当前目录）匹配 |
| `capabilities` | `readable`、`writable`、`executable`、`owner`、`local`（支持 `!` 排除） | 不限 | 基于已缓存元数据判断 |
| `try_exec` | 可执行程序名或绝对路径列表 | 无 | 任一依赖程序不存在时自动隐藏该操作 |

### `[actions.run]`

命令默认以 `argv` 数组直接 `execve` 启动，不经隐式 shell 解析；如需 shell 语法请显式使用 `["sh", "-c", "...", "_"]`。

| 字段 | 可选值 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `argv` | 非空字符串数组 | 必填 | 可执行文件与参数模板 |
| `cwd` | `"parent"` \| `"current"` \| `"home"` \| `"/abs/path"` | `"parent"` | 工作目录策略 |
| `mode` | `"detached"` \| `"external_terminal"` \| `"embedded_terminal"` \| `"background"` | `"detached"` | 执行模式 |
| `close_on_exit` | `"never"` \| `"on_success"` \| `"always"` | `"never"` | `embedded_terminal` 进程退出后的标签页行为 |
| `notify` | `"always"` \| `"on_error"` \| `"never"` | `"always"` | `background` 模式完成/出错后的通知策略 |
| `timeout_secs` | 正整数 | 无 | `background` 模式超时秒数 |
| `max_spawns` | `1..=64` | `16` | 多选搭配单数占位符（`%f`、`%u` 等）时的最大并发/逐项启动上限 |
| `env` | `{ KEY = "VALUE" }` | `{}` | 附加环境变量 |

#### 四种执行模式

- `detached`：独立后台分离启动，适合图形界面程序。
- `external_terminal`：在外部终端模拟器（`$GDS_TERMINAL` 或 `xdg-terminal-exec`）中执行。
- `embedded_terminal`：在 Files 底部嵌入式终端栏中新建标签页直接运行命令，按 `close_on_exit` 决定退出后是否保留输出供查看。
- `background`：在独立进程组中后台运行，并在底栏“后台任务”中实时显示最新输出行、支持超时控制及一键取消（向整组发送 `SIGTERM` → `SIGKILL`）。

## 图标配置

`icon` 支持四种写法：

- **简写名称**：`icon = "terminal"` —— 优先匹配内置 Lucide 图标名，未命中则按当前系统 FreeDesktop 图标主题解析。
- **简写绝对路径**：`icon = "/home/user/.config/gds/icons/tool.svg"` —— 直接加载本地 PNG/SVG/位图文件（上限 2 MiB；`*-symbolic.svg` 自动适配主题文字颜色）。
- **显式内置图标**：`icon = { builtin = "sparkles" }`。
- **显式主题图标或本地文件并指定回退图标**：
  - `icon = { theme = "utilities-terminal", fallback = "terminal" }`
  - `icon = { path = "/abs/path/to/icon.png", fallback = "zap" }`

## 占位符与环境变量

占位符以无损原始 `OsString` 字节展开（安全处理空格、引号及非 UTF-8 文件名）。复数占位符（`%F`、`%U`、`%B`、`%D`、`%W`、`%X`）必须独占一个 `argv` 元素。未识别的 `%?` 会触发配置错误，字面百分号请写成 `%%`。

| 占位符 | 含义 |
| --- | --- |
| `%f` / `%F` | 首个 / 全部选中项的本地路径 |
| `%u` / `%U` | 首个 / 全部选中项的 URI（`file://`、`sftp://`、`smb://`） |
| `%b` / `%B` | 首个 / 全部文件名 |
| `%d` / `%D` | 首个 / 全部父目录路径 |
| `%w` / `%W` | 首个 / 全部不含最后扩展名的文件名 |
| `%x` / `%X` | 首个 / 全部扩展名（不含 `.`） |
| `%C` | 当前目录路径 |
| `%c` | 选中项数量 |
| `%%` | 字面 `%` |

当选中多个项目且 `argv` 仅含单数占位符（如 `%f`）时，Files 会逐项展开命令（受 `max_spawns` 保护）。

所有操作和脚本均会收到以下环境变量：

- `GDS_FILES_SURFACE`（`"selection"` 或 `"background"`）
- `GDS_FILES_CURRENT_DIR`（当前本地目录路径）
- `GDS_FILES_SELECTED_COUNT`（选中数量）
- `GDS_FILES_SELECTED_PATHS`（换行分隔的本地路径列表）
- `GDS_FILES_SELECTED_URIS`（换行分隔的 URI 列表）

## 即放即用 `scripts/` 目录

将任意非隐藏的可执行脚本（`chmod +x` 且非全局可写）放入 `$XDG_CONFIG_HOME/gds/app/files/scripts/` 后，即自动出现在本地文件及目录空白处右键的 **脚本** 子菜单中：

- 子目录会自动变成嵌套子菜单（最多 4 层，最多加载 128 个脚本）。
- 默认以 `background` 模式运行（`cwd = "current"`、`notify = "always"`），将选中项本地路径（或空白处当前目录）作为 `"$@"` 参数传入，同时附带全部 `GDS_FILES_*` 环境变量。
- 如需按 MIME 过滤、自定义图标或在嵌入式终端中运行，请在 `actions/*.toml` 中声明。
