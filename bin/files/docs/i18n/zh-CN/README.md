[English](../../../README.md) | 简体中文

> 本项目仍处于早期开发阶段，功能与界面会持续调整。仅支持 **Linux + Wayland**。
> 安装方式、数据目录与 `--enable-logs` 调试说明见[安装、数据位置与调试](../../../../../docs/i18n/zh-CN/install.md)。

# <img src="../../../../../assets/files/icon-desktop.svg" alt="GDS Files 图标" width="32" height="32" align="middle"> GDS Files

基于 `zgui` 开发的原生文件管理器与系统文件选择器。

![GDS Files 概览](../../assets/overview.png)

## 功能一览

| 模块 | 当前支持的能力 |
| --- | --- |
| **浏览与视图** | 列表与网格视图（`Ctrl+G`）、按目录记住视图/排序/列宽偏好、当前目录实时筛选（`Ctrl+F`）、流式子目录递归搜索（`Ctrl+Shift+F`，筛选栏内 `Folder`/`FolderTree` 图标+计数连续作用域切换、路径压缩紧凑目录树、单节点与一键全部折叠/展开、`Enter` 定位首个命中、`Ctrl+A` 仅选命中项、「所在文件夹中显示」与单次 `Esc` 恢复原目录），以及不打断选中项和滚动位置的目录实时监听。 |
| **导航与页签** | 侧边栏纵向页签、固定页签顺序持久化、按页签独立的前进/后退历史（`Alt+Left` / `Alt+Right`）、可编辑面包屑与地址栏（`Ctrl+L`）、快速访问、收藏夹与最近位置。 |
| **文件操作** | 本地与远程复制、剪切、粘贴（剪切项淡化与剪刀角标、`Esc` 取消剪切、底部剪贴板状态浮层）、撤销/重做、重命名（`F2`）、新建文件夹（`Ctrl+Shift+N`）、复制文件路径（`Ctrl+Shift+C`）、统一交互式粘贴冲突弹窗（跳过 / 保留两者 / 替换 / 合并 / 应用到全部，不静默覆盖）、FreeDesktop 回收站 1.0 及永久删除二次确认（`Shift+Delete`）。 |
| **归档与压缩** | 内置虚拟归档浏览（`archive://`），支持 `.zip`（含老版 GB18030/GBK 文件名兼容）、`.tar` / `.tar.{gz,bz2,xz,zst}`、`.7z` 以及单文件 `.gz`/`.bz2`/`.xz`/`.zst` 视图，提供面包屑导航、压缩后大小列、详情侧栏、宿主文件监听、遵循 XDG 默认打开方式分流、加密 ZIP/7z 解锁弹窗、单文件与嵌套包只读预览、带交互式冲突弹窗（替换 / 合并 / 重命名 / 跳过 / 应用到全部）的智能「解压到此处」/「解压到…」/「提取选中项」、归档内 `Ctrl+C` 复制后粘贴到本地自动解压，以及「压缩…」打包创建（ZIP64、`.tar.zst`/`.tar.xz` 有限多线程压缩、AES-256 ZIP/7z，内置 Zip Slip、符号链接链、膨胀比防炸弹与磁盘空间预检）。 |
| **预览与元信息** | 可折叠详情面板（`Ctrl+P`），内置图片（含 SVG/SVGZ）、音频（标签与封面）与文本头预览，并支持 `bwrap` 沙盒外部 `.thumbnailer`（视频、PDF、Office、EPUB、字体、HEIF/AVIF/JXL），复用标准 `~/.cache/thumbnails/` 缩略图缓存。 |
| **键盘操作** | 侧边栏、页签、内容列表、搜索目录树、菜单与弹窗全流程键盘可达，支持键入首字母快速定位（typeahead）、内置快捷键参考页（`F1`）与 `Alt` 助记键。 |
| **内置终端** | 窗口底部内置终端面板（``Ctrl+` `` 或 `F4`），自动跟随当前目录，支持自定义 Shell 与字体。 |
| **插件与脚本** | 内嵌 QuickJS-NG ES 模块右键插件（`plugins/`），支持异步条件判断、动态子菜单与原生工作区/弹窗/任务 API，并提供零配置热重载 `scripts/` 目录。 |
| **卷与网络位置** | 通过 UDisks2 发现/挂载/卸载/解锁移动卷，原生支持 SFTP（`sftp://`）与 SMB（`smb://`）浏览、复制与移动（同共享服务端原子重命名、跨端校验后移动及交互式冲突处理），可选集成 `user.xdg.tags` / Baloo 文件标签。 |
| **桌面集成** | 支持 `org.freedesktop.FileManager1`（“在文件夹中显示”）、Wayland 拖拽与多 MIME 剪贴板、命令行选择器（`--pick-file` / `--pick-directory`），以及配合 **GDS Portal** 提供系统文件选择对话框。 |

