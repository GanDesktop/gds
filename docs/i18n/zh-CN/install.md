[English](../../install.md) | 简体中文

# 安装、数据位置与调试

本文汇总所有 GDS 应用的安装方式、配置与数据目录、运行日志调试以及源码构建命令。

## 组件与包管理器支持

仅支持 **Linux + Wayland**。

### 组件

| 组件 | 命令 | Wayland App ID | Nix 包属性 | `install.sh --enable` |
| --- | --- | --- | --- | --- |
| **GDS Files** | `gds-files` | `io.github.GanDesktop.GdsFiles` | `#gds-files` | `files` |
| **GDS Images** | `gds-images` | `io.github.GanDesktop.GdsImages`（截图模式为 `*.Capture`） | `#gds-images` | `images` |
| **GDS Portal** | `xdg-desktop-portal-gds` | — | `#xdg-desktop-portal-gds` | `portal` |

### 包管理器支持

| 包管理器 | 支持情况 | 架构 | 说明 |
| --- | --- | --- | --- |
| **Nix**（`nix profile` / NixOS / Home Manager） | 支持（推荐） | `x86_64`、`aarch64` | 提供 Flake 包及 NixOS / Home Manager 模块（`github:GanDesktop/gds`）。 |
| **pacman**（Arch Linux、CachyOS 等） | 支持 | `x86_64` | 通过 `install.sh` 或 GitHub Releases 提供 `.pkg.tar.zst` 预编译包；仓库内含 AUR `PKGBUILD`。 |
| **apt**（Debian 13、Ubuntu 24.04 / 26.04 LTS 及衍生版） | 支持 | `x86_64` | 通过 `install.sh` 或 GitHub Releases 提供 `.deb` 预编译包。 |
| **dnf**（Fedora 43 / 44、Nobara 等） | 支持 | `x86_64` | 通过 `install.sh` 或 GitHub Releases 提供 `.rpm` 预编译包。 |
| **Flatpak / Snap / AppImage** | 不支持 | — | 暂不提供打包。 |
| **zypper / apk / xbps / portage / brew** | 不支持 | — | 无预编译包，可通过 Nix 安装或从源码构建。 |

## 让 Agent 帮忙安装

```text
帮我按这份文档安装 GDS 应用：https://github.com/GanDesktop/gds/blob/main/docs/i18n/zh-CN/install.md
```

## Nix 安装（推荐）

Flake 为 `x86_64-linux` 与 `aarch64-linux` 导出 `gds-files`、`gds-images`、`xdg-desktop-portal-gds` 以及精选外部缩略图合集包（`gds-thumbnailers`、`gds-thumbnailers-full`）。

| 组件 | Profile 包 | NixOS 模块 | Home Manager 模块 | 启用选项 |
| --- | --- | --- | --- | --- |
| **GDS Files** | `github:GanDesktop/gds#gds-files` | `nixosModules.gds-files` | `homeManagerModules.gds-files` | `programs.gds-files.enable` |
| **GDS Images** | `github:GanDesktop/gds#gds-images` | `nixosModules.gds-images` | `homeManagerModules.gds-images` | `programs.gds-images.enable` |
| **GDS Portal** | `github:GanDesktop/gds#xdg-desktop-portal-gds` | `nixosModules.gds-portal` | `homeManagerModules.gds-portal` | `services.gds-portal.enable` |
| **GDS Thumbnailers** | `github:GanDesktop/gds#gds-thumbnailers`（完整版 `#gds-thumbnailers-full`） | `nixosModules.gds-files` | `homeManagerModules.gds-files` | `programs.gds-files.thumbnailers.enable` |

### Nix Profile

```sh
nix profile add github:GanDesktop/gds#gds-files
nix profile add github:GanDesktop/gds#gds-images
nix profile add github:GanDesktop/gds#xdg-desktop-portal-gds
nix profile add github:GanDesktop/gds#gds-thumbnailers
```

### Home Manager

在 `flake.nix` 中添加 `inputs.gds.url = "github:GanDesktop/gds";` 并将 `gds` 传入 `outputs`，再向 Home Manager 的 `modules`（NixOS 集成时为 `home-manager.sharedModules`）添加所需组件：

```nix
gds.homeManagerModules.default
{
  programs.gds-files = {
    enable = true;              # 设为默认文件夹打开程序（不接管可设 defaultFileManager = false）
    fileManager1.enable = true; # 响应其他应用的“在文件夹中显示”等 D-Bus 请求
    thumbnailers.enable = true; # 推荐：一键安装 bubblewrap 与精选外部缩略图包（视频、PDF/漫画、Office、EPUB、字体、HEIF/AVIF/JXL，不污染应用菜单）
  };
  programs.gds-images = {
    enable = true;              # 设为受支持图片格式的默认查看器（不接管可设 defaultImageViewer = false）
  };
  services.gds-portal.enable = true; # 可选：原生 FileChooser 桌面 Portal 后端（需同时安装 gds-files）
}
```

