> 本项目仍处于早期开发阶段，功能与界面会持续调整。
> 首要支持 **Linux + Wayland**。X11、Windows 和 macOS 的适配仍在完善。

# <img src="../../../../../assets/files/icon-desktop.svg" alt="GDS Files 图标" width="32" height="32" align="middle"> GDS Files

GDS Files 是基于 zgui 开发的原生文件管理器。专注于为Wayland用户提供一个美观易用的文件管理体验。

![概览](../../assets/overview.png)

## 关键功能
### 大猩猩也会用！
完整的文件浏览器功能，类似Windows文件浏览器的体验，非专业人士也能快速上手。

![浏览文件夹、切换视图与筛选文件](../../assets/file-browsing.gif)

### 我去！内置终端！
的确，在linux的环境上，终端或许比文件浏览器更不可或缺，为了更方便专业用户的体验，我们内置了一个简单的终端。
![内置终端中运行 fastfetch](../../assets/terminal.png)


### 半透明的窗口，跟随我的系统主题变动。
这下你终于可以看到你的二次元美少女壁纸了，我知道这很重要。除此之外，你还可以调节字号和字体，获得最适合你的体验。

![浅色模式下，GDS Files 随 16 张经典壁纸同步改变配色](../../assets/theme-sync.gif)

### 全键盘操作！
也许你的确没有鼠标呢？我们非常理解您的处境！

![用键盘打开页签、选择文件、预览和切换页签](../../assets/keyboard-navigation.gif)

### 还有最炸裂的功能：**复制路径！！！**
天哪，为什么这么多文件浏览器都不支持复制文件路径，简直让人感觉不可思议。
![右键菜单中的复制路径](../../assets/copy-path.png)

[查看复制路径并粘贴到地址栏的演示](../../assets/copy-path.gif)。

## 安装与启动
### 让您的agent帮您安装
```
帮我安装这个文件浏览器：https://github.com/GanDesktop/gds/blob/main/bin/files/README.md
```

### Nix 安装（推荐）

**Profile 安装**：

```sh
nix profile add github:GanDesktop/gds#gds-files
```

**Home Manager 安装**：在 `flake.nix` 添加输入，并将 `gds` 加入 `outputs` 参数：

```nix
inputs.gds.url = "github:GanDesktop/gds";
```

将以下条目加入 Home Manager 的 `modules` 列表；如果通过 NixOS 集成 Home Manager，
则加入 `home-manager.sharedModules`：

```nix
gds.homeManagerModules.gds-files
{
  programs.gds-files.enable = true;
  programs.gds-files.fileManager1.enable = true;
}
```

Files 默认作为文件夹打开程序；`fileManager1.enable` 用于处理其他应用的“在文件夹中显示”等请求。

**可选：GDS Portal。** 让使用桌面 Portal 的应用通过 Files 打开“打开文件”和“保存文件”对话框，
在同一个模块列表中追加：

```nix
gds.homeManagerModules.gds-portal
{
  services.gds-portal.enable = true;
}
```

如果通过 NixOS 集成 Home Manager，且设置了 `home-manager.useUserPackages = true`，
还需在 **NixOS 配置**中加入以下内容，让 Portal 能找到后端：

```nix
environment.pathsToLink = [ "/share/applications" "/share/xdg-desktop-portal" ];
```

**NixOS 系统安装**：在 `flake.nix` 添加输入，并将 `gds` 加入 `outputs` 参数：

```nix
inputs.gds.url = "github:GanDesktop/gds";
```

在系统的 `modules` 列表中加入：

```nix
gds.nixosModules.gds-files
gds.nixosModules.gds-portal
{
  programs.gds-files = {
    enable = true;              # 安装 Files，默认作为文件夹打开程序
    fileManager1.enable = true; # 支持其他应用的“在文件夹中显示”等请求
  };
  services.gds-portal.enable = true; # 单独安装 GDS Portal，提供系统文件选择接口
}
```

在系统配置目录重建：

```sh
sudo nixos-rebuild switch --flake .
```

### 原生安装包

提供 `x86_64` 架构的 Arch Linux、Debian 13、Ubuntu 24.04 / 26.04 LTS 和 Fedora 43 / 44 安装包（同时支持 Ubuntu 非 LTS 中间版本，以及 CachyOS、Linux Mint、Nobara 等兼容衍生版）。运行：

```sh
curl -fsSL https://gds.gandesktop.dev/install.sh | bash -s -- --enable files
```