## 界面与流程展示

### 浏览目录、切换视图、筛选与预览

![浏览文件夹、切换视图与筛选文件](../../assets/file-browsing.gif)

### 键盘操作流程

![用键盘打开页签、选择文件、预览和切换页签](../../assets/keyboard-navigation.gif)

### 复制路径

![右键菜单中的复制路径](../../assets/copy-path.png)

[查看复制路径并粘贴到地址栏的演示](../../assets/copy-path.gif)。

### 内置终端

![内置终端中运行 fastfetch](../../assets/terminal.png)

### 原生文件选择器（配合 GDS Portal 或命令行）

![筛选图片并多选文件的原生选择器](../../assets/file-picker.png)

```sh
gds-files --pick-file --multiple --filter '图片:*.png,*.jpg,*.webp'
gds-files --pick-directory "$HOME/Documents"
```

确认后向标准输出写入 JSON 并退出；取消时不返回选中文件。完整命令行参数可通过 `gds-files --help` 查看。

## 外观与主题

| 项目 | 说明 |
| --- | --- |
| **跟随系统主题** | 支持 **Noctalia**（系统配色、终端色板、明暗模式与壁纸取色）、**DankMaterialShell**（系统配色、明暗模式与壁纸取色）、**KDE Plasma**（系统配色方案）与 **GNOME**（明暗偏好与 GTK 外观）。 |
| **内置与自定义主题** | 可在**设置**（`Ctrl+,`）中切换系统主题、内置预设或自定义 TOML 配色。 |
| **窗口透明度** | 主区域与侧边栏透明度分别独立可调。 |
| **圆角、字体与动画** | 支持圆角开关、字体与字号调整，以及侧边栏和详情面板展开/收起动画开关。 |

![浅色模式下，GDS Files 随 16 张经典壁纸同步改变配色](../../assets/theme-sync.gif)

![外观设置：主题、圆角、动画、透明度与字体](../../assets/appearance-settings.png)

| 不透明 | 半透明 |
| --- | --- |
| ![主界面与侧边栏均为 100% 不透明度](../../assets/opacity-opaque.png) | ![主界面 65%、侧边栏 35% 不透明度](../../assets/opacity-translucent.png) |

| 关闭圆角 | 开启圆角 |
| --- | --- |
| ![直角窗口](../../assets/corners-square.png) | ![圆角窗口](../../assets/corners-rounded.png) |

| 字体与字号（`14 px` 对比 `20 px`） | 界面动画 |
| --- | --- |
| ![同一界面在两种字号下的效果](../../assets/font-size.gif) | ![侧边栏和详情面板的展开与收起](../../assets/interface-animations.gif) |

## FreeDesktop / XDG 规范支持