如果通过 NixOS 集成 Home Manager 且启用了 `home-manager.useUserPackages = true`，同时使用 **GDS Portal** 或 **外部缩略图** 时还需在 **NixOS 系统配置** 中加入：

```nix
environment.pathsToLink = [
  "/share/applications"
  "/share/xdg-desktop-portal"
  "/share/thumbnailers"
];
```

### NixOS 系统安装

在 `flake.nix` 中添加 `inputs.gds.url = "github:GanDesktop/gds";`，并在系统 `modules` 中加入：

```nix
gds.nixosModules.default
{
  programs.gds-files = {
    enable = true;
    fileManager1.enable = true;
    thumbnailers.enable = true;
  };
  programs.gds-images.enable = true;
  services.gds-portal.enable = true;
}
```

在系统配置目录重建生效：

```sh
sudo nixos-rebuild switch --flake .
```

更多包覆盖、NUR 配置与桌面 Portal 路由说明见 [Nix / NixOS 安装指南](../../nixos.md)。

## 原生 Linux 安装包

提供 `x86_64` 预编译包，覆盖 **Arch Linux**、**Debian 13**、**Ubuntu 24.04 / 26.04 LTS**、**Fedora 43 / 44**（以及 CachyOS、Ubuntu 中间版本、Linux Mint、Nobara 等兼容发行版）。

| 操作 | 命令 |
| --- | --- |
| 交互式安装或升级 | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash` |
| 安装指定组件 | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --enable files,images` |
| 非交互静默安装 | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- -y --enable all` |
| 仅预览计划，不改动系统 | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --dry-run` |
| 原地升级已安装组件 | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash` |
| 卸载全部组件（保留用户数据） | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --uninstall` |
| 仅卸载单个组件 | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --uninstall --enable portal` |
| 卸载并清理用户配置与缓存 | `curl -fsSL https://gds.gandesktop.dev/install.sh \| bash -s -- --uninstall --purge` |

- 全新交互式安装默认全部不勾选，按需选择后执行。
- 也可直接从 [GitHub Releases](https://github.com/GanDesktop/gds/releases) 下载原生安装包。
- 各发行版打包与手动 Portal 配置说明：[Arch / AUR](../../apps/files/arch.md) · [Debian / Ubuntu](../../apps/files/debian.md) · [Fedora](../../apps/files/fedora.md)。

## 设置与数据目录

应用内通过主菜单或 `Ctrl+,` 打开设置，修改立即生效并自动保存；如设置了对应 XDG 环境变量则以环境变量为准。

| 应用 | 数据内容 | 默认路径 |
| --- | --- | --- |
| **GDS Files** | 应用设置 | `~/.config/gds/app/files/settings.toml` |
| **GDS Files** | JS 右键插件与脚本目录 | `~/.config/gds/app/files/plugins/` · `~/.config/gds/app/files/scripts/` |
| **GDS Files** | 收藏、最近位置与各目录视图偏好 | `~/.local/state/gds/files/state.sqlite` |
| **GDS Images** | 应用设置 | `~/.config/gds/app/images/settings.toml` |
| **共用** | 标准缩略图缓存 | `~/.cache/thumbnails/` |

## Debug 与日志

内存日志与内置日志面板（`Ctrl+Shift+L`）**默认关闭**，需按进程显式启用：

| 应用 | 启用日志与日志面板 |
| --- | --- |
| **GDS Files** | `gds-files --enable-logs` |
| **GDS Images** | `gds-images --enable-logs /path/to/photo.png` |

## 源码构建与开发运行

在仓库根目录执行（需安装 Nix 与 `just`）：

| 用途 | 命令 |
| --- | --- |
| 构建开发版 | `just build files` · `just build images` · `just build all` |
| 带日志运行开发版 | `just dev files --enable-logs` · `just dev images /path/to/photo.png --enable-logs` |
| 构建 Release 版 | `just release files` · `just release images` · `just release all` |
| 安装 Release 版到本机 Nix profile | `just install files` · `just install images` · `just install portal` · `just install thumbnailers` |
| 安装指向 `target/debug` 的本机开发入口 | `just install-dev files` · `just install-dev images` |
| 代码检查与测试 | `just lint` · `just test` |

在仓库根目录运行 `just --list` 可查看全部构建、打包与卸载（`just uninstall`）命令。

## 许可证

GDS 自有代码采用 [Apache-2.0](../../../LICENSE) 许可证，第三方依赖保留各自许可证。