在交互终端中运行（`curl -fsSL https://gds.gandesktop.dev/install.sh | bash`）会自动检测本机已安装版本（区分全新安装、升级或重装），全新安装默认全部不勾选，可按需交互式勾选 GDS Files、GDS Images 与可选的 GDS Portal；非交互环境请追加 `-y --enable files`（例如 `bash -s -- -y --enable files,portal` 或 `-y --enable all`），预览计划可使用 `--dry-run`，已安装后不带 `--enable` 重复运行即可原地升级已安装的组件。如需卸载，可传入 `bash -s -- --uninstall`（保留 `~/.config/gds`、`~/.local/state/gds` 与 `~/.cache/gds` 中的用户数据）、`--uninstall --enable portal`（或 `--portal-only`，仅卸载 GDS Portal），或 `--uninstall --purge` 一并清理 GDS 用户配置、状态与缓存。也可从 [GitHub Releases](https://github.com/GanDesktop/gds/releases) 下载对应安装包，按 [Portal 配置说明](../../../../../docs/apps/files/fedora.md#optional-gds-portal) 手动启用。

安装后，从应用菜单打开 **GDS Files**，或运行 `gds-files`。

## 定制样式
### 主题
您可以选择跟随系统主题、使用内置主题，或者自定义主题。

| 桌面环境 | 跟随的系统外观 |
| --- | --- |
| Noctalia | 系统配色、终端色板与明暗模式，包括壁纸生成的配色 |
| DankMaterialShell | 系统配色与明暗模式，包括壁纸生成的配色 |
| KDE Plasma | 系统配色方案 |
| GNOME | 系统明暗偏好与 GTK 外观 |

![外观设置：主题、圆角、动画、透明度与字体](../../assets/appearance-settings.png)

### 透明度
主界面与侧边栏的透明度可以分别调整。下面是同一窗口、同一壁纸下的效果：

| 不透明 | 半透明 |
| --- | --- |
| ![主界面与侧边栏均为 100% 不透明度](../../assets/opacity-opaque.png) | ![主界面 65%、侧边栏 35% 不透明度](../../assets/opacity-translucent.png) |

### 圆角

| 关闭圆角 | 开启圆角 |
| --- | --- |
| ![直角窗口](../../assets/corners-square.png) | ![圆角窗口](../../assets/corners-rounded.png) |

### 字体与字号
选择喜欢的字体和字号。下面使用本机字体，对比 14 px 与 20 px 的显示效果。

![同一界面在两种字号下的效果](../../assets/font-size.gif)

### 动画
侧边栏和详情面板支持展开、收起动画，也可以在外观设置中关闭。

![侧边栏和详情面板的展开与收起](../../assets/interface-animations.gif)

## 设置与数据

从主菜单进入“设置”。设置更改立即生效并自动保存。

Linux 下的数据位置如下；设置了 XDG 环境变量时，使用对应的目录：

| 内容 | 默认位置 |
| --- | --- |
| 应用设置 | `~/.config/gds/app/files/settings.toml` |
| 收藏、最近位置与各位置的视图偏好 | `~/.local/state/gds/files/state.sqlite` |
| 标准缩略图缓存 | `~/.cache/thumbnails/` |


## 文件选择器

GDS Portal 是 GDS 的桌面 Portal 后端，目前提供文件选择接口。启用 GDS Portal 后，采用该接口的应用可以唤起 Files 的原生选择器，指定打开或保存模式、文件类型、初始位置和其他选择项。

![筛选图片并多选文件的原生选择器](../../assets/file-picker.png)

## Debug

使用以下命令启用本进程的内存日志与日志面板；默认不开启此功能：

```sh
gds-files --enable-logs
```

## 许可证

GDS Files 的自有代码采用 [Apache-2.0 许可证](../../../../../LICENSE)，第三方依赖保留各自的许可证。

## 开发与集成

在仓库根目录构建开发版，或启用日志启动：

```sh
just build files
just dev files --enable-logs
```

开发环境与构建方法见[开发指南](../../../../../docs/development.md)。

集成文件选择器时，也可以通过命令行调用：

```sh
gds-files --pick-file --multiple --filter '图片:*.png,*.jpg,*.webp'
gds-files --pick-directory "$HOME/Documents"
```

命令行选择器确认后向标准输出写入 JSON，再退出；取消时不会返回选中文件。参数和返回格式见[文件选择器说明](../../../../../docs/apps/files/picker.md)。

截图与动图的复录方法见[素材录制说明](../../assets/capture.md)。