| 规范 | 支持情况 | 说明 |
| --- | --- | --- |
| **XDG Base Directory 与 User Dirs（`user-dirs.dirs`）** | 支持 | 遵循标准 XDG 配置/状态/缓存目录；实时监听同步 `user-dirs.dirs` 快速访问项，并支持 `XDG_TEMPLATES_DIR`。 |
| **Shared MIME-Info（`mime.cache` v1.2）与 MIME Apps 1.0.1** | 支持 | 读取二进制 `mime.cache` 并支持纯文本回退、XML 命名空间细化、`application/x-zerosize`、`<glob-deleteall/>`，以及按 `mimeapps.list` 解析归档默认打开方式。 |
| **FreeDesktop Trash 1.0** | 支持 | 支持主回收站与分卷 `.Trash-$uid` / `.Trash/$uid`、`directorysizes` 以及回收站实时监听。 |
| **Thumbnail Managing Standard** | 支持 | 遵循 `~/.cache/thumbnails/`（`x-large` 及 `large`/`normal` 回退）、外部 `.thumbnailer`、只读 `.sh_thumbnails/` 与变更级联失效。 |
| **Icon Theme 0.13 与 Icon Naming** | 支持 | 纯 Rust 系统图标主题解析（`index.theme`、`Inherits=`、`*-symbolic.svg`），默认内置 Lucide 图标。 |
| **Desktop Entry 1.5 与 `org.freedesktop.Application`** | 支持 | 解析 `.desktop` 启动器并带信任校验（`Type=Application`/`Link`），支持 `DBusActivatable=true`（`Activate`/`Open`/`new-window`）。 |
| **`org.freedesktop.FileManager1`** | 支持 | 支持 `ShowFolders`、`ShowItems` 与独立属性窗 `ShowItemProperties`。 |
| **XDG Desktop Portals（`FileChooser`、`OpenURI`、`Inhibit`、`FileTransfer`）** | 部分支持 | 通过 **GDS Portal** 提供 `FileChooser`，支持沙盒剪贴板/拖拽双向 `FileTransfer`；Wayland 拖拽 `ASK` 落点菜单与实时父窗口句柄导出仍待上游 `zgui` 补齐。 |
| **Desktop Bookmark 1.0（`recently-used.xbel`）** | 支持 | 保留第三方 XML 节点与 `<bookmark:private/>`，带跨进程 `flock` 文件锁。 |
| **Secret Service 0.2（`org.freedesktop.secrets`）** | 支持 | 跨 GNOME Keyring、KWallet、KeePassXC 存储与解锁 SFTP、SMB 和 LUKS 凭据。 |
| **UDisks2（`Filesystem` / `Encrypted`）** | 支持 | 移动存储发现、挂载/卸载、LUKS 加密卷解锁/锁定与 `HintIconName`。 |
| **通用扩展属性（`user.xdg.*`、`user.mime_type`）** | 支持 | 读取 `user.mime_type`、`user.xdg.tags`、`comment`、`origin.url`、`referrer.url`、`origin.email.*` 与 `user.charset`。 |
| **特定桌面方言（`.directory`、GTK/KDE 共享书签、`x-gvfs-*`）** | 不支持 | 不耦合单一桌面私有格式；为互通兼容保留 `.hidden` 清单及 GNOME/KDE 剪贴板剪切/复制 MIME。 |

## 当前边界与限制

| 范围 | 当前状态 |
| --- | --- |
| **压缩包** | 已内置 ZIP、TAR（`gz`/`bz2`/`xz`/`zst`）、7z 与单文件压缩流的虚拟浏览、只读预览、交互式提取与压缩创建；暂不支持 RAR、包内原地编辑与拖拽提取。 |
| **批量重命名** | 暂不支持多文件批量重命名（`F2` 为单文件重命名）。 |
| **远程 SFTP / SMB** | 支持浏览、复制与移动；暂不支持远程拖拽传输、SMB 服务器根共享枚举与 `~/.ssh/config` `ProxyJump`。 |
| **移动卷挂载** | 依赖会话中运行的 UDisks2 与 polkit 认证代理。 |

## 相关文档

- [安装、数据位置与调试](../../../../../docs/i18n/zh-CN/install.md) — Nix、原生包、XDG 路径、`--enable-logs` 与源码构建
- [JavaScript 插件与脚本](../../../../../docs/apps/files/i18n/zh-CN/plugins-js.md) — QuickJS-NG `plugins/` API、TypeScript 类型导出（`--print-plugin-types`）与 `scripts/` 目录
- [素材录制说明](../../assets/capture.md) — 截图与动图复录方法
- [更新日志](../../../../../CHANGELOG.md) — 版本发布记录
- [Apache-2.0 许可证](../../../../../LICENSE)
