> 本项目仍处于早期开发阶段，功能与界面会持续调整。
> 首要支持 **Linux + Wayland**。X11、Windows 和 macOS 的适配仍在完善。

# <img src="../../../../../assets/images/icon-desktop.svg" alt="GDS Images 图标" width="32" height="32" align="middle"> GDS Images

GDS Images 是基于 zgui 开发的原生图片查看器与截图标注工具。专注于为 Wayland 用户提供一个轻快、美观、顺手的看图与编辑体验。

## 安装与启动

### 让您的agent帮您安装

```text
帮我安装这个图片查看器：https://github.com/GanDesktop/gds/blob/main/bin/images/README.md
```

### Nix 安装（推荐）

**Profile 安装**：

```sh
nix profile add github:GanDesktop/gds#gds-images
```

**Home Manager 安装**：在 `flake.nix` 添加输入，并将 `gds` 加入 `outputs` 参数：

```nix
inputs.gds.url = "github:GanDesktop/gds";
```

将以下条目加入 Home Manager 的 `modules` 列表；如果通过 NixOS 集成 Home Manager，则加入 `home-manager.sharedModules`：

```nix
gds.homeManagerModules.gds-images
{
  programs.gds-images.enable = true;
}
```

Images 默认会注册为所支持图片 MIME 类型的默认查看器；如果希望保留现有的默认看图应用，可设置 `programs.gds-images.defaultImageViewer = false`。

**NixOS 系统安装**：在 `flake.nix` 添加输入，并将 `gds` 加入 `outputs` 参数：

```nix
inputs.gds.url = "github:GanDesktop/gds";
```

在系统的 `modules` 列表中加入：

```nix
gds.nixosModules.gds-images
{
  programs.gds-images = {
    enable = true; # 安装 Images，默认作为受支持图片格式的默认查看器
  };
}
```

在系统配置目录重建：

```sh
sudo nixos-rebuild switch --flake .
```

### 原生安装包

提供 `x86_64` 架构的 Arch Linux、Debian 13、Ubuntu 24.04 / 26.04 LTS 和 Fedora 43 / 44 安装包（同时支持 Ubuntu 非 LTS 中间版本，以及 CachyOS、Linux Mint、Nobara 等兼容衍生版）。运行：

```sh
curl -fsSL https://gds.gandesktop.dev/install.sh | bash -s -- --enable images
```

在交互终端中运行（`curl -fsSL https://gds.gandesktop.dev/install.sh | bash`）会自动检测本机已安装版本（区分全新安装、升级或重装），全新安装默认全部不勾选，可按需交互式勾选 GDS Files、GDS Images 与可选的 GDS Portal；非交互环境请追加 `-y --enable images`（例如 `bash -s -- -y --enable files,images` 或 `-y --enable all`），预览计划可使用 `--dry-run`，已安装后不带 `--enable` 重复运行即可原地升级已安装的组件。如需卸载，可传入 `bash -s -- --uninstall --enable images`（仅卸载 Images）或 `--uninstall`（卸载全部已安装的 GDS 组件，追加 `--purge` 一并清理用户配置、状态与缓存）。也可从 [GitHub Releases](https://github.com/GanDesktop/gds/releases) 直接下载对应安装包。

安装后，从应用菜单打开 **GDS Images**，或运行 `gds-images /path/to/photo.png`。

## 定制样式

### 主题

您可以选择跟随系统主题、使用内置主题，或者自定义主题。

| 桌面环境 | 跟随的系统外观 |
| --- | --- |
| Noctalia | 系统配色与明暗模式，包括壁纸生成的配色 |
| DankMaterialShell | 系统配色与明暗模式，包括壁纸生成的配色 |
| KDE Plasma | 系统配色方案 |
| GNOME | 系统明暗偏好与 GTK 外观 |

### 窗口、看图与导出偏好

在 **设置**（`Ctrl+,`）中可随时调整窗口透明度、圆角、字体与字号、界面动画、透明图片棋盘格背景、剪贴板复制时是否剥离隐私元数据，以及默认的 JPEG 导出画质（`10–100`）。

## 设置与数据

从主菜单进入“设置”（`Ctrl+,`）。设置更改立即生效并自动保存。

Linux 下的数据位置如下；设置了 XDG 环境变量时，使用对应的目录：

| 内容 | 默认位置 |
| --- | --- |
| 应用设置 | `~/.config/gds/app/images/settings.toml` |
| 标准缩略图缓存 | `~/.cache/thumbnails/` |

## 截图捕获工作流

GDS Images 可直接对接 `grim` / `slurp` 等 Wayland 截图工具：

```sh
# 框选截图 -> 打开标注 -> 保存时自动复制到剪贴板并退出
grim -g "$(slurp)" - | gds-images --stdin --copy-on-save --early-exit

# 直接打开当前剪贴板中的图片
gds-images --clipboard

# 指定默认保存路径，按 Ctrl+S 直接落盘并退出
grim -g "$(slurp)" - | gds-images --stdin -o "$HOME/Pictures/capture.png" --early-exit
```

取消框选时（`slurp` 输出空 EOF），`gds-images --stdin` 会静默退出而不会弹出空窗口。通过截图参数启动时会使用独立的 Wayland App ID（`io.github.GanDesktop.GdsImages.Capture`），与常规看图窗口（`io.github.GanDesktop.GdsImages`）区分开来，便于混成器单独配置浮动或居中窗口规则。

## Debug

使用以下命令启用本进程的内存日志与日志面板（`Ctrl+Shift+L`）；默认不开启此功能：

```sh
gds-images --enable-logs
```

## 许可证

GDS Images 的自有代码采用 [Apache-2.0 许可证](../../../../../LICENSE)，第三方依赖保留各自的许可证。

## 开发与集成

在仓库根目录构建开发版，或启用日志启动：

```sh
just build images
just dev images /path/to/photo.png --enable-logs
```

开发环境与构建方法见[开发指南](../../../../../docs/development.md)；完整格式支持矩阵、CLI 参数与快捷键速查表见 [GDS Images 功能参考](../../../../../docs/apps/images/README.md)。
